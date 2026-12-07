//! Autotests de la mémoire réservés à des scénarios de test, chacun derrière
//! sa fonctionnalité cargo : ils épuisent volontairement une ressource, ce
//! qu'un démarrage ordinaire ne fait jamais.

#[cfg(any(feature = "selftest-oom", feature = "selftest-heap-guard"))]
use core::alloc::Layout;
// Chaque pointeur rendu par `alloc` passe par `black_box` : sans cela, le
// compilateur peut supprimer une allocation dont le résultat ne sert qu'à
// une comparaison avec nul, et la tenir pour réussie sans appeler le tas.
#[cfg(any(feature = "selftest-oom", feature = "selftest-heap-guard"))]
use core::hint::black_box;

#[cfg(any(feature = "selftest-oom", feature = "selftest-heap-guard"))]
use silex_heap::PAGE;

#[cfg(any(feature = "selftest-oom", feature = "selftest-heap-guard"))]
use crate::frames;
#[cfg(any(feature = "selftest-oom", feature = "selftest-heap-guard"))]
use crate::println;

/// Scénario `oom` : alloue des trames une à une jusqu'au refus de
/// l'allocateur, chacune chaînée à la précédente par un lien écrit dans la
/// trame (rien d'autre n'est alloué) ; vérifie que toutes les trames libres
/// ont été données, que le tas refuse alors proprement un bloc qui demande
/// des pages neuves (pointeur nul, aucune panique), puis rend tout et
/// vérifie que le compte est revenu et que les blocs ont entièrement
/// fusionné : le nombre de blocs libres de chaque ordre est exactement
/// celui d'avant l'épuisement (une fusion manquée, même partielle, laisse
/// des blocs plus petits en trop).
#[cfg(feature = "selftest-oom")]
pub fn oom() {
    use silex_boot_info::PHYS_OFFSET;
    use silex_paging::PhysAddr;

    /// Fin de la chaîne (jamais une adresse de trame alignée).
    const END: u64 = u64::MAX;
    let (free_before, _) = frames::counts();
    let blocks_before = frames::free_blocks();
    let mut head = END;
    let mut count = 0u64;
    while let Some(frame) = frames::alloc_zeroed(0) {
        // SAFETY: `frame` vient d'être allouée à ce test seul ; c'est une
        // trame entière d'une région `Usable`, projetée inscriptible à
        // `PHYS_OFFSET + frame` par construction de la projection physique
        // (voir `frames::alloc_zeroed`), alignée sur 4 Kio.
        unsafe { ((PHYS_OFFSET + frame.as_u64()) as *mut u64).write(head) };
        head = frame.as_u64();
        count += 1;
    }
    if count != free_before || frames::counts().0 != 0 {
        panic!("oom: {count} frames allocated, {free_before} were free");
    }
    let layout =
        Layout::from_size_align(2 * PAGE, PAGE).unwrap_or_else(|_| panic!("oom: bad layout"));
    // SAFETY: `layout` a une taille non nulle.
    let block = black_box(unsafe { alloc::alloc::alloc(layout) });
    if !block.is_null() {
        panic!("oom: heap block allocated with no frame left");
    }
    println!("oom: {count} frames allocated, then refused");
    while head != END {
        // SAFETY: `head` est une trame de la chaîne, encore allouée à ce
        // test ; son premier mot a été écrit ci-dessus.
        let next = unsafe { ((PHYS_OFFSET + head) as *const u64).read() };
        frames::free(PhysAddr::new(head), 0);
        head = next;
    }
    if frames::counts().0 != free_before {
        panic!(
            "oom: {} frames free after return, {free_before} before",
            frames::counts().0
        );
    }
    let blocks_after = frames::free_blocks();
    if blocks_after != blocks_before {
        panic!(
            "oom: freed frames did not merge back: free blocks per order {blocks_after:?}, {blocks_before:?} before"
        );
    }
    println!("oom: all frames returned");
}

/// Scénario `heap-guard` : alloue des blocs de 1 Mio jusqu'au refus du tas,
/// et vérifie que ce refus vient de la borne `KERNEL_HEAP_MAX` — il reste
/// des trames libres, rien n'est projeté juste après la région — et qu'un
/// bloc plus grand que toute la région est refusé ; puis rend tout et
/// vérifie que pages et trames sont revenues.
#[cfg(feature = "selftest-heap-guard")]
pub fn heap_guard() {
    use crate::heap;
    use crate::layout::{KERNEL_HEAP_BASE, KERNEL_HEAP_MAX};
    use crate::physmap;
    use crate::takeover;

    const BLOCK: usize = 1024 * 1024;
    const SLOTS: usize = KERNEL_HEAP_MAX as usize / BLOCK + 1;
    let layout =
        Layout::from_size_align(BLOCK, PAGE).unwrap_or_else(|_| panic!("heap-guard: bad layout"));
    let mapped_before = heap::mapped_pages();
    let (free_before, _) = frames::counts();
    let mut blocks = [core::ptr::null_mut::<u8>(); SLOTS];
    let mut count = 0;
    while count < SLOTS {
        // SAFETY: `layout` a une taille non nulle.
        let p = black_box(unsafe { alloc::alloc::alloc(layout) });
        if p.is_null() {
            break;
        }
        blocks[count] = p;
        count += 1;
    }
    if count == SLOTS {
        panic!("heap-guard: more than KERNEL_HEAP_MAX allocated");
    }
    let (free_now, _) = frames::counts();
    if free_now < (BLOCK / PAGE) as u64 {
        panic!("heap-guard: refusal caused by missing frames ({free_now} free)");
    }
    if physmap::is_mapped(
        takeover::active_root(),
        KERNEL_HEAP_BASE + KERNEL_HEAP_MAX,
        1,
    ) {
        panic!("heap-guard: page mapped past the end of the heap");
    }
    let whole = Layout::from_size_align(KERNEL_HEAP_MAX as usize + PAGE, PAGE)
        .unwrap_or_else(|_| panic!("heap-guard: bad layout"));
    // SAFETY: `whole` a une taille non nulle.
    if !black_box(unsafe { alloc::alloc::alloc(whole) }).is_null() {
        panic!("heap-guard: block larger than the heap allocated");
    }
    println!("heap-guard: refused after {count} MiB, {free_now} frames still free");
    for p in &blocks[..count] {
        // SAFETY: chaque bloc a été rendu par `alloc` avec `layout`, et
        // n'est rendu qu'une fois.
        unsafe { alloc::alloc::dealloc(*p, layout) };
    }
    if heap::mapped_pages() != mapped_before || frames::counts().0 != free_before {
        panic!("heap-guard: pages or frames not returned");
    }
    println!("heap-guard: all pages returned");
}
