//! Projections du noyau dans son propre espace d'adressage : projeter et
//! retirer des pages de 4 Kio dans les tables actives, avec `basalte-paging`,
//! en prenant les tables manquantes dans l'allocateur de trames.
//!
//! Toute projection respecte W^X (refusée par `Mapper::map` sinon) ; retirer
//! une projection invalide son entrée de la TLB (`invlpg`) avant de rendre
//! la main. Deux règles de l'étape 1 s'y ajoutent
//! (`basalte_paging::kernel_map_refusal`) : aucune projection exécutable
//! (elles viendront au jalon 1.5 avec leur propre règle : trame non
//! inscriptible par aucun autre alias), et aucune nouvelle entrée de
//! niveau 4 dans la moitié haute — celles qui existent à la fin du
//! démarrage (image du noyau, pile, tas, projection physique) sont
//! définitives et seront partagées telles quelles par les espaces
//! d'adressage à venir.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

use basalte_boot_info::PHYS_OFFSET;
use basalte_paging::{
    FrameAllocator, KernelMapRefusal, MapError, Mapper, PageFlags, PageSize, PhysAddr,
    ProtectError, UnmapError, VirtAddr, kernel_map_refusal, set_page_writable, split_large_page,
    top_level_entry_present, translate, unmap as unmap_entry,
};

use crate::layout::KERNEL_HEAP_BASE;
use crate::physmap::PhysmapTables;
use crate::sync::SpinLock;
use crate::takeover;
use crate::{features, frames};

/// Exclusivité sur les tables actives du noyau pendant une modification.
/// Ordre de prise : après le tas, avant les trames.
static TABLES: SpinLock<()> = SpinLock::new(());

/// Droits d'une page de données du noyau : lecture et écriture, jamais
/// exécutable, globale (la moitié haute est commune à tous les espaces
/// d'adressage à venir).
pub const KERNEL_DATA: PageFlags = PageFlags {
    writable: true,
    executable: false,
    user: false,
    global: true,
    uncached: false,
};

/// Trames des tables intermédiaires : prises dans l'allocateur de trames,
/// déjà mises à zéro.
struct TableFrames;

impl FrameAllocator for TableFrames {
    fn allocate_frame(&mut self) -> Option<PhysAddr> {
        frames::alloc_zeroed(0)
    }
}

/// Tables prises pour découper une page de 2 Mio de la projection
/// physique (jamais rendues) : les bilans de trames des autotests les
/// déduisent.
static SPLIT_TABLES: AtomicU64 = AtomicU64::new(0);

/// Trames des tables de découpe : comme [`TableFrames`], comptées.
struct SplitFrames;

impl FrameAllocator for SplitFrames {
    fn allocate_frame(&mut self) -> Option<PhysAddr> {
        let frame = frames::alloc_zeroed(0)?;
        SPLIT_TABLES.fetch_add(1, Ordering::Relaxed);
        Some(frame)
    }
}

/// Tables de découpe prises depuis le démarrage.
pub fn split_tables() -> u64 {
    SPLIT_TABLES.load(Ordering::Relaxed)
}

/// Refus d'une projection par `map`.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum VmmError {
    /// Refus par les règles de l'étape 1 : page exécutable, ou nouvelle
    /// entrée de niveau 4 dans la moitié haute.
    Refused(KernelMapRefusal),
    /// Refus de `Mapper::map`.
    Map(MapError),
}

impl core::fmt::Display for VmmError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(f),
            Self::Map(e) => e.fmt(f),
        }
    }
}

/// Projette la page de 4 Kio `virt` sur la trame `phys` avec les droits
/// `flags`, dans les tables actives. Refusé, sans rien changer : une page
/// exécutable ou une page de la moitié haute dont l'entrée de niveau 4
/// n'existe pas (`VmmError::Refused`) ; les refus de `Mapper::map` (W^X,
/// désalignement, page déjà projetée, plus de trame pour une table).
pub fn map(virt: VirtAddr, phys: PhysAddr, flags: PageFlags) -> Result<(), VmmError> {
    // Tables isolées : aucune page du noyau n'est globale (une entrée
    // globale servirait la traduction depuis la vue utilisateur).
    let flags = PageFlags {
        global: flags.global && !features::kpti_on(),
        ..flags
    };
    let _tables = TABLES.lock();
    // SAFETY: seules la racine active et les tables qu'elle désigne (toutes
    // dans la projection physique, inscriptibles : tables du chargeur en
    // `LOADER_DATA`, ou trames `Usable` données par l'allocateur) sont
    // lues et écrites, entrée par entrée ; le verrou `TABLES` est pris,
    // rien d'autre ne les modifie pendant l'appel.
    let mut access = unsafe { PhysmapTables::new() };
    let root = takeover::active_root();
    if let Some(refusal) = kernel_map_refusal(&mut access, root, virt, flags) {
        return Err(VmmError::Refused(refusal));
    }
    let mut alloc = TableFrames;
    Mapper::new(root, &mut alloc, &mut access)
        .map(virt, phys, PageSize::Size4K, flags)
        .map_err(VmmError::Map)
}

/// Adresse physique de l'octet `virt` dans les tables actives, si une
/// page le couvre.
pub fn physical(virt: u64) -> Option<u64> {
    let virt = VirtAddr::new(virt).ok()?;
    let _tables = TABLES.lock();
    // SAFETY: comme dans `map` ; parcours en lecture seulement.
    let mut access = unsafe { PhysmapTables::new() };
    translate(&mut access, takeover::active_root(), virt).map(|t| t.phys.as_u64())
}

/// Vrai si l'entrée de niveau 4 qui couvre `virt` existe dans les tables
/// actives.
pub fn top_level_present(virt: VirtAddr) -> bool {
    let _tables = TABLES.lock();
    // SAFETY: comme dans `map` ; une seule entrée de la racine est lue.
    let mut access = unsafe { PhysmapTables::new() };
    top_level_entry_present(&mut access, takeover::active_root(), virt)
}

/// Retire la page de 4 Kio qui couvre `virt` des tables actives, invalide
/// son entrée de la TLB, et renvoie sa trame (que l'appelant rend ou
/// garde). Les tables intermédiaires restent.
pub fn unmap(virt: VirtAddr) -> Result<PhysAddr, UnmapError> {
    let _tables = TABLES.lock();
    // SAFETY: comme dans `map`.
    let mut access = unsafe { PhysmapTables::new() };
    let frame = unmap_entry(&mut access, takeover::active_root(), virt)?;
    invalidate(virt);
    // Les autres espaces peuvent garder la page sous leur PCID.
    crate::pcid::kernel_mapping_changed();
    Ok(frame)
}

/// Pose (`writable`) ou retire le droit d'écriture de l'alias de la trame
/// `frame` dans la projection physique (sceau d'une mémoire exécutable),
/// puis l'invalide de toute TLB : ici par `invlpg` (entrée globale
/// comprise), sous les PCID des autres espaces par leur éviction. Une page
/// de 2 Mio de la projection est découpée en pages de 4 Kio, une fois pour
/// toutes (table prise à l'allocateur de trames, au plus une par 2 Mio de
/// mémoire vive). Faux, sans rien changer, si cette table manque.
pub fn set_alias_writable(frame: u64, writable: bool) -> bool {
    let changed = change_alias(frame, writable);
    if changed {
        // Tables isolées : les entrées du noyau ne sont pas globales,
        // d'autres espaces peuvent garder l'ancien droit (ou la grande page)
        // sous leur PCID. Un seul cœur jusqu'au jalon 1.8.
        crate::pcid::kernel_mapping_changed();
    }
    changed
}

/// Comme [`set_alias_writable`] vers la lecture seule, invalidée ici
/// seulement : les PCID des autres espaces sont évincés une fois pour tout
/// un pas de sceau ([`crate::pcid::kernel_mapping_changed`], par
/// `Machine::seal_frames_done`), avant qu'aucun autre espace ne tourne.
pub fn seal_alias(frame: u64) -> bool {
    change_alias(frame, false)
}

/// Droit de l'alias de `frame` changé et invalidé par `invlpg` sur ce cœur.
fn change_alias(frame: u64, writable: bool) -> bool {
    let Ok(virt) = VirtAddr::new(PHYS_OFFSET + frame) else {
        panic!("physmap: frame {frame:#x} has no alias");
    };
    let _tables = TABLES.lock();
    // SAFETY: comme dans `map` : seules la racine active et les tables de la
    // projection physique qu'elle désigne (communes à tous les espaces par
    // leurs entrées de niveau 4) sont lues et écrites, entrée par entrée,
    // sous le verrou `TABLES`.
    let mut access = unsafe { PhysmapTables::new() };
    let root = takeover::active_root();
    // Deux étapes : la découpe (mêmes droits) est invalidée avant que le
    // droit ne change, pour qu'aucune TLB ne tienne deux tailles aux droits
    // différents (SDM vol. 3A, 4.10.2.3).
    match split_large_page(&mut access, &mut SplitFrames, root, virt) {
        Ok(true) => invalidate(virt),
        Ok(false) => {}
        Err(ProtectError::OutOfFrames) => return false,
        Err(ProtectError::NotMapped | ProtectError::Large) => {
            panic!("physmap: frame {frame:#x} has no alias")
        }
    }
    if set_page_writable(&mut access, root, virt, writable).is_err() {
        panic!("physmap: alias of {frame:#x} not split");
    }
    invalidate(virt);
    true
}

/// Trame `frame` que le noyau a remplie et va exposer exécutable à un
/// processus (programme d'un autotest) : son alias passe en lecture seule,
/// comme celui d'une mémoire scellée. Panique sans table de découpe (au
/// démarrage seulement).
pub fn seal_kernel_frame(frame: PhysAddr) {
    if !set_alias_writable(frame.as_u64(), false) {
        panic!(
            "physmap: no frame to split the alias of {:#x}",
            frame.as_u64()
        );
    }
}

/// Inverse de [`seal_kernel_frame`], une fois la trame hors de toute
/// projection, avant de la rendre (la page est déjà de 4 Kio).
pub fn unseal_kernel_frame(frame: PhysAddr) {
    if !set_alias_writable(frame.as_u64(), true) {
        panic!("physmap: alias of {:#x} not restored", frame.as_u64());
    }
}

/// Invalide l'entrée de la TLB de la page qui contient `virt`, globale
/// comprise.
pub fn invalidate(virt: VirtAddr) {
    // SAFETY: `invlpg` ne lit ni n'écrit la mémoire désignée : il retire
    // seulement de la TLB l'entrée de cette page, si elle y est ; sans
    // effet sur la pile ni sur les drapeaux.
    unsafe {
        asm!("invlpg [{}]", in(reg) virt.as_u64(), options(nostack, preserves_flags));
    }
}

/// Bit « globale » d'une entrée de table.
const GLOBAL: u64 = 1 << 8;

/// Tables isolées : retire le bit « globale » de toute feuille de la moitié
/// haute des tables actives hors de `keep` (le texte d'entrée), puis vide
/// tout le TLB, entrées globales comprises (`CR4.PGE` baissé puis levé,
/// SDM vol. 3A, 4.10.4.1). Rend le nombre de feuilles changées.
pub fn clear_globals(keep: core::ops::Range<u64>) -> u64 {
    let mut cleared = 0;
    {
        let _tables = TABLES.lock();
        // SAFETY: comme dans `map` ; seules des feuilles de la moitié
        // haute sont réécrites, bit 8 baissé, adresse et droits inchangés.
        let mut access = unsafe { PhysmapTables::new() };
        basalte_paging::visit_leaves(
            &mut access,
            takeover::active_root(),
            256..512,
            &mut |va, _, entry, slot| {
                if entry & GLOBAL != 0 && !keep.contains(&va) {
                    *slot = Some(entry & !GLOBAL);
                    cleared += 1;
                }
            },
        );
    }
    let cr4 = crate::cpu::cr4();
    // SAFETY: `CR4.PGE` (bit 7) baissé puis rétabli : seul effet, le vidage
    // de tout le TLB ; les tables ne changent pas.
    unsafe {
        crate::cpu::write_cr4(cr4 & !(1 << 7));
        crate::cpu::write_cr4(cr4);
    }
    cleared
}

/// Adresse d'une feuille globale de la moitié haute des tables actives
/// hors de `keep`, s'il en reste une.
pub fn global_outside(keep: core::ops::Range<u64>) -> Option<u64> {
    let _tables = TABLES.lock();
    // SAFETY: comme dans `map`, en lecture.
    let mut access = unsafe { PhysmapTables::new() };
    let mut found = None;
    basalte_paging::visit_leaves(
        &mut access,
        takeover::active_root(),
        256..512,
        &mut |va, _, entry, _| {
            if entry & GLOBAL != 0 && !keep.contains(&va) && found.is_none() {
                found = Some(va);
            }
        },
    );
    found
}

/// Projette `virt` sur `phys` dans les tables de racine `root` (autres que
/// les tables actives : arbre commun de la vue utilisateur), tables
/// manquantes prises à l'allocateur. W^X tenu par `Mapper::map`.
pub fn map_into(
    root: PhysAddr,
    virt: VirtAddr,
    phys: PhysAddr,
    flags: PageFlags,
) -> Result<(), MapError> {
    let _tables = TABLES.lock();
    // SAFETY: `root` et ses tables sont des trames de l'allocateur,
    // projetées inscriptibles dans la projection physique, à l'appelant.
    let mut access = unsafe { PhysmapTables::new() };
    let mut alloc = TableFrames;
    Mapper::new(root, &mut alloc, &mut access).map(virt, phys, PageSize::Size4K, flags)
}

/// Entrée `index` de la racine `root`.
pub fn root_entry(root: PhysAddr, index: usize) -> u64 {
    // SAFETY: comme `map_into`, en lecture.
    let mut access = unsafe { PhysmapTables::new() };
    basalte_paging::TableAccess::read(&mut access, root, index)
}

/// Contrôle de la vue utilisateur : chaque feuille de l'entrée 511 de
/// `root` doit être permise par `regions` (`entry_view_allowed`) ; panique
/// `kpti: kernel page <adresse> visible in user view` sinon. Rend le
/// nombre de pages de 4 Kio.
pub fn check_view(root: PhysAddr, regions: &[basalte_uspace::ViewRegion]) -> u64 {
    let _tables = TABLES.lock();
    // SAFETY: comme `map_into`, en lecture.
    let mut access = unsafe { PhysmapTables::new() };
    let mut pages = 0;
    basalte_paging::visit_leaves(&mut access, root, 256..512, &mut |va, size, entry, _| {
        let leaf = basalte_uspace::Leaf {
            va,
            size,
            user: entry & (1 << 2) != 0,
            writable: entry & (1 << 1) != 0,
            executable: entry & (1 << 63) == 0,
            global: entry & GLOBAL != 0,
        };
        if !basalte_uspace::entry_view_allowed(regions, &leaf) {
            panic!("kpti: kernel page {va:#x} visible in user view");
        }
        pages += size / 4096;
    });
    pages
}

/// Contrôle W^X à travers les alias : chaque page exécutable par
/// l'utilisateur dans la moitié basse de l'espace `root` doit avoir un
/// alias en lecture seule dans la projection physique ; panique `exec
/// alias: frame <trame> executable at <adresse> has a writable alias`
/// sinon. Rend le nombre de pages vues. Avant chaque premier passage à
/// l'anneau 3 d'un espace (autotests, `init`).
pub fn check_exec_aliases(root: PhysAddr) -> u64 {
    let active = takeover::active_root();
    let _tables = TABLES.lock();
    // SAFETY: comme `map_into`, en lecture.
    let mut access = unsafe { PhysmapTables::new() };
    let mut pages = 0;
    basalte_paging::visit_leaves(&mut access, root, 0..256, &mut |va, size, entry, _| {
        if entry & (1 << 2) == 0 || entry & (1 << 63) != 0 {
            return;
        }
        let base = entry & basalte_arch::ADDR_MASK & !(size - 1);
        for offset in (0..size).step_by(4096) {
            let frame = base + offset;
            if crate::physmap::is_writable(active, PHYS_OFFSET + frame, 4096) {
                panic!(
                    "exec alias: frame {frame:#x} executable at {:#x} has a writable alias",
                    va + offset
                );
            }
            pages += 1;
        }
    });
    pages
}

/// Valeur écrite par `check_remap` dans la première trame.
const REMAP_PATTERN: u64 = 0x5A5A_C3C3_0F0F_9696;

/// Contrôle de démarrage des projections du noyau, silencieux s'il
/// réussit : projette une trame A à `KERNEL_HEAP_BASE`, y écrit
/// `REMAP_PATTERN` (lu aussi par l'alias de A dans la projection
/// physique), retire la projection, projette une trame B (mise à zéro) au
/// même endroit et relit : une entrée périmée de la TLB rendrait encore la
/// valeur de A. Vérifie enfin que l'adresse n'est plus projetée, et rend
/// A et B. Panique en nommant l'étape fautive.
pub fn check_remap() {
    let virt = VirtAddr::new(KERNEL_HEAP_BASE)
        .unwrap_or_else(|_| panic!("vmm: non-canonical check address"));
    let page = virt.as_u64() as *mut u64;
    let (Some(a), Some(b)) = (frames::alloc_zeroed(0), frames::alloc_zeroed(0)) else {
        panic!("vmm: no frame for the remap check");
    };
    if let Err(e) = map(virt, a, KERNEL_DATA) {
        panic!("vmm: map {:#x}: {e}", virt.as_u64());
    }
    // SAFETY: `virt` vient d'être projetée en lecture et écriture sur A,
    // trame de 4 Kio allouée à ce contrôle seul ; `page` est aligné. Accès
    // volatils : la lecture qui suit doit réellement passer par la
    // traduction, pas par une valeur gardée en registre.
    unsafe { page.write_volatile(REMAP_PATTERN) };
    // SAFETY: alias de A dans la projection physique (trame `Usable`,
    // projetée), aligné ; lecture seule d'un `u64`, tout motif est valide.
    let alias = unsafe { ((PHYS_OFFSET + a.as_u64()) as *const u64).read_volatile() };
    if alias != REMAP_PATTERN {
        panic!(
            "vmm: write through {:#x} not seen in its frame",
            virt.as_u64()
        );
    }
    match unmap(virt) {
        Ok(frame) if frame == a => {}
        other => panic!("vmm: unmap {:#x} gave {other:?}", virt.as_u64()),
    }
    if let Err(e) = map(virt, b, KERNEL_DATA) {
        panic!("vmm: remap {:#x}: {e}", virt.as_u64());
    }
    // SAFETY: `virt` est maintenant projetée sur B (mise à zéro), allouée
    // à ce contrôle seul ; aligné, lecture volatile d'un `u64`.
    let seen = unsafe { page.read_volatile() };
    if seen != 0 {
        panic!("vmm: stale TLB entry after unmap ({seen:#x})");
    }
    if unmap(virt) != Ok(b) {
        panic!("vmm: unmap {:#x} after remap failed", virt.as_u64());
    }
    let still_mapped = {
        let _tables = TABLES.lock();
        // SAFETY: comme dans `map` ; parcours en lecture seulement.
        let mut access = unsafe { PhysmapTables::new() };
        translate(&mut access, takeover::active_root(), virt).is_some()
    };
    if still_mapped {
        panic!("vmm: {:#x} still mapped after unmap", virt.as_u64());
    }
    frames::free(a, 0);
    frames::free(b, 0);
}
