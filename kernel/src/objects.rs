//! Objets du noyau et capacités (jalon 1.4) : le [`Kernel`] de `basalte-cap`
//! derrière un seul verrou, sur la projection physique et l'allocateur de
//! trames. Toute la logique (tables de poignées, comptes, appels système)
//! est dans `basalte-cap`, testée sur l'hôte et sous Miri ; ce module ne
//! fournit que la machine.

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_acpi::{AcpiTables, MAX_ECAMS};
use basalte_boot_info::{
    FramebufferInfo, MemoryKind, MemoryRegion, PHYS_OFFSET, PixelFormat, ScreenSpan, screen_span,
};
use basalte_cap::{FrameSource, IndexClamp, Kernel, Machine, PhysMem, ProcessRef};
use basalte_memobj::without;
use basalte_paging::{PhysAddr, VirtAddr};
use basalte_trap::{FIRST_FREE_VECTOR, LAST_MSI_VECTOR};

use crate::sync::SpinLock;
use crate::{apic, context, cpu, entry, frames, heap, pcid, println, takeover, usercopy, vmm};

/// La machine vue par `basalte-cap` : mémoire physique par la projection
/// physique, trames de l'allocateur.
pub struct KernelMachine;

impl PhysMem for KernelMachine {
    fn read(&self, addr: u64) -> u64 {
        // SAFETY: `basalte-cap` ne lit que trois sortes de trames : celles
        // qu'il a prises par `alloc_frame` (pages de slab, tables de
        // poignées, objets, tables de pages des processus), toutes de la
        // mémoire vive `Usable` ; la racine des tables du noyau
        // (`kernel_root`, trame `Loader` de `takeover`), dont il copie la
        // moitié haute ; et rien d'autre : il ne suit jamais un mot nul ou
        // périmé (un processus mort n'a plus de répertoire, `kill` saute un
        // répertoire nul, testé sur la machine simulée, qui panique à tout
        // accès hors d'une trame prise ou ajoutée). `Usable` et `Loader`
        // sont projetées inscriptibles à `PHYS_OFFSET + addr` pour toute la
        // vie du noyau (projection physique, voir `vmm::map`) ; l'adresse est alignée sur 8
        // (décalages de mots). Lecture volatile : la mémoire est partagée
        // avec ce que le noyau projette.
        unsafe { core::ptr::read_volatile((PHYS_OFFSET + addr) as *const u64) }
    }

    fn write(&mut self, addr: u64, value: u64) {
        // SAFETY: les trames prises par `alloc_frame` seulement (la racine
        // du noyau n'est jamais écrite : `basalte-cap` en copie les entrées
        // dans une trame à lui), projetées inscriptibles comme pour `read` ;
        // `&mut self` vient du verrou `KERNEL`, seul chemin vers ces
        // objets : aucune autre référence vers ce mot n'existe pendant
        // l'écriture.
        unsafe { core::ptr::write_volatile((PHYS_OFFSET + addr) as *mut u64, value) }
    }
}

impl FrameSource for KernelMachine {
    fn alloc_frame(&mut self) -> Option<u64> {
        held(0)
    }

    fn free_frame(&mut self, frame: u64) {
        // Aucun autre cœur ne garde de traduction vers la trame (0.16.0).
        crate::smp::tlb_complete();
        context::check_not_loaded_in(frame);
        frames::free(PhysAddr::new(frame), 0);
        frames::unhold(1);
    }
}

/// Bloc de `2^order` trames mis à zéro, pris pour un processus.
fn held(order: usize) -> Option<u64> {
    let first = frames::alloc_zeroed(order)?;
    frames::hold(1 << order);
    Some(first.as_u64())
}

impl IndexClamp for KernelMachine {
    #[inline]
    fn clamp(&self, i: usize, len: usize) -> Option<usize> {
        usercopy::Clamp.clamp(i, len)
    }
}

/// Racine des tables du noyau, où le cœur revient quand l'espace actif
/// meurt (posée par [`init`]).
static KERNEL_ROOT: AtomicU64 = AtomicU64::new(0);

/// Racine des tables du noyau (après [`init`]).
pub fn kernel_root() -> PhysAddr {
    PhysAddr::new(KERNEL_ROOT.load(Ordering::Relaxed))
}

impl Machine for KernelMachine {
    fn invalidate(&mut self, root: u64, va: u64) {
        if takeover::active_root().as_u64() == root {
            if let Ok(va) = VirtAddr::new(va) {
                vmm::invalidate(va);
            }
            // Tables isolées : la même page sous le PCID utilisateur.
            entry::invalidate_user_page(va);
        } else {
            // Espace inactif : ses traductions peuvent rester sous son PCID
            // (deux vues). Sa case est évincée : son prochain chargement
            // prend une case neuve, sans `NOFLUSH` (vide la vue du noyau,
            // SDM vol. 3A, 4.10.4.1), et la sortie qui suit vide la vue
            // utilisateur (`pcid`). Ses pages utilisateur ne sont jamais
            // globales. Sans PCID, tout chargement vide déjà.
            pcid::lost_translation(root);
        }
        // Les autres cœurs (0.16.0) : l'espace peut y tourner (un autre fil
        // du processus) ou rester en cache ; une demande, envoyée avant la
        // prochaine trame rendue ou la fin de la tenue du verrou.
        crate::smp::tlb_dirty();
    }

    fn retire_space(&mut self, root: u64) {
        // L'espace qui meurt est actif : le cœur revient à la racine du
        // noyau (PCID 0). Actif ou non, sa case est évincée : sa racine peut
        // resservir à un autre espace, qui prendra une case neuve, vidée
        // (voir `invalidate`), dans le cache de chaque cœur ; un autre cœur
        // qui l'a encore dans `CR3` (aucun de ses fils n'y tourne : le
        // démontage les a attendus, mais un cœur au repos garde le dernier
        // espace) revient à la racine du noyau, et chaque autre cœur vide
        // sa TLB, avant que la moindre table ne soit rendue (0.16.0).
        if takeover::active_root().as_u64() == root {
            takeover::load_root(kernel_root());
        }
        pcid::evict(root);
        crate::smp::tlb_retire(root);
        // Une sortie vers cette racine sera un changement d'espace (IBPB,
        // RSB).
        entry::forget_space(root);
    }

    fn forget_thread_state(&mut self, area: u64) {
        context::forget_area(area);
    }

    fn cpus_online(&self) -> u64 {
        crate::dispatch::serving()
    }

    fn cpus_idle(&self) -> u64 {
        crate::dispatch::idle_cpus()
    }

    fn kick(&mut self, cpu: usize, _band: u8) {
        crate::dispatch::kick(cpu);
    }

    fn current_cpu(&self) -> usize {
        entry::current_cpu()
    }

    fn read_port(&mut self, port: u16) -> u8 {
        use basalte_uart16550::PortIo;
        crate::port::X86Ports.read(port)
    }

    fn write_port(&mut self, port: u16, value: u8) {
        use basalte_uart16550::PortIo;
        crate::port::X86Ports.write(port, value);
    }

    fn prepare_line(&mut self, line: basalte_apic::ioapic::Line, vector: u8, apic_id: u32) -> bool {
        apic::prepare_line(line, vector, apic_id)
    }

    fn free_vector(&mut self, vector: u8) {
        apic::free_line(vector);
        // Le message que garde le périphérique n'a plus d'entrée (0.36.0).
        crate::iommu::withdraw(vector);
        crate::trap::GATES.free(vector);
        crate::trap::SERVED.discard(vector);
        // Vecteur dirigé vers un autre cœur (0.26.0) : rendu au cœur 0.
        crate::trap::set_owner(vector, 0);
    }

    fn apic_id_of(&self, cpu: usize) -> Option<u32> {
        crate::smp::apic_id(cpu)
    }

    fn route_vector(&mut self, vector: u8, cpu: usize, apic_id: u32) -> bool {
        if crate::iommu::interrupts_remapped() {
            // Destination sur 8 bits (format xAPIC de l'entrée).
            let Ok(d) = u8::try_from(apic_id) else {
                return false;
            };
            crate::iommu::direct(vector, d);
        }
        crate::trap::set_owner(vector, cpu);
        true
    }

    fn user_view_top(&self) -> Option<u64> {
        entry::user_view_top()
    }

    fn alloc_pair(&mut self) -> Option<u64> {
        // Bloc d'ordre 1 du buddy : deux trames, aligné sur 8 Kio.
        held(1)
    }

    fn free_pair(&mut self, first: u64) {
        crate::smp::tlb_complete();
        frames::free(PhysAddr::new(first), 1);
        frames::unhold(2);
    }

    fn alloc_block(&mut self, order: u32) -> Option<u64> {
        // Bloc du buddy, mis à zéro, aligné sur sa taille (0.19.0).
        held(order as usize)
    }

    fn free_block(&mut self, base: u64, order: u32) {
        // Plus aucune projection ne l'atteint : aucun cœur n'en garde de
        // traduction avant qu'il ne resserve.
        crate::smp::tlb_complete();
        frames::free(PhysAddr::new(base), order as usize);
        frames::unhold(1 << order);
    }

    fn zero_frame(&mut self, frame: u64) {
        // Une page de l'arène passe à un autre détenteur : aucun cœur ne
        // garde de traduction de l'ancien (0.16.0).
        crate::smp::tlb_complete();
        // SAFETY: `basalte-cap` ne met à zéro que des pages de l'arène
        // (mémoire vive `Usable` retirée de l'allocateur, projetée
        // inscriptible à `PHYS_OFFSET + frame`) et les trames d'une mémoire
        // scellée qui meurt, une fois leur alias rendu inscriptible
        // (`unseal_frame`) ; alignées sur 4 Kio ; `&mut self` vient du
        // verrou `KERNEL` : aucune référence Rust ne porte sur ces octets.
        unsafe { core::ptr::write_bytes((PHYS_OFFSET + frame) as *mut u8, 0, 4096) }
    }

    fn seal_frame(&mut self, frame: u64) -> bool {
        vmm::seal_alias(frame)
    }

    fn dma_attach(
        &mut self,
        device: u64,
        base: u64,
        pages: u64,
        writable: bool,
        owner: u64,
        budget: u64,
    ) -> (Result<u64, basalte_abi::Error>, u64) {
        crate::iommu::attach(device, base, pages, writable, owner, budget)
    }

    fn dma_confined(&mut self, device: u64) -> Result<bool, basalte_abi::Error> {
        crate::iommu::confined(device)
    }

    fn dma_detach(&mut self, id: u64, base: u64, pages: u64) -> u64 {
        crate::iommu::detach(id, base, pages)
    }

    fn dma_attach_frames(
        &mut self,
        device: u64,
        lot: basalte_cap::DmaBatch,
        writable: bool,
        owner: u64,
        budget: u64,
    ) -> (Result<u64, basalte_abi::Error>, u64) {
        crate::iommu::attach_frames(device, lot, writable, owner, budget)
    }

    fn dma_detach_frames(&mut self, id: u64, lot: basalte_cap::DmaBatch) -> u64 {
        crate::iommu::detach_frames(id, lot)
    }

    fn interrupts_remapped(&self) -> bool {
        crate::iommu::interrupts_remapped()
    }

    fn seal_frames_done(&mut self) {
        // Une éviction des PCID pour tout le pas de sceau, avant la sortie
        // de l'appel ; les autres cœurs vident leur TLB avant que le verrou
        // ne soit rendu (0.16.0).
        pcid::kernel_mapping_changed();
        crate::smp::tlb_dirty();
    }

    fn unseal_frame(&mut self, frame: u64) {
        // Scellée, la page est déjà de 4 Kio : aucune table à prendre.
        if !vmm::set_alias_writable(frame, true) {
            panic!("seal: alias of {frame:#x} not restored");
        }
        // Un droit rendu doit aussi être perdu partout (0.16.0) : une TLB
        // qui garde l'alias en lecture seule (autre cœur, ou autre PCID de
        // ce cœur) fait fauter l'écriture suivante au lieu de relire les
        // tables (SDM vol. 3A, 4.10.4.3). Vu sous quatre cœurs : la trame
        // rendue, reprise ailleurs, mise à zéro par `zero_frame` → faute de
        // protection en écriture dans la projection physique, panique.
        pcid::kernel_mapping_changed();
        crate::smp::tlb_dirty();
    }
}

// Tailles visées des objets (plan du jalon 1.4) : chacun tient dans sa
// classe de slab ; une projection tient dans la plus petite.
const _: () = {
    use basalte_cap::layout::{
        E_SIZE, I_SIZE, M_SIZE, M_TRACKED_SIZE, MAP_SIZE, MAP_TRACKED_SIZE, P_SIZE,
    };
    // 0.32.0 : 512 octets ne suffisaient plus (liste de tous les
    // processus, nom, poignées pour `stats_read`) ; la classe suivante.
    assert!(P_SIZE <= 1024);
    assert!(M_SIZE <= 128);
    assert!(E_SIZE <= 128);
    assert!(I_SIZE <= 64);
    assert!(MAP_SIZE <= 64);
    // Mémoires révocables et leurs projections (0.38.0).
    assert!(M_TRACKED_SIZE <= 256 && MAP_TRACKED_SIZE <= 128);
};

/// Une plage que la racine des périphériques doit refuser, nommée par sa
/// classe : l'autotest essaie d'en dériver la première et la dernière page.
#[derive(Clone, Copy)]
struct Probe {
    class: &'static str,
    start: u64,
    end: u64,
}

/// Plages essayées par l'autotest ([`devices`]).
const MAX_PROBES: usize = 32;

/// Nom d'un genre de région, pour un message.
pub(crate) fn kind_name(kind: MemoryKind) -> &'static str {
    match kind {
        MemoryKind::Usable => "Usable region",
        MemoryKind::Reserved => "Reserved region",
        MemoryKind::AcpiReclaimable => "AcpiReclaimable region",
        MemoryKind::AcpiNvs => "AcpiNvs region",
        MemoryKind::Loader => "Loader region",
        MemoryKind::Kernel => "Kernel region",
        MemoryKind::Firmware => "Firmware region",
        MemoryKind::FirmwareReserved => "FirmwareReserved region",
        MemoryKind::PreservedLog => "PreservedLog region",
    }
}

/// Classe des morceaux de mémoire réservée par le micrologiciel hors de
/// l'ECAM.
const RESERVED_CLASS: &str = "reserved firmware memory";

const NO_PROBE: Probe = Probe {
    class: "",
    start: 0,
    end: 0,
};

struct Probes {
    list: [Probe; MAX_PROBES],
    count: usize,
}

impl Probes {
    /// Panique décrite si la liste est pleine : une classe non essayée
    /// passerait pour vérifiée.
    fn add(&mut self, class: &'static str, start: u64, end: u64) {
        if start >= end {
            return;
        }
        if self.count == MAX_PROBES {
            panic!("caps: too many probed ranges");
        }
        self.list[self.count] = Probe { class, start, end };
        self.count += 1;
    }
}

/// Carte mémoire, gardée pour l'autotest : chaque région d'un genre exclu
/// est essayée.
static REGIONS: SpinLock<&'static [MemoryRegion]> = SpinLock::new(&[]);

/// Plages que la racine doit refuser.
static PROBES: SpinLock<Probes> = SpinLock::new(Probes {
    list: [NO_PROBE; MAX_PROBES],
    count: 0,
});

/// Plages que la racine doit donner : l'ECAM tirée de la mémoire réservée
/// par le micrologiciel.
static DERIVABLE: SpinLock<Probes> = SpinLock::new(Probes {
    list: [NO_PROBE; MAX_PROBES],
    count: 0,
});

/// Zones de la fonction d'affichage retenues (0.23.0) : l'autotest les
/// dérive et le dit.
static DISPLAY: SpinLock<Probes> = SpinLock::new(Probes {
    list: [NO_PROBE; MAX_PROBES],
    count: 0,
});

/// Fenêtres ECAM que la MCFG désigne, où qu'elles soient dans la carte :
/// l'autotest dit de chacune si la racine la donne, sans rien exiger.
static ECAM_WINDOWS: SpinLock<Probes> = SpinLock::new(Probes {
    list: [NO_PROBE; MAX_PROBES],
    count: 0,
});

/// Le noyau des objets ; `None` avant [`init`].
///
/// Posé vide dès la compilation (0.17.2) et complété sur place par
/// [`init`] : le noyau, quelques dizaines de Kio, ne passe jamais par la
/// pile de démarrage.
pub static KERNEL: SpinLock<Option<Kernel<KernelMachine>>> =
    SpinLock::kernel(Some(Kernel::empty(KernelMachine)));

/// Crée le processus racine : son compte reçoit les trames libres moins
/// la réserve du noyau (une page par tranche de 2 Mio de mémoire vive,
/// 16 pages, 18 par processeur annoncé). Pose ensuite ses capacités de
/// départ à leurs indices figés (réservés dès la création de la racine,
/// posés dans n'importe quel ordre) : racine des périphériques (sauf
/// carte incomplète, où une région de mémoire vive pourrait passer pour
/// un périphérique), arène DMA, racine des interruptions. Panique décrite
/// sans trame.
pub fn init(
    regions: &'static [MemoryRegion],
    acpi: &AcpiTables,
    lines: [Option<basalte_apic::ioapic::Line>; basalte_acpi::ISA_LINES],
    map_complete: bool,
    framebuffer: FramebufferInfo,
    display: crate::display::Spans,
) {
    let madt = &acpi.madt;
    let processors = madt.processors;
    let arena = frames::arena();
    let ram: u64 = regions
        .iter()
        .filter(|r| r.kind.is_ram_like())
        .map(|r| r.page_count)
        .sum();
    let reserve = basalte_quota::kernel_reserve(ram, u64::from(processors))
        .saturating_add(crate::iommu::uncharged_frames());
    // Le tas ne grandit plus : rien de non débité ne prend de trame hors
    // de la réserve.
    heap::freeze();
    let kernel_root = takeover::active_root().as_u64();
    KERNEL_ROOT.store(kernel_root, Ordering::Relaxed);
    let mut guard = KERNEL.lock();
    let kernel = guard.as_mut().expect("caps: kernel slot");
    kernel
        .start(reserve, kernel_root, |_| frames::counts().0)
        .unwrap_or_else(|e| panic!("caps: no frame for the root process ({e:?})"));
    // Chemin rapide des messages (4.3, 6.3) : équivalent au chemin lent
    // (test différentiel de `basalte-cap`).
    kernel.set_fast_path(true);
    // Plage du tampon d'écran annoncé, jugée contre la carte.
    let screen = screen_span(&framebuffer, regions);
    if !map_complete {
        println!("devices: none, memory map incomplete");
    } else if madt.ioapics_dropped {
        // Un IOAPIC inconnu n'est ni masqué ni exclu.
        println!("devices: none, too many IOAPICs");
    } else {
        // Espaces de configuration PCI Express désignés par la MCFG, sans
        // ambiguïté (`Ecam::window`), et tampon d'écran désigné par le
        // chargeur (`screen_span` : aucune page dans de la mémoire vive, du
        // noyau, du chargeur, de l'ACPI ou des services d'exécution) :
        // seules parties de la mémoire réservée par le micrologiciel qui
        // restent dérivables, chacune exactement sur sa plage.
        let mut ecam = [(0, 0); MAX_ECAMS];
        let mut ecams = 0;
        for w in acpi.mcfg.ecams().iter().filter_map(|e| e.window()) {
            ecam[ecams] = w;
            ecams += 1;
        }
        let ecam = &ecam[..ecams];
        // Zones de la fonction d'affichage (0.23.0, K5) : l'OpRegion, en
        // mémoire réservée ou ACPI NVS, et la mémoire volée.
        let mut holes = [(0, 0); MAX_ECAMS + 4];
        holes[..ecams].copy_from_slice(ecam);
        if let ScreenSpan::Device { start, end } = screen {
            holes[ecams] = (start, end);
        }
        holes[ecams + 1] = display.opregion.unwrap_or((0, 0));
        holes[ecams + 2] = display.stolen.unwrap_or((0, 0));
        holes[ecams + 3] = display.table.unwrap_or((0, 0));
        let holes = &holes[..ecams + 4];
        let nvs_holes = &[display.opregion.unwrap_or((0, 0))];
        let span = |r: &MemoryRegion| {
            (
                r.start,
                r.start.saturating_add(r.page_count.saturating_mul(4096)),
            )
        };
        let mut probes = PROBES.lock();
        let mut derivable = DERIVABLE.lock();
        let mut screen_reserved = false;
        for io in madt.ioapics() {
            let page = io.address & !0xFFF;
            probes.add("IOAPIC", page, page + 4096);
        }
        for (start, end) in crate::iommu::register_pages(acpi) {
            probes.add("IOMMU", start, end);
        }
        for r in regions
            .iter()
            .filter(|r| r.kind == MemoryKind::FirmwareReserved)
        {
            let (start, end) = span(r);
            for (s, e) in without(start, end, holes) {
                probes.add(RESERVED_CLASS, s, e);
            }
            for &(ws, we) in ecam {
                derivable.add("ECAM", start.max(ws), end.min(we));
            }
            if let ScreenSpan::Device { start: ss, end: se } = screen
                && start < se
                && ss < end
            {
                screen_reserved = true;
            }
        }
        // Rien autour du tampon : la page d'avant et celle d'après, si la
        // mémoire réservée les tient (et qu'aucune ECAM ne les prend),
        // sont essayées. Calcul refait ici sur le tampon annoncé, sans
        // passer par la plage percée ci-dessus.
        if screen_reserved {
            let bytes = u64::from(framebuffer.stride)
                .saturating_mul(u64::from(framebuffer.height))
                .saturating_mul(4);
            let after = framebuffer
                .addr
                .saturating_add(bytes.div_ceil(4096).saturating_mul(4096));
            let before = (framebuffer.addr & !0xFFF).saturating_sub(4096);
            for (class, page) in [
                ("page before the screen", before),
                ("page after the screen", after),
            ] {
                let reserved = regions.iter().any(|r| {
                    let (start, end) = span(r);
                    r.kind == MemoryKind::FirmwareReserved && start <= page && page < end
                });
                // Un tampon dans la mémoire volée a pour voisines des pages
                // prêtées avec elle (0.44.0).
                let lent = [display.table, display.stolen];
                let mut given = ecam.iter().copied().chain(lent.into_iter().flatten());
                if reserved && !given.any(|(s, e)| s <= page && page < e) {
                    probes.add(class, page, page.saturating_add(4096));
                }
            }
        }
        // Chaque zone d'affichage retenue : sa première et sa dernière page
        // données (autotest), la page d'avant et celle d'après refusées si
        // de la mémoire réservée ou ACPI NVS les tient hors de toute
        // plage percée.
        let mut shown = DISPLAY.lock();
        for (class, range) in [
            ("OpRegion", display.opregion),
            ("stolen memory", display.stolen),
            ("address table", display.table),
        ] {
            let Some((start, end)) = range else { continue };
            shown.add(class, start, end);
            for page in [start.saturating_sub(4096), end] {
                let guarded = regions.iter().any(|r| {
                    let (s, e) = span(r);
                    matches!(r.kind, MemoryKind::FirmwareReserved | MemoryKind::AcpiNvs)
                        && s <= page
                        && page < e
                });
                let pierced = holes.iter().any(|&(s, e)| s <= page && page < e);
                if guarded && !pierced {
                    probes.add(
                        "page next to a display range",
                        page,
                        page.saturating_add(4096),
                    );
                }
            }
        }
        drop(shown);
        let mut windows = ECAM_WINDOWS.lock();
        for &(ws, we) in ecam {
            windows.add("ECAM", ws, we);
        }
        drop((probes, derivable, windows));
        if let (true, ScreenSpan::Device { start, end }) = (screen_reserved, screen) {
            println!(
                "devices: screen {start:#x}-{end:#x} derivable inside reserved firmware memory"
            );
        }
        *REGIONS.lock() = regions;
        let lapic = apic::base_address();
        // Liste positive : seule la MMIO déclarée (`Reserved`), l'ECAM que
        // la MCFG désigne et le tampon d'écran que le chargeur désigne dans
        // la mémoire réservée par le micrologiciel, et les trous de la
        // carte restent dérivables ; tout autre genre est
        // exclu, ainsi que les pages de l'APIC local, des IOAPIC et des
        // tables ACPI lues. L'arène DMA et tout ce que le noyau prend
        // (image, pile, tables de pages, tas, dalle, métadonnées de
        // l'allocateur) sont dans des régions exclues par leur genre ;
        // l'autotest les essaie toutes.
        let excluded = regions
            .iter()
            .filter(|r| r.kind != MemoryKind::Reserved)
            .flat_map(|r| {
                let (start, end) = span(r);
                let holes: &[(u64, u64)] = match r.kind {
                    MemoryKind::FirmwareReserved => holes,
                    MemoryKind::AcpiNvs => nvs_holes,
                    _ => &[],
                };
                without(start, end, holes)
            })
            .chain([(lapic, lapic + 4096)])
            // Les IOAPIC, masqués au démarrage : un détenteur de la racine
            // ne doit pas pouvoir démasquer une broche vers un vecteur du
            // noyau ou un mode de livraison INIT, NMI ou SMI.
            .chain(madt.ioapics().iter().map(|io| {
                let page = io.address & !0xFFF;
                (page, page + 4096)
            }))
            // Les registres des unités de remappage DMA (0.18.0) : un
            // détenteur de la racine ne doit pas pouvoir couper la
            // traduction ni réécrire ses tables.
            .chain(crate::iommu::register_pages(acpi))
            // Les tables ACPI lues, si le micrologiciel les range dans une
            // région `Reserved` (scénario `acpi-reserved`), et toutes les
            // tables énumérées pour `init` (jalon 1.7) : il les lit dans
            // sa copie, jamais en place.
            .chain(apic::table_ranges().into_iter().map(|t| {
                (
                    t.addr & !0xFFF,
                    t.addr.saturating_add(t.len).next_multiple_of(4096),
                )
            }))
            .chain(apic::listed_pages());
        match kernel.install_device_root(physical_width(), excluded) {
            Ok(()) => {}
            Err(basalte_abi::Error::Exhausted) => {
                println!("devices: none, too many excluded ranges")
            }
            Err(e) => panic!("caps: device root not installed ({e:?})"),
        }
    }
    if let Some(arena) = arena {
        kernel
            .install_arena(arena.start, arena.pages)
            .unwrap_or_else(|e| panic!("caps: DMA arena not installed ({e:?})"));
    }
    kernel
        .install_interrupt_root(FIRST_FREE_VECTOR, LAST_MSI_VECTOR, apic::local_id())
        .unwrap_or_else(|e| panic!("caps: interrupt root not installed ({e:?})"));
    kernel
        .install_ioports_root(acpi.reset.map(|reset| reset.port))
        .expect("caps: I/O port root");
    kernel.install_log_root().expect("caps: log root");
    // Arrêt et redémarrage : la capacité, et les ports qui éteignent la
    // machine retirés de ce qu'un pilote peut demander.
    kernel.install_power().expect("caps: power");
    kernel.install_wall_clock().expect("caps: clock");
    kernel.install_stats().expect("caps: stats");
    kernel.name_root(b"init").expect("caps: root name");
    let (ports, count) = crate::power::reserved_ports();
    kernel
        .reserve_power_ports(&ports[..count])
        .expect("caps: power ports");
    crate::power::report();
    kernel.install_isa_lines(lines).expect("caps: ISA lines");
    let (image, pages) = crate::bootimg::frames();
    kernel
        .install_boot_image(image, pages)
        .unwrap_or_else(|e| panic!("caps: boot image not installed ({e:?})"));
    install_acpi_copy(kernel);
    install_smbios_copy(kernel);
    install_kernel_log(kernel);
    install_framebuffer(kernel, &framebuffer, screen);
    drop(guard);
}

/// Géométrie du tampon GOP passée à `init` (E4) : `rdx` = largeur |
/// hauteur << 32, `r8` = pas | format << 32 (0 : RGB, 1 : BGR) ; (0, 0)
/// sans tampon posé.
static FB_GEOMETRY: SpinLock<(u64, u64)> = SpinLock::new((0, 0));

/// Registres de géométrie du tampon GOP pour `init` (E4).
pub fn framebuffer_geometry() -> (u64, u64) {
    *FB_GEOMETRY.lock()
}

/// Plage physique `[début, fin)` du tampon d'écran posé chez `init` ;
/// (0, 0) sans tampon.
static FB_SPAN: SpinLock<(u64, u64)> = SpinLock::new((0, 0));

/// Vrai si la poignée `h` de `caller` désigne une mémoire de périphérique
/// qui recouvre le tampon d'écran : la projeter, c'est prendre l'écran
/// (0.7.13 ; le noyau cesse alors d'y dessiner).
pub fn is_screen(k: &Kernel<KernelMachine>, caller: &ProcessRef, h: u64) -> bool {
    let (start, end) = *FB_SPAN.lock();
    k.device_span(caller, h)
        .is_some_and(|(base, pages)| base < end && start < base.saturating_add(pages * 4096))
}

/// Tampon GOP pour `init` (E4, jalon 1.7) : dérivé de la racine des
/// périphériques (donc jamais de la mémoire vive ni une plage exclue ;
/// `screen` est sa plage jugée contre la carte, voir `screen_span`),
/// écriture combinée, posé à l'indice `INIT_FRAMEBUFFER`. Ligne
/// `framebuffer: <l>x<h>, stride <p>, <rgb|bgr> at index 4`, ou
/// `framebuffer: none (<raison>)` : l'indice reste vide. Une plage qui
/// touche une région d'un genre exclu la nomme (`not derivable, inside a
/// <genre> region`).
fn install_framebuffer(k: &mut Kernel<KernelMachine>, fb: &FramebufferInfo, screen: ScreenSpan) {
    let why = if fb.addr == 0 || fb.width == 0 || fb.height == 0 {
        Some("no framebuffer")
    } else if fb.stride < fb.width {
        Some("stride below width")
    } else if !fb.addr.is_multiple_of(4096) {
        Some("not page aligned")
    } else {
        None
    };
    if let Some(why) = why {
        println!("framebuffer: none ({why})");
        return;
    }
    // Quatre octets par pixel (GOP RGB ou BGR 32 bits) : plage calculée
    // par `screen_span`, arrondie à la page, sans débordement.
    let (start, end) = match screen {
        ScreenSpan::Device { start, end } => (start, end),
        ScreenSpan::Touches(kind) => {
            println!(
                "framebuffer: none (not derivable, inside a {})",
                kind_name(kind)
            );
            return;
        }
        ScreenSpan::Invalid => {
            println!("framebuffer: none (range out of bounds)");
            return;
        }
    };
    let root = k.root();
    let rights = basalte_abi::Rights::READ
        | basalte_abi::Rights::WRITE
        | basalte_abi::Rights::MAP
        | basalte_abi::Rights::DUPLICATE;
    let derived = k.sys_memory_derive(
        &root,
        u64::from(basalte_abi::INIT_DEVICE_ROOT),
        start / 4096,
        (end - start) / 4096,
        u64::from(rights.bits()),
        basalte_abi::CACHE_WRITE_COMBINING,
    );
    k.put(root);
    let h = match derived {
        Ok(h) => h,
        Err(e) => {
            println!("framebuffer: none (not derivable, {e:?})");
            return;
        }
    };
    k.install_framebuffer(h)
        .unwrap_or_else(|e| panic!("caps: framebuffer not installed ({e:?})"));
    let (format, name) = match fb.format {
        PixelFormat::Rgb => (0, "rgb"),
        PixelFormat::Bgr => (1, "bgr"),
    };
    *FB_GEOMETRY.lock() = (
        u64::from(fb.width) | u64::from(fb.height) << 32,
        u64::from(fb.stride) | format << 32,
    );
    *FB_SPAN.lock() = (start, end);
    println!(
        "framebuffer: {}x{}, stride {}, {name} at index 4",
        fb.width, fb.height, fb.stride
    );
}

/// Copie des tables ACPI pour `init` (N10, jalon 1.7) : `Memory` anonyme
/// de la racine écrite par la projection physique, puis scellée et posée
/// à l'indice `INIT_ACPI_TABLES` (`acpi: <n> tables copied for init
/// (<octets> bytes)`).
fn install_acpi_copy(k: &mut Kernel<KernelMachine>) {
    let (len, count) = apic::copy_size();
    let root = k.root();
    let mem = k
        .sys_memory_create(&root, len.div_ceil(4096), 0, 0)
        .unwrap_or_else(|e| panic!("caps: ACPI copy not created ({e:?})"));
    apic::copy_tables(|offset, bytes| crate::userinit::write_bytes(k, &root, mem, offset, bytes));
    k.put(root);
    k.install_acpi_tables(mem)
        .unwrap_or_else(|e| panic!("caps: ACPI copy not installed ({e:?})"));
    println!("acpi: {count} tables copied for init ({len} bytes)");
}

/// Copie des tables SMBIOS (0.9.0), si le chargeur en a transmis le point
/// d'entrée et que tout a été vérifié (`smbios::init`) : `Memory` anonyme
/// remplie, scellée et posée à l'indice `INIT_SMBIOS_TABLES` (`smbios:
/// copied for init (<octets> bytes)`). Une table qui ne se relit plus :
/// la copie incomplète est détruite, l'indice reste vide.
fn install_smbios_copy(k: &mut Kernel<KernelMachine>) {
    let Some(len) = crate::smbios::copy_len() else {
        return;
    };
    let root = k.root();
    let mem = k
        .sys_memory_create(&root, len.div_ceil(4096), 0, 0)
        .unwrap_or_else(|e| panic!("caps: SMBIOS copy not created ({e:?})"));
    let whole = crate::smbios::copy(|offset, bytes| {
        crate::userinit::write_bytes(k, &root, mem, offset, bytes)
    });
    if !whole {
        k.sys_handle_close(&root, mem)
            .unwrap_or_else(|e| panic!("caps: SMBIOS copy not dropped ({e:?})"));
        k.put(root);
        println!("smbios: refused (structure table unreadable), nothing handed");
        return;
    }
    k.put(root);
    k.install_smbios_tables(mem)
        .unwrap_or_else(|e| panic!("caps: SMBIOS copy not installed ({e:?})"));
    println!("smbios: copied for init ({len} bytes)");
}

/// Journal du noyau pour `init` (0.6.21) : seize trames contiguës, gardées
/// pour toujours, reçoivent le journal au format de
/// `basalte_boot_info::dmesg` et chaque ligne ensuite ; `init` les reçoit
/// en lecture seule à l'indice `INIT_KERNEL_LOG` (`dmesg: readable by init
/// at index 8 (64 KiB)`). Sans seize trames contiguës, l'indice reste
/// vide et le noyau le dit.
fn install_kernel_log(k: &mut Kernel<KernelMachine>) {
    const ORDER: usize = 4;
    const _: () = assert!(1 << ORDER == basalte_boot_info::dmesg::PRESERVED_LOG_PAGES);
    let Some(log) = frames::alloc_zeroed(ORDER) else {
        println!("dmesg: not readable by init (no sixteen contiguous frames)");
        return;
    };
    k.install_kernel_log(log.as_u64(), 1 << ORDER)
        .unwrap_or_else(|e| panic!("caps: kernel log not installed ({e:?})"));
    if !crate::console::attach_reader(log.as_u64()) {
        panic!("caps: kernel log already attached");
    }
    println!("dmesg: readable by init at index 8 (64 KiB)");
}

/// Largeur des adresses physiques (`MAXPHYADDR`) : `CPUID.80000008H:EAX`
/// bits 7 à 0, 36 sans cette feuille, au plus 52 (SDM vol. 3A, 2.2.1 et
/// 4.1.4). Une réduction par le chiffrement de la mémoire (TME) n'est pas
/// déduite : une page au-delà ferait fauter son processus, pas le noyau.
pub fn physical_width() -> u32 {
    let width = if cpu::cpuid(0x8000_0000).eax >= 0x8000_0008 {
        cpu::cpuid(0x8000_0008).eax & 0xFF
    } else {
        36
    };
    width.min(52)
}

/// Autotest `caps: ok`, à chaque démarrage : les appels système du jalon
/// tournent au nom d'un processus de test sans fil (quota de 64 pages) ;
/// à la fin tout est détruit, et le compte racine comme les trames libres
/// reviennent exactement à leur valeur de départ. Panique décrite au
/// premier écart.
/// Sert toute la liste de travail du démontage des processus : autotests
/// du démarrage, avant que l'ordonnanceur ne la serve par pas.
pub fn settle(k: &mut Kernel<KernelMachine>) {
    while k.reap(0, basalte_cap::REAP_STEP) {}
}

pub fn self_test() {
    let mut guard = KERNEL.lock();
    let k = guard.as_mut().expect("caps: kernel not initialised");
    let root = k.root();
    let start = (k.account(&root), frames::counts().0);
    let test = k
        .sys_process_create(&root, 64, 1, 0, 0)
        .unwrap_or_else(|e| panic!("caps: process_create: {e:?}"));
    let proc = k
        .process_of(&root, test)
        .unwrap_or_else(|e| panic!("caps: process_of: {e:?}"));
    // Indices figés réservés : un objet créé ne s'y pose jamais, et l'arène
    // absente (carte réduite) laisse son indice vide.
    expect(
        test & 0x7FFF > u64::from(basalte_abi::INIT_SMBIOS_TABLES),
        "object created at a boot index",
    );
    expect(
        k.lookup(&root, u64::from(basalte_abi::INIT_DMA_ARENA))
            .is_ok()
            == frames::arena().is_some(),
        "arena index not as installed",
    );
    handles(k, &root, &proc);
    projections(k, &root, test, &proc);
    devices(k, &root);
    memory(k, &root, &proc);
    active_space(k, &root);
    if k.sys_object_destroy(&root, test).is_err() || k.lookup(&root, test).is_ok() {
        panic!("caps: test process not destroyed");
    }
    // Rendue, la référence laisse finir le processus mort.
    k.put(proc);
    settle(k);
    if (k.account(&root), frames::counts().0) != start {
        panic!("caps: root account or free frames not restored");
    }
    k.put(root);
    expect(k.outstanding() == 0, "process reference not returned");
}

/// Sceau d'une mémoire anonyme (hors du bilan de [`self_test`] : la
/// découpe d'une page de 2 Mio de la projection physique garde sa table) :
/// la racine projette exécutable une mémoire de deux pages ; l'alias de
/// chaque trame dans la projection physique doit être en lecture seule,
/// puis redevenir inscriptible quand la mémoire meurt. Avec
/// `selftest-seal-alias` (scénario `seal-alias`), le noyau écrit par cet
/// alias : faute de page décrite, sinon `seal-alias: STILL WRITABLE`.
pub fn seal_self_test() {
    use basalte_abi::{ACCESS_EXECUTE, ACCESS_READ, INIT_SELF};
    const VA: u64 = 0x40_0000;
    const PAGES: u64 = 2;
    let mut guard = KERNEL.lock();
    let k = guard.as_mut().expect("caps: kernel not initialised");
    let root = k.root();
    let me = u64::from(INIT_SELF);
    let m = k
        .sys_memory_create(&root, PAGES, 0, 0)
        .unwrap_or_else(|e| panic!("seal: memory_create: {e:?}"));
    k.sys_memory_map(&root, me, m, VA, 0, PAGES, ACCESS_READ | ACCESS_EXECUTE)
        .unwrap_or_else(|e| panic!("seal: memory_map: {e:?}"));
    let mut aliases = [0; PAGES as usize];
    for (i, alias) in aliases.iter_mut().enumerate() {
        let va = VA + 4096 * i as u64;
        // Projection paresseuse : la page vient à la faute.
        k.user_fault(&root, va, ACCESS_READ | ACCESS_EXECUTE)
            .unwrap_or_else(|e| panic!("seal: page {i} not taken: {e:?}"));
        let frame = k
            .translate(&root, va)
            .map(basalte_memobj::frame_of)
            .unwrap_or_else(|| panic!("seal: page {i} not mapped"));
        *alias = PHYS_OFFSET + frame;
        if crate::physmap::is_writable(takeover::active_root(), *alias, 4096) {
            panic!("seal: writable alias at {:#x}", *alias);
        }
    }
    #[cfg(feature = "selftest-seal-alias")]
    {
        println!("seal-alias: writing {:#x}", aliases[1]);
        // SAFETY: scénario de test seulement. L'alias désigne une trame
        // d'une mémoire anonyme de la racine, prise par le sceau, que rien
        // d'autre ne lit ; l'octet est relu puis réécrit tel quel.
        unsafe {
            let p = aliases[1] as *mut u8;
            p.write_volatile(p.read_volatile());
        }
        println!("seal-alias: STILL WRITABLE");
    }
    k.sys_memory_unmap(&root, me, VA, PAGES)
        .and_then(|_| k.sys_handle_close(&root, m))
        .unwrap_or_else(|e| panic!("seal: release: {e:?}"));
    // La mémoire meurt par pas : ses alias redeviennent inscriptibles.
    settle(k);
    for alias in aliases {
        if !crate::physmap::is_writable(takeover::active_root(), alias, 4096) {
            panic!("seal: alias at {alias:#x} not restored");
        }
    }
    k.put(root);
}

/// Exige `cond`, sinon panique en nommant la vérification.
fn expect(cond: bool, what: &str) {
    if !cond {
        panic!("caps: {what}");
    }
}

/// Poignées : duplication réduite puis élargissement refusé, poignée
/// fermée refusée, `Endpoint` détenue dans deux tables détruite.
fn handles(k: &mut Kernel<KernelMachine>, root: &ProcessRef, proc: &ProcessRef) {
    use basalte_abi::{Error, Rights};
    let send = u64::from(Rights::SEND.bits());
    let dup = u64::from(Rights::DUPLICATE.bits());
    let e = k.sys_endpoint_create(proc);
    expect(e.is_ok(), "endpoint_create");
    let e = e.unwrap_or(0);
    let reduced = k.sys_handle_duplicate(proc, e, send | dup, 0, 0);
    expect(reduced.is_ok(), "reduced duplicate");
    let reduced = reduced.unwrap_or(0);
    let wider = u64::from((Rights::SEND | Rights::RECEIVE).bits());
    expect(
        k.sys_handle_duplicate(proc, reduced, wider, 0, 0) == Err(Error::AccessDenied),
        "widening not refused",
    );
    expect(k.sys_handle_close(proc, reduced).is_ok(), "handle_close");
    expect(
        k.sys_handle_close(proc, reduced) == Err(Error::InvalidHandle),
        "closed handle accepted",
    );
    let there = k.copy_handle(proc, e, root, send);
    expect(there.is_ok(), "copy to a second table");
    let there = there.map_or(0, |h| u64::from(h.raw()));
    expect(k.sys_object_destroy(proc, e).is_ok(), "object_destroy");
    expect(
        k.lookup(proc, e) == Err(Error::InvalidHandle)
            && k.lookup(root, there) == Err(Error::InvalidHandle),
        "handle survived object_destroy",
    );
}

/// Projections (N9) : une `Memory` projetée dans l'espace du processus de
/// test, détruite, reste lisible par ses tables ; ses trames reviennent au
/// `memory_unmap`. `process_status` rend le compte du processus.
fn projections(k: &mut Kernel<KernelMachine>, root: &ProcessRef, test: u64, proc: &ProcessRef) {
    use basalte_abi::{ACCESS_READ, ACCESS_WRITE, INIT_SELF};
    const VA: u64 = 0x40_0000;
    const PATTERN: u64 = 0x5113_C0DE_0000_0009;
    let me = u64::from(INIT_SELF);
    let m = k.sys_memory_create(proc, 2, 0, 0).unwrap_or(0);
    expect(
        k.sys_memory_map(proc, me, m, VA, 0, 2, ACCESS_READ | ACCESS_WRITE)
            .is_ok(),
        "memory_map",
    );
    // Projection paresseuse : aucune entrée avant la faute de page.
    expect(k.translate(proc, VA).is_none(), "lazy projection written");
    for va in [VA, VA + 4096] {
        expect(
            k.user_fault(proc, va, ACCESS_READ | ACCESS_WRITE).is_ok(),
            "page fault in a projection",
        );
    }
    let frame = k.translate(proc, VA + 4096).map(basalte_memobj::frame_of);
    expect(frame.is_some(), "projection not in the tables");
    let frame = frame.unwrap_or(0);
    KernelMachine.write(frame, PATTERN);
    expect(
        k.sys_object_destroy(proc, m).is_ok(),
        "object_destroy of a memory",
    );
    expect(
        k.translate(proc, VA + 4096).map(basalte_memobj::frame_of) == Some(frame)
            && KernelMachine.read(frame) == PATTERN,
        "projection lost with the handles",
    );
    let before = frames::counts().0;
    expect(k.sys_memory_unmap(proc, me, VA, 2).is_ok(), "memory_unmap");
    // La mémoire meurt par pas, dans la liste de travail du démontage.
    settle(k);
    expect(
        k.translate(proc, VA).is_none() && frames::counts().0 >= before + 3,
        "frames not returned at the last unmap",
    );
    let status = k.sys_process_status(root, test);
    let a = k.account(proc);
    expect(
        status.is_ok_and(|s| (s.used, s.limit) == (a.used, a.limit)),
        "process_status",
    );
}

/// Mort d'un espace actif : le cœur charge l'espace d'un processus, qui
/// est détruit ; le cœur doit être revenu à la racine du noyau avant que
/// les tables ne soient rendues (sinon il s'exécuterait sur des trames
/// libres).
fn active_space(k: &mut Kernel<KernelMachine>, root: &ProcessRef) {
    use basalte_abi::{ACCESS_READ, ACCESS_WRITE, INIT_SELF};
    let kernel = takeover::active_root();
    let h = k.sys_process_create(root, 16, 1, 0, 0);
    expect(h.is_ok(), "process_create for the active space");
    let h = h.unwrap_or(0);
    let p = k.process_of(root, h);
    expect(p.is_ok(), "process_of for the active space");
    let Ok(p) = p else { return };
    let me = u64::from(INIT_SELF);
    let m = k.sys_memory_create(&p, 1, 0, 0).unwrap_or(0);
    expect(
        k.sys_memory_map(&p, me, m, 0x40_0000, 0, 1, ACCESS_READ | ACCESS_WRITE)
            .is_ok()
            && k.user_fault(&p, 0x40_0000, ACCESS_READ | ACCESS_WRITE)
                .is_ok(),
        "memory_map in the active space",
    );
    let space = k.space_root(&p).unwrap_or(0);
    takeover::load_space(PhysAddr::new(space));
    expect(
        takeover::active_root().as_u64() == space,
        "space not loaded",
    );
    expect(
        k.sys_object_destroy(root, h).is_ok(),
        "destroy of the active space",
    );
    // L'espace est retiré par le démontage, une fois ses fils finis
    // (0.16.0 : pas avant, un fil d'un autre cœur pourrait y tourner).
    while k.reap(0, basalte_cap::REAP_STEP) {}
    expect(takeover::active_root() == kernel, "dead space still active");
    k.put(p);
}

/// Périphériques et interruptions : une page de mémoire vive refusée à la
/// racine des périphériques, par dérivation comme par projection directe
/// de la racine (sur une page de l'allocateur et sur la racine des tables
/// du noyau) ; un vecteur créé, son message MSI vers le cœur 0, puis
/// détruit.
fn devices(k: &mut Kernel<KernelMachine>, root: &ProcessRef) {
    use basalte_abi::{
        ACCESS_READ, ACCESS_WRITE, Error, INIT_DEVICE_ROOT, INIT_INTERRUPT_ROOT, INIT_SELF, Rights,
    };
    const VA: u64 = 0x40_0000;
    let device_root = u64::from(INIT_DEVICE_ROOT);
    if k.lookup(root, device_root).is_ok() {
        // Chaque classe exclue : première et dernière page refusées. Toutes
        // sont essayées avant la panique, chaque page donnée écrite : une
        // exclusion manquante nomme toutes les classes qu'elle découvre.
        let read = u64::from((Rights::READ | Rights::MAP).bits());
        let mut derived = 0u32;
        let mut refuse = |class: &str, start: u64, end: u64| {
            if start >= end {
                return;
            }
            for page in [start / 4096, (end - 1) / 4096] {
                if k.sys_memory_derive(root, device_root, page, 1, read, 0)
                    != Err(Error::AccessDenied)
                {
                    println!(
                        "caps: {class} page {:#x} derived from the device root",
                        page * 4096
                    );
                    derived += 1;
                }
            }
        };
        let probes = PROBES.lock();
        for probe in &probes.list[..probes.count] {
            refuse(probe.class, probe.start, probe.end);
        }
        // Chaque région d'un genre exclu (la mémoire réservée par le
        // micrologiciel l'est morceau par morceau, ci-dessus ; la mémoire
        // ACPI NVS hors de l'OpRegion retenue, 0.23.0).
        let opregion = {
            let shown = DISPLAY.lock();
            shown.list[..shown.count]
                .iter()
                .find(|r| r.class == "OpRegion")
                .map_or((0, 0), |r| (r.start, r.end))
        };
        for r in REGIONS
            .lock()
            .iter()
            .filter(|r| !matches!(r.kind, MemoryKind::Reserved | MemoryKind::FirmwareReserved))
        {
            let end = r.start.saturating_add(r.page_count.saturating_mul(4096));
            let holes: &[(u64, u64)] = if r.kind == MemoryKind::AcpiNvs {
                &[opregion]
            } else {
                &[]
            };
            for (s, e) in without(r.start, end, holes) {
                refuse(kind_name(r.kind), s, e);
            }
        }
        // Ce que le noyau tient, chacun par une de ses pages.
        let page_of = |virt: u64| vmm::physical(virt).map_or((0, 0), |p| (p, p + 1));
        let local = 0u64;
        for (class, (start, end)) in [
            ("kernel code", page_of(devices as fn(_, _) as usize as u64)),
            ("kernel data", page_of(&PROBES as *const _ as u64)),
            ("kernel stack", page_of(&local as *const u64 as u64)),
            ("heap", page_of(crate::layout::KERNEL_HEAP_BASE)),
            ("page tables", {
                let r = takeover::active_root().as_u64();
                (r, r + 4096)
            }),
            ("slab", (root.address(), root.address() + 1)),
            ("allocator metadata", frames::metadata()),
            ("local APIC", {
                let l = apic::base_address();
                (l, l + 4096)
            }),
        ] {
            expect(start < end, "probe address unknown");
            refuse(class, start, end);
        }
        // Une petite machine démarre sans arène.
        if let Some(a) = frames::arena() {
            refuse("DMA arena", a.start, a.start + a.pages * 4096);
        }
        for t in apic::table_ranges() {
            refuse("ACPI table", t.addr, t.addr.saturating_add(t.len));
        }
        // Toutes les tables copiées pour `init` (jalon 1.7).
        for (start, end) in apic::listed_pages() {
            refuse("ACPI table", start, end);
        }
        if derived > 0 {
            panic!("caps: {derived} excluded pages derived from the device root");
        }
        let refused = probes.list[..probes.count]
            .iter()
            .filter(|p| p.class == RESERVED_CLASS)
            .count();
        drop(probes);
        // L'ECAM désignée par la MCFG : première et dernière page données.
        let derivable = DERIVABLE.lock();
        for probe in &derivable.list[..derivable.count] {
            for page in [probe.start / 4096, (probe.end - 1) / 4096] {
                let h = k.sys_memory_derive(root, device_root, page, 1, read, 0);
                expect(
                    h.is_ok_and(|h| k.sys_handle_close(root, h).is_ok()),
                    "ECAM page not derivable from the device root",
                );
            }
        }
        match derivable.list[..derivable.count].first() {
            Some(first) => println!(
                "devices: ECAM {:#x}-{:#x} derivable ({} range{}), {refused} reserved firmware range{} refused",
                first.start,
                first.end,
                derivable.count,
                if derivable.count > 1 { "s" } else { "" },
                if refused > 1 { "s" } else { "" },
            ),
            None => println!(
                "devices: no ECAM derivable, {refused} reserved firmware range{} refused",
                if refused > 1 { "s" } else { "" },
            ),
        }
        drop(derivable);
        // Chaque fenêtre que la MCFG désigne, où qu'elle soit (trou de la
        // carte, MMIO déclarée ou mémoire réservée) : dite, jamais exigée.
        let windows = ECAM_WINDOWS.lock();
        for w in &windows.list[..windows.count] {
            let given = [w.start / 4096, (w.end - 1) / 4096]
                .into_iter()
                .all(|page| {
                    k.sys_memory_derive(root, device_root, page, 1, read, 0)
                        .is_ok_and(|h| k.sys_handle_close(root, h).is_ok())
                });
            println!(
                "devices: MCFG ECAM {:#x}-{:#x} {}",
                w.start,
                w.end,
                if given { "derivable" } else { "refused" },
            );
        }
        if windows.count == 0 {
            println!("devices: MCFG names no ECAM");
        }
        drop(windows);
        // Tant que le noyau dessine, sa fenêtre existe (0.44.1).
        let drawing = crate::console::drawing();
        expect(
            !drawing || crate::window::screen_combines(),
            "kernel screen window not write-combining",
        );
        let screen = *FB_SPAN.lock();
        let shown = DISPLAY.lock();
        for range in &shown.list[..shown.count] {
            for page in [range.start / 4096, (range.end - 1) / 4096] {
                let h = k.sys_memory_derive(root, device_root, page, 1, read, 0);
                expect(
                    h.is_ok_and(|h| k.sys_handle_close(root, h).is_ok()),
                    "display range not derivable from the device root",
                );
            }
            // D'un seul tenant, au type de cache que le pilote emploie, le
            // tampon d'écran compris s'il est dedans (0.44.0).
            use basalte_abi::Rights;
            let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP).bits());
            let cache = if range.class == "stolen memory" {
                basalte_abi::CACHE_WRITE_COMBINING
            } else {
                basalte_abi::CACHE_UNCACHED
            };
            let (first, pages) = (range.start / 4096, (range.end - range.start) / 4096);
            let whole = k.sys_memory_derive(root, device_root, first, pages, rights, cache);
            expect(
                whole.is_ok_and(|h| k.sys_handle_close(root, h).is_ok()),
                "display range not derivable in one piece",
            );
            // Tout le tampon posé pour `init`, pas une partie (0.44.1).
            if screen.0 < screen.1 && range.start <= screen.0 && screen.1 <= range.end {
                println!(
                    "devices: display {} holds the whole screen, both derived write-combining{}",
                    range.class,
                    if drawing {
                        ", as the kernel window"
                    } else {
                        ""
                    }
                );
            }
            println!(
                "devices: display {} {:#x}-{:#x} derivable",
                range.class, range.start, range.end
            );
        }
        drop(shown);
        let page = frames::alloc_zeroed(0).map_or(0, |f| f.as_u64());
        expect(
            k.sys_memory_derive(root, device_root, page / 4096, 1, read, 0)
                == Err(Error::AccessDenied),
            "RAM page derived from the device root",
        );
        let kernel_tables = takeover::active_root().as_u64();
        for target in [page, kernel_tables] {
            expect(
                k.sys_memory_map(
                    root,
                    u64::from(INIT_SELF),
                    device_root,
                    VA,
                    target / 4096,
                    1,
                    ACCESS_READ | ACCESS_WRITE,
                ) == Err(Error::AccessDenied)
                    && k.translate(root, VA).is_none(),
                "device root mapped onto RAM",
            );
        }
        frames::free(PhysAddr::new(page), 0);
    }
    let irq = k.sys_interrupt_create(root, u64::from(INIT_INTERRUPT_ROOT), 0);
    expect(irq.is_ok(), "interrupt_create");
    let irq = irq.unwrap_or(0);
    let id = u64::from(apic::local_id());
    let expected = if crate::iommu::interrupts_remapped() {
        Some((basalte_apic::msi_remapped(u16::from(FIRST_FREE_VECTOR)), 0))
    } else {
        (id <= 0xFF).then(|| (0xFEE0_0000 | id << 12, u64::from(FIRST_FREE_VECTOR)))
    };
    expect(
        k.sys_interrupt_msi_message(root, irq).ok() == expected,
        "interrupt_msi_message",
    );
    expect(
        k.sys_handle_close(root, irq).is_ok(),
        "interrupt handle_close",
    );
}

/// Mémoire : pages prises puis rendues, quota épuisé par `memory_create`,
/// arène dérivée sans `DMA` refusée à `memory_physical`, avec `DMA` rendue
/// dans l'arène.
fn memory(k: &mut Kernel<KernelMachine>, root: &ProcessRef, proc: &ProcessRef) {
    use basalte_abi::{Error, INIT_DMA_ARENA, Rights};
    let m = k.sys_memory_create(proc, 8, 0, 0);
    expect(m.is_ok(), "memory_create");
    let m = m.unwrap_or(0);
    expect(
        (0..8).all(|i| k.back_page(proc, m, i).is_ok()),
        "pages of an anonymous memory not backed",
    );
    let mut refused = Ok(0);
    for _ in 0..64 {
        refused = k.sys_memory_create(proc, 8, 0, 0);
        if refused.is_err() {
            break;
        }
    }
    expect(
        refused == Err(Error::QuotaExceeded),
        "quota not exhausted by memory_create",
    );
    // Sans arène (carte réduite), rien de plus à vérifier.
    let Some(arena) = frames::arena() else {
        return;
    };
    let rights = |r: Rights| u64::from(r.bits());
    let all = rights(Rights::READ | Rights::WRITE | Rights::MAP | Rights::DMA | Rights::DUPLICATE);
    let here = k.copy_handle(root, u64::from(INIT_DMA_ARENA), proc, all);
    expect(here.is_ok(), "arena copied to the test process");
    let here = here.map_or(0, |h| u64::from(h.raw()));
    let plain = k.sys_memory_derive(
        root,
        u64::from(INIT_DMA_ARENA),
        0,
        1,
        rights(Rights::READ),
        0,
    );
    expect(
        plain.is_ok_and(|h| k.sys_memory_physical(root, h) == Err(Error::AccessDenied)),
        "memory_physical without DMA",
    );
    if let Ok(h) = plain {
        let _ = k.sys_handle_close(root, h);
    }
    let _ = k.sys_handle_close(proc, here);
    let dma = k.sys_memory_derive(
        root,
        u64::from(INIT_DMA_ARENA),
        4,
        1,
        rights(Rights::DMA),
        0,
    );
    let address = dma.and_then(|h| k.sys_memory_physical(root, h));
    expect(
        address == Ok(arena.start + 4 * 4096),
        "memory_physical in the arena",
    );
    if let Ok(h) = dma {
        let _ = k.sys_handle_close(root, h);
    }
    // Une plage rendue puis tirée à nouveau de la racine revient à zéro.
    let page = arena.start + 4 * 4096;
    KernelMachine.write(page + 8, 0x5113_A5A5_0000_0004);
    let again = k.sys_memory_derive(
        root,
        u64::from(INIT_DMA_ARENA),
        4,
        1,
        rights(Rights::DMA),
        0,
    );
    expect(
        again.is_ok() && KernelMachine.read(page + 8) == 0,
        "arena range given again without zeroing",
    );
    if let Ok(h) = again {
        let _ = k.sys_handle_close(root, h);
    }
}

/// Épuisement d'un quota (scénario `quota-exhaust`) : un processus reçoit
/// tout ce que la racine peut donner, crée des `Memory` (512 pages, puis
/// de moitié en moitié) et en prend chaque page par `back_page`, le chemin
/// de la faute de page à venir, jusqu'au refus de son quota. L'allocateur
/// de trames ne doit jamais manquer avant (la réserve du noyau l'en
/// garde) ; tout détruit, le compte racine et les trames libres reviennent.
#[cfg(feature = "selftest-quota")]
pub fn quota_exhaust(tsc_hz: u64) {
    use basalte_abi::Error;
    // Mesures d'abord : la table racine y grandit, ses pages restent.
    let (create, lookup, destroy) = costs(tsc_hz);
    let mut guard = KERNEL.lock();
    let k = guard.as_mut().expect("quota: kernel not initialised");
    let root = k.root();
    let start = (k.account(&root), frames::counts().0);
    // Réserve du noyau : les trames libres que nul compte ne peut prendre.
    let reserve = start.1.saturating_sub(start.0.free());
    // L'objet `Process` prend peut-être une page de slab à la racine.
    let mut quota = k.account(&root).free();
    let test = loop {
        match k.sys_process_create(&root, quota, 1, 0, 0) {
            Ok(h) => break h,
            Err(Error::QuotaExceeded) if quota > k.min_process_quota() => quota -= 1,
            Err(e) => panic!("quota: process_create: {e:?}"),
        }
    };
    let proc = k
        .process_of(&root, test)
        .unwrap_or_else(|e| panic!("quota: process_of: {e:?}"));
    let mut chunk = 512;
    while chunk > 0 {
        match k.sys_memory_create(&proc, chunk, 0, 0) {
            Ok(h) => {
                for i in 0..chunk {
                    if let Err(e) = k.back_page(&proc, h, i) {
                        panic!("quota: frame allocator empty before the quota ({e:?})");
                    }
                }
            }
            Err(Error::QuotaExceeded) => chunk /= 2,
            Err(e) => panic!("quota: memory_create: {e:?}"),
        }
    }
    let used = k.account(&proc).used;
    // Tout ce qui était promis est pris, sauf ce que la racine et le
    // processus n'ont pas pu dépenser : la réserve doit être intacte.
    let unspent = k.account(&root).free() + k.account(&proc).free();
    let left = frames::counts().0;
    if left < reserve + unspent {
        panic!("quota: kernel reserve eaten ({left} frames left, {reserve} reserved)");
    }
    // Avec une IOMMU, la réserve couvre aussi ses tables de contexte.
    let contexts = crate::iommu::take_every_bus();
    if contexts > 0 {
        println!("quota: {contexts} context tables taken at exhaustion, one per bus");
    }
    if k.sys_object_destroy(&root, test).is_err() {
        panic!("quota: test process not destroyed");
    }
    k.put(proc);
    settle(k);
    // Le noyau garde les tables de contexte.
    let end = (k.account(&root), frames::counts().0 + contexts);
    k.put(root);
    drop(guard);
    if end != start {
        panic!("quota: root account or free frames not restored");
    }
    println!("cost: object {create} ns, lookup {lookup} ns, destroy {destroy} ns per handle");
    println!("quota: kernel reserve {reserve} frames kept");
    println!("quota: exhausted at {used} pages, frames intact");
}

/// Coûts mesurés au TSC, en nanosecondes : créer une `Endpoint` (moyenne
/// sur 1 000), trouver une poignée (moyenne sur 100 000), détruire un
/// objet tenu par 1 001 poignées (par poignée) ; le minimum de 25 paires
/// de tours, un battement de la minuterie (10 ms) entre deux paires. Tout
/// est rendu. À appeler interruptions masquées, sans verrou tenu.
#[cfg(feature = "selftest-quota")]
fn costs(tsc_hz: u64) -> (u64, u64, u64) {
    // Un hôte chargé peut ralentir plusieurs tours de suite (cinq tours
    // consécutifs, jusqu'à 0.4.13, ont tous été mesurés dix fois trop
    // lents sous 32 machines en parallèle) : les tours sont étalés sur
    // 250 ms et le minimum est retenu ; `xtask` borne les valeurs sous KVM.
    // Deux tours de suite après chaque attente : le premier, juste après
    // `hlt`, trouve le processeur et ses caches refroidis (création
    // mesurée deux fois plus lente, 13 à 14 ns au lieu de 6 à 7).
    const SLOTS: usize = 25;
    let mut best = (u64::MAX, u64::MAX, u64::MAX);
    for slot in 0..SLOTS {
        if slot > 0 {
            cpu::wait_for_interrupt();
        }
        let mut guard = KERNEL.lock();
        let k = guard.as_mut().expect("cost: kernel not initialised");
        for _ in 0..2 {
            let (c, l, d) = cost_round(k, tsc_hz);
            best = (best.0.min(c), best.1.min(l), best.2.min(d));
        }
    }
    best
}

/// Un tour de mesure : création de 1 000 `Endpoint`, 100 000 recherches,
/// destruction d'un objet tenu par 1 001 poignées.
#[cfg(feature = "selftest-quota")]
fn cost_round(k: &mut Kernel<KernelMachine>, tsc_hz: u64) -> (u64, u64, u64) {
    const OBJECTS: u64 = 1000;
    const LOOKUPS: u64 = 100_000;
    const COPIES: u64 = 1000;
    let ns = |cycles: u64, n: u64| cycles * 1_000_000_000 / tsc_hz.max(1) / n;
    let root = k.root();
    let mut made = [0u64; OBJECTS as usize];
    let t0 = cpu::rdtsc();
    for h in made.iter_mut() {
        *h = k.sys_endpoint_create(&root).unwrap_or(0);
    }
    let create = ns(cpu::rdtsc() - t0, OBJECTS);
    let t0 = cpu::rdtsc();
    let mut found = 0;
    for i in 0..LOOKUPS {
        found += u64::from(k.lookup(&root, made[(i % OBJECTS) as usize]).is_ok());
    }
    let lookup = ns(cpu::rdtsc() - t0, LOOKUPS);
    expect(found == LOOKUPS, "cost: lookup failed");
    for &h in &made[1..] {
        let _ = k.sys_handle_close(&root, h);
    }
    let all = u64::from(basalte_abi::Rights::for_creator(basalte_abi::ObjectType::Endpoint).bits());
    for _ in 0..COPIES {
        expect(
            k.sys_handle_duplicate(&root, made[0], all, 0, 0).is_ok(),
            "cost: duplicate",
        );
    }
    // Révocation entière : l'appel (au plus `DESTROY_STEP` poignées) puis
    // la liste de travail du démontage, qui vide le reste (0.5.3) ; les
    // cases reviennent à la table avant le tour suivant.
    let t0 = cpu::rdtsc();
    expect(
        k.sys_object_destroy(&root, made[0]).is_ok(),
        "cost: destroy",
    );
    while k.reap(0, basalte_cap::REAP_STEP) {}
    let destroy = ns(cpu::rdtsc() - t0, COPIES + 1);
    k.put(root);
    (create, lookup, destroy)
}
