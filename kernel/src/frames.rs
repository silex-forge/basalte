//! Allocateur de trames physiques du noyau : amorçage d'après la carte
//! mémoire, puis accès derrière un verrou. La logique (buddy, plan
//! d'amorçage) est dans `basalte-frame-alloc` ; ici, seulement le tampon des
//! métadonnées, pris dans la mémoire libre et atteint par la projection
//! physique. La mémoire libre sous 1 Mio (`LOW_MEMORY_END`) n'est jamais
//! donnée à l'allocateur : elle reste en réserve pour le démarrage des
//! autres cœurs (jalon 1.8). L'arène DMA (16 Mio contigus, jalon 1.4) est
//! découpée avant l'amorçage : le buddy, qui s'arrête à 4 Mio, ne pourrait
//! pas la fournir.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_arch::PAGE_SIZE;
use basalte_boot_info::{MemoryKind, MemoryRegion, PHYS_OFFSET};
use basalte_frame_alloc::{FrameAllocator, FrameMeta, FrameRange, plan_bootstrap};
use basalte_paging::PhysAddr;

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

/// Vrai dès que `init` a commencé : un second appel est refusé avant toute
/// écriture dans les métadonnées de l'allocateur en service.
static INITIALISED: AtomicBool = AtomicBool::new(false);

/// Amorce l'allocateur : métadonnées placées et initialisées selon
/// `plan_bootstrap`, puis chaque région `Usable` de `regions` donnée,
/// arrondie aux pages entières, sans la mémoire basse (sous
/// `LOW_MEMORY_END`, gardée en réserve) ni les métadonnées. Renvoie le
/// nombre de trames libres laissées hors de l'allocateur faute de place
/// pour leurs métadonnées (`Bootstrap::unmanaged`, 0 d'ordinaire).
/// Panique (en nommant la cause) si `init` est appelée deux fois (avant
/// toute écriture), si aucune région ne peut recevoir les métadonnées, si
/// elles ne sont pas inscriptibles dans la projection physique, ou si
/// l'allocateur refuse une région.
///
/// `regions` doit avoir été vérifiée : aucune région `Usable` n'en
/// chevauche une autre (`has_overlapping_usable`).
pub fn init(regions: &[MemoryRegion]) -> u64 {
    if INITIALISED.swap(true, Ordering::AcqRel) {
        panic!("frames: allocator initialised twice");
    }
    let Some(plan) = plan_bootstrap(usable(regions)) else {
        panic!("frames: no usable region can hold the allocator metadata");
    };
    // Sans région assez grande (cartes réduites), le noyau démarre sans
    // arène : les pilotes qui en ont besoin seront refusés, pas le système.
    let plan = plan
        .with_arena(usable(regions), DMA_ARENA_BYTES, DMA_ARENA_ALIGN)
        .unwrap_or(plan);
    let len = plan.frames as usize;
    let bytes = len * size_of::<FrameMeta>();
    let virt = PHYS_OFFSET + plan.meta_start;
    if !physmap::is_writable(takeover::active_root(), virt, bytes as u64) {
        panic!("frames: allocator metadata not writable in the physical mapping");
    }
    *METADATA.lock() = (plan.meta_start, bytes as u64);
    let ptr = virt as *mut FrameMeta;
    for i in 0..len {
        // SAFETY: `ptr + i` est dans les `bytes` octets à partir de
        // `meta_start`, première trame entière (alignée sur 4 Kio, donc
        // pour `FrameMeta`) d'une région `Usable` dont la suite les contient
        // (`plan_bootstrap`) ; ils sont projetés inscriptibles (vérifié
        // ci-dessus). Mémoire libre que rien n'utilise : une région `Usable`
        // ne chevauche ni le noyau, ni sa pile, ni le `BootInfo`, ni les
        // tables (vérifié par `has_overlapping_usable` avant l'appel), et
        // aucun allocateur n'existe encore (`INITIALISED`, ci-dessus : ce
        // code ne s'exécute qu'une fois). Écriture sans lecture de l'ancien
        // contenu ; elle est nécessaire pour initialiser la mémoire avant
        // d'en faire une tranche, même si `FrameAllocator::new` la remplit
        // de nouveau.
        unsafe { ptr.add(i).write(FrameMeta::RESERVED) };
    }
    // SAFETY: les `len` éléments viennent d'être initialisés (boucle
    // ci-dessus), alignés, `bytes` octets au plus de quelques Mio (bien
    // moins que `isize::MAX`). Ces trames ne sont jamais données à
    // l'allocateur (`handed_over` les retire) ni à quoi que ce soit
    // d'autre, et `init` ne s'exécute qu'une fois (`INITIALISED`) : la
    // tranche est la seule voie d'accès à cette mémoire, pour toute la vie
    // du noyau (`'static`).
    let meta = unsafe { core::slice::from_raw_parts_mut(ptr, len) };
    let mut alloc = FrameAllocator::new(meta)
        .unwrap_or_else(|e| panic!("frames: allocator metadata refused: {e}"));
    for part in usable(regions).flat_map(|r| plan.pieces(r)).flatten() {
        if let Err(e) = alloc.add_region(PhysAddr::new(part.start), part.pages) {
            panic!(
                "frames: region {:#x} ({} pages): {e}",
                part.start, part.pages
            );
        }
    }
    *FRAMES.lock() = Some(alloc);
    if let Some(arena) = plan.arena {
        // SAFETY: l'arène est faite de trames entières d'une part donnée par
        // `handed_over` (région `Usable`, au-dessus de 1 Mio, hors des
        // métadonnées), jamais données à l'allocateur (`pieces` les retire) :
        // rien d'autre n'y accède. Ces trames sont projetées inscriptibles à
        // `PHYS_OFFSET + adresse` (même argument que `alloc_zeroed`).
        unsafe {
            core::ptr::write_bytes(
                (PHYS_OFFSET + arena.start) as *mut u8,
                0,
                DMA_ARENA_BYTES as usize,
            );
        }
        *ARENA.lock() = Some(arena);
    }
    plan.unmanaged
}

/// Taille de l'arène DMA (N2).
pub const DMA_ARENA_BYTES: u64 = 16 << 20;
/// Alignement de l'arène DMA : une page de 2 Mio.
const DMA_ARENA_ALIGN: u64 = 2 << 20;

/// Métadonnées de l'allocateur : adresse physique et taille en octets,
/// posées par `init`.
static METADATA: SpinLock<(u64, u64)> = SpinLock::new((0, 0));

/// Plage physique `[début, fin)` des métadonnées de l'allocateur (vide
/// avant `init`).
pub fn metadata() -> (u64, u64) {
    let (start, bytes) = *METADATA.lock();
    (start, start + bytes)
}

/// L'arène DMA, découpée par `init`.
static ARENA: SpinLock<Option<FrameRange>> = SpinLock::new(None);

/// L'arène DMA ; `None` avant `init` ou sans région assez grande.
pub fn arena() -> Option<FrameRange> {
    *ARENA.lock()
}

/// Alloue un bloc de `2^order` trames et le met à zéro avant de le rendre :
/// une trame qui sort de l'allocateur ne laisse rien fuir de son ancien
/// usage. `None` si l'allocateur n'est pas amorcé, si aucun bloc libre
/// n'est assez grand, ou si l'ordre dépasse `MAX_ORDER`.
pub fn alloc_zeroed(order: usize) -> Option<PhysAddr> {
    let frame = FRAMES.lock().as_mut()?.allocate(order).ok()?;
    let bytes = (PAGE_SIZE as usize) << order;
    // SAFETY: le bloc vient d'être alloué : il est à l'appelant seul, et
    // rien d'autre n'y accède. Il est fait de trames entières données par
    // `init`, toutes dans des régions `Usable` ; `PHYS_OFFSET + frame` est
    // aligné sur 4 Kio. Ces trames sont projetées inscriptibles par
    // construction, et non par un contrôle de démarrage
    // (`check_usable_mapped` ne vérifie que la présence de la première et
    // de la dernière page de chaque région) : le chargeur ne transmet
    // `Usable` qu'une région que sa projection physique couvre entièrement
    // (les autres sont déclassées `Reserved`), et
    // `basalte_paging::physmap_page` y pose toute trame de mémoire vive
    // inscriptible, sauf une trame qui chevauche une plage du noyau en
    // lecture seule — jamais `Usable` (régions `Kernel` du chargeur).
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

/// Nombre de blocs libres de chaque ordre (`FrameAllocator::free_blocks`) ;
/// tout à zéro avant `init`.
#[cfg(feature = "selftest-oom")]
pub fn free_blocks() -> [u64; basalte_frame_alloc::ORDERS] {
    FRAMES.lock().as_ref().map_or(
        [0; basalte_frame_alloc::ORDERS],
        FrameAllocator::free_blocks,
    )
}

/// `(trames libres, trames totales)` ; `(0, 0)` avant `init`.
pub fn counts() -> (u64, u64) {
    FRAMES
        .lock()
        .as_ref()
        .map_or((0, 0), |a| (a.free_frames(), a.total_frames()))
}

/// Trames prises pour des processus : ce que `basalte-cap` prend, et les
/// tables de l'IOMMU débitées à un compte (0.37.0).
static HELD: AtomicU64 = AtomicU64::new(0);

/// `pages` trames passent à un processus.
pub fn hold(pages: u64) {
    HELD.fetch_add(pages, Ordering::Relaxed);
}

/// `pages` trames ne sont plus à un processus. Un noyau de développement
/// s'arrête si le compte passe sous zéro : la part du noyau serait fausse.
pub fn unhold(pages: u64) {
    let before = HELD.fetch_sub(pages, Ordering::Relaxed);
    if cfg!(feature = "debug-syscalls") && before < pages {
        panic!("frames: {pages} frames given back by processes that held {before}");
    }
}

/// Compte de [`hold`].
pub fn held() -> u64 {
    HELD.load(Ordering::Relaxed)
}
