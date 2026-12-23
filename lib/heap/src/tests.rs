use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use crate::{
    CLASSES, Cache, ChunkMemory, Chunked, Heap, HeapMemory, Links, MAX_PAGES, PAGE, Size,
    SizedHeap, cache_limit, size_class,
};

const BASE: u64 = 0xFFFF_FFFF_D000_0000;

/// Double de test : pages projetées, liens écrits, budget de trames. Toute
/// lecture ou écriture d'un lien doit tomber dans une page projetée.
pub(crate) struct FakeMemory {
    mapped: BTreeSet<u64>,
    links: BTreeMap<u64, u64>,
    pub(crate) frames: usize,
    /// Pages demandées jusqu'ici, accordées ou non.
    pub(crate) asked: usize,
}

impl FakeMemory {
    pub(crate) fn new(frames: usize) -> Self {
        Self {
            mapped: BTreeSet::new(),
            links: BTreeMap::new(),
            frames,
            asked: 0,
        }
    }

    fn page_of(addr: u64) -> u64 {
        addr & !(PAGE as u64 - 1)
    }
}

impl HeapMemory for FakeMemory {
    fn map_page(&mut self, addr: u64) -> bool {
        assert_eq!(addr % PAGE as u64, 0, "page non alignée");
        self.asked += 1;
        assert!(
            self.mapped.insert(addr),
            "page {addr:#x} projetée deux fois"
        );
        if self.frames == 0 {
            self.mapped.remove(&addr);
            return false;
        }
        self.frames -= 1;
        true
    }

    fn unmap_page(&mut self, addr: u64) {
        assert!(self.mapped.remove(&addr), "page {addr:#x} jamais projetée");
        // Les liens de la page disparaissent avec elle.
        self.links.retain(|a, _| Self::page_of(*a) != addr);
        self.frames += 1;
    }
}

impl Links for FakeMemory {
    fn read_link(&mut self, addr: u64) -> u64 {
        assert!(
            self.mapped.contains(&Self::page_of(addr)),
            "lecture hors page"
        );
        *self.links.get(&addr).expect("lien jamais écrit")
    }

    fn write_link(&mut self, addr: u64, value: u64) {
        assert!(
            self.mapped.contains(&Self::page_of(addr)),
            "écriture hors page"
        );
        assert_eq!(addr % 8, 0, "lien non aligné");
        self.links.insert(addr, value);
    }
}

#[test]
fn sizes_go_to_power_of_two_classes_from_16_bytes_to_2_kib() {
    assert_eq!(CLASSES, 8);
    assert_eq!(size_class(0, 1), Some(Size::Class(0)));
    assert_eq!(size_class(1, 1), Some(Size::Class(0)));
    assert_eq!(size_class(16, 8), Some(Size::Class(0)));
    assert_eq!(size_class(17, 1), Some(Size::Class(1)));
    assert_eq!(size_class(1024, 1), Some(Size::Class(6)));
    assert_eq!(size_class(2048, 1), Some(Size::Class(7)));
    // L'alignement compte comme une taille minimale.
    assert_eq!(size_class(8, 64), Some(Size::Class(2)));
    assert_eq!(size_class(8, 2048), Some(Size::Class(7)));
}

#[test]
fn larger_sizes_and_alignments_take_whole_pages() {
    assert_eq!(size_class(2049, 1), Some(Size::Pages(1)));
    assert_eq!(size_class(4096, 4096), Some(Size::Pages(1)));
    assert_eq!(size_class(1, 4096), Some(Size::Pages(1)));
    assert_eq!(size_class(8193, 8), Some(Size::Pages(3)));
}

#[test]
fn impossible_requests_have_no_class() {
    // Alignement au-delà d'une page, ou qui n'est pas une puissance de deux.
    assert_eq!(size_class(1, 8192), None);
    assert_eq!(size_class(1, 3), None);
    assert_eq!(size_class(1, 0), None);
    assert_eq!(size_class(usize::MAX, 1), None);
}

#[test]
fn small_blocks_are_aligned_distinct_and_share_a_page() {
    let mut mem = FakeMemory::new(16);
    let mut heap = Heap::new(BASE, 16);
    let blocks: Vec<u64> = (0..PAGE / 16)
        .map(|_| heap.allocate(&mut mem, 16, 8).unwrap())
        .collect();
    assert_eq!(heap.mapped_pages(), 1);
    let distinct: BTreeSet<u64> = blocks.iter().copied().collect();
    assert_eq!(distinct.len(), blocks.len());
    for b in &blocks {
        assert_eq!(b % 16, 0);
        assert!((BASE..BASE + PAGE as u64).contains(b));
    }
    // La page est pleine : le bloc suivant en prend une autre.
    let next = heap.allocate(&mut mem, 16, 8).unwrap();
    assert_eq!(heap.mapped_pages(), 2);
    assert!(next >= BASE + PAGE as u64);
}

#[test]
fn a_freed_block_is_reused_first() {
    let mut mem = FakeMemory::new(16);
    let mut heap = Heap::new(BASE, 16);
    let a = heap.allocate(&mut mem, 100, 8).unwrap();
    let b = heap.allocate(&mut mem, 100, 8).unwrap();
    heap.deallocate(&mut mem, a, 100, 8);
    assert_eq!(heap.allocate(&mut mem, 128, 1), Some(a));
    assert_ne!(a, b);
    // Une autre classe ne le reprend pas.
    heap.deallocate(&mut mem, a, 100, 8);
    let c = heap.allocate(&mut mem, 64, 8).unwrap();
    assert_ne!(c, a);
}

#[test]
fn every_alignment_up_to_a_page_is_honoured() {
    let mut mem = FakeMemory::new(64);
    let mut heap = Heap::new(BASE, 64);
    let mut align = 1;
    while align <= PAGE {
        for size in [1, align, 3 * align / 2 + 1] {
            let a = heap.allocate(&mut mem, size, align).unwrap();
            assert_eq!(a % align as u64, 0, "taille {size}, alignement {align}");
        }
        align *= 2;
    }
}

#[test]
fn a_multi_page_block_is_contiguous_and_given_back_on_free() {
    let mut mem = FakeMemory::new(16);
    let mut heap = Heap::new(BASE, 16);
    let a = heap.allocate(&mut mem, 3 * PAGE - 5, 8).unwrap();
    assert_eq!(a % PAGE as u64, 0);
    assert_eq!(heap.mapped_pages(), 3);
    for i in 0..3 {
        assert!(mem.mapped.contains(&(a + (i * PAGE) as u64)));
    }
    heap.deallocate(&mut mem, a, 3 * PAGE - 5, 8);
    assert_eq!(heap.mapped_pages(), 0);
    assert!(mem.mapped.is_empty());
    assert_eq!(mem.frames, 16);
}

#[test]
fn a_freed_run_of_pages_is_found_again() {
    let mut mem = FakeMemory::new(16);
    let mut heap = Heap::new(BASE, 16);
    let a = heap.allocate(&mut mem, 2 * PAGE, PAGE).unwrap();
    let b = heap.allocate(&mut mem, PAGE, PAGE).unwrap();
    assert_eq!(b, a + 2 * PAGE as u64);
    heap.deallocate(&mut mem, a, 2 * PAGE, PAGE);
    assert_eq!(heap.allocate(&mut mem, 2 * PAGE, PAGE), Some(a));
    // Trois pages ne tiennent pas dans le trou de deux : après `b`.
    heap.deallocate(&mut mem, a, 2 * PAGE, PAGE);
    assert_eq!(
        heap.allocate(&mut mem, 3 * PAGE, PAGE),
        Some(b + PAGE as u64)
    );
}

#[test]
fn the_virtual_range_bounds_the_heap_even_with_frames_left() {
    let mut mem = FakeMemory::new(100);
    let mut heap = Heap::new(BASE, 4);
    let a = heap.allocate(&mut mem, 4 * PAGE, PAGE).unwrap();
    assert_eq!(heap.allocate(&mut mem, PAGE, PAGE), None);
    assert_eq!(heap.allocate(&mut mem, 16, 8), None);
    // Plus grand que toute la région : refusé d'emblée.
    assert_eq!(heap.allocate(&mut mem, 5 * PAGE, 8), None);
    assert!(mem.mapped.iter().all(|p| *p < BASE + 4 * PAGE as u64));
    heap.deallocate(&mut mem, a, 4 * PAGE, PAGE);
    assert!(heap.allocate(&mut mem, 16, 8).is_some());
}

#[test]
fn running_out_of_frames_is_a_clean_refusal() {
    let mut mem = FakeMemory::new(2);
    let mut heap = Heap::new(BASE, 16);
    // Trois pages, deux trames : refus, et les deux projetées sont rendues.
    assert_eq!(heap.allocate(&mut mem, 3 * PAGE, 8), None);
    assert_eq!(heap.mapped_pages(), 0);
    assert!(mem.mapped.is_empty());
    assert_eq!(mem.frames, 2);
    // Les pages de la tentative ne sont pas restées réservées.
    let a = heap.allocate(&mut mem, 2 * PAGE, 8).unwrap();
    assert_eq!(a, BASE);
    assert_eq!(heap.allocate(&mut mem, 16, 8), None);
}

#[test]
fn an_impossible_request_is_refused_without_side_effect() {
    let mut mem = FakeMemory::new(4);
    let mut heap = Heap::new(BASE, 4);
    assert_eq!(heap.allocate(&mut mem, 8, 8192), None);
    assert_eq!(heap.allocate(&mut mem, usize::MAX, 8), None);
    assert_eq!(heap.mapped_pages(), 0);
}

#[test]
#[should_panic]
fn a_heap_larger_than_the_page_map_is_refused() {
    let _ = Heap::new(BASE, MAX_PAGES + 1);
}

/// Un tas dimensionné par sa table va au-delà des 16 Mio de [`Heap`] : un
/// bloc de 20 Mio d'un seul tenant dans une région de 32 Mio.
#[test]
fn a_sized_heap_holds_a_block_larger_than_sixteen_mebibytes() {
    let pages = 2 * MAX_PAGES;
    let mut mem = FakeMemory::new(pages);
    let mut heap = SizedHeap::<128>::new(BASE, pages);
    let size = 20 << 20;
    let block = heap.allocate(&mut mem, size, PAGE).unwrap();
    assert_eq!(block, BASE);
    assert_eq!(heap.mapped_pages(), size / PAGE);
    // La région borne toujours : 20 Mio de plus n'y tiennent pas.
    assert_eq!(heap.allocate(&mut mem, size, PAGE), None);
    heap.deallocate(&mut mem, block, size, PAGE);
    assert_eq!(heap.mapped_pages(), 0);
}

#[test]
#[should_panic]
fn a_sized_heap_larger_than_its_page_map_is_refused() {
    let _ = SizedHeap::<128>::new(BASE, 128 * 64 + 1);
}

/// Double de test d'une mémoire par tranches : tranches accordées dans
/// l'ordre des demandes, budget de tranches, liens écrits.
struct FakeChunks {
    granted: Vec<(u64, usize)>,
    budget: usize,
    links: BTreeMap<u64, u64>,
}

impl FakeChunks {
    fn new(budget: usize) -> Self {
        Self {
            granted: Vec::new(),
            budget,
            links: BTreeMap::new(),
        }
    }

    fn covers(&self, addr: u64) -> bool {
        self.granted
            .iter()
            .any(|&(at, pages)| addr >= at && addr < at + (pages * PAGE) as u64)
    }
}

impl ChunkMemory for FakeChunks {
    fn map_chunk(&mut self, addr: u64, pages: usize) -> bool {
        assert!(!self.covers(addr), "tranche {addr:#x} projetée deux fois");
        if self.budget == 0 {
            return false;
        }
        self.budget -= 1;
        self.granted.push((addr, pages));
        true
    }
}

impl Links for FakeChunks {
    fn read_link(&mut self, addr: u64) -> u64 {
        assert!(self.covers(addr), "lecture hors tranche");
        *self.links.get(&addr).expect("lien jamais écrit")
    }

    fn write_link(&mut self, addr: u64, value: u64) {
        assert!(self.covers(addr), "écriture hors tranche");
        self.links.insert(addr, value);
    }
}

/// Tranche des essais : 16 pages.
const CHUNK: usize = 16;
const CHUNK_BYTES: u64 = (CHUNK * PAGE) as u64;

#[test]
fn chunks_are_mapped_once_and_in_order_as_the_heap_grows() {
    let mut mem = Chunked::new(BASE, CHUNK, FakeChunks::new(8));
    let mut heap = Heap::new(BASE, 8 * CHUNK);
    assert_eq!(mem.chunks(), 0);
    // Premier petit bloc : une tranche, pas une page.
    heap.allocate(&mut mem, 64, 8).unwrap();
    assert_eq!(mem.memory().granted, [(BASE, CHUNK)]);
    // Les quinze pages suivantes sont déjà là.
    let block = heap.allocate(&mut mem, 15 * PAGE, PAGE).unwrap();
    assert_eq!(mem.chunks(), 1);
    // Un bloc à cheval sur trois tranches les obtient dans l'ordre.
    let wide = heap.allocate(&mut mem, 40 * PAGE, PAGE).unwrap();
    assert_eq!(wide, BASE + CHUNK_BYTES);
    assert_eq!(
        mem.memory().granted,
        [
            (BASE, CHUNK),
            (BASE + CHUNK_BYTES, CHUNK),
            (BASE + 2 * CHUNK_BYTES, CHUNK),
            (BASE + 3 * CHUNK_BYTES, CHUNK),
        ]
    );
    // Rendues, les pages restent projetées et resservent sans tranche de plus.
    heap.deallocate(&mut mem, wide, 40 * PAGE, PAGE);
    heap.deallocate(&mut mem, block, 15 * PAGE, PAGE);
    assert_eq!(
        heap.allocate(&mut mem, 40 * PAGE, PAGE),
        Some(BASE + PAGE as u64)
    );
    assert_eq!(mem.chunks(), 4);
}

#[test]
fn a_refused_chunk_refuses_the_allocation_and_keeps_the_heap_usable() {
    // Deux tranches accordées, pas une de plus (le compte du processus).
    let mut mem = Chunked::new(BASE, CHUNK, FakeChunks::new(2));
    let mut heap = Heap::new(BASE, 8 * CHUNK);
    assert_eq!(heap.allocate(&mut mem, 40 * PAGE, PAGE), None);
    // Rien n'est réservé par la tentative ; les tranches obtenues restent.
    assert_eq!(heap.mapped_pages(), 0);
    assert_eq!(mem.chunks(), 2);
    // Ce qui tient dans les tranches obtenues est servi.
    assert_eq!(heap.allocate(&mut mem, 32 * PAGE, PAGE), Some(BASE));
    assert_eq!(heap.allocate(&mut mem, 16, 8), None);
    assert_eq!(mem.chunks(), 2);
}

#[test]
fn an_address_below_the_region_is_never_mapped() {
    let mut mem = Chunked::new(BASE, CHUNK, FakeChunks::new(1));
    assert!(!mem.map_page(BASE - PAGE as u64));
    assert_eq!(mem.chunks(), 0);
}

/// Générateur pseudo-aléatoire déterministe (xorshift64).
struct XorShift(u64);

impl XorShift {
    fn below(&mut self, n: u64) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x % n
    }
}

/// Suites aléatoires d'allocations de toutes tailles : blocs alignés, dans
/// la région, sans chevauchement ; tout rendu, seules les pages des classes
/// restent projetées.
#[test]
fn random_sequences_never_overlap() {
    let steps = if cfg!(miri) { 100 } else { 3000 };
    let mut rng = XorShift(0x2545_F491_4F6C_DD1D);
    let mut mem = FakeMemory::new(256);
    let mut heap = Heap::new(BASE, 256);
    let mut live: Vec<(u64, usize, usize)> = Vec::new();
    for _ in 0..steps {
        if live.is_empty() || rng.below(5) < 3 {
            let size = match rng.below(4) {
                0 => 1 + rng.below(64) as usize,
                1 => 1 + rng.below(2048) as usize,
                _ => 1 + rng.below(3 * PAGE as u64) as usize,
            };
            let align = 1 << rng.below(13);
            let Some(a) = heap.allocate(&mut mem, size, align) else {
                continue;
            };
            assert_eq!(a % align as u64, 0);
            assert!(a >= BASE && a + size as u64 <= BASE + 256 * PAGE as u64);
            for (b, len, _) in &live {
                let disjoint = a + size as u64 <= *b || *b + *len as u64 <= a;
                assert!(disjoint, "{a:#x}+{size} chevauche {b:#x}+{len}");
            }
            live.push((a, size, align));
        } else {
            let (a, size, align) = live.swap_remove(rng.below(live.len() as u64) as usize);
            heap.deallocate(&mut mem, a, size, align);
        }
        assert_eq!(heap.mapped_pages(), mem.mapped.len());
    }
    for (a, size, align) in live.drain(..) {
        heap.deallocate(&mut mem, a, size, align);
    }
    // Il ne reste que des pages découpées en blocs de classe.
    assert!(heap.mapped_pages() <= 256);
    assert_eq!(heap.mapped_pages() + mem.frames, 256);
}

// ---- Caches devant le tas central (0.34.0) ----

/// Relecture de 0.34.0, M2 : vider les caches avant une grosse allocation
/// ne servirait à rien. Une page découpée en petits blocs, même tous
/// rendus, n'est pas rendue au stock de pages : la demande d'une page
/// échoue toujours. D'où la borne tenue par la taille des caches.
#[test]
fn small_blocks_given_back_never_make_a_page_again() {
    let mut mem = FakeMemory::new(4);
    let mut heap = Heap::new(BASE, 4);
    let mut blocks = Vec::new();
    while let Some(b) = heap.allocate(&mut mem, 16, 16) {
        blocks.push(b);
    }
    assert_eq!(blocks.len(), 4 * PAGE / 16);
    for b in blocks {
        heap.deallocate(&mut mem, b, 16, 16);
    }
    assert_eq!(heap.allocate(&mut mem, PAGE, PAGE), None);
    assert_eq!(heap.mapped_pages(), 4);
}

/// La borne d'un cache : 16 Kio par classe, au moins 32 blocs ; 192 Kio en
/// tout, découpés pour de bon (limite de 0.34.0, relecture M2 : des
/// caches plus petits ou ouverts à la demande coûtaient du temps, mesuré).
#[test]
fn a_cache_keeps_sixteen_kib_or_thirty_two_blocks_per_class() {
    let limits: Vec<u32> = (0..CLASSES).map(cache_limit).collect();
    assert_eq!(limits, [1024, 512, 256, 128, 64, 32, 32, 32]);
    assert_eq!(crate::CACHE_HELD_BYTES, 192 * 1024);
}

/// Cache vide : un lot (la moitié de la borne) est pris au central, un
/// bloc en sort ; les blocs sont ceux du central, distincts.
#[test]
fn an_empty_cache_takes_half_its_bound_from_the_central_heap() {
    let mut mem = FakeMemory::new(64);
    let mut central = Heap::new(BASE, 64);
    let mut cache = Cache::new();
    assert_eq!(cache.pop(&mut mem, 0), None);
    assert!(cache.refill(&mut mem, &mut central, 0));
    assert_eq!(cache.blocks(), cache_limit(0) / 2);
    let mut seen = BTreeSet::new();
    while let Some(b) = cache.pop(&mut mem, 0) {
        assert_eq!(b % 16, 0);
        assert!(seen.insert(b), "bloc {b:#x} donné deux fois");
    }
    assert_eq!(seen.len() as u32, cache_limit(0) / 2);
    // Le central ne les redonne pas.
    let next = central.allocate(&mut mem, 16, 16).unwrap();
    assert!(!seen.contains(&next));
}

/// Au-delà de la borne, `push` le dit, et `spill` rend au central de quoi
/// revenir à la moitié.
#[test]
fn a_full_cache_spills_down_to_half_its_bound() {
    let class = 7;
    let mut mem = FakeMemory::new(64);
    let mut central = Heap::new(BASE, 64);
    let mut cache = Cache::new();
    let blocks: Vec<u64> = (0..=cache_limit(class))
        .map(|_| central.allocate(&mut mem, 2048, 1).unwrap())
        .collect();
    let mut over = Vec::new();
    for b in &blocks {
        over.push(cache.push(&mut mem, class, *b));
    }
    assert!(over[..over.len() - 1].iter().all(|o| !o));
    assert!(over[over.len() - 1]);
    cache.spill(&mut mem, &mut central, class);
    assert_eq!(cache.blocks(), cache_limit(class) / 2);
    // Ce qui a été rendu ressert au central.
    let again = central.allocate(&mut mem, 2048, 1).unwrap();
    assert!(blocks.contains(&again));
}

/// `drain` rend tout ; le central ressert chaque bloc une fois.
#[test]
fn a_drained_cache_gives_every_block_back() {
    let mut mem = FakeMemory::new(64);
    let mut central = Heap::new(BASE, 64);
    let mut cache = Cache::new();
    for class in 0..CLASSES {
        assert!(cache.refill(&mut mem, &mut central, class));
    }
    let kept = cache.blocks();
    assert!(kept > 0);
    let pages = central.mapped_pages();
    cache.drain(&mut mem, &mut central);
    assert_eq!(cache.blocks(), 0);
    // Aucune page de plus pour resservir ce qui était gardé.
    let mut seen = BTreeSet::new();
    for class in 0..CLASSES {
        for _ in 0..cache_limit(class) / 2 {
            let b = central.allocate(&mut mem, 16 << class, 1).unwrap();
            assert!(seen.insert(b));
        }
    }
    assert_eq!(central.mapped_pages(), pages);
}

/// Central à court : un cache ne prend que ce qui reste, et dit faux s'il
/// n'a rien eu.
#[test]
fn a_refill_from_an_exhausted_central_heap_takes_what_is_left() {
    let mut mem = FakeMemory::new(1);
    let mut central = Heap::new(BASE, 1);
    let mut cache = Cache::new();
    // Une page de blocs de 2 Kio : deux blocs, moins que le lot (16).
    assert!(cache.refill(&mut mem, &mut central, 7));
    assert_eq!(cache.blocks(), 2);
    assert!(!cache.refill(&mut mem, &mut central, 7));
    assert!(!cache.refill(&mut mem, &mut central, 0));
    assert_eq!(cache.blocks(), 2);
}

/// Quatre fils, huit caches et un central, chacun sous un verrou de la std
/// (l'ordre du tas de processus : un cache, puis le central) : aucun bloc
/// donné deux fois à des vivants, et tout revient au central à la fin.
/// Doubles de `shards` pour plusieurs fils : caches et tas central sous
/// des verrous de la std, pris sans attendre pour les caches
/// (`try_lock`), comme les drapeaux de `ProcessHeap`.
mod threads {
    use std::sync::Mutex;
    use std::vec::Vec;

    use super::FakeMemory;
    use crate::shards::{Central, Shards};
    use crate::{Cache, Heap, Links, MAX_PAGES};

    pub(crate) struct Caches(pub(crate) Vec<Mutex<Cache>>);

    impl Shards for Caches {
        fn count(&self) -> usize {
            self.0.len()
        }
        fn try_with<R>(&self, index: usize, f: impl FnOnce(&mut Cache) -> R) -> Option<R> {
            let mut cache = self.0[index].try_lock().ok()?;
            Some(f(&mut cache))
        }
        fn wait(&self, _round: u32) {
            std::thread::yield_now();
        }
    }

    pub(crate) struct Pool {
        pub(crate) heap: Mutex<Heap>,
        pub(crate) mem: Mutex<FakeMemory>,
    }

    impl Central<{ MAX_PAGES / 64 }> for Pool {
        type Memory = FakeMemory;
        fn with<R>(&self, f: impl FnOnce(&mut Heap, &mut FakeMemory) -> R) -> R {
            let mut heap = self.heap.lock().unwrap();
            let mut mem = self.mem.lock().unwrap();
            f(&mut heap, &mut mem)
        }
    }

    pub(crate) struct Through<'a>(pub(crate) &'a Pool);

    impl Links for Through<'_> {
        fn read_link(&mut self, addr: u64) -> u64 {
            self.0.mem.lock().unwrap().read_link(addr)
        }
        fn write_link(&mut self, addr: u64, value: u64) {
            self.0.mem.lock().unwrap().write_link(addr, value);
        }
    }
}

/// Blocs que le tas central peut encore donner, par classe, sans page
/// neuve (la mémoire est mise à court d'abord) ; ils sont repris.
fn free_bytes_without_new_pages(pool: &threads::Pool) -> usize {
    let mut heap = pool.heap.lock().unwrap();
    let mut mem = pool.mem.lock().unwrap();
    mem.frames = 0;
    let mut bytes = 0;
    for class in 0..CLASSES {
        while heap.allocate_class(&mut *mem, class).is_some() {
            bytes += 16 << class;
        }
    }
    bytes
}

/// Quatre fils, huit caches et un tas central, par `basalte_heap::shards`
/// (l'algorithme de `ProcessHeap`) : aucun bloc donné deux fois, et, tout
/// rendu puis les caches vidés, chaque octet des pages découpées revient
/// au tas central (relecture de 0.34.0, m5 : l'essai d'avant acceptait un
/// bloc perdu).
#[test]
fn caches_shared_by_threads_never_give_a_block_twice_and_lose_none() {
    use std::sync::{Arc, Mutex};
    use threads::{Caches, Pool, Through};
    const THREADS: u64 = 4;
    const SHARDS: usize = 8;
    let steps = if cfg!(miri) { 60 } else { 20_000 };
    let pool = Arc::new(Pool {
        heap: Mutex::new(Heap::new(BASE, 512)),
        mem: Mutex::new(FakeMemory::new(512)),
    });
    let caches = Arc::new(Caches(
        (0..SHARDS).map(|_| Mutex::new(Cache::new())).collect(),
    ));
    let live = Arc::new(Mutex::new(BTreeSet::new()));
    let workers: Vec<_> = (0..THREADS)
        .map(|t| {
            let (pool, caches, live) = (Arc::clone(&pool), Arc::clone(&caches), Arc::clone(&live));
            std::thread::spawn(move || {
                let mut rng = XorShift(0x9E37_79B9_7F4A_7C15 ^ (t + 1));
                let mut mine: Vec<(u64, usize)> = Vec::new();
                for _ in 0..steps {
                    let home = rng.below(SHARDS as u64) as usize;
                    let mut links = Through(&pool);
                    if mine.len() < 8 || rng.below(2) == 0 {
                        let class = rng.below(CLASSES as u64) as usize;
                        let block = crate::shards::alloc(&*caches, &*pool, &mut links, home, class)
                            .unwrap();
                        assert!(live.lock().unwrap().insert(block), "{block:#x} deux fois");
                        mine.push((block, class));
                    } else {
                        let at = rng.below(mine.len() as u64) as usize;
                        let (block, class) = mine.swap_remove(at);
                        assert!(live.lock().unwrap().remove(&block));
                        crate::shards::dealloc(&*caches, &*pool, &mut links, home, class, block);
                    }
                }
                for (block, class) in mine {
                    assert!(live.lock().unwrap().remove(&block));
                    crate::shards::dealloc(&*caches, &*pool, &mut Through(&pool), 0, class, block);
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    for cache in &caches.0 {
        assert!(cache.lock().unwrap().blocks() <= (0..CLASSES).map(cache_limit).sum::<u32>());
    }
    crate::shards::drain_all(&*caches, &*pool);
    assert!(caches.0.iter().all(|c| c.lock().unwrap().blocks() == 0));
    let pages = pool.heap.lock().unwrap().mapped_pages();
    assert!(pages > 0);
    assert_eq!(
        free_bytes_without_new_pages(&pool),
        pages * PAGE,
        "un bloc perdu"
    );
}

/// Relecture de 0.34.0 (m5) : le tas à court. Quatre fils allouent des
/// blocs de 2 Kio sur huit trames jusqu'à l'échec, puis rendent tout, dix
/// fois. Chaque échec arrive avec toute la mémoire en service ou en
/// passe de l'être (jamais avec des blocs oubliés dans un cache : sur un
/// seul fil, le compte est exact, voir l'essai suivant), aucun bloc n'est
/// donné deux fois, et tout revient à la fin.
#[test]
fn caches_at_the_heap_limit_lose_nothing_across_threads() {
    use std::sync::{Arc, Mutex};
    use threads::{Caches, Pool, Through};
    const THREADS: usize = 4;
    const FRAMES: usize = 8;
    const CLASS: usize = 7;
    let rounds = if cfg!(miri) { 2 } else { 10 };
    let pool = Arc::new(Pool {
        heap: Mutex::new(Heap::new(BASE, 512)),
        mem: Mutex::new(FakeMemory::new(FRAMES)),
    });
    let caches = Arc::new(Caches(
        (0..THREADS).map(|_| Mutex::new(Cache::new())).collect(),
    ));
    let live = Arc::new(Mutex::new(BTreeSet::new()));
    let workers: Vec<_> = (0..THREADS)
        .map(|t| {
            let (pool, caches, live) = (Arc::clone(&pool), Arc::clone(&caches), Arc::clone(&live));
            std::thread::spawn(move || {
                for _ in 0..rounds {
                    let mut mine = Vec::new();
                    while let Some(block) =
                        crate::shards::alloc(&*caches, &*pool, &mut Through(&pool), t, CLASS)
                    {
                        assert!(live.lock().unwrap().insert(block), "{block:#x} deux fois");
                        mine.push(block);
                    }
                    for block in mine {
                        assert!(live.lock().unwrap().remove(&block));
                        crate::shards::dealloc(
                            &*caches,
                            &*pool,
                            &mut Through(&pool),
                            t,
                            CLASS,
                            block,
                        );
                    }
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    crate::shards::drain_all(&*caches, &*pool);
    assert_eq!(pool.heap.lock().unwrap().mapped_pages(), FRAMES);
    assert_eq!(free_bytes_without_new_pages(&pool), FRAMES * PAGE);
}

/// Sur un seul fil, à court : toute la mémoire est donnée, même quand des
/// blocs libres dorment dans d'autres caches que celui du fil.
#[test]
fn every_block_is_given_at_the_limit_even_from_other_caches() {
    use one_thread::{Caches, Pool, Through};
    use std::cell::RefCell;
    const CLASS: usize = 7;
    const FRAMES: usize = 8;
    let pool = Pool::new(BASE, FRAMES);
    let caches = Caches((0..4).map(|_| RefCell::new(Cache::new())).collect());
    let mut links = Through(&pool);
    let mut live = BTreeSet::new();
    // Des blocs pris et rendus dans chacun des quatre caches.
    for home in 0..4 {
        let a = crate::shards::alloc(&caches, &pool, &mut links, home, CLASS).unwrap();
        crate::shards::dealloc(&caches, &pool, &mut links, home, CLASS, a);
    }
    while let Some(block) = crate::shards::alloc(&caches, &pool, &mut links, 0, CLASS) {
        assert!(live.insert(block));
    }
    assert_eq!(live.len(), FRAMES * PAGE / 2048, "toute la mémoire donnée");
}

/// `Links` suffit au chemin rapide d'un cache.
#[test]
fn a_cache_needs_only_links_to_pop_and_push() {
    struct Plain(BTreeMap<u64, u64>);
    impl Links for Plain {
        fn read_link(&mut self, addr: u64) -> u64 {
            self.0[&addr]
        }
        fn write_link(&mut self, addr: u64, value: u64) {
            self.0.insert(addr, value);
        }
    }
    let mut links = Plain(BTreeMap::new());
    let mut cache = Cache::new();
    assert!(!cache.push(&mut links, 3, 0x1000));
    assert!(!cache.push(&mut links, 3, 0x2000));
    assert_eq!(cache.pop(&mut links, 3), Some(0x2000));
    assert_eq!(cache.pop(&mut links, 3), Some(0x1000));
    assert_eq!(cache.pop(&mut links, 3), None);
}

/// Doubles de `shards` pour un seul fil : caches en `RefCell` (pris =
/// déjà emprunté), tas central et sa mémoire en `RefCell`, et un voleur
/// appelé après chaque passage au tas central, qui y prend les blocs de
/// sa classe (un autre fil qui remplirait son cache entre deux passages).
mod one_thread {
    use std::cell::RefCell;
    use std::vec::Vec;

    use super::FakeMemory;
    use crate::shards::{Central, Shards};
    use crate::{Cache, Heap, Links, MAX_PAGES};

    pub(crate) struct Caches(pub(crate) Vec<RefCell<Cache>>);

    impl Shards for Caches {
        fn count(&self) -> usize {
            self.0.len()
        }
        fn try_with<R>(&self, index: usize, f: impl FnOnce(&mut Cache) -> R) -> Option<R> {
            let mut cache = self.0[index].try_borrow_mut().ok()?;
            Some(f(&mut cache))
        }
    }

    pub(crate) struct Pool {
        pub(crate) heap: RefCell<Heap>,
        pub(crate) mem: RefCell<FakeMemory>,
        /// Classe que vole le voleur, s'il y en a un.
        pub(crate) thief: Option<usize>,
        pub(crate) stolen: RefCell<Vec<u64>>,
    }

    impl Pool {
        pub(crate) fn new(base: u64, frames: usize) -> Self {
            Self {
                heap: RefCell::new(Heap::new(base, MAX_PAGES)),
                mem: RefCell::new(FakeMemory::new(frames)),
                thief: None,
                stolen: RefCell::new(Vec::new()),
            }
        }
    }

    impl Central<{ MAX_PAGES / 64 }> for Pool {
        type Memory = FakeMemory;
        fn with<R>(&self, f: impl FnOnce(&mut Heap, &mut FakeMemory) -> R) -> R {
            let result = f(&mut self.heap.borrow_mut(), &mut self.mem.borrow_mut());
            if let Some(class) = self.thief {
                let (mut heap, mut mem) = (self.heap.borrow_mut(), self.mem.borrow_mut());
                // Tout ce qu'il peut prendre : les essais n'ont plus de
                // trame, il ne prend donc que des blocs déjà libres.
                while let Some(block) = heap.allocate_class(&mut *mem, class) {
                    self.stolen.borrow_mut().push(block);
                }
            }
            result
        }
    }

    /// Les liens, lus et écrits dans la mémoire du tas central.
    pub(crate) struct Through<'a>(pub(crate) &'a Pool);

    impl Links for Through<'_> {
        fn read_link(&mut self, addr: u64) -> u64 {
            self.0.mem.borrow_mut().read_link(addr)
        }
        fn write_link(&mut self, addr: u64, value: u64) {
            self.0.mem.borrow_mut().write_link(addr, value);
        }
    }
}

/// Relecture de 0.34.0 (M1) : à court, le vidage rend au tas central les
/// blocs d'un autre cache ; si un autre fil les reprend avant que la
/// demande soit refaite, elle échouait alors qu'il en restait. La demande
/// doit être servie dans le même passage au tas central que le vidage.
#[test]
fn a_drained_block_is_given_before_another_thread_can_take_it() {
    use one_thread::{Caches, Pool, Through};
    use std::cell::RefCell;
    const CLASS: usize = 7; // 2 Kio : deux blocs par page
    // Une seule trame : une page de 2 Kio, deux blocs, puis plus rien.
    let mut pool = Pool::new(BASE, 1);
    let caches = Caches((0..4).map(|_| RefCell::new(Cache::new())).collect());
    // Les deux blocs de la page dans le cache 2.
    let (a, b) = {
        let mut links = Through(&pool);
        let a = crate::shards::alloc(&caches, &pool, &mut links, 2, CLASS).unwrap();
        let b = crate::shards::alloc(&caches, &pool, &mut links, 2, CLASS).unwrap();
        crate::shards::dealloc(&caches, &pool, &mut links, 2, CLASS, a);
        crate::shards::dealloc(&caches, &pool, &mut links, 2, CLASS, b);
        (a, b)
    };
    assert_eq!(caches.0[2].borrow().count(CLASS), 2);
    // Un autre fil reprend tout bloc de 2 Kio libre au tas central dès
    // qu'il le peut ; le cache 0 est vide, le tas central à court.
    pool.thief = Some(CLASS);
    let got = crate::shards::alloc(&caches, &pool, &mut Through(&pool), 0, CLASS);
    assert!(
        got == Some(a) || got == Some(b),
        "{got:?} : la mémoire était là"
    );
}

/// Relecture de f7c47dc (m-a) : pendant le vidage, d'autres fils font
/// passer des blocs d'un cache pas encore vidé, par le tas central, dans
/// un cache déjà vidé. Un passage unique ne les voit plus ; le vidage doit
/// voir qu'un bloc est passé par le tas central et refaire un passage.
#[test]
fn blocks_moved_into_a_drained_cache_during_the_drain_are_found() {
    use crate::shards::{Central, Shards};
    use one_thread::{Pool, Through};
    use std::cell::{Cell, RefCell};
    const CLASS: usize = 7;
    /// Les caches, et d'autres fils simulés : au premier essai du cache
    /// `at`, le cache `from` rend tout au tas central (une borne
    /// dépassée), puis le cache `to` s'y recharge.
    struct Moving<'a> {
        caches: Vec<RefCell<Cache>>,
        pool: &'a Pool,
        at: usize,
        from: usize,
        to: usize,
        moved: Cell<bool>,
    }
    impl Shards for Moving<'_> {
        fn count(&self) -> usize {
            self.caches.len()
        }
        fn try_with<R>(&self, index: usize, f: impl FnOnce(&mut Cache) -> R) -> Option<R> {
            if index == self.at && !self.moved.replace(true) {
                let mut from = self.caches[self.from].borrow_mut();
                self.pool.with(|heap, mem| from.drain(mem, heap));
                let mut to = self.caches[self.to].borrow_mut();
                self.pool
                    .with(|heap, mem| assert!(to.refill(mem, heap, CLASS)));
            }
            let mut cache = self.caches[index].try_borrow_mut().ok()?;
            Some(f(&mut cache))
        }
    }
    // Une trame : une page de deux blocs de 2 Kio, gardés par le cache 3.
    let pool = Pool::new(BASE, 1);
    let caches = Moving {
        caches: (0..4).map(|_| RefCell::new(Cache::new())).collect(),
        pool: &pool,
        at: 2,
        from: 3,
        to: 1,
        moved: Cell::new(false),
    };
    let (a, b) = {
        let mut links = Through(&pool);
        let a = crate::shards::alloc(&caches, &pool, &mut links, 3, CLASS).unwrap();
        let b = crate::shards::alloc(&caches, &pool, &mut links, 3, CLASS).unwrap();
        crate::shards::dealloc(&caches, &pool, &mut links, 3, CLASS, a);
        crate::shards::dealloc(&caches, &pool, &mut links, 3, CLASS, b);
        (a, b)
    };
    let got = crate::shards::alloc(&caches, &pool, &mut Through(&pool), 0, CLASS);
    assert!(caches.moved.get());
    assert!(
        got == Some(a) || got == Some(b),
        "{got:?} : les blocs étaient dans le cache 1"
    );
}

/// Relecture de 54f2558 (m3) : un refus au tas plein vide tous les caches
/// sans demander une page neuve à chacun ; une page neuve est demandée une
/// fois par passage, à sa fin (jusqu'ici, une fois par cache : 65 appels
/// au noyau par passage, sous le verrou central).
#[test]
fn a_refusal_asks_for_a_new_page_once_per_pass_not_once_per_cache() {
    use one_thread::{Caches, Pool, Through};
    use std::cell::RefCell;
    const CLASS: usize = 7;
    let pool = Pool::new(BASE, 0);
    let caches = Caches((0..8).map(|_| RefCell::new(Cache::new())).collect());
    let got = crate::shards::alloc(&caches, &pool, &mut Through(&pool), 3, CLASS);
    assert_eq!(got, None);
    // Une demande pour la recharge du cache, une à la fin du passage.
    assert_eq!(pool.mem.borrow().asked, 2);
}

/// Relecture de 0.34.0 (M2) : pages découpées en plus du tas sans caches,
/// pour une même charge (quatre fils sur quatre caches, blocs vivants de
/// toutes les classes, puis tout rendu). Une page découpée n'est jamais
/// rendue au stock de pages : ce surplus manque ensuite aux gros blocs.
/// Il est borné par ce que les caches servis peuvent garder
/// ([`crate::CACHE_HELD_BYTES`] chacun), plus une page par classe et par
/// cache (le reste d'une page découpée pour un lot).
#[test]
fn caches_split_at_most_what_they_can_hold_beyond_the_plain_heap() {
    use one_thread::{Caches, Pool, Through};
    use std::cell::RefCell;
    const THREADS: usize = 4;
    let run = |cached: bool| -> usize {
        let pool = Pool::new(BASE, 4096);
        let caches = Caches((0..THREADS).map(|_| RefCell::new(Cache::new())).collect());
        let mut rng = XorShift(0x2545_F491_4F6C_DD1D);
        let mut live: Vec<Vec<(u64, usize)>> = (0..THREADS).map(|_| Vec::new()).collect();
        // Sous Miri, moins de pas : la borne vaut pour tout nombre de pas.
        let steps = if cfg!(miri) { 2_000 } else { 40_000 };
        for step in 0..steps {
            let t = step % THREADS;
            let mut links = Through(&pool);
            if live[t].len() < 64 && (live[t].len() < 16 || rng.below(2) == 0) {
                let class = rng.below(CLASSES as u64) as usize;
                let block = if cached {
                    crate::shards::alloc(&caches, &pool, &mut links, t, class)
                } else {
                    pool.heap
                        .borrow_mut()
                        .allocate_class(&mut *pool.mem.borrow_mut(), class)
                }
                .unwrap();
                live[t].push((block, class));
            } else if !live[t].is_empty() {
                let at = rng.below(live[t].len() as u64) as usize;
                let (block, class) = live[t].swap_remove(at);
                if cached {
                    crate::shards::dealloc(&caches, &pool, &mut links, t, class, block);
                } else {
                    pool.heap.borrow_mut().deallocate_class(
                        &mut *pool.mem.borrow_mut(),
                        class,
                        block,
                    );
                }
            }
        }
        pool.heap.borrow().mapped_pages()
    };
    let (plain, cached) = (run(false), run(true));
    let bound = THREADS * (crate::CACHE_HELD_BYTES / PAGE + CLASSES);
    std::println!(
        "pages découpées : sans caches {plain}, avec {cached} ; surplus {} Kio, borne {} Kio",
        (cached - plain) * PAGE / 1024,
        bound * PAGE / 1024
    );
    assert!(
        cached <= plain + bound,
        "surplus {} pages > {bound}",
        cached - plain
    );
}

/// heap-tight, phase 3 (demande du coordinateur sur la 0.34.0) : après des
/// fils mêlés jusqu'au refus et des rendus dans d'autres caches, un fil
/// seul obtient exactement ce qui reste libre de sa classe (caches, tas
/// central, pages), puis chaque demande suivante est refusée : sans rendu,
/// un refus d'un fil seul ne se dément pas. Tous les ordres tirés, tous les
/// caches désignés pour le fil seul.
#[test]
fn a_lone_thread_refusal_is_final_and_comes_after_every_free_block() {
    use one_thread::{Caches, Pool, Through};
    use std::cell::RefCell;
    const SMALL: usize = 7; // 2 Kio
    const MEDIUM: usize = 6; // 1 Kio
    const THREADS: usize = 3;
    let seeds = if cfg!(miri) { 4 } else { 300 };
    for seed in 1..=seeds {
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15 ^ seed);
        let pool = Pool::new(BASE, 48 + rng.below(32) as usize);
        let caches = Caches((0..8).map(|_| RefCell::new(Cache::new())).collect());
        let mut links = Through(&pool);
        // Avant : des blocs de 1 Kio laissés dans des caches (phase 2).
        let mut medium = Vec::new();
        for _ in 0..rng.below(64) {
            let home = rng.below(8) as usize;
            if let Some(b) = crate::shards::alloc(&caches, &pool, &mut links, home, MEDIUM) {
                medium.push(b);
            }
        }
        for &b in &medium {
            let home = rng.below(8) as usize;
            crate::shards::dealloc(&caches, &pool, &mut links, home, MEDIUM, b);
        }
        // Trois fils mêlés au hasard jusqu'au refus de chacun.
        let mut held: Vec<Vec<u64>> = (0..THREADS).map(|_| Vec::new()).collect();
        let mut refused = [false; THREADS];
        let homes: Vec<usize> = (0..THREADS).map(|_| rng.below(8) as usize).collect();
        while refused.iter().any(|r| !r) {
            let t = rng.below(THREADS as u64) as usize;
            if refused[t] {
                continue;
            }
            match crate::shards::alloc(&caches, &pool, &mut links, homes[t], SMALL) {
                Some(b) => held[t].push(b),
                None => refused[t] = true,
            }
        }
        // Tout rendu, chaque bloc dans un cache tiré (rendus d'autres fils,
        // ou du fil principal à d'autres profondeurs).
        let lone = rng.below(8) as usize;
        for b in held.iter().flatten() {
            let home = rng.below(8) as usize;
            crate::shards::dealloc(&caches, &pool, &mut links, home, SMALL, *b);
        }
        let free_now = |pool: &Pool, caches: &Caches| {
            let cached: usize = caches
                .0
                .iter()
                .map(|c| c.borrow().count(SMALL) as usize)
                .sum();
            let heap = pool.heap.borrow();
            let listed = heap.listed(&mut *pool.mem.borrow_mut(), SMALL);
            let pages = heap.free_pages().min(pool.mem.borrow().frames);
            cached + listed + 2 * pages
        };
        let expected = free_now(&pool, &caches);
        let mut alone = Vec::new();
        while let Some(b) = crate::shards::alloc(&caches, &pool, &mut links, lone, SMALL) {
            alone.push(b);
        }
        assert_eq!(alone.len(), expected, "graine {seed}");
        assert_eq!(
            free_now(&pool, &caches),
            0,
            "graine {seed} : rien de libre au refus"
        );
        for again in 0..16 {
            assert_eq!(
                crate::shards::alloc(&caches, &pool, &mut links, (lone + again) % 8, SMALL),
                None,
                "graine {seed} : servi après le refus"
            );
        }
    }
}
