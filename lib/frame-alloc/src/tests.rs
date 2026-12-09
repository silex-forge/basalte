use std::vec;
use std::vec::Vec;

use basalte_arch::PAGE_SIZE;
use basalte_paging::PhysAddr;

use crate::{
    Bootstrap, FrameAllocator, FrameError, FrameMeta, FrameRange, MAX_ORDER, ORDERS, plan_bootstrap,
};

/// Métadonnées pour `frames` trames.
fn meta(frames: usize) -> Vec<FrameMeta> {
    vec![FrameMeta::RESERVED; frames]
}

fn addr(frame: u64) -> PhysAddr {
    PhysAddr::new(frame * PAGE_SIZE)
}

fn frame_of(a: PhysAddr) -> u64 {
    a.as_u64() / PAGE_SIZE
}

/// Nombre de blocs libres de chaque ordre.
fn free_blocks(alloc: &FrameAllocator<'_>) -> [u64; ORDERS] {
    alloc.free_blocks()
}

#[test]
fn a_new_allocator_holds_no_frame() {
    let mut m = meta(16);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    assert_eq!(alloc.free_frames(), 0);
    assert_eq!(alloc.total_frames(), 0);
    assert_eq!(alloc.allocate(0), Err(FrameError::OutOfFrames));
}

#[test]
fn frames_come_from_the_given_region_and_are_counted() {
    let mut m = meta(64);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    alloc.add_region(addr(10), 3).unwrap();
    assert_eq!((alloc.free_frames(), alloc.total_frames()), (3, 3));
    let mut got: Vec<u64> = (0..3)
        .map(|_| frame_of(alloc.allocate(0).unwrap()))
        .collect();
    got.sort_unstable();
    assert_eq!(got, [10, 11, 12]);
    assert_eq!((alloc.free_frames(), alloc.total_frames()), (0, 3));
    assert_eq!(alloc.allocate(0), Err(FrameError::OutOfFrames));
}

#[test]
fn a_block_of_order_k_is_aligned_on_its_size() {
    let mut m = meta(1024);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    // Région de départ volontairement non alignée sur les gros ordres.
    alloc.add_region(addr(3), 1021).unwrap();
    for order in 0..=7 {
        let block = alloc.allocate(order).unwrap();
        assert_eq!(frame_of(block) % (1 << order), 0, "ordre {order}");
        assert!(frame_of(block) >= 3);
    }
}

#[test]
fn freed_buddies_merge_back_into_one_block() {
    let mut m = meta(8);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    alloc.add_region(addr(0), 8).unwrap();
    assert_eq!(free_blocks(&alloc)[3], 1);
    let frames: Vec<PhysAddr> = (0..8).map(|_| alloc.allocate(0).unwrap()).collect();
    assert_eq!(alloc.allocate(0), Err(FrameError::OutOfFrames));
    for f in frames {
        alloc.free(f, 0).unwrap();
    }
    assert_eq!(free_blocks(&alloc), {
        let mut expected = [0; ORDERS];
        expected[3] = 1;
        expected
    });
    // Le bloc fusionné se donne d'un seul tenant.
    assert_eq!(alloc.allocate(3), Ok(addr(0)));
}

#[test]
fn a_larger_block_is_split_and_its_halves_kept_free() {
    let mut m = meta(16);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    alloc.add_region(addr(0), 16).unwrap();
    let one = alloc.allocate(0).unwrap();
    assert_eq!(alloc.free_frames(), 15);
    // 16 = 1 + 1 + 2 + 4 + 8 : une moitié de chaque ordre reste libre.
    let blocks = free_blocks(&alloc);
    assert_eq!(&blocks[..4], [1, 1, 1, 1]);
    alloc.free(one, 0).unwrap();
    assert_eq!(free_blocks(&alloc)[4], 1);
}

#[test]
fn a_reserved_buddy_does_not_merge() {
    let mut m = meta(4);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    // Trame 0 jamais donnée : la trame 1 reste seule.
    alloc.add_region(addr(1), 3).unwrap();
    assert_eq!(&free_blocks(&alloc)[..3], [1, 1, 0]);
    assert_eq!(alloc.allocate(2), Err(FrameError::OutOfFrames));
}

#[test]
fn exhaustion_is_a_clean_refusal_and_everything_comes_back() {
    let mut m = meta(100);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    alloc.add_region(addr(0), 37).unwrap();
    alloc.add_region(addr(50), 50).unwrap();
    let before = free_blocks(&alloc);
    let mut held = Vec::new();
    while let Ok(f) = alloc.allocate(0) {
        held.push(f);
    }
    assert_eq!(held.len(), 87);
    assert_eq!(alloc.free_frames(), 0);
    assert_eq!(alloc.allocate(0), Err(FrameError::OutOfFrames));
    for f in held {
        alloc.free(f, 0).unwrap();
    }
    assert_eq!(alloc.free_frames(), 87);
    assert_eq!(free_blocks(&alloc), before);
}

#[test]
fn a_double_free_is_refused_and_changes_nothing() {
    let mut m = meta(8);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    alloc.add_region(addr(0), 8).unwrap();
    let f = alloc.allocate(0).unwrap();
    alloc.free(f, 0).unwrap();
    let blocks = free_blocks(&alloc);
    assert_eq!(alloc.free(f, 0), Err(FrameError::NotAllocated));
    assert_eq!(alloc.free_frames(), 8);
    assert_eq!(free_blocks(&alloc), blocks);
}

#[test]
fn a_free_must_name_the_allocated_block_and_its_order() {
    let mut m = meta(16);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    alloc.add_region(addr(0), 16).unwrap();
    let block = alloc.allocate(2).unwrap();
    // Mauvais ordre, trame intérieure, trame jamais donnée, hors des
    // métadonnées, adresse non alignée : refusés.
    assert_eq!(alloc.free(block, 1), Err(FrameError::NotAllocated));
    let inner = PhysAddr::new(block.as_u64() + PAGE_SIZE);
    assert_eq!(alloc.free(inner, 0), Err(FrameError::NotAllocated));
    assert_eq!(alloc.free(addr(16), 0), Err(FrameError::OutOfRange));
    let odd = PhysAddr::new(block.as_u64() + 8);
    assert_eq!(alloc.free(odd, 2), Err(FrameError::Misaligned));
    assert_eq!(
        alloc.free(block, MAX_ORDER + 1),
        Err(FrameError::OrderTooLarge)
    );
    assert_eq!(alloc.free_frames(), 12);
    alloc.free(block, 2).unwrap();
    assert_eq!(alloc.free_frames(), 16);
}

#[test]
fn a_frame_never_given_cannot_be_freed() {
    let mut m = meta(8);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    alloc.add_region(addr(4), 4).unwrap();
    assert_eq!(alloc.free(addr(0), 0), Err(FrameError::NotAllocated));
    assert_eq!(alloc.free_frames(), 4);
}

#[test]
fn an_order_beyond_the_maximum_is_refused() {
    let mut m = meta(4096);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    alloc.add_region(addr(0), 4096).unwrap();
    assert_eq!(MAX_ORDER, 10);
    assert_eq!(
        alloc.allocate(MAX_ORDER + 1),
        Err(FrameError::OrderTooLarge)
    );
    // 4 Mio d'un seul tenant : l'ordre maximal.
    let big = alloc.allocate(MAX_ORDER).unwrap();
    assert_eq!(frame_of(big) % 1024, 0);
    assert_eq!(alloc.free_frames(), 3072);
}

#[test]
fn a_misaligned_region_is_refused() {
    let mut m = meta(8);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    assert_eq!(
        alloc.add_region(PhysAddr::new(PAGE_SIZE + 1), 2),
        Err(FrameError::Misaligned)
    );
    assert_eq!(alloc.total_frames(), 0);
}

#[test]
fn a_region_beyond_the_metadata_is_refused_whole() {
    let mut m = meta(8);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    assert_eq!(alloc.add_region(addr(6), 3), Err(FrameError::OutOfRange));
    assert_eq!(
        alloc.add_region(PhysAddr::new(!(PAGE_SIZE - 1)), 2),
        Err(FrameError::OutOfRange)
    );
    assert_eq!(alloc.total_frames(), 0);
    // Une région vide ne change rien.
    alloc.add_region(addr(6), 0).unwrap();
    assert_eq!(alloc.total_frames(), 0);
}

#[test]
fn a_frame_cannot_be_given_twice() {
    let mut m = meta(16);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    alloc.add_region(addr(0), 8).unwrap();
    let _held = alloc.allocate(0).unwrap();
    assert_eq!(alloc.add_region(addr(7), 2), Err(FrameError::AlreadyGiven));
    assert_eq!(alloc.add_region(addr(0), 1), Err(FrameError::AlreadyGiven));
    assert_eq!((alloc.free_frames(), alloc.total_frames()), (7, 8));
}

#[test]
fn new_forgets_what_the_buffer_held() {
    let mut m = meta(8);
    {
        let mut alloc = FrameAllocator::new(&mut m).unwrap();
        alloc.add_region(addr(0), 8).unwrap();
    }
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    assert_eq!(alloc.free_frames(), 0);
    assert_eq!(alloc.free(addr(0), 3), Err(FrameError::NotAllocated));
    alloc.add_region(addr(0), 8).unwrap();
}

/// Générateur pseudo-aléatoire déterministe (xorshift64) : mêmes suites à
/// chaque exécution, sans dépendance.
struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Suites aléatoires d'allocations et de libérations, sur des allocateurs
/// de 512 à 5 111 trames et pour tous les ordres (0 à `MAX_ORDER`) :
/// chaque bloc rendu est aligné, dans une région donnée, sans chevaucher
/// un bloc tenu ; les compteurs suivent ; les listes libres restent
/// intègres à chaque pas (`check_lists`) ; tout rendu, les blocs libres
/// redeviennent ceux du départ (toutes les fusions ont eu lieu). Hors
/// Miri, des blocs de l'ordre maximal sont réellement alloués.
#[test]
fn random_sequences_keep_every_invariant() {
    let (seeds, steps) = if cfg!(miri) { (2, 300) } else { (32, 4000) };
    let mut top_order_allocations = 0;
    for seed in 1..=seeds {
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15 ^ seed);
        let frames = 512 + rng.below(4600) as usize;
        let mut m = meta(frames);
        let mut alloc = FrameAllocator::new(&mut m).unwrap();
        // Trois régions disjointes, de bornes quelconques.
        let cut1 = 1 + rng.below(frames as u64 / 3);
        let cut2 = cut1 + 1 + rng.below(frames as u64 / 3);
        let regions = [
            (0, cut1 - 1),
            (cut1, cut2 - cut1 - 1),
            (cut2, frames as u64 - cut2),
        ];
        let mut given = vec![false; frames];
        for (start, len) in regions {
            alloc.add_region(addr(start), len).unwrap();
            given[start as usize..(start + len) as usize].fill(true);
        }
        let total = given.iter().filter(|g| **g).count() as u64;
        assert_eq!(alloc.total_frames(), total);
        let initial = free_blocks(&alloc);
        let mut owner = vec![false; frames];
        let mut held: Vec<(PhysAddr, usize)> = Vec::new();
        let mut held_frames = 0;
        for _ in 0..steps {
            if held.is_empty() || rng.below(3) != 0 {
                let order = rng.below(ORDERS as u64) as usize;
                match alloc.allocate(order) {
                    Ok(block) => {
                        let first = frame_of(block) as usize;
                        assert_eq!(first % (1 << order), 0);
                        for f in first..first + (1 << order) {
                            assert!(given[f], "trame {f} jamais donnée");
                            assert!(!owner[f], "trame {f} donnée deux fois");
                            owner[f] = true;
                        }
                        held.push((block, order));
                        held_frames += 1 << order;
                        if order == MAX_ORDER {
                            top_order_allocations += 1;
                        }
                    }
                    Err(e) => {
                        assert_eq!(e, FrameError::OutOfFrames);
                        // Refus seulement si aucun bloc libre assez grand.
                        assert!(free_blocks(&alloc)[order..].iter().all(|n| *n == 0));
                    }
                }
            } else {
                let (block, order) = held.swap_remove(rng.below(held.len() as u64) as usize);
                alloc.free(block, order).unwrap();
                let first = frame_of(block) as usize;
                owner[first..first + (1 << order)].fill(false);
                held_frames -= 1 << order;
            }
            assert_eq!(alloc.free_frames(), total - held_frames);
            alloc.check_lists();
        }
        for (block, order) in held.drain(..) {
            alloc.free(block, order).unwrap();
        }
        assert_eq!(alloc.free_frames(), total);
        alloc.check_lists();
        assert_eq!(free_blocks(&alloc), initial, "graine {seed}");
    }
    if !cfg!(miri) {
        assert!(
            top_order_allocations > 0,
            "aucun bloc d'ordre maximal alloué"
        );
    }
}

fn range(start: u64, pages: u64) -> FrameRange {
    FrameRange { start, pages }
}

#[test]
fn the_metadata_covers_every_frame_up_to_the_highest_usable_one() {
    let usable = [range(0, 0x9F), range(0x10_0000, 0x7000)];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    // Dernière trame : 0x10_0000 / 4096 + 0x7000 = 0x7100 trames.
    assert_eq!(plan.frames, 0x7100);
    let bytes = 0x7100 * size_of::<FrameMeta>() as u64;
    assert_eq!(plan.meta_pages, bytes.div_ceil(PAGE_SIZE));
}

#[test]
fn the_metadata_goes_in_the_first_usable_region_large_enough() {
    // 0x100 pages suffisent aux métadonnées de 0x7200 trames (86 pages).
    let usable = [range(0x10_0000, 0x100), range(0x20_0000, 0x7000)];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    assert_eq!((plan.meta_start, plan.meta_pages), (0x10_0000, 86));
    // Deux pages n'y suffisent pas : la région suivante les reçoit.
    let small = [range(0x10_0000, 2), range(0x20_0000, 0x7000)];
    let plan = plan_bootstrap(small.iter().copied()).unwrap();
    assert_eq!(plan.meta_start, 0x20_0000);
}

#[test]
fn the_metadata_is_never_placed_below_1_mib() {
    // La région basse (0x9F pages) suffirait aux métadonnées (85 pages) :
    // elles vont pourtant au-dessus de 1 Mio.
    assert_eq!(crate::LOW_MEMORY_END, 0x10_0000);
    let usable = [range(0, 0x9F), range(0x10_0000, 0x7000)];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    assert_eq!(plan.meta_start, 0x10_0000);
    // Une région à cheval sur 1 Mio ne les reçoit qu'au-dessus.
    let across = [range(0x8_0000, 0x7080)];
    let plan = plan_bootstrap(across.iter().copied()).unwrap();
    assert_eq!(plan.meta_start, 0x10_0000);
    // De la mémoire basse seulement : rien à gérer.
    let low = [range(0x1000, 0x9E)];
    assert_eq!(plan_bootstrap(low.iter().copied()), None);
}

#[test]
fn frames_below_1_mib_are_never_handed_over() {
    let usable = [range(0, 0x9F), range(0x8_0000, 0x100), range(0x20_0000, 4)];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    assert_eq!(plan.handed_over(usable[0]), None);
    // 0x8_0000 + 0x100 pages = 0x18_0000 : seule la part au-dessus de
    // 1 Mio (0x80 pages, moins les métadonnées qu'elle porte) est donnée.
    assert_eq!(plan.meta_start, 0x10_0000);
    assert_eq!(
        plan.handed_over(usable[1]),
        Some(range(
            0x10_0000 + plan.meta_pages * PAGE_SIZE,
            0x80 - plan.meta_pages
        ))
    );
    assert_eq!(plan.handed_over(usable[2]), Some(range(0x20_0000, 4)));
}

#[test]
fn a_region_is_handed_over_without_the_metadata() {
    let usable = [range(0x10_0000, 2), range(0x20_0000, 0x7000)];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    assert_eq!(plan.handed_over(usable[0]), Some(range(0x10_0000, 2)));
    let rest = plan.handed_over(usable[1]).unwrap();
    assert_eq!(rest.start, 0x20_0000 + plan.meta_pages * PAGE_SIZE);
    assert_eq!(rest.pages, 0x7000 - plan.meta_pages);
}

#[test]
fn a_region_entirely_used_by_the_metadata_hands_over_nothing() {
    let plan = Bootstrap {
        frames: 0x200,
        meta_start: 0x10_0000,
        meta_pages: 4,
        unmanaged: 0,
        arena: None,
    };
    assert_eq!(plan.handed_over(range(0x10_0000, 4)), None);
    assert_eq!(plan.handed_over(range(0x10_0000, 0)), None);
}

#[test]
fn an_unaligned_region_is_rounded_inwards() {
    // 0x10_0800 + 10 pages = 0x10_A800 : pages entières 0x10_1000 à
    // 0x10_A000, soit 9.
    let usable = [range(0x20_0000, 0x100), range(0x10_0800, 10)];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    assert_eq!(plan.handed_over(usable[1]), Some(range(0x10_1000, 9)));
    // Moins d'une page entière : rien.
    assert_eq!(plan.handed_over(range(0x10_0800, 1)), None);
    // Une région non alignée reçoit les métadonnées à sa première page
    // entière.
    let unaligned = [range(0x10_0001, 0x7000), range(0x20_0000, 0x7000)];
    let plan = plan_bootstrap(unaligned.iter().copied()).unwrap();
    assert_eq!(plan.meta_start, 0x10_1000);
    assert_eq!(
        plan.handed_over(unaligned[0]),
        Some(range(
            0x10_1000 + plan.meta_pages * PAGE_SIZE,
            0x6FFF - plan.meta_pages
        ))
    );
}

#[test]
fn metadata_that_fit_nowhere_drop_the_highest_regions() {
    // Une région de 16 pages à 4 Gio : 0x10_0010 trames à couvrir, 3 073
    // pages de métadonnées, qu'aucune région ne peut recevoir. Sans elle,
    // 0x200 trames suffisent (2 pages).
    let usable = [range(0x10_0000, 0x100), range(0x1_0000_0000, 0x10)];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    assert_eq!(plan.frames, 0x200);
    assert_eq!((plan.meta_start, plan.meta_pages), (0x10_0000, 2));
    assert_eq!(plan.unmanaged, 0x10);
    assert_eq!(plan.handed_over(usable[1]), None);
    // Il faut parfois en laisser plusieurs : ici, les deux plus hautes.
    let usable = [
        range(0x10_0000, 0x40),
        range(0x4000_0000, 0x300),
        range(0x1_0000_0000, 0x10),
    ];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    assert_eq!(plan.frames, 0x140);
    assert_eq!(plan.unmanaged, 0x310);
}

#[test]
fn every_usable_frame_is_managed_when_the_metadata_fit() {
    let usable = [range(0, 0x9F), range(0x10_0000, 0x7000)];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    assert_eq!(plan.unmanaged, 0);
}

#[test]
fn no_usable_region_large_enough_means_no_plan() {
    // Seule une page à 256 Mio est gérable : 0x10001 trames, 193 pages de
    // métadonnées ; sans elle, plus rien.
    let usable = [range(0, 1), range(0x1000_0000, 1)];
    assert_eq!(plan_bootstrap(usable.iter().copied()), None);
    assert_eq!(plan_bootstrap(core::iter::empty()), None);
}

#[test]
fn frames_beyond_the_index_limit_are_left_out() {
    // Une région qui finirait au-delà de `MAX_FRAMES` trames est rognée.
    let top = crate::MAX_FRAMES * PAGE_SIZE;
    // Première région assez grande pour les métadonnées de toutes ces
    // trames (64 Gio) : seul le calcul compte, rien n'est alloué.
    let usable = [range(0x10_0000, 0x100_0000), range(top - 4 * PAGE_SIZE, 8)];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    assert_eq!(plan.frames, crate::MAX_FRAMES);
    assert_eq!(plan.unmanaged, 4);
    assert_eq!(
        plan.handed_over(usable[1]),
        Some(range(top - 4 * PAGE_SIZE, 4))
    );
    assert_eq!(plan.handed_over(range(top, 8)), None);
}

#[test]
fn the_plan_drives_a_working_allocator() {
    let usable = [
        range(0, 0x9F),
        range(0x10_0000, 2),
        range(0x10_4000, 60),
        range(0x20_0800, 4),
    ];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    let mut m = meta(plan.frames as usize);
    let mut alloc = FrameAllocator::new(&mut m).unwrap();
    for r in usable {
        if let Some(r) = plan.handed_over(r) {
            alloc.add_region(PhysAddr::new(r.start), r.pages).unwrap();
        }
    }
    assert_eq!(alloc.total_frames(), 2 + 60 + 3 - plan.meta_pages);
    // Aucune trame des métadonnées ni de la mémoire basse n'est jamais
    // donnée.
    let meta_frames = plan.meta_start / PAGE_SIZE..plan.meta_start / PAGE_SIZE + plan.meta_pages;
    while let Ok(f) = alloc.allocate(0) {
        assert!(!meta_frames.contains(&frame_of(f)));
        assert!(f.as_u64() >= crate::LOW_MEMORY_END);
    }
}

#[test]
fn a_buffer_larger_than_the_index_limit_is_refused() {
    // Seule la longueur compte : une tranche de types à taille nulle ne
    // coûte rien. Ici, une tranche réelle juste au-dessus de la limite
    // serait trop grande pour un test : la limite est vérifiée par calcul.
    assert_eq!(crate::MAX_FRAMES, u64::from(u32::MAX));
    assert!(FrameAllocator::accepts_len(crate::MAX_FRAMES as usize));
    assert!(!FrameAllocator::accepts_len(crate::MAX_FRAMES as usize + 1));
}

const MIB: u64 = 0x10_0000;

#[test]
fn the_arena_is_carved_aligned_in_the_first_region_that_holds_it_after_the_metadata() {
    // Région 1 : 1 Mio à 6 Mio, trop petite pour 16 Mio. Région 2 : 8 Mio
    // à 40 Mio, qui commence par… rien (les métadonnées sont en région 1).
    let usable = [
        range(MIB, 5 * MIB / PAGE_SIZE),
        range(8 * MIB + 0x3000, 32 * MIB / PAGE_SIZE),
    ];
    let plan = plan_bootstrap(usable.iter().copied())
        .unwrap()
        .with_arena(usable.iter().copied(), 16 * MIB, 2 * MIB)
        .unwrap();
    let arena = plan.arena.unwrap();
    // Première adresse alignée sur 2 Mio dans la région 2 : 10 Mio.
    assert_eq!(arena, range(10 * MIB, 16 * MIB / PAGE_SIZE));
    // La région 2 est donnée en deux morceaux autour de l'arène.
    let pieces = plan.pieces(usable[1]);
    assert_eq!(
        pieces,
        [
            Some(range(8 * MIB + 0x3000, (2 * MIB - 0x3000) / PAGE_SIZE)),
            Some(range(
                26 * MIB,
                (8 * MIB + 0x3000 + 32 * MIB - 26 * MIB) / PAGE_SIZE
            )),
        ]
    );
    // La région 1 n'est pas touchée (un seul morceau, celui d'avant).
    assert_eq!(plan.pieces(usable[0]), [plan.handed_over(usable[0]), None]);
}

#[test]
fn the_arena_never_overlaps_the_metadata() {
    // Une seule grande région : les métadonnées en tête, l'arène après,
    // alignée.
    let usable = [range(2 * MIB, 64 * MIB / PAGE_SIZE)];
    let plan = plan_bootstrap(usable.iter().copied())
        .unwrap()
        .with_arena(usable.iter().copied(), 16 * MIB, 2 * MIB)
        .unwrap();
    let arena = plan.arena.unwrap();
    let meta_end = plan.meta_start + plan.meta_pages * PAGE_SIZE;
    assert!(arena.start >= meta_end);
    assert_eq!(arena.start % (2 * MIB), 0);
    assert_eq!(arena.start, 4 * MIB);
    // Les morceaux et l'arène couvrent exactement ce qui était donné.
    let given = plan.handed_over(usable[0]).unwrap();
    let pieces: u64 = plan
        .pieces(usable[0])
        .iter()
        .flatten()
        .map(|p| p.pages)
        .sum();
    assert_eq!(pieces + arena.pages, given.pages);
}

#[test]
fn without_room_for_the_arena_the_plan_is_refused() {
    let usable = [
        range(MIB, 15 * MIB / PAGE_SIZE),
        range(20 * MIB, 17 * MIB / PAGE_SIZE),
    ];
    let plan = plan_bootstrap(usable.iter().copied()).unwrap();
    // 17 Mio à 20 Mio : la première adresse alignée est 20 Mio, il reste
    // 17 Mio ; mais avec un alignement de 8 Mio, 24 Mio + 16 > 37 Mio.
    assert!(
        plan.with_arena(usable.iter().copied(), 16 * MIB, 2 * MIB)
            .is_some()
    );
    assert!(
        plan.with_arena(usable.iter().copied(), 16 * MIB, 8 * MIB)
            .is_none()
    );
    // Sans arène : un seul morceau, celui de `handed_over`.
    assert_eq!(plan.pieces(usable[1]), [plan.handed_over(usable[1]), None]);
}
