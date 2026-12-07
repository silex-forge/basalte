//! Allocateur de trames physiques du noyau : amorçage d'après la carte
//! mémoire, puis accès derrière un verrou. La logique (buddy, plan
//! d'amorçage) est dans `silex-frame-alloc` ; ici, seulement le tampon des
//! métadonnées, pris dans la mémoire libre et atteint par la projection
//! physique.

use silex_arch::PAGE_SIZE;
use silex_boot_info::{MemoryKind, MemoryRegion, PHYS_OFFSET};
use silex_frame_alloc::{FrameAllocator, FrameMeta, FrameRange, plan_bootstrap};
use silex_paging::PhysAddr;

use crate::physmap;
use crate::sync::SpinLock;
use crate::takeover;

/// L'allocateur, `None` avant `init`.
static FRAMES: SpinLock<Option<FrameAllocator<'static>>> = SpinLock::new(None);

/// Régions `Usable` de la carte, en plages de trames.
fn usable(regions: &[MemoryRegion]) -> impl Iterator<Item = FrameRange> + Clone + '_ {
    regions
        .iter()
        .filter(|r| r.kind == MemoryKind::Usable)
        .map(|r| FrameRange {
            start: r.start,
            pages: r.page_count,
        })
}

/// Amorce l'allocateur : métadonnées placées et initialisées selon
/// `plan_bootstrap`, puis chaque région `Usable` de `regions` donnée,
/// moins les métadonnées. Panique (en nommant la cause) si aucune région ne peut recevoir les
/// métadonnées, si elles ne sont pas inscriptibles dans la projection
/// physique, si l'allocateur refuse une région, ou si `init` est appelée
/// deux fois.
///
/// `regions` doit avoir été vérifiée : aucune région `Usable` n'en
/// chevauche une autre (`has_overlapping_usable`).
pub fn init(regions: &[MemoryRegion]) {
    let Some(plan) = plan_bootstrap(usable(regions)) else {
        panic!("frames: no usable region can hold the allocator metadata");
    };
    let len = plan.frames as usize;
    let bytes = len * size_of::<FrameMeta>();
    let virt = PHYS_OFFSET + plan.meta_start;
    if !physmap::is_writable(takeover::active_root(), virt, bytes as u64) {
        panic!("frames: allocator metadata not writable in the physical mapping");
    }
    let ptr = virt as *mut FrameMeta;
    for i in 0..len {
        // SAFETY: `ptr + i` est dans les `bytes` octets à partir de
        // `meta_start`, début (aligné sur 4 Kio, donc pour `FrameMeta`)
        // d'une région `Usable` qui les contient (`plan_bootstrap`) ; ils
        // sont projetés inscriptibles (vérifié ci-dessus). Mémoire libre que
        // rien n'utilise : une région `Usable` ne chevauche ni le noyau, ni
        // sa pile, ni le `BootInfo`, ni les tables (vérifié par
        // `has_overlapping_usable` avant l'appel). Écriture sans lecture de
        // l'ancien contenu.
        unsafe { ptr.add(i).write(FrameMeta::RESERVED) };
    }
    // SAFETY: les `len` éléments viennent d'être initialisés (boucle
    // ci-dessus), alignés, `bytes` octets au plus de quelques Mio (bien
    // moins que `isize::MAX`). Ces trames ne sont jamais données à
    // l'allocateur (`handed_over` les retire) ni à quoi que ce soit
    // d'autre : la tranche est la seule voie d'accès à cette mémoire, pour
    // toute la vie du noyau (`'static`).
    let meta = unsafe { core::slice::from_raw_parts_mut(ptr, len) };
    let mut alloc = FrameAllocator::new(meta)
        .unwrap_or_else(|e| panic!("frames: allocator metadata refused: {e}"));
    for range in usable(regions) {
        let Some(part) = plan.handed_over(range) else {
            continue;
        };
        if let Err(e) = alloc.add_region(PhysAddr::new(part.start), part.pages) {
            panic!(
                "frames: region {:#x} ({} pages): {e}",
                part.start, part.pages
            );
        }
    }
    let mut frames = FRAMES.lock();
    if frames.is_some() {
        panic!("frames: allocator initialised twice");
    }
    *frames = Some(alloc);
}

/// Alloue un bloc de `2^order` trames et le met à zéro avant de le rendre :
/// une trame qui sort de l'allocateur ne laisse rien fuir de son ancien
/// usage. `None` si l'allocateur n'est pas amorcé, si aucun bloc libre
/// n'est assez grand, ou si l'ordre dépasse `MAX_ORDER`.
pub fn alloc_zeroed(order: usize) -> Option<PhysAddr> {
    let frame = FRAMES.lock().as_mut()?.allocate(order).ok()?;
    let bytes = (PAGE_SIZE as usize) << order;
    // SAFETY: le bloc vient d'être alloué : il est à l'appelant seul, et
    // rien d'autre n'y accède. Il est fait de trames données par `init`,
    // toutes dans des régions `Usable`, que la projection physique couvre
    // en écriture (contrat de passage de relais : toute région `Usable`
    // reçue est projetée, inscriptible hors des trames du noyau, qui ne
    // sont jamais `Usable`) ; `PHYS_OFFSET + frame` est aligné sur 4 Kio.
    unsafe { core::ptr::write_bytes((PHYS_OFFSET + frame.as_u64()) as *mut u8, 0, bytes) };
    Some(frame)
}

/// Rend le bloc d'ordre `order` qui commence à `frame`, tel quel (la mise à
/// zéro est faite à l'allocation). Panique si l'allocateur le refuse
/// (double libération, mauvais ordre…) : c'est un bogue du noyau.
pub fn free(frame: PhysAddr, order: usize) {
    let mut frames = FRAMES.lock();
    let Some(alloc) = frames.as_mut() else {
        panic!("frames: free before init");
    };
    if let Err(e) = alloc.free(frame, order) {
        panic!("frames: free of {:#x} (order {order}): {e}", frame.as_u64());
    }
}

/// `(trames libres, trames totales)` ; `(0, 0)` avant `init`.
pub fn counts() -> (u64, u64) {
    FRAMES
        .lock()
        .as_ref()
        .map_or((0, 0), |a| (a.free_frames(), a.total_frames()))
}
