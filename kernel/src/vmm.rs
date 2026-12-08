//! Projections du noyau dans son propre espace d'adressage : projeter et
//! retirer des pages de 4 Kio dans les tables actives, avec `silex-paging`,
//! en prenant les tables manquantes dans l'allocateur de trames.
//!
//! Toute projection respecte W^X (refusée par `Mapper::map` sinon) ; retirer
//! une projection invalide son entrée de la TLB (`invlpg`) avant de rendre
//! la main. Deux règles de l'étape 1 s'y ajoutent
//! (`silex_paging::kernel_map_refusal`) : aucune projection exécutable
//! (elles viendront au jalon 1.5 avec leur propre règle : trame non
//! inscriptible par aucun autre alias), et aucune nouvelle entrée de
//! niveau 4 dans la moitié haute — celles qui existent à la fin du
//! démarrage (image du noyau, pile, tas, projection physique) sont
//! définitives et seront partagées telles quelles par les espaces
//! d'adressage à venir.

use core::arch::asm;

use silex_boot_info::PHYS_OFFSET;
use silex_paging::{
    FrameAllocator, KernelMapRefusal, MapError, Mapper, PageFlags, PageSize, PhysAddr, UnmapError,
    VirtAddr, kernel_map_refusal, top_level_entry_present, translate, unmap as unmap_entry,
};

use crate::frames;
use crate::layout::KERNEL_HEAP_BASE;
use crate::physmap::PhysmapTables;
use crate::sync::SpinLock;
use crate::takeover;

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
    Ok(frame)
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
