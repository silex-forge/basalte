use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use crate::{
    CLASSES, ChunkMemory, Chunked, Heap, HeapMemory, MAX_PAGES, PAGE, Size, SizedHeap, size_class,
};

const BASE: u64 = 0xFFFF_FFFF_D000_0000;

/// Double de test : pages projetées, liens écrits, budget de trames. Toute
/// lecture ou écriture d'un lien doit tomber dans une page projetée.
struct FakeMemory {
    mapped: BTreeSet<u64>,
    links: BTreeMap<u64, u64>,
    frames: usize,
}

impl FakeMemory {
    fn new(frames: usize) -> Self {
        Self {
            mapped: BTreeSet::new(),
            links: BTreeMap::new(),
            frames,
        }
    }

    fn page_of(addr: u64) -> u64 {
        addr & !(PAGE as u64 - 1)
    }
}

impl HeapMemory for FakeMemory {
    fn map_page(&mut self, addr: u64) -> bool {
        assert_eq!(addr % PAGE as u64, 0, "page non alignée");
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
