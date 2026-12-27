//! Remappage DMA (Intel VT-d, 0.18.0, demande W1 du pilote Wi-Fi).
//!
//! Le noyau lit la DMAR, projette les registres de chaque unité, puis
//! active la traduction sur ses propres tables. Toute fonction PCI voit
//! d'abord le domaine commun : les plages réservées (RMRR) de la DMAR, à
//! l'identique (adresse vue par le périphérique = adresse physique), rien
//! d'autre de la mémoire vive, pas même l'arène DMA (0.36.0, constat D-2 de
//! l'audit : une carte jamais attachée lisait les tampons d'arène de tous
//! les pilotes). `memory_attach` confine ensuite une fonction dans son propre domaine, où n'entrent que les
//! mémoires DMA qu'on y attache et les plages réservées qui la nomment ;
//! la fin d'une mémoire attachée la retire du domaine, TLB de l'unité
//! invalidée avant que ses pages ne resservent. Tout autre accès est
//! refusé par l'unité, relevé par le cœur 0 avant chaque repos et écrit
//! au journal ; le système continue.
//!
//! L'écran du micrologiciel (0.40.0) : la carte graphique intégrée lit son
//! image en mémoire, et rien n'oblige le micrologiciel à déclarer cette
//! mémoire en plage réservée. Elle a donc dès l'activation un domaine à
//! elle, l'image du micrologiciel en lecture seule, plus les plages réservées
//! qui la nomment. Une attache les garde ; le pilote parti, elle retrouve ce
//! domaine. Aucune autre fonction ne voit cette image, et une plage réservée
//! qui la recouvre n'y change rien (0.42.1) : cette partie reste en lecture
//! pour la carte, fermée aux autres. Image inconnue : la carte a ses plages
//! réservées en écriture, et celles qui ne nomment qu'elle ne sont à personne
//! d'autre (0.42.2). Qui tient la carte peut donc lire
//! l'écran par elle, et un travail laissé dans la carte le peut encore après
//! son pilote.
//!
//! Sans DMAR (ou DMAR refusée), rien ne change : le journal le dit, et
//! `memory_attach` réussit sans effet. Les registres des unités sont
//! retirés de la racine des périphériques dans tous les cas.
//!
//! Remappage des interruptions (0.21.0) : si chaque unité le prend en
//! charge (file d'invalidation comprise), le noyau pose une table d'une
//! page, où un vecteur de périphérique (33 à 239) n'a d'entrée que de sa
//! création à sa fin (0.36.0), et refuse le format compatible. Un message MSI désigne alors
//! l'entrée de son vecteur (`interrupt_msi_message`), une broche d'IOAPIC
//! aussi ; tout autre message (vecteur 240 à 255, entrée absente, format
//! compatible) est refusé par l'unité et écrit au journal. Toutes les
//! invalidations passent ensuite par la file.
//!
//! Limites : segment PCI 0 seul ; portées d'un seul pas (un chemin à
//! travers des ponts n'est pas suivi) ; source d'une interruption non
//! vérifiée (un périphérique peut lever le vecteur d'un autre, jamais un
//! vecteur hors de la réserve) ; carte graphique jamais remise à zéro entre
//! deux pilotes (cela éteindrait l'écran que ce module garde allumé).

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_abi::Error;
use basalte_acpi::AcpiTables;
use basalte_acpi::dmar::{Dmar, MAX_UNITS};
use basalte_arch::PAGE_SIZE;
use basalte_boot_info::PHYS_OFFSET;
use basalte_cap::{DmaBatch, FrameSource, PhysMem};
use basalte_iommu::ir::{self, Queue};
use basalte_iommu::{self as vtd, Capabilities, Fault, MapError, Registers, Stuck, Tables};
use basalte_paging::{PageFlags, PhysAddr, VirtAddr};
use basalte_trap::{FIRST_FREE_VECTOR, LAST_MSI_VECTOR};

use crate::display::FUNCTION as DISPLAY;
use crate::layout::IOMMU_WINDOW;
use crate::sync::SpinLock;
use crate::{frames, println, vmm};

/// Domaines propres au plus (fonctions confinées par `memory_attach`).
const MAX_DOMAINS: usize = 64;
/// Identifiant du domaine commun ; ceux des domaines propres suivent.
const COMMON_DID: u16 = 1;
/// Celui de la carte graphique intégrée tant qu'aucun pilote ne l'attache,
/// si elle a une image ou des plages réservées à elle seule ; sinon le premier des domaines propres.
const INHERITED_DID: u16 = 2;
/// Fautes relevées au plus par unité et par relevé.
const FAULTS_PER_REPORT: usize = 8;

/// Registres d'une unité : inscriptibles, non exécutables, non cachables.
const REGISTER_FLAGS: PageFlags = PageFlags {
    writable: true,
    executable: false,
    user: false,
    global: false,
    uncached: true,
};

/// La traduction est en marche sur au moins une unité.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Les interruptions sont remappées par chaque unité.
static REMAPPED: AtomicBool = AtomicBool::new(false);

/// Registres projetés d'une unité, à l'adresse virtuelle `va`.
struct Mapped {
    va: u64,
}

impl Registers for Mapped {
    fn read32(&mut self, offset: u64) -> u32 {
        // SAFETY: `va` est la page de registres de l'unité, projetée non
        // cachable à `IOMMU_WINDOW` par `init` et jamais retirée ; les
        // décalages viennent de `basalte-iommu` (dans la page, alignés).
        unsafe { ((self.va + offset) as *const u32).read_volatile() }
    }
    fn write32(&mut self, offset: u64, value: u32) {
        // SAFETY: comme `read32`.
        unsafe { ((self.va + offset) as *mut u32).write_volatile(value) }
    }
    fn read64(&mut self, offset: u64) -> u64 {
        // SAFETY: comme `read32`.
        unsafe { ((self.va + offset) as *const u64).read_volatile() }
    }
    fn write64(&mut self, offset: u64, value: u64) {
        // SAFETY: comme `read32`.
        unsafe { ((self.va + offset) as *mut u64).write_volatile(value) }
    }
}

/// Tables des unités : trames de l'allocateur, lues et écrites par la
/// projection physique, chaque mot écrit vidé du cache (`clflush`) pour
/// une unité sans cohérence.
struct KernelTables;

impl PhysMem for KernelTables {
    fn read(&self, addr: u64) -> u64 {
        // SAFETY: `basalte-iommu` ne lit que les tables que ce module a
        // prises par `alloc_frame` (mémoire vive projetée à
        // `PHYS_OFFSET + addr`), alignées sur 8 ; verrou `STATE` tenu.
        unsafe { ((PHYS_OFFSET + addr) as *const u64).read_volatile() }
    }
    fn write(&mut self, addr: u64, value: u64) {
        // SAFETY: comme `read`.
        unsafe { ((PHYS_OFFSET + addr) as *mut u64).write_volatile(value) }
    }
}

impl FrameSource for KernelTables {
    fn alloc_frame(&mut self) -> Option<u64> {
        frames::alloc_zeroed(0).map(|f| f.as_u64())
    }
    fn free_frame(&mut self, frame: u64) {
        frames::free(PhysAddr::new(frame), 0);
    }
}

impl Tables for KernelTables {
    fn flush(&mut self, addr: u64) {
        // SAFETY: `clflush` d'une adresse de la projection physique d'une
        // table prise par ce module ; `sfence` ordonne le vidage avant
        // toute commande à l'unité.
        unsafe {
            core::arch::asm!(
                "clflush [{0}]",
                "sfence",
                in(reg) PHYS_OFFSET + addr,
                options(nostack, preserves_flags)
            );
        }
    }
}

#[derive(Clone, Copy)]
struct Unit {
    va: u64,
    caps: Capabilities,
    /// Traduction en marche.
    on: bool,
    /// File d'invalidation, si elle est en marche : toute invalidation
    /// passe alors par elle.
    queue: Option<Queue>,
}

impl Unit {
    /// Tampon d'écriture vidé, puis TLB (et cache des contextes si
    /// `contexts`) invalidés, par la file si elle est en marche.
    fn invalidate(&mut self, contexts: bool) -> Result<(), Stuck> {
        let regs = &mut Mapped { va: self.va };
        vtd::flush_write_buffer(regs, self.caps)?;
        match (&mut self.queue, contexts) {
            (Some(q), true) => q.invalidate_translations(regs, &mut KernelTables),
            (Some(q), false) => q.invalidate_iotlb(regs, &mut KernelTables),
            (None, true) => {
                vtd::invalidate_contexts(regs).and_then(|()| vtd::invalidate_iotlb(regs, self.caps))
            }
            (None, false) => vtd::invalidate_iotlb(regs, self.caps),
        }
    }
}

/// Domaine propre d'une fonction confinée (0.33.0, audit B3) : ses
/// tables sont débitées au compte `owner` et rendues, racine comprise,
/// quand sa dernière page ouverte sort.
#[derive(Clone, Copy, Default)]
struct Domain {
    function: u16,
    root: u64,
    did: u16,
    owner: u64,
    /// Pages ouvertes par `attach` et `attach_frames`, hors plages
    /// réservées.
    pages: u64,
    /// Tables prises (racine comprise), toutes débitées à `owner`.
    tables: u64,
}

/// Tables d'un domaine : prises de l'allocateur, `budget` au plus,
/// comptées pour être débitées au compte du domaine.
struct Charged {
    budget: u64,
    taken: u64,
}

impl PhysMem for Charged {
    fn read(&self, addr: u64) -> u64 {
        KernelTables.read(addr)
    }
    fn write(&mut self, addr: u64, value: u64) {
        KernelTables.write(addr, value);
    }
}

impl FrameSource for Charged {
    fn alloc_frame(&mut self) -> Option<u64> {
        if self.taken == self.budget {
            return None;
        }
        let frame = KernelTables.alloc_frame()?;
        self.taken += 1;
        frames::hold(1);
        Some(frame)
    }
    fn free_frame(&mut self, frame: u64) {
        KernelTables.free_frame(frame);
        frames::unhold(1);
    }
}

impl Tables for Charged {
    fn flush(&mut self, addr: u64) {
        KernelTables.flush(addr);
    }
}

struct State {
    dmar: Option<Dmar>,
    units: [Option<Unit>; MAX_UNITS],
    levels: u8,
    /// Fenêtre ECAM du segment 0 : `[début, fin)`.
    ecam: (u64, u64),
    /// Table des bus, commune aux unités.
    root_table: u64,
    /// Table des contextes commune : toute fonction dans le domaine commun.
    common_contexts: u64,
    /// Table des contextes propre à chaque bus qui a une fonction
    /// confinée (0 : la commune).
    bus_contexts: [u64; 256],
    common_root: u64,
    /// Ce que la carte graphique intégrée lit pour l'image du micrologiciel
    /// (plages vides : rien), et la table de son domaine (0 : aucun, elle est
    /// dans le domaine commun).
    inherited: [(u64, u64); 2],
    inherited_root: u64,
    domains: [Domain; MAX_DOMAINS],
    domain_count: usize,
    /// Table de remappage des interruptions (0 : aucune) et identifiant
    /// APIC du cœur 0, destination de chaque entrée.
    interrupt_table: u64,
    destination: u8,
    /// Plage réservée simulée au nom de la carte graphique et de sa voisine.
    #[cfg(feature = "selftest-display-overlap")]
    simulated: (u64, u64),
}

static STATE: SpinLock<State> = SpinLock::new(State {
    dmar: None,
    units: [None; MAX_UNITS],
    levels: 0,
    ecam: (0, 0),
    root_table: 0,
    common_contexts: 0,
    bus_contexts: [0; 256],
    common_root: 0,
    inherited: [(0, 0); 2],
    inherited_root: 0,
    domains: [Domain {
        function: 0,
        root: 0,
        did: 0,
        owner: 0,
        pages: 0,
        tables: 0,
    }; MAX_DOMAINS],
    domain_count: 0,
    interrupt_table: 0,
    destination: 0,
    #[cfg(feature = "selftest-display-overlap")]
    simulated: (0, 0),
});

/// Pages de registres des unités que la DMAR déclare, à retirer de la
/// racine des périphériques (même si le noyau n'active rien : un
/// détenteur de la racine ne doit jamais atteindre une unité).
pub fn register_pages(acpi: &AcpiTables) -> impl Iterator<Item = (u64, u64)> + Clone + '_ {
    let units = match &acpi.dmar {
        Some(Ok(dmar)) => dmar.units(),
        _ => &[],
    };
    units.iter().map(|u| (u.registers, u.registers + PAGE_SIZE))
}

/// Lit la DMAR, construit le domaine commun et active la traduction, si
/// chaque unité atteint l'arène DMA (`arena`, s'il y en a une) ; écrit au
/// journal ce qui est fait ou pourquoi rien ne l'est. `inherited` : ce que la
/// carte graphique intégrée, s'il y en a une, lit pour l'image du
/// micrologiciel.
pub fn init(acpi: &AcpiTables, arena: Option<(u64, u64)>, inherited: Option<[(u64, u64); 2]>) {
    // La fenêtre ECAM du segment 0 sert `memory_attach` même sans IOMMU
    // (la page de configuration doit être celle d'une fonction).
    let ecam = acpi
        .mcfg
        .ecams()
        .iter()
        .find(|e| e.segment == 0)
        .and_then(|e| e.window());
    STATE.lock().ecam = ecam.unwrap_or((0, 0));
    let dmar = match &acpi.dmar {
        None => return println!("iommu: none, DMA not confined"),
        Some(Err(e)) => return println!("iommu: none, DMAR refused ({e}), DMA not confined"),
        Some(Ok(dmar)) => *dmar,
    };
    let why = if dmar.dropped {
        Some("more units, ranges or scopes than the kernel holds")
    } else if dmar.units().is_empty() {
        Some("no remapping unit")
    } else if dmar.units().iter().any(|u| u.segment != 0) {
        Some("a unit outside PCI segment 0")
    } else {
        None
    };
    if let Some(why) = why {
        return println!("iommu: none, {why}, DMA not confined");
    }
    let Some(ecam) = ecam else {
        return println!("iommu: none, no ECAM for segment 0, DMA not confined");
    };
    let mut state = STATE.lock();
    for (i, u) in dmar.units().iter().enumerate() {
        let va = IOMMU_WINDOW + i as u64 * PAGE_SIZE;
        let virt = VirtAddr::new(va).expect("iommu: non-canonical window");
        vmm::map(virt, PhysAddr::new(u.registers), REGISTER_FLAGS)
            .unwrap_or_else(|e| panic!("iommu: cannot map {:#x}: {e}", u.registers));
        let caps = Capabilities::read(&mut Mapped { va });
        // Registres de faute annoncés près de 16 Kio plus loin (D-6).
        #[cfg(feature = "selftest-adverse")]
        let caps = Capabilities {
            cap: caps.cap | 0x3FF << 24,
            ..caps
        };
        state.units[i] = Some(Unit {
            va,
            caps,
            on: false,
            queue: None,
        });
    }
    let caps = || state.units.iter().flatten().map(|u| u.caps);
    // Une seule page de registres est projetée, et retirée de la racine des
    // périphériques, par unité (0.36.0, constat D-6 de l'audit).
    if !caps().all(|c| c.registers_fit(PAGE_SIZE)) {
        return println!("iommu: none, a unit's registers span pages, DMA not confined");
    }
    let Some(levels) = vtd::common_levels(caps()) else {
        return println!("iommu: none, no table depth common to every unit, DMA not confined");
    };
    let width = caps()
        .map(|c| c.width())
        .min()
        .unwrap_or(0)
        .min(12 + 9 * levels);
    #[cfg(feature = "selftest-display-overlap")]
    let inherited = inherited.map(|ranges| state.simulate_overlap(ranges));
    let reserved = dmar.reserved().iter().filter(|r| r.segment == 0);
    let too_wide = |end: u64| end > 1 << width;
    if arena.is_some_and(|(start, pages)| too_wide(start + pages * PAGE_SIZE))
        || reserved.clone().any(|r| too_wide(r.end))
    {
        return println!("iommu: none, memory beyond the {width}-bit unit width, DMA not confined");
    }
    let t = &mut KernelTables;
    let frame = |t: &mut KernelTables| t.alloc_frame().expect("iommu: no frame for a table");
    let common = frame(t);
    for (start, end) in inherited.into_iter().flatten().filter(|r| too_wide(r.1)) {
        println!(
            "iommu: display image {start:#x}-{end:#x} beyond the {width}-bit unit width, not kept, the screen may go dark"
        );
    }
    state.inherited = vtd::image_ranges(inherited.unwrap_or_default(), 1 << width);
    // Une plage au nom de la seule carte graphique n'ouvre rien aux autres
    // (0.42.2) : la carte l'a dans son domaine, même sans image connue.
    let own = reserved.clone().any(|r| r.scopes.only(DISPLAY));
    let named = reserved.map(|r| ((r.start, r.end), r.scopes.only(DISPLAY)));
    #[cfg(feature = "selftest-display-overlap")]
    let named = named.chain([(state.simulated, false)]);
    let mut ranges = 0;
    for (range, alone) in named {
        if !alone {
            state
                .map_reserved(t, common, levels, range)
                .expect("iommu: common domain");
            ranges += 1;
        }
        if state
            .inherited
            .iter()
            .any(|i| i.0 < range.1 && range.0 < i.1)
        {
            println!(
                "iommu: reserved range {:#x}-{:#x} overlaps the firmware image, kept read-only for 00:02.0 and closed to any other function",
                range.0, range.1
            );
        }
    }
    let contexts = frame(t);
    let (low, high) = vtd::context_entry(common, levels, COMMON_DID);
    for i in 0..256 {
        write_entry(t, contexts + i * 16, low, high);
    }
    let root_table = frame(t);
    let (low, high) = vtd::root_entry(contexts);
    for bus in 0..256 {
        write_entry(t, root_table + bus * 16, low, high);
    }
    state.dmar = Some(dmar);
    state.levels = levels;
    state.ecam = ecam;
    state.root_table = root_table;
    state.common_contexts = contexts;
    state.common_root = common;
    if own || state.inherited != [(0, 0); 2] {
        state.inherit().expect("iommu: inherited domain");
        #[cfg(feature = "selftest-display-overlap")]
        state.measure_attach();
    }
    let mut on = 0;
    for unit in state.units.iter_mut().flatten() {
        match vtd::enable(&mut Mapped { va: unit.va }, unit.caps, root_table) {
            Ok(()) => {
                unit.on = true;
                on += 1;
            }
            Err(Stuck(step)) => println!("iommu: a unit is stuck ({step}), its DMA not confined"),
        }
    }
    let remapping = remap_interrupts(&mut state);
    drop(state);
    if on > 0 {
        ACTIVE.store(true, Ordering::Release);
        println!(
            "iommu: {on} unit{}, translation on ({levels} levels), common domain: {ranges} reserved range{}",
            if on > 1 { "s" } else { "" },
            if ranges == 1 { "" } else { "s" },
        );
        match remapping {
            Ok(()) => println!(
                "iommu: interrupts remapped, vectors {FIRST_FREE_VECTOR} to {LAST_MSI_VECTOR} only"
            ),
            Err(why) => println!("iommu: interrupts not remapped, {why}"),
        }
        let (kept, translated) = {
            let mut state = STATE.lock();
            (state.inherited, state.unit_of(DISPLAY).is_some())
        };
        if inherited.is_some() && !translated {
            println!("iommu: display 00:02.0 not translated, its DMA not confined");
        } else if inherited.is_some() {
            for (start, end) in kept.into_iter().filter(|r| r.0 < r.1) {
                println!(
                    "iommu: display 00:02.0 keeps reading {start:#x}-{end:#x}, the firmware image"
                );
            }
            if kept == [(0, 0); 2] {
                println!(
                    "iommu: display 00:02.0 has no known image in memory, its screen may go dark"
                );
            }
        }
    }
}

/// Met en marche la file d'invalidation puis le remappage des
/// interruptions de chaque unité, si toutes le peuvent : table d'une page,
/// une place par vecteur de la réserve des périphériques, vide tant que le
/// vecteur n'est pas attribué. Sinon rien, et la raison.
fn remap_interrupts(state: &mut State) -> Result<(), &'static str> {
    let units = || state.units.iter().flatten();
    if units().any(|u| !u.on) {
        return Err("a unit is not translating");
    }
    if !units().all(|u| u.caps.queued_invalidation() && u.caps.interrupt_remapping()) {
        return Err("a unit cannot");
    }
    let destination =
        u8::try_from(crate::apic::local_id()).map_err(|_| "APIC identifier beyond 255")?;
    let t = &mut KernelTables;
    let frame = |t: &mut KernelTables| t.alloc_frame().expect("iommu: no frame for interrupts");
    // Toute entrée absente : celle d'un vecteur n'est posée qu'à sa
    // création (0.36.0, constat C1 de l'audit).
    let table = frame(t);
    for unit in state.units.iter_mut().flatten() {
        let mut queue = Queue::new(frame(t), frame(t));
        let regs = &mut Mapped { va: unit.va };
        stuck(queue.enable(regs));
        unit.queue = Some(queue);
        let queue = unit.queue.as_mut().expect("iommu: queue");
        stuck(ir::enable(regs, queue, t, table));
    }
    state.interrupt_table = table;
    state.destination = destination;
    REMAPPED.store(true, Ordering::Release);
    Ok(())
}

/// Trames que le noyau peut encore prendre hors de tout compte : une table
/// de contextes par bus, gardée (0.36.0, constat D-4 de l'audit).
pub fn uncharged_frames() -> u64 {
    if ACTIVE.load(Ordering::Acquire) {
        256
    } else {
        0
    }
}

/// Scénario `quota-exhaust-iommu` (constat D-4) : quota épuisé, une table
/// des contextes pour chacun des 256 bus, comme si une carte y était
/// attachée. Rend les trames prises ; panique si l'allocateur manque.
#[cfg(feature = "selftest-quota")]
pub fn take_every_bus() -> u64 {
    if !ACTIVE.load(Ordering::Acquire) {
        return 0;
    }
    let before = crate::frames::counts().0;
    let mut state = STATE.lock();
    for bus in 0..256 {
        if !state.own_contexts(bus) {
            panic!("quota: no frame left for the contexts of bus {bus}");
        }
    }
    before - crate::frames::counts().0
}

/// Vrai si les interruptions des périphériques passent par la table du
/// noyau : un message doit désigner l'entrée de son vecteur.
pub fn interrupts_remapped() -> bool {
    REMAPPED.load(Ordering::Acquire)
}

/// L'entrée de `vector` est déclenchée par niveau (`level`) ou par front ;
/// cache des entrées de chaque unité invalidé. Rien sans remappage, ni
/// pour un vecteur hors de la réserve (aucune entrée n'est jamais posée
/// pour lui).
pub fn set_trigger(vector: u8, level: bool) {
    write_route(vector, None, level);
}

/// L'entrée de `vector` désigne le cœur d'identifiant `destination`, par
/// front (0.26.0, K6 : un MSI dirigé vers un cœur choisi) ; cache des
/// entrées invalidé. Rien sans remappage ni hors de la réserve.
pub fn direct(vector: u8, destination: u8) {
    write_route(vector, Some(destination), false);
}

/// L'entrée de `vector`, rendu à la réserve, est absente (0.36.0, C1) : un
/// périphérique qui garde son message n'interrompt plus personne. L'unité
/// le refuse sans relever de faute : la carte d'un pilote mort remplirait
/// le journal, une ligne par message.
pub fn withdraw(vector: u8) {
    if has_entry(vector) {
        let mut state = STATE.lock();
        SILENCED[usize::from(vector / 64)].fetch_and(!(1 << (vector % 64)), Ordering::AcqRel);
        change_entry(&mut state, vector, |_, _| ir::WITHDRAWN);
    }
}

/// Vecteurs dont l'entrée est tue ([`silence`]), un bit chacun. Écrit sous
/// le verrou `STATE`, avec l'entrée ; lu sans lui.
static SILENCED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Vecteurs tus, un bit chacun.
pub fn silenced() -> [u64; 4] {
    SILENCED.each_ref().map(|w| w.load(Ordering::Acquire))
}

/// L'entrée de `vector` ne livre plus (0.36.0, C1) : sa source se tait à
/// l'unité, sans retenir aucun autre vecteur ni relever une faute par
/// message perdu. Appelé par le gestionnaire d'interruption : `STATE`
/// masque les interruptions du cœur qui le tient. Faux sans remappage ou
/// sans entrée présente : rien n'est fait.
pub fn silence(vector: u8) -> bool {
    has_entry(vector) && {
        let mut state = STATE.lock();
        let present = entry_of(&state, vector) & 1 != 0;
        if present {
            SILENCED[usize::from(vector / 64)].fetch_or(1 << (vector % 64), Ordering::AcqRel);
            change_entry(&mut state, vector, |low, high| {
                (ir::silenced(low, true), high)
            });
        }
        present
    }
}

/// L'entrée de `vector` livre de nouveau. Vrai si elle était tue : un
/// message a pu se perdre entre-temps.
pub fn unsilence(vector: u8) -> bool {
    let (word, bit) = (&SILENCED[usize::from(vector / 64)], 1 << (vector % 64));
    word.load(Ordering::Acquire) & bit != 0 && {
        let mut state = STATE.lock();
        let was = word.fetch_and(!bit, Ordering::AcqRel) & bit != 0;
        if was {
            change_entry(&mut state, vector, |low, high| {
                (ir::silenced(low, false), high)
            });
        }
        was
    }
}

/// Seuls les vecteurs de la réserve ont une entrée : jamais 240 à 255.
fn has_entry(vector: u8) -> bool {
    interrupts_remapped() && (FIRST_FREE_VECTOR..=LAST_MSI_VECTOR).contains(&vector)
}

/// Mot bas de l'entrée de `vector`.
fn entry_of(state: &State, vector: u8) -> u64 {
    KernelTables.read(state.interrupt_table + u64::from(vector) * 16)
}

/// Écrit l'entrée de `vector` : vers `destination`, sinon le cœur 0.
fn write_route(vector: u8, destination: Option<u8>, level: bool) {
    if !has_entry(vector) {
        return;
    }
    let mut state = STATE.lock();
    let destination = destination.unwrap_or(state.destination);
    change_entry(&mut state, vector, |_, _| {
        ir::entry(vector, destination, level)
    });
}

/// Remplace l'entrée de `vector` (mots bas et haut) ; cache des entrées de
/// chaque unité invalidé.
fn change_entry(state: &mut State, vector: u8, new: impl FnOnce(u64, u64) -> (u64, u64)) {
    let t = &mut KernelTables;
    let at = state.interrupt_table + u64::from(vector) * 16;
    let (low, high) = new(t.read(at), t.read(at + 8));
    write_entry(t, at, low, high);
    for unit in state.units.iter_mut().flatten() {
        let regs = &mut Mapped { va: unit.va };
        let queue = unit
            .queue
            .as_mut()
            .expect("iommu: remapping without a queue");
        stuck(queue.invalidate_entries(regs, t));
    }
}

/// Écrit une entrée de 128 bits (mot haut d'abord : l'entrée n'est
/// présente qu'avec son mot bas), vidée du cache.
fn write_entry(t: &mut KernelTables, at: u64, low: u64, high: u64) {
    t.write(at + 8, high);
    t.write(at, low);
    t.flush(at);
}

/// Ouvre `[start, end)` à l'identique dans la table `root`, en écriture
/// si `writable` ; en cas d'échec, ce qui a été ouvert est refermé.
fn map_range(
    t: &mut impl Tables,
    root: u64,
    levels: u8,
    (start, end): (u64, u64),
    writable: bool,
) -> Result<(), Error> {
    let mut page = start;
    while page < end {
        if let Err(e) = vtd::map(t, root, levels, page, page, writable) {
            unmap_range(t, root, levels, start, page);
            return Err(refusal(e));
        }
        page += PAGE_SIZE;
    }
    Ok(())
}

fn refusal(e: MapError) -> Error {
    match e {
        MapError::NoFrame => Error::OutOfMemory,
        MapError::TooWide => Error::InvalidArgument,
        MapError::Shared => Error::Busy,
    }
}

fn unmap_range(t: &mut impl Tables, root: u64, levels: u8, start: u64, end: u64) {
    let mut page = start;
    while page < end {
        vtd::unmap(t, root, levels, page);
        page += PAGE_SIZE;
    }
}

impl State {
    /// `selftest-display-overlap` : la mémoire volée simulée, sauf ses quatre
    /// premières pages, est aussi une plage réservée au nom des deux cartes, et
    /// l'image est élargie aux tranches de 2 Mio qui la portent.
    #[cfg(feature = "selftest-display-overlap")]
    fn simulate_overlap(&mut self, [(start, end), _]: [(u64, u64); 2]) -> [(u64, u64); 2] {
        const CHUNK: u64 = 2 << 20;
        self.simulated = (start + 4 * PAGE_SIZE, end);
        [(start & !(CHUNK - 1), end.next_multiple_of(CHUNK)), (0, 0)]
    }

    /// `selftest-display-overlap` : ce que coûte la première attache d'une
    /// carte graphique à 136 Mio d'image, page par page puis par tranches
    /// reprises d'un domaine déjà fait.
    #[cfg(feature = "selftest-display-overlap")]
    fn measure_attach(&self) {
        const IMAGE: (u64, u64) = (0x6000_0000, 0x6880_0000);
        let t = &mut KernelTables;
        let mut build = |built| {
            let root = t.alloc_frame().expect("iommu: measure");
            let start = crate::cpu::rdtsc();
            vtd::map_image(t, root, self.levels, IMAGE, built).expect("iommu: measure");
            (root, crate::cpu::rdtsc() - start)
        };
        let (built, paged) = build(None);
        let (again, shared) = build(Some(built));
        for root in [again, built] {
            vtd::free_tables(t, root, self.levels);
        }
        println!("iommu: a 136 MiB image takes {paged} cycles by pages, {shared} by shared tables");
    }

    /// Ouvre une plage réservée dans la table `root`, en écriture, hors de
    /// l'image du micrologiciel : celle-ci n'est qu'en lecture, et à la seule
    /// carte graphique, quoi que déclare la DMAR (0.42.1).
    fn map_reserved(
        &self,
        t: &mut impl Tables,
        root: u64,
        levels: u8,
        range: (u64, u64),
    ) -> Result<(), Error> {
        for part in vtd::outside_image(range, self.inherited) {
            map_range(t, root, levels, part, true)?;
        }
        Ok(())
    }

    /// Pose le domaine de la carte graphique intégrée ([`Self::inherited`]).
    fn inherit(&mut self) -> Result<(), Error> {
        let k = &mut KernelTables;
        let root = k.alloc_frame().ok_or(Error::OutOfMemory)?;
        self.map_own(k, root, DISPLAY)?;
        if !self.own_contexts(usize::from(DISPLAY >> 8)) {
            return Err(Error::OutOfMemory);
        }
        self.inherited_root = root;
        self.write_context(DISPLAY, self.idle_context(DISPLAY));
        Ok(())
    }

    /// Ouvre dans `root` ce que `function` garde quel que soit son pilote :
    /// l'image du micrologiciel en lecture seule pour la carte graphique
    /// intégrée, par les tables de son premier domaine s'il est fait, puis les
    /// plages réservées qui la nomment, hors de l'image.
    fn map_own(&self, t: &mut impl Tables, root: u64, function: u16) -> Result<(), Error> {
        if function == DISPLAY {
            for range in self.inherited {
                let built = (self.inherited_root != 0).then_some(self.inherited_root);
                vtd::map_image(t, root, self.levels, range, built).map_err(refusal)?;
            }
        }
        let dmar = self.dmar.as_ref().ok_or(Error::InvalidArgument)?;
        for r in dmar
            .reserved()
            .iter()
            .filter(|r| r.segment == 0 && r.scopes.covers(function))
        {
            self.map_reserved(t, root, self.levels, (r.start, r.end))?;
        }
        // Au nom de toute carte attachée.
        #[cfg(feature = "selftest-display-overlap")]
        self.map_reserved(t, root, self.levels, self.simulated)?;
        Ok(())
    }

    /// Contexte d'une fonction dont le pilote est parti : aucun, tout accès
    /// lui est refusé ; pour la carte graphique intégrée, celui qui garde
    /// l'image du micrologiciel.
    fn idle_context(&self, function: u16) -> (u64, u64) {
        if function == DISPLAY && self.inherited_root != 0 {
            vtd::context_entry(self.inherited_root, self.levels, INHERITED_DID)
        } else {
            (0, 0)
        }
    }

    /// Écrit le contexte de `function`, dont le bus a sa propre table. Les
    /// caches de l'unité restent à invalider.
    fn write_context(&self, function: u16, (low, high): (u64, u64)) {
        let at = self.bus_contexts[usize::from(function >> 8)] + u64::from(function & 0xFF) * 16;
        write_entry(&mut KernelTables, at, low, high);
    }

    /// Fonction PCI dont `page` est l'espace de configuration.
    fn function_of(&self, page: u64) -> Option<u16> {
        let (start, end) = self.ecam;
        (start <= page && page < end && page.is_multiple_of(PAGE_SIZE))
            .then(|| ((page - start) / PAGE_SIZE) as u16)
    }

    /// Unité qui traduit les accès de `function`, si sa traduction est en
    /// marche.
    fn unit_of(&mut self, function: u16) -> Option<&mut Unit> {
        let index = self.dmar.as_ref()?.unit_for(0, function)?;
        self.units[index].as_mut().filter(|u| u.on)
    }

    /// Domaine propre de `function` pour le compte `owner` (son indice),
    /// créé s'il manque, ses tables prises par `t` : table du domaine avec
    /// les plages réservées qui la nomment, contexte de la fonction posé
    /// dans une table des contextes propre à son bus, cache des contextes
    /// et TLB de l'unité invalidés. Tenu par un autre compte : `Busy`. En
    /// cas d'échec, rien ne reste pris.
    fn domain(&mut self, function: u16, owner: u64, t: &mut Charged) -> Result<usize, Error> {
        if let Some(i) = self.domains[..self.domain_count]
            .iter()
            .position(|d| d.function == function)
        {
            return match self.domains[i].owner == owner {
                true => Ok(i),
                false => Err(Error::Busy),
            };
        }
        // Le plus petit identifiant libre : ceux des domaines rendus
        // resservent.
        let first = INHERITED_DID + u16::from(self.inherited_root != 0);
        let did = (first..)
            .find(|&did| {
                !self.domains[..self.domain_count]
                    .iter()
                    .any(|d| d.did == did)
            })
            .ok_or(Error::Exhausted)?;
        let domains = self
            .unit_of(function)
            .ok_or(Error::InvalidArgument)?
            .caps
            .domains();
        if self.domain_count == MAX_DOMAINS || u32::from(did) >= domains {
            return Err(Error::Exhausted);
        }
        let bus = usize::from(function >> 8);
        let levels = self.levels;
        let root = t.alloc_frame().ok_or(Error::OutOfMemory)?;
        if let Err(e) = self.map_own(t, root, function) {
            // Jamais posée : aucune unité n'a lu ces tables.
            t.taken -= vtd::free_tables(t, root, levels);
            return Err(e);
        }
        if !self.own_contexts(bus) {
            t.taken -= vtd::free_tables(t, root, levels);
            return Err(Error::OutOfMemory);
        }
        self.write_context(function, vtd::context_entry(root, levels, did));
        if let Some(unit) = self.unit_of(function) {
            stuck(unit.invalidate(true));
        }
        let i = self.domain_count;
        self.domains[i] = Domain {
            function,
            root,
            did,
            owner,
            pages: 0,
            tables: 0,
        };
        self.domain_count += 1;
        Ok(i)
    }

    /// Table des contextes propre au bus `bus`, créée si elle manque :
    /// partagée par ses fonctions, gardée par le noyau (une par bus au plus,
    /// [`uncharged_frames`]). Faux sans trame.
    fn own_contexts(&mut self, bus: usize) -> bool {
        if self.bus_contexts[bus] != 0 {
            return true;
        }
        let k = &mut KernelTables;
        let Some(own) = k.alloc_frame() else {
            return false;
        };
        for i in 0..256 {
            let at = self.common_contexts + i * 16;
            let (low, high) = (k.read(at), k.read(at + 8));
            write_entry(k, own + i * 16, low, high);
        }
        let (low, high) = vtd::root_entry(own);
        write_entry(k, self.root_table + bus as u64 * 16, low, high);
        self.bus_contexts[bus] = own;
        true
    }

    /// Fin du domaine d'indice `i` : le contexte de la fonction est
    /// retiré (elle ne revient pas au domaine commun, qui couvre les plages
    /// réservées : tout accès lui est refusé jusqu'à sa prochaine attache,
    /// [`Self::idle_context`]),
    /// caches de l'unité invalidés, puis toutes ses tables rendues. Rend
    /// leur nombre, à rembourser à son compte.
    fn release(&mut self, i: usize) -> u64 {
        let d = self.domains[i];
        let k = &mut KernelTables;
        self.write_context(d.function, self.idle_context(d.function));
        if let Some(unit) = self.unit_of(d.function) {
            stuck(unit.invalidate(true));
        }
        let freed = vtd::free_tables(k, d.root, self.levels);
        assert_eq!(freed, d.tables, "iommu: domain tables miscounted");
        frames::unhold(freed);
        self.domain_count -= 1;
        self.domains[i] = self.domains[self.domain_count];
        freed
    }

    /// Après une attache de `pages` pages (0 : échec) au domaine `i`, ses
    /// tables prises par `t` : les tables nettes à débiter. Un domaine
    /// resté sans page (créé par cet appel, qui a échoué) est rendu
    /// aussitôt, rien de débité.
    fn settle(&mut self, i: usize, pages: u64, t: &Charged) -> u64 {
        let d = &mut self.domains[i];
        d.pages += pages;
        d.tables += t.taken;
        if d.pages == 0 {
            self.release(i);
            return 0;
        }
        t.taken
    }

    /// Le domaine de la fonction d'identifiant `id`, s'il existe.
    fn domain_of(&self, id: u64) -> Option<usize> {
        let function = u16::try_from(id.checked_sub(1)?).ok()?;
        self.domains[..self.domain_count]
            .iter()
            .position(|d| d.function == function)
    }

    /// `pages` pages sorties du domaine `i` : ses tables rendues s'il n'en
    /// a plus (leur nombre), TLB invalidée sinon, si `last`.
    fn leave(&mut self, i: usize, pages: u64, last: bool) -> u64 {
        let d = &mut self.domains[i];
        d.pages = d
            .pages
            .checked_sub(pages)
            .expect("iommu: more pages detached than attached");
        let function = d.function;
        if d.pages == 0 {
            return self.release(i);
        }
        if last && let Some(unit) = self.unit_of(function) {
            stuck(unit.invalidate(false));
        }
        0
    }
}

/// Une unité qui ne prend plus une invalidation ne protège plus rien :
/// arrêt plutôt qu'une page rendue qu'un périphérique atteint encore.
fn stuck(r: Result<(), Stuck>) {
    if let Err(Stuck(step)) = r {
        panic!("iommu: unit stuck ({step})");
    }
}

/// `dma_confined` (0.43.0, demande 9 de Quartz) : les requêtes DMA de la
/// fonction dont `device` est la page de configuration sont traduites
/// ([`vtd::confines`] : jamais oui hors du bus 0). Lu dans les registres, pas
/// dans ce que le noyau a voulu ; la lecture s'arrête à la première unité qui
/// ne traduit pas. `device` hors de l'ECAM du segment 0 : `InvalidArgument`.
pub fn confined(device: u64) -> Result<bool, Error> {
    let function = STATE.lock().function_of(device);
    function.map(translated).ok_or(Error::InvalidArgument)
}

/// [`confined`], pour la fonction `function` du segment 0.
pub fn translated(function: u16) -> bool {
    let mut state = STATE.lock();
    let served = state.unit_of(function).is_some();
    let units = state.units.iter().flatten();
    vtd::confines(
        function,
        served,
        units.map(|u| u.on && vtd::enabled(&mut Mapped { va: u.va })),
    )
}

/// `memory_attach` : ouvre les `pages` pages à `base` à la fonction PCI
/// dont `device` est l'espace de configuration, dans son domaine propre,
/// en écriture si `writable` (une épingle de lecture seule, 0.22.0 : en
/// lecture seulement).
/// Rend l'identifiant de la fonction + 1, et les tables prises pour le
/// compte `owner`, `budget` au plus (0.33.0, audit B3). `device` hors de
/// l'ECAM du segment 0 : `InvalidArgument`. Sans traduction pour cette
/// fonction : rien à faire, succès.
pub fn attach(
    device: u64,
    base: u64,
    pages: u64,
    writable: bool,
    owner: u64,
    budget: u64,
) -> (Result<u64, Error>, u64) {
    let mut state = STATE.lock();
    let Some(function) = state.function_of(device) else {
        return (Err(Error::InvalidArgument), 0);
    };
    let id = u64::from(function) + 1;
    if state.unit_of(function).is_none() {
        return (Ok(id), 0);
    }
    let Some(end) = pages
        .checked_mul(PAGE_SIZE)
        .and_then(|len| base.checked_add(len))
    else {
        return (Err(Error::InvalidArgument), 0);
    };
    let t = &mut Charged { budget, taken: 0 };
    let i = match state.domain(function, owner, t) {
        Ok(i) => i,
        Err(e) => return (Err(e), 0),
    };
    // Invalidé même en cas d'échec (audit 0.28.0, B2) : `map_range` a pu
    // ouvrir puis refermer des pages, dont le périphérique a pu garder la
    // traduction ; sans invalidation, ses trames rendues resteraient
    // atteintes.
    let mapped = map_range(
        t,
        state.domains[i].root,
        state.levels,
        (base, end),
        writable,
    );
    if let Some(unit) = state.unit_of(function) {
        stuck(unit.invalidate(false));
    }
    let opened = if mapped.is_ok() { pages } else { 0 };
    let taken = state.settle(i, opened, t);
    (mapped.map(|()| id), taken)
}

/// Ouvre les pages éparses `frames` (une épingle, 0.22.0) à la seule
/// fonction dont `device` est la page de configuration : toutes ou aucune,
/// une invalidation au dernier lot ou à l'échec. Une trame déjà ouverte à cette fonction :
/// `Busy`, rien d'ouvert. Tables comme [`attach`].
pub fn attach_frames(
    device: u64,
    DmaBatch { frames, last }: DmaBatch,
    writable: bool,
    owner: u64,
    budget: u64,
) -> (Result<u64, Error>, u64) {
    let mut state = STATE.lock();
    let Some(function) = state.function_of(device) else {
        return (Err(Error::InvalidArgument), 0);
    };
    let id = u64::from(function) + 1;
    if state.unit_of(function).is_none() {
        return (Ok(id), 0);
    }
    let t = &mut Charged { budget, taken: 0 };
    let i = match state.domain(function, owner, t) {
        Ok(i) => i,
        Err(e) => return (Err(e), 0),
    };
    let (root, levels) = (state.domains[i].root, state.levels);
    let mut result = Ok(id);
    if frames
        .iter()
        .any(|&f| vtd::translate(t, root, levels, f).is_some())
    {
        result = Err(Error::Busy);
    } else {
        for (n, &frame) in frames.iter().enumerate() {
            if let Err(e) = map_range(t, root, levels, (frame, frame + PAGE_SIZE), writable) {
                for &done in &frames[..n] {
                    vtd::unmap(t, root, levels, done);
                }
                result = Err(e);
                break;
            }
        }
    }
    if (last || result.is_err())
        && let Some(unit) = state.unit_of(function)
    {
        stuck(unit.invalidate(false));
    }
    let opened = if result.is_ok() {
        frames.len() as u64
    } else {
        0
    };
    let taken = state.settle(i, opened, t);
    (result, taken)
}

/// Fin des pages `frames` ouvertes par [`attach_frames`] : retirées du
/// domaine ; au dernier lot, une invalidation, finie avant le retour,
/// couvre tous les lots. Rend les
/// tables rendues (toutes celles du domaine s'il n'a plus de page).
pub fn detach_frames(id: u64, DmaBatch { frames, last }: DmaBatch) -> u64 {
    let mut state = STATE.lock();
    let Some(i) = state.domain_of(id) else {
        return 0;
    };
    let (root, levels) = (state.domains[i].root, state.levels);
    for &frame in frames {
        vtd::unmap(&mut KernelTables, root, levels, frame);
    }
    let freed = state.leave(i, frames.len() as u64, last);
    drop(state);
    said(id, freed)
}

/// Écrit au journal la fin du domaine de la fonction `id` quand ses
/// `freed` tables sont rendues (verrou `STATE` rendu) ; rend `freed`.
fn said(id: u64, freed: u64) -> u64 {
    if freed > 0 {
        let f = id - 1;
        println!(
            "iommu: domain of {:02x}:{:02x}.{} released, {freed} tables returned to its account",
            f >> 8,
            (f >> 3) & 0x1F,
            f & 7
        );
    }
    freed
}

/// Fin d'une mémoire attachée par [`attach`] (identifiant `id`) : ses
/// pages sortent du domaine de la fonction, TLB de l'unité invalidée
/// avant le retour (avant que les pages ne resservent). Rend les tables
/// rendues, comme [`detach_frames`].
pub fn detach(id: u64, base: u64, pages: u64) -> u64 {
    let mut state = STATE.lock();
    let Some(i) = state.domain_of(id) else {
        return 0;
    };
    let (root, levels) = (state.domains[i].root, state.levels);
    unmap_range(
        &mut KernelTables,
        root,
        levels,
        base,
        base + pages * PAGE_SIZE,
    );
    let freed = state.leave(i, pages, true);
    drop(state);
    said(id, freed)
}

/// Relève les fautes de chaque unité et les écrit au journal (cœur 0,
/// avant le repos, aucun autre verrou tenu). Le périphérique fautif n'est
/// pas arrêté : son accès a été refusé, rien de plus.
pub fn report() {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let mut found = [Fault::default(); FAULTS_PER_REPORT];
    let mut count = 0;
    let mut lost = false;
    {
        let state = STATE.lock();
        for unit in state.units.iter().flatten().filter(|u| u.on) {
            let (n, l) =
                vtd::take_faults(&mut Mapped { va: unit.va }, unit.caps, &mut found[count..]);
            count += n;
            lost |= l;
        }
    }
    for f in &found[..count] {
        if let Some(entry) = f.interrupt() {
            println!(
                "iommu: blocked interrupt by {:02x}:{:02x}.{} (entry {entry}, reason {:#x})",
                f.source >> 8,
                (f.source >> 3) & 0x1F,
                f.source & 7,
                f.reason
            );
            continue;
        }
        println!(
            "iommu: blocked {} by {:02x}:{:02x}.{} at {:#x} (reason {})",
            if f.write { "write" } else { "read" },
            f.source >> 8,
            (f.source >> 3) & 0x1F,
            f.source & 7,
            f.address,
            f.reason
        );
    }
    if lost {
        println!("iommu: faults lost (every record was full)");
    }
}
