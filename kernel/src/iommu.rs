//! Remappage DMA (Intel VT-d, 0.18.0, demande W1 du pilote Wi-Fi).
//!
//! Le noyau lit la DMAR, projette les registres de chaque unité, puis
//! active la traduction sur ses propres tables. Toute fonction PCI voit
//! d'abord le domaine commun : l'arène DMA et les plages réservées (RMRR)
//! de la DMAR, à l'identique (adresse vue par le périphérique = adresse
//! physique), rien d'autre de la mémoire vive. `memory_attach` confine
//! ensuite une fonction dans son propre domaine, où n'entrent que les
//! mémoires DMA qu'on y attache et les plages réservées qui la nomment ;
//! la fin d'une mémoire attachée la retire du domaine, TLB de l'unité
//! invalidée avant que ses pages ne resservent. Tout autre accès est
//! refusé par l'unité, relevé par le cœur 0 avant chaque repos et écrit
//! au journal ; le système continue.
//!
//! Sans DMAR (ou DMAR refusée), rien ne change : le journal le dit, et
//! `memory_attach` réussit sans effet. Les registres des unités sont
//! retirés de la racine des périphériques dans tous les cas.
//!
//! Limites : segment PCI 0 seul ; portées d'un seul pas (un chemin à
//! travers des ponts n'est pas suivi) ; aucun remappage des
//! interruptions ; tables d'un domaine jamais rendues (une fonction garde
//! son domaine, tables comprises, jusqu'à l'arrêt).

use core::sync::atomic::{AtomicBool, Ordering};

use basalte_abi::Error;
use basalte_acpi::AcpiTables;
use basalte_acpi::dmar::{Dmar, MAX_UNITS};
use basalte_arch::PAGE_SIZE;
use basalte_boot_info::PHYS_OFFSET;
use basalte_cap::{FrameSource, PhysMem};
use basalte_iommu::{self as vtd, Capabilities, Fault, MapError, Registers, Stuck, Tables};
use basalte_paging::{PageFlags, PhysAddr, VirtAddr};

use crate::layout::IOMMU_WINDOW;
use crate::sync::SpinLock;
use crate::{frames, println, vmm};

/// Domaines propres au plus (fonctions confinées par `memory_attach`).
const MAX_DOMAINS: usize = 64;
/// Identifiant du domaine commun ; ceux des domaines propres suivent.
const COMMON_DID: u16 = 1;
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
}

#[derive(Clone, Copy, Default)]
struct Domain {
    function: u16,
    root: u64,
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
    domains: [Domain; MAX_DOMAINS],
    domain_count: usize,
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
    domains: [Domain {
        function: 0,
        root: 0,
    }; MAX_DOMAINS],
    domain_count: 0,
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

/// Lit la DMAR, construit le domaine commun (`arena` : l'arène DMA, s'il
/// y en a une) et active la traduction ; écrit au journal ce qui est fait
/// ou pourquoi rien ne l'est.
pub fn init(acpi: &AcpiTables, arena: Option<(u64, u64)>) {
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
        state.units[i] = Some(Unit {
            va,
            caps,
            on: false,
        });
    }
    let caps = || state.units.iter().flatten().map(|u| u.caps);
    let Some(levels) = vtd::common_levels(caps()) else {
        return println!("iommu: none, no table depth common to every unit, DMA not confined");
    };
    let width = caps()
        .map(|c| c.width())
        .min()
        .unwrap_or(0)
        .min(12 + 9 * levels);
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
    let mut ranges = 0;
    for (start, end) in arena
        .map(|(start, pages)| (start, start + pages * PAGE_SIZE))
        .into_iter()
        .chain(reserved.clone().map(|r| (r.start, r.end)))
    {
        map_range(t, common, levels, start, end).expect("iommu: common domain");
        ranges += 1;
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
    drop(state);
    if on > 0 {
        ACTIVE.store(true, Ordering::Release);
        println!(
            "iommu: {on} unit{}, translation on ({levels} levels), common domain: DMA arena and {} reserved range{}",
            if on > 1 { "s" } else { "" },
            ranges - usize::from(arena.is_some()),
            if ranges - usize::from(arena.is_some()) == 1 {
                ""
            } else {
                "s"
            },
        );
    }
}

/// Écrit une entrée de 128 bits (mot haut d'abord : l'entrée n'est
/// présente qu'avec son mot bas), vidée du cache.
fn write_entry(t: &mut KernelTables, at: u64, low: u64, high: u64) {
    t.write(at + 8, high);
    t.write(at, low);
    t.flush(at);
}

/// Ouvre `[start, end)` à l'identique dans la table `root` ; en cas
/// d'échec, ce qui a été ouvert est refermé.
fn map_range(
    t: &mut KernelTables,
    root: u64,
    levels: u8,
    start: u64,
    end: u64,
) -> Result<(), Error> {
    let mut page = start;
    while page < end {
        if let Err(e) = vtd::map(t, root, levels, page, page) {
            unmap_range(t, root, levels, start, page);
            return Err(match e {
                MapError::NoFrame => Error::OutOfMemory,
                MapError::TooWide => Error::InvalidArgument,
            });
        }
        page += PAGE_SIZE;
    }
    Ok(())
}

fn unmap_range(t: &mut KernelTables, root: u64, levels: u8, start: u64, end: u64) {
    let mut page = start;
    while page < end {
        vtd::unmap(t, root, levels, page);
        page += PAGE_SIZE;
    }
}

impl State {
    /// Fonction PCI dont `page` est l'espace de configuration.
    fn function_of(&self, page: u64) -> Option<u16> {
        let (start, end) = self.ecam;
        (start <= page && page < end && page.is_multiple_of(PAGE_SIZE))
            .then(|| ((page - start) / PAGE_SIZE) as u16)
    }

    /// Unité qui traduit les accès de `function`, si sa traduction est en
    /// marche.
    fn unit_of(&self, function: u16) -> Option<Unit> {
        let index = self.dmar.as_ref()?.unit_for(0, function)?;
        self.units[index].filter(|u| u.on)
    }

    /// Domaine propre de `function`, créé s'il manque : table du domaine
    /// avec les plages réservées qui la nomment, contexte de la fonction
    /// posé dans une table des contextes propre à son bus, cache des
    /// contextes et TLB de l'unité invalidés.
    fn domain(&mut self, function: u16, unit: Unit) -> Result<Domain, Error> {
        if let Some(d) = self.domains[..self.domain_count]
            .iter()
            .find(|d| d.function == function)
        {
            return Ok(*d);
        }
        let did = COMMON_DID + 1 + self.domain_count as u16;
        if self.domain_count == MAX_DOMAINS || u32::from(did) >= unit.caps.domains() {
            return Err(Error::Exhausted);
        }
        let t = &mut KernelTables;
        let bus = usize::from(function >> 8);
        let levels = self.levels;
        let root = t.alloc_frame().ok_or(Error::OutOfMemory)?;
        let dmar = self.dmar.as_ref().ok_or(Error::InvalidArgument)?;
        for r in dmar
            .reserved()
            .iter()
            .filter(|r| r.segment == 0 && r.scopes.covers(function))
        {
            map_range(t, root, levels, r.start, r.end)?;
        }
        if self.bus_contexts[bus] == 0 {
            let own = t.alloc_frame().ok_or(Error::OutOfMemory)?;
            for i in 0..256 {
                let at = self.common_contexts + i * 16;
                let (low, high) = (t.read(at), t.read(at + 8));
                write_entry(t, own + i * 16, low, high);
            }
            let (low, high) = vtd::root_entry(own);
            write_entry(t, self.root_table + bus as u64 * 16, low, high);
            self.bus_contexts[bus] = own;
        }
        let (low, high) = vtd::context_entry(root, levels, did);
        let at = self.bus_contexts[bus] + u64::from(function & 0xFF) * 16;
        write_entry(t, at, low, high);
        let regs = &mut Mapped { va: unit.va };
        let invalidated = vtd::flush_write_buffer(regs, unit.caps)
            .and_then(|()| vtd::invalidate_contexts(regs))
            .and_then(|()| vtd::invalidate_iotlb(regs, unit.caps));
        stuck(invalidated);
        let d = Domain { function, root };
        self.domains[self.domain_count] = d;
        self.domain_count += 1;
        Ok(d)
    }
}

/// Une unité qui ne prend plus une invalidation ne protège plus rien :
/// arrêt plutôt qu'une page rendue qu'un périphérique atteint encore.
fn stuck(r: Result<(), Stuck>) {
    if let Err(Stuck(step)) = r {
        panic!("iommu: unit stuck ({step})");
    }
}

/// `memory_attach` : ouvre les `pages` pages à `base` à la fonction PCI
/// dont `device` est l'espace de configuration, dans son domaine propre.
/// Rend l'identifiant de la fonction + 1. `device` hors de l'ECAM du
/// segment 0 : `InvalidArgument`. Sans traduction pour cette fonction :
/// rien à faire, succès.
pub fn attach(device: u64, base: u64, pages: u64) -> Result<u64, Error> {
    let mut state = STATE.lock();
    let function = state.function_of(device).ok_or(Error::InvalidArgument)?;
    let id = u64::from(function) + 1;
    let Some(unit) = state.unit_of(function) else {
        return Ok(id);
    };
    let domain = state.domain(function, unit)?;
    let t = &mut KernelTables;
    let end = pages
        .checked_mul(PAGE_SIZE)
        .and_then(|len| base.checked_add(len))
        .ok_or(Error::InvalidArgument)?;
    map_range(t, domain.root, state.levels, base, end)?;
    let regs = &mut Mapped { va: unit.va };
    stuck(
        vtd::flush_write_buffer(regs, unit.caps)
            .and_then(|()| vtd::invalidate_iotlb(regs, unit.caps)),
    );
    Ok(id)
}

/// Fin d'une mémoire attachée par [`attach`] (identifiant `id`) : ses
/// pages sortent du domaine de la fonction, TLB de l'unité invalidée
/// avant le retour (avant que les pages ne resservent).
pub fn detach(id: u64, base: u64, pages: u64) {
    let state = STATE.lock();
    let Some(function) = id.checked_sub(1).and_then(|f| u16::try_from(f).ok()) else {
        return;
    };
    let Some(unit) = state.unit_of(function) else {
        return;
    };
    let Some(domain) = state.domains[..state.domain_count]
        .iter()
        .find(|d| d.function == function)
    else {
        return;
    };
    let t = &mut KernelTables;
    unmap_range(t, domain.root, state.levels, base, base + pages * PAGE_SIZE);
    let regs = &mut Mapped { va: unit.va };
    stuck(
        vtd::flush_write_buffer(regs, unit.caps)
            .and_then(|()| vtd::invalidate_iotlb(regs, unit.caps)),
    );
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
