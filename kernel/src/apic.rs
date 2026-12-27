//! APIC local du cœur 0 : mode x2APIC (registres par MSR) s'il est offert,
//! sinon xAPIC (page des registres projetée non cachable, non exécutable,
//! hors de la projection de la mémoire vive) ; adresse vérifiée contre la
//! MADT ; PIC 8259 hérité masqué ; vecteur parasite 255.

use core::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

use basalte_acpi::enumerate::{self, COPY_ENTRY, COPY_HEADER, TableList};
use basalte_acpi::{
    AcpiTables, ISA_LINES, MAX_IOAPICS, Madt, PageByPage, PageWindow, PhysicalMemory, TableRange,
};
use basalte_apic::ioapic;
use basalte_apic::{
    ApicMode, IA32_APIC_BASE, IA32_PAT, LVT_MASKED, PAT_UC, PAT_WC, Register, UNCACHED_PAT_INDEX,
    WRITE_COMBINING_PAT_INDEX, apic_base_address, apic_enabled, apic_id, choose_mode, irr_bit,
    isr_bit, lvt_entries, pat_entry, pat_with, reg, spurious_register, with_x2apic,
};
use basalte_arch::PAGE_SIZE;
use basalte_boot_info::{KERNEL_BASE, MemoryRegion, PHYS_OFFSET, is_ram_like_at, overlaps_usable};
use basalte_paging::{PageFlags, PhysAddr, VirtAddr};
use basalte_trap::SPURIOUS_VECTOR;
use basalte_uart16550::PortIo;

use crate::layout::{ACPI_WINDOW, IOAPIC_WINDOW, XAPIC_BASE};
use crate::port::X86Ports;
use crate::println;
use crate::sync::SpinLock;
use crate::{cpu, physmap, takeover, vmm};

/// Aucun APIC configuré.
const MODE_NONE: u8 = 0;
const MODE_X2APIC: u8 = 1;
const MODE_XAPIC: u8 = 2;

/// Mode d'accès, fixé une fois par [`init`] ; lu par les gestionnaires
/// (fin d'interruption) sans verrou.
static MODE: AtomicU8 = AtomicU8::new(MODE_NONE);

/// Projection de la page des registres en mode xAPIC : inscriptible, non
/// exécutable, non cachable (`PCD` et `PWT` : entrée PAT3, vérifiée UC),
/// globale.
const XAPIC_FLAGS: PageFlags = PageFlags {
    writable: true,
    executable: false,
    user: false,
    global: true,
    uncached: true,
};

/// Projection d'une page de table ACPI dans la fenêtre : lecture seule,
/// non exécutable, non cachable (la page peut ne pas être de la mémoire
/// vive), non globale.
const ACPI_WINDOW_FLAGS: PageFlags = PageFlags {
    writable: false,
    executable: false,
    user: false,
    global: false,
    uncached: true,
};

/// Lecture des tables ACPI page par page : par la projection physique si
/// la page y est, sinon par la fenêtre `ACPI_WINDOW`, projetée le temps de
/// la copie puis retirée (RSDP dans la zone du BIOS, table en mémoire
/// réservée).
pub(crate) struct TableWindow;

/// Une seule lecture par la fenêtre à la fois.
static WINDOW: SpinLock<()> = SpinLock::new(());

impl TableWindow {
    /// Copie depuis `virt`, adresse déjà vérifiée lisible.
    ///
    /// # Safety
    ///
    /// Les `buf.len()` octets à partir de `virt` doivent être projetés et
    /// lisibles pendant toute la copie, et ne pas recouvrir `buf`.
    unsafe fn copy(virt: u64, buf: &mut [u8]) {
        // Lecture volatile : la page peut ne pas être de la mémoire
        // ordinaire, chaque octet est lu une fois.
        for (i, byte) in buf.iter_mut().enumerate() {
            // SAFETY: `virt + i` est dans les `buf.len()` octets projetés et
            // lisibles que garantit l'appelant ; tout motif est valide pour
            // un octet.
            *byte = unsafe { core::ptr::read_volatile((virt as *const u8).add(i)) };
        }
    }
}

impl TableWindow {
    /// Lit le registre de 32 bits à l'adresse physique `at`, d'un seul accès
    /// non cachable ; `None` s'il n'est pas aligné ou ne se projette pas.
    pub fn read_register(&self, at: u64) -> Option<u32> {
        if !at.is_multiple_of(4) {
            return None;
        }
        let _window = WINDOW.lock();
        let virt =
            VirtAddr::new(ACPI_WINDOW).unwrap_or_else(|_| panic!("acpi: non-canonical window"));
        vmm::map(virt, PhysAddr::new(at & !0xFFF), ACPI_WINDOW_FLAGS).ok()?;
        // SAFETY: la page vient d'être projetée à `ACPI_WINDOW`, en lecture,
        // et le reste jusqu'au retrait ci-dessous (`WINDOW` tenu) ; le mot
        // est aligné et dans la page.
        let value = unsafe { ((ACPI_WINDOW + (at & 0xFFF)) as *const u32).read_volatile() };
        vmm::unmap(virt).unwrap_or_else(|e| panic!("acpi: cannot unmap the window: {e}"));
        Some(value)
    }
}

impl PageWindow for TableWindow {
    fn read_in_page(&mut self, page: u64, offset: usize, buf: &mut [u8]) -> bool {
        let Some(physmap_page) = page.checked_add(PHYS_OFFSET) else {
            return false;
        };
        if physmap_page
            .checked_add(PAGE_SIZE)
            .is_some_and(|end| end <= KERNEL_BASE)
            && physmap::is_mapped(takeover::active_root(), physmap_page, PAGE_SIZE)
        {
            // SAFETY: la page est dans la moitié de la projection physique
            // et projetée dans les tables actives (vérifié ci-dessus) ;
            // `offset + buf.len() <= PAGE_SIZE` (contrat de `PageWindow`) ;
            // `buf` est sur la pile ou dans les données du noyau, hors de la
            // projection.
            unsafe { Self::copy(physmap_page + offset as u64, buf) };
            return true;
        }
        let _window = WINDOW.lock();
        let virt =
            VirtAddr::new(ACPI_WINDOW).unwrap_or_else(|_| panic!("acpi: non-canonical window"));
        if vmm::map(virt, PhysAddr::new(page), ACPI_WINDOW_FLAGS).is_err() {
            return false;
        }
        // SAFETY: la page vient d'être projetée à `ACPI_WINDOW`, en lecture,
        // et le reste jusqu'au retrait ci-dessous (le verrou `WINDOW` est
        // tenu) ; `offset + buf.len() <= PAGE_SIZE` ; `buf` n'est pas dans
        // la fenêtre.
        unsafe { Self::copy(ACPI_WINDOW + offset as u64, buf) };
        // La trame n'appartient pas au noyau : elle n'est pas rendue.
        vmm::unmap(virt).unwrap_or_else(|e| panic!("acpi: cannot unmap the window: {e}"));
        true
    }
}

/// Plages de la RSDP, de la XSDT et de la MADT vérifiées par [`init`],
/// gardées pour le jalon 1.7 (`init` reçoit les tables) et contrôlées hors
/// de la mémoire distribuable par [`check_tables_kept`].
static TABLE_RANGES: SpinLock<Option<[TableRange; 4]>> = SpinLock::new(None);

/// Plages des tables ACPI lues par `init` (RSDP, XSDT, MADT, MCFG ; vide
/// pour une table absente) ; vides avant `init`.
pub fn table_ranges() -> [TableRange; 4] {
    (*TABLE_RANGES.lock()).unwrap_or([TableRange { addr: 0, len: 0 }; 4])
}

/// Vérifie qu'aucune table gardée n'est dans une région `Usable` de
/// `regions`, que l'allocateur de trames pourrait distribuer ; panique
/// `acpi: table at <adresse> lies in usable memory` sinon.
pub fn check_tables_kept(regions: &[MemoryRegion]) {
    let ranges = (*TABLE_RANGES.lock()).unwrap_or_else(|| panic!("acpi: tables not walked"));
    for (rank, range) in ranges.into_iter().enumerate() {
        // Scénario `acpi-usable` : la MADT (rang 2) est tenue pour de la
        // mémoire distribuable, comme le ferait une carte qui la range mal.
        let simulated = cfg!(feature = "selftest-acpi-usable") && rank == 2;
        if simulated || overlaps_usable(regions, range.addr, range.len) {
            panic!("acpi: table at {:#x} lies in usable memory", range.addr);
        }
    }
}

/// Toutes les tables énumérées par [`enumerate_tables`] (jalon 1.7, N10) :
/// copiées pour `init` par [`copy_tables`], exclues de la racine des
/// périphériques ; `None` avant l'énumération.
static TABLE_LIST: SpinLock<Option<TableList>> = SpinLock::new(None);

/// Énumère toutes les tables à partir de la RSDP (après [`init`] et
/// [`check_tables_kept`]) : une table malformée ou dans la mémoire
/// distribuable est sautée et dite (`acpi: table at <adresse> skipped
/// (<raison>)`, au plus 16 lignes, puis `acpi: <n> more tables skipped`),
/// jamais une panique ; la RSDP et la XSDT, déjà vérifiées par [`init`],
/// sont exigées.
pub fn enumerate_tables(rsdp: u64, regions: &[MemoryRegion]) {
    // Scénario `acpi-skip` : la MCFG est tenue pour de la mémoire
    // distribuable, comme le ferait une carte qui la range mal.
    #[cfg(feature = "selftest-acpi-skip")]
    let refused = table_ranges()[3].addr;
    #[cfg(not(feature = "selftest-acpi-skip"))]
    let refused = u64::MAX;
    let list = enumerate::enumerate(&mut PageByPage(TableWindow), rsdp, |addr, len| {
        addr != refused && !overlaps_usable(regions, addr, len)
    })
    .unwrap_or_else(|e| panic!("acpi: {e}"));
    for s in list.skipped() {
        println!("acpi: table at {:#x} skipped ({})", s.addr, s.reason);
    }
    if list.skipped_beyond() > 0 {
        println!("acpi: {} more tables skipped", list.skipped_beyond());
    }
    if physmap::is_mapped(takeover::active_root(), ACPI_WINDOW, PAGE_SIZE) {
        panic!("acpi: table window left mapped");
    }
    *TABLE_LIST.lock() = Some(list);
}

/// Plages de toutes les tables énumérées (vide avant
/// [`enumerate_tables`]), page entière : exclues de la racine des
/// périphériques.
pub fn listed_pages() -> impl Iterator<Item = (u64, u64)> {
    let list = *TABLE_LIST.lock();
    let mut pages = [(0, 0); enumerate::MAX_ENTRIES];
    let mut n = 0;
    for t in list.iter().flat_map(TableList::tables) {
        let end = t.addr.saturating_add(t.len).next_multiple_of(PAGE_SIZE);
        pages[n] = (t.addr & !(PAGE_SIZE - 1), end);
        n += 1;
    }
    pages.into_iter().take(n)
}

/// Longueur de la copie des tables et nombre de tables ; panique
/// `acpi: tables not enumerated` avant [`enumerate_tables`].
pub fn copy_size() -> (u64, usize) {
    let list = (*TABLE_LIST.lock()).unwrap_or_else(|| panic!("acpi: tables not enumerated"));
    (list.copy_len(), list.tables().len())
}

/// Écrit la copie des tables par `write(décalage, octets)` : en-tête,
/// index, puis chaque table relue morceau par morceau. Panique `acpi:
/// table at <adresse> unreadable for the copy` si une table vérifiée ne
/// se relit plus ; `init` revérifie de toute façon chaque table qu'il lit
/// dans la copie (sommes de contrôle de `basalte_acpi::walk`).
pub fn copy_tables(mut write: impl FnMut(u64, &[u8])) {
    let list = (*TABLE_LIST.lock()).unwrap_or_else(|| panic!("acpi: tables not enumerated"));
    write(0, &list.header());
    for (i, (t, at)) in list.placed().enumerate() {
        write(
            COPY_HEADER + COPY_ENTRY * i as u64,
            &enumerate::entry(&t, at),
        );
    }
    let mut mem = PageByPage(TableWindow);
    let mut buf = [0u8; 512];
    for (t, at) in list.placed() {
        let mut done = 0;
        while done < t.len {
            let n = (t.len - done).min(buf.len() as u64) as usize;
            if !mem.read(t.addr + done, &mut buf[..n]) {
                panic!("acpi: table at {:#x} unreadable for the copy", t.addr);
            }
            write(at + done, &buf[..n]);
            done += n as u64;
        }
    }
    if physmap::is_mapped(takeover::active_root(), ACPI_WINDOW, PAGE_SIZE) {
        panic!("acpi: table window left mapped");
    }
}

/// Projection de la page des registres d'un IOAPIC dans sa fenêtre :
/// inscriptible, non exécutable, non cachable (registres de périphérique),
/// non globale.
const IOAPIC_WINDOW_FLAGS: PageFlags = PageFlags {
    writable: true,
    executable: false,
    user: false,
    global: false,
    uncached: true,
};

/// Registres d'un IOAPIC dans sa fenêtre permanente.
/// `base` : adresse virtuelle d'`IOREGSEL`.
struct MappedIoApic {
    base: u64,
}

impl ioapic::Registers for MappedIoApic {
    fn read(&mut self, index: u8) -> u32 {
        // SAFETY: `base` est dans une des pages projetées à partir de
        // `IOAPIC_WINDOW` (inscriptibles, non cachables, jamais retirées).
        // `IOREGSEL` (+0) et `IOWIN` (+0x10) y tiennent tous deux
        // (`basalte-acpi` refuse un IOAPIC dont les registres franchiraient
        // la page) ; accès par mots de 32 bits alignés, comme l'exige la
        // fiche technique (3.1.2) ; aucune référence Rust ne porte sur ces
        // registres.
        unsafe {
            core::ptr::write_volatile((self.base + ioapic::IOREGSEL) as *mut u32, u32::from(index));
            core::ptr::read_volatile((self.base + ioapic::IOWIN) as *const u32)
        }
    }

    fn write(&mut self, index: u8, value: u32) {
        // SAFETY: comme pour `read`.
        unsafe {
            core::ptr::write_volatile((self.base + ioapic::IOREGSEL) as *mut u32, u32::from(index));
            core::ptr::write_volatile((self.base + ioapic::IOWIN) as *mut u32, value);
        }
    }
}

/// Bilan du masquage des IOAPIC.
pub struct IoApicSummary {
    pub ioapics: usize,
    pub pins: u32,
    pub were_unmasked: u32,
    pub lines: [Option<ioapic::Line>; ISA_LINES],
}

/// Chaque contrôleur garde sa fenêtre. Les adresses sont écrites une
/// fois au démarrage puis uniquement lues. Un vecteur de ligne garde
/// l'indice du contrôleur plus un et le numéro de broche, jamais une
/// adresse de l'objet que le pilote pourrait fermer. Mot d'un vecteur :
/// broche (bits 0 à 7), indice du contrôleur plus un (bits 8 à 15),
/// [`PIN_LEVEL`] ; 0 : pas une ligne.
static CONTROLLERS: [AtomicU64; MAX_IOAPICS] = [const { AtomicU64::new(0) }; MAX_IOAPICS];
static PINS: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
/// Ligne de niveau : masquée de chaque livraison à son acquittement.
const PIN_LEVEL: u32 = 1 << 16;

fn registers(index: u8) -> Option<MappedIoApic> {
    let base = CONTROLLERS.get(usize::from(index))?.load(Ordering::Acquire);
    (base != 0).then_some(MappedIoApic { base })
}

/// Sous le verrou du noyau, interruptions masquées. La porte reste
/// fermée et l'entrée masquée jusqu'à interrupt_bind.
pub fn prepare_line(line: ioapic::Line, vector: u8, destination: u32) -> bool {
    let _io = IOAPIC.lock();
    let Some(mut regs) = registers(line.controller) else {
        return false;
    };
    // Interruptions remappées (0.21.0) : l'entrée de la table du noyau
    // prend le déclenchement de la ligne, la broche désigne cette entrée.
    let programmed = if crate::iommu::interrupts_remapped() {
        crate::iommu::set_trigger(vector, line.level);
        line.program_remapped(&mut regs, vector)
    } else {
        line.program(&mut regs, vector, destination)
    };
    if !programmed {
        // Rien n'est gardé d'un échec.
        crate::iommu::withdraw(vector);
        return false;
    }
    let level = if line.level { PIN_LEVEL } else { 0 };
    let pin = u32::from(u16::from_be_bytes([line.controller + 1, line.pin])) | level;
    PINS[usize::from(vector)].store(pin, Ordering::Release);
    true
}

/// Sur le cœur de démarrage, interruptions masquées : le choix du
/// registre (IOREGSEL) et l'accès à IOWIN ne peuvent pas être séparés
/// par le choix d'un autre registre. Ni verrou ni allocation dans le
/// gestionnaire. Pour un MSI, une seule lecture et rien à faire.
pub fn mask_line(vector: u8, masked: bool) {
    set_line_mask(PINS[usize::from(vector)].load(Ordering::Acquire), masked);
}

/// De la livraison à l'acquittement, une ligne de **niveau** est tenue
/// masquée (`held`) : encore levée, elle interromprait sans fin. Une
/// ligne sur **front** ne l'est jamais : l'IOAPIC ignore un front reçu
/// sous le masque (82093AA, 3.2.4), et un contrôleur qui garde sa ligne
/// levée tant que son octet n'est pas lu (i8042) n'en produirait plus
/// aucun ; la porte du vecteur retient ce front et l'acquittement le
/// signale. Mêmes conditions que [`mask_line`].
pub fn hold_line(vector: u8, held: bool) {
    let route = PINS[usize::from(vector)].load(Ordering::Acquire);
    if route & PIN_LEVEL != 0 {
        set_line_mask(route, held);
    }
}

/// Accès aux IOAPIC (registres d'indice et de donnée) : le gestionnaire
/// d'interruption du cœur 0 et un appel servi sur un autre cœur (0.16.0)
/// ne s'entremêlent pas.
static IOAPIC: crate::sync::SpinLock<()> = crate::sync::SpinLock::new(());

/// La broche du vecteur est de niveau : l'IOAPIC la masque
/// ([`hold_line`]).
pub fn is_level(vector: u8) -> bool {
    PINS[usize::from(vector)].load(Ordering::Acquire) & PIN_LEVEL != 0
}

fn set_line_mask(route: u32, masked: bool) {
    let _io = IOAPIC.lock();
    if route != 0 {
        let [controller, pin] = (route as u16).to_be_bytes();
        let mut io = registers(controller - 1).expect("ioapic: missing controller");
        if !ioapic::set_mask(&mut io, pin, masked) {
            panic!("ioapic: pin {pin} did not take mask {masked}");
        }
    }
}

pub fn free_line(vector: u8) {
    mask_line(vector, true);
    PINS[usize::from(vector)].store(0, Ordering::Release);
}

/// Conserve chaque page de registres pour le masquage au fil des
/// interruptions. Le noyau ne distribue que les broches identifiées
/// sans ambiguïté par les tables et le matériel.
pub fn mask_ioapics(madt: &Madt, regions: &[MemoryRegion]) -> IoApicSummary {
    let mut summary = IoApicSummary {
        ioapics: 0,
        pins: 0,
        were_unmasked: 0,
        lines: [None; ISA_LINES],
    };
    let mut counts = [0; MAX_IOAPICS];
    for (i, io) in madt.ioapics().iter().enumerate() {
        let page = io.address & !(PAGE_SIZE - 1);
        if is_ram_like_at(regions, page) {
            panic!("ioapic: registers at {:#x} lie in RAM", io.address);
        }
        let window = IOAPIC_WINDOW + i as u64 * PAGE_SIZE;
        let virt = VirtAddr::new(window).expect("ioapic: non-canonical window");
        vmm::map(virt, PhysAddr::new(page), IOAPIC_WINDOW_FLAGS)
            .unwrap_or_else(|e| panic!("ioapic: cannot map {:#x}: {e}", io.address));
        let mut regs = MappedIoApic {
            base: window + io.address % PAGE_SIZE,
        };
        #[cfg(feature = "selftest-ioapic-unmasked")]
        if summary.ioapics == 0 {
            crate::selftest::ioapic_unmask(&mut regs);
        }
        let report = ioapic::mask_all(&mut regs)
            .unwrap_or_else(|e| panic!("ioapic: {e:?} at {:#x}", io.address));
        CONTROLLERS[i].store(regs.base, Ordering::Release);
        counts[i] = report.pins;
        summary.ioapics += 1;
        summary.pins += report.pins;
        summary.were_unmasked += report.were_unmasked;
    }
    summary.lines = madt.isa.map(|route| {
        let (index, pin) = madt.ioapic_pin(route.gsi, &counts[..summary.ioapics])?;
        Some(ioapic::Line {
            controller: index as u8,
            pin,
            active_low: route.active_low,
            // Scénario `irq-line-level` : le chemin des lignes de niveau,
            // exercé par le clavier.
            level: route.level || cfg!(feature = "selftest-isa-level"),
        })
    });
    summary
}

/// Masque les deux 8259 hérités (registre de masque, OCW1 : port impair,
/// 1 = masquée), qu'ils servent ou non : aucune de leurs lignes ne doit
/// atteindre le processeur. Ports 0x21 et 0xA1 : convention PC/AT.
pub fn mask_pic() {
    let mut ports = X86Ports;
    ports.write(0x21, 0xFF);
    ports.write(0xA1, 0xFF);
}

/// Lecture de la MADT avant la construction des pages d'entrée de
/// tous les processeurs, sans activer les interruptions.
pub fn tables(rsdp: u64) -> AcpiTables {
    let tables: AcpiTables = basalte_acpi::walk(&mut PageByPage(TableWindow), rsdp)
        .unwrap_or_else(|e| panic!("acpi: {e}"));
    *TABLE_RANGES.lock() = Some(tables.ranges);
    crate::power::init(&tables);
    if physmap::is_mapped(takeover::active_root(), ACPI_WINDOW, PAGE_SIZE) {
        panic!("acpi: table window left mapped");
    }
    tables
}

/// Vérifie la base annoncée par la MADT et active l'APIC du cœur 0.
pub fn init(tables: &AcpiTables) -> ApicMode {
    let leaf1 = cpu::cpuid(1);
    let mode = choose_mode(leaf1.ecx, leaf1.edx).unwrap_or_else(|| panic!("apic: no local APIC"));
    // SAFETY: `IA32_APIC_BASE` existe dès que CPUID annonce un APIC local
    // (vérifié par `choose_mode`) ; sa lecture est sans effet.
    let base = unsafe { cpu::rdmsr(IA32_APIC_BASE) };
    if !apic_enabled(base) {
        panic!("apic: disabled in IA32_APIC_BASE");
    }
    let madt = tables.madt.local_apic_address;
    if apic_base_address(base) != madt {
        panic!(
            "apic: MADT address {madt:#x} differs from IA32_APIC_BASE {:#x}",
            apic_base_address(base)
        );
    }
    match mode {
        ApicMode::X2Apic => {
            // SAFETY: CPUID annonce x2APIC ; passer de xAPIC activé à
            // x2APIC est une transition permise (SDM vol. 3A, 13.12.1 et 13.12.5),
            // l'adresse et le bit BSP sont gardés. Aucune interruption ne
            // peut être servie (masquées).
            unsafe { cpu::wrmsr(IA32_APIC_BASE, with_x2apic(base)) };
            MODE.store(MODE_X2APIC, Ordering::SeqCst);
        }
        ApicMode::XApic => {
            map_xapic(madt);
            MODE.store(MODE_XAPIC, Ordering::SeqCst);
        }
    }
    configure();
    mode
}

/// Le BSP a déjà projeté la page xAPIC commune, si nécessaire.
pub fn init_secondary() {
    // SAFETY: processeur admis, APIC local présent comme sur le BSP.
    let base = unsafe { cpu::rdmsr(IA32_APIC_BASE) };
    if !apic_enabled(base) || cpu::cpuid(1).edx & (1 << 9) == 0 {
        panic!("smp: local APIC unavailable");
    }
    if x2apic() {
        if cpu::cpuid(1).ecx & (1 << 21) == 0 {
            panic!("smp: x2APIC unavailable");
        }
        // SAFETY: même transition permise que sur le BSP.
        unsafe { cpu::wrmsr(IA32_APIC_BASE, with_x2apic(base)) };
    }
    configure();
}

fn configure() {
    write(reg::TPR, 0);
    // Toute entrée de la LVT que le micrologiciel a pu laisser active est
    // masquée (minuterie comprise, réarmée par `timer`) : aucune
    // interruption locale ne part sans que le noyau l'ait voulue. Seules
    // les entrées qui existent sont écrites (une entrée absente fait
    // fauter en x2APIC).
    let entries = lvt_entries(read(reg::VERSION));
    for &entry in entries {
        write(entry, LVT_MASKED);
    }
    // Relecture : chaque entrée garde son masque (un bit que l'APIC
    // refuserait laisserait une source locale active).
    for &entry in entries {
        if read(entry) & LVT_MASKED == 0 {
            panic!("apic: LVT entry {:#x} not masked", entry.offset());
        }
    }
    // Scénario `nmi-user` : la NMI du moniteur de QEMU passe par `LINT1`
    // (`apic_deliver_nmi`) ; mode de délivrance NMI (100b, bits 8 à 10),
    // démasquée. Ailleurs elle reste masquée.
    #[cfg(feature = "selftest-nmi")]
    write(reg::LVT_LINT1, 0b100 << 8);
    write(reg::SVR, spurious_register(SPURIOUS_VECTOR));
    // Relecture : l'accès aux registres marche dans le mode retenu, et
    // l'APIC est activé avec le vecteur parasite.
    let svr = read(reg::SVR);
    if svr != spurious_register(SPURIOUS_VECTOR) {
        panic!("apic: spurious vector register reads {svr:#x}");
    }
}

/// Projette la page des registres xAPIC, à l'adresse physique `phys`, à
/// `XAPIC_BASE`, non cachable ; panique si l'entrée PAT que choisissent
/// `PCD` et `PWT` n'est pas UC (micrologiciel qui aurait changé la PAT).
fn map_xapic(phys: u64) {
    // SAFETY: `IA32_PAT` existe sur tout processeur x86_64 ; lecture sans
    // effet.
    let pat = unsafe { cpu::rdmsr(IA32_PAT) };
    if pat_entry(pat, UNCACHED_PAT_INDEX) != PAT_UC {
        panic!("apic: PAT entry {UNCACHED_PAT_INDEX} is not UC (IA32_PAT {pat:#x})");
    }
    let virt = VirtAddr::new(XAPIC_BASE).unwrap_or_else(|_| panic!("apic: non-canonical base"));
    vmm::map(virt, PhysAddr::new(phys), XAPIC_FLAGS)
        .unwrap_or_else(|e| panic!("apic: cannot map the xAPIC page: {e}"));
}

/// Programme l'entrée 4 de la PAT à `WC` (N1), les autres inchangées,
/// puis vide les caches et la TLB (entrées globales comprises) et relit :
/// la procédure de la SDM (vol. 3A, 14.12.4). Panique décrite si la
/// relecture diffère. Appelée au démarrage, avant toute projection `WC`.
pub fn enable_write_combining() {
    // SAFETY: `IA32_PAT` existe sur tout processeur x86_64 ; lecture sans
    // effet.
    let pat = unsafe { cpu::rdmsr(IA32_PAT) };
    let wanted = pat_with(pat, WRITE_COMBINING_PAT_INDEX, PAT_WC);
    // SAFETY: `WC` (01H) est un type défini (tableau 14-10) : pas de `#GP`.
    // Sur le premier cœur, aucune projection n'emploie encore l'entrée 4.
    // Sur les autres, la fenêtre de l'écran l'emploie déjà (0.44.0,
    // `window::combine_screen`) : elle y valait son type d'origine, WB. Ce
    // cœur n'y a rien écrit, et les caches vidés ci-dessous ne gardent rien
    // qu'il y aurait lu d'avance.
    unsafe { cpu::wrmsr(IA32_PAT, wanted) };
    cpu::write_back_and_invalidate_caches();
    takeover::flush_tlb();
    // SAFETY: comme la première lecture.
    let read = unsafe { cpu::rdmsr(IA32_PAT) };
    if read != wanted {
        panic!("pat: entry {WRITE_COMBINING_PAT_INDEX} not write-combining (IA32_PAT {read:#x})");
    }
}

/// Vrai si l'entrée 4 de la PAT du cœur courant est `WC`.
pub fn write_combining_enabled() -> bool {
    // SAFETY: comme dans [`enable_write_combining`].
    let pat = unsafe { cpu::rdmsr(IA32_PAT) };
    pat_with(pat, WRITE_COMBINING_PAT_INDEX, PAT_WC) == pat
}

/// Identifiant APIC du cœur courant (bits 31 à 24 du registre en xAPIC,
/// le registre entier en x2APIC).
pub fn local_id() -> u32 {
    let mode = match MODE.load(Ordering::Relaxed) {
        MODE_X2APIC => ApicMode::X2Apic,
        MODE_XAPIC => ApicMode::XApic,
        _ => panic!("apic: not initialised"),
    };
    apic_id(mode, read(reg::ID))
}

/// Adresse physique de la page des registres de l'APIC local
/// (`IA32_APIC_BASE`), même en x2APIC où elle ne sert pas.
pub fn base_address() -> u64 {
    // SAFETY: `IA32_APIC_BASE` existe (vérifié par `init`) ; lecture sans
    // effet.
    apic_base_address(unsafe { cpu::rdmsr(IA32_APIC_BASE) })
}

/// Lit le registre `register`. Un registre ne désigne jamais que la page
/// des registres ou un MSR de l'APIC (`basalte_apic::Register`).
pub fn read(register: Register) -> u32 {
    match MODE.load(Ordering::Relaxed) {
        // SAFETY: mode x2APIC activé par `init` ; `register.msr()` est dans
        // la plage 0x800 à 0x83F des MSR de l'APIC (construction de
        // `Register`) ; lire un registre en écriture seule y est une faute
        // décrite, pas un accès mémoire. Les registres x2APIC font 32
        // bits : la troncature est voulue.
        MODE_X2APIC => unsafe { cpu::rdmsr(register.msr()) as u32 },
        // SAFETY: la page des registres est projetée à `XAPIC_BASE` (non
        // cachable) par `init` ; `register.offset()` est aligné sur 16 et
        // inférieur à 0x400 (construction de `Register`) : l'accès reste
        // dans la page ; lecture de 32 bits alignée, comme l'exige l'APIC.
        MODE_XAPIC => unsafe {
            ((XAPIC_BASE + u64::from(register.offset())) as *const u32).read_volatile()
        },
        _ => panic!("apic: not initialised"),
    }
}

/// Écrit `value` dans le registre `register`. Ni verrou ni allocation :
/// appelée par le gestionnaire de la minuterie.
pub fn write(register: Register, value: u32) {
    match MODE.load(Ordering::Relaxed) {
        // SAFETY: mode x2APIC activé par `init` ; MSR de l'APIC (voir
        // `read`) ; `value` est une valeur que le noyau y écrit à dessein.
        MODE_X2APIC => unsafe { cpu::wrmsr(register.msr(), u64::from(value)) },
        // SAFETY: voir `read` ; écriture de 32 bits alignée dans la page.
        MODE_XAPIC => unsafe {
            ((XAPIC_BASE + u64::from(register.offset())) as *mut u32).write_volatile(value);
        },
        _ => panic!("apic: not initialised"),
    }
}

fn x2apic() -> bool {
    MODE.load(Ordering::Relaxed) == MODE_X2APIC
}

/// IPI physique. En xAPIC le mot bas lance l'envoi. Les interruptions
/// sont masquées, donc aucun autre envoi ne s'intercale entre les mots.
pub fn send(destination: u32, ipi: basalte_smp::Ipi) {
    if !try_send(destination, ipi, 1_000_000) {
        panic!("apic: ICR busy");
    }
}

/// [`send`], sans panique : faux si l'envoi précédent (xAPIC) n'est pas
/// parti après `tries` lectures. Rien n'est alors envoyé.
pub fn try_send(destination: u32, ipi: basalte_smp::Ipi, tries: u32) -> bool {
    let x2 = x2apic();
    let command = ipi.icr(destination, x2).expect("apic: invalid IPI");
    // Les écritures x2APIC ne sont pas sérialisantes. La boîte aux
    // lettres doit être visible avant l'interruption.
    // SAFETY: barrières disponibles en mode long, sans accès à la pile.
    unsafe { core::arch::asm!("mfence", "lfence", options(nostack, preserves_flags)) };
    if x2 {
        // SAFETY: APIC activé dans ce mode, ICR encodé ci-dessus.
        unsafe { cpu::wrmsr(reg::ICR.msr(), command) };
        true
    } else {
        for _ in 0..tries {
            if read(reg::ICR) & (1 << 12) == 0 {
                // SAFETY: moitié haute de l'ICR xAPIC, adresse alignée
                // dans la page non cachable, jamais utilisée en x2APIC.
                unsafe {
                    ((XAPIC_BASE + 0x310) as *mut u32).write_volatile((command >> 32) as u32)
                };
                write(reg::ICR, command as u32);
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }
}

/// Fin d'interruption : écrire 0 dans `EOI` (en x2APIC, toute autre valeur
/// est une faute).
pub fn end_of_interrupt() {
    write(reg::EOI, 0);
}

/// Vrai si une interruption du vecteur `vector` est acceptée par l'APIC et
/// pas encore servie (bit de l'IRR).
pub fn pending(vector: u8) -> bool {
    let (register, mask) = irr_bit(vector);
    read(register) & mask != 0
}

/// Vrai si une interruption du vecteur `vector` est en service à l'APIC
/// (bit de l'ISR : acceptée et servie, fin pas encore signalée) ; faux
/// tant que l'APIC n'est pas pris en main. Ni verrou ni allocation :
/// appelée au début de chaque trappe.
pub fn in_service(vector: u8) -> bool {
    if MODE.load(Ordering::Relaxed) == MODE_NONE {
        return false;
    }
    let (register, mask) = isr_bit(vector);
    read(register) & mask != 0
}
