extern crate std;

use std::collections::BTreeMap;
use std::vec::Vec;

use super::sim::SimMachine;
use super::*;

/// Machine de `frames` trames, avec une trame (non débitée) pour les têtes
/// de listes.
fn setup(frames: usize) -> (SimMachine, u64, Account) {
    let mut m = SimMachine::new(frames);
    let heads = m.alloc_frame().unwrap();
    (m, heads, Account::new(frames as u64 - 1))
}

#[test]
fn size_classes_are_powers_of_two_from_64_to_2048() {
    assert_eq!(CLASSES, [64, 128, 256, 512, 1024, 2048]);
    assert_eq!(class_of(1), Some(0));
    assert_eq!(class_of(64), Some(0));
    assert_eq!(class_of(65), Some(1));
    assert_eq!(class_of(2048), Some(5));
    assert_eq!(class_of(2049), None);
    assert_eq!(class_of(0), None);
    // Un en-tête de 64 octets, puis les cases.
    assert_eq!(slots_per_page(0), 63);
    assert_eq!(slots_per_page(2), 15);
    assert_eq!(slots_per_page(5), 1);
}

#[test]
fn the_first_object_takes_and_charges_one_page_and_the_last_free_gives_it_back() {
    let (mut m, heads, mut account) = setup(8);
    let free = m.free_frames();
    let a = alloc(&mut m, heads, &mut account, 100).unwrap();
    assert_eq!(account.used, 1);
    assert_eq!(m.free_frames(), free - 1);
    let b = alloc(&mut m, heads, &mut account, 128).unwrap();
    assert_eq!(account.used, 1, "même classe, même page");
    assert_eq!(a & !0xFFF, b & !0xFFF);
    free_object(&mut m, heads, &mut account, a);
    assert_eq!(account.used, 1);
    free_object(&mut m, heads, &mut account, b);
    assert_eq!(account.used, 0);
    assert_eq!(m.free_frames(), free);
}

#[test]
fn an_object_is_zeroed_even_where_a_freed_one_left_data() {
    let (mut m, heads, mut account) = setup(8);
    let keep = alloc(&mut m, heads, &mut account, 256).unwrap();
    let a = alloc(&mut m, heads, &mut account, 256).unwrap();
    for w in 0..32 {
        m.write(a + 8 * w, u64::MAX);
    }
    free_object(&mut m, heads, &mut account, a);
    let b = alloc(&mut m, heads, &mut account, 256).unwrap();
    assert_eq!(b, a);
    for w in 0..32 {
        assert_eq!(m.read(b + 8 * w), 0);
    }
    free_object(&mut m, heads, &mut account, b);
    free_object(&mut m, heads, &mut account, keep);
}

#[test]
fn no_page_without_quota_and_nothing_charged_without_a_frame() {
    let (mut m, heads, _) = setup(8);
    let mut empty = Account::new(0);
    assert_eq!(
        alloc(&mut m, heads, &mut empty, 64),
        Err(Error::QuotaExceeded)
    );
    // Quota présent, trames épuisées : `OutOfMemory`, débit annulé.
    let mut rich = Account::new(100);
    while m.alloc_frame().is_some() {}
    assert_eq!(alloc(&mut m, heads, &mut rich, 64), Err(Error::OutOfMemory));
    assert_eq!(rich.used, 0);
    assert_eq!(
        alloc(&mut m, heads, &mut rich, 4096),
        Err(Error::InvalidArgument)
    );
}

#[test]
fn a_full_page_leaves_the_partial_list_and_comes_back_when_a_slot_frees() {
    let (mut m, heads, mut account) = setup(8);
    // Classe 2 048 : une case par page, chaque objet a sa page.
    let a = alloc(&mut m, heads, &mut account, 2048).unwrap();
    let b = alloc(&mut m, heads, &mut account, 2048).unwrap();
    assert_ne!(a & !0xFFF, b & !0xFFF);
    assert_eq!(account.used, 2);
    free_object(&mut m, heads, &mut account, a);
    free_object(&mut m, heads, &mut account, b);
    assert_eq!(account.used, 0);
    // Classe 1 024 : trois cases ; la quatrième ouvre une page, et
    // libérer une case de la première la remet dans la liste.
    let objs: Vec<u64> = (0..4)
        .map(|_| alloc(&mut m, heads, &mut account, 1024).unwrap())
        .collect();
    assert_eq!(account.used, 2);
    free_object(&mut m, heads, &mut account, objs[0]);
    let again = alloc(&mut m, heads, &mut account, 1024).unwrap();
    assert_eq!(again, objs[0]);
    assert_eq!(account.used, 2);
}

/// Générateur déterministe (xorshift64).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn random_allocations_never_overlap_and_the_charge_equals_the_pages_held() {
    // Sous Miri, une graine et moins de pas : chaque mot écrit est interprété.
    let (seeds, steps): (u64, u64) = if cfg!(miri) { (1, 120) } else { (20, 600) };
    for seed in 1..=seeds {
        let (mut m, heads, mut account) = setup(64);
        let base = m.free_frames();
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        // Objet vivant → (taille de sa classe, motif écrit dedans).
        let mut live: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
        for step in 0..steps {
            if !rng.next().is_multiple_of(3) || live.is_empty() {
                let size = 1 + rng.next() % 2048;
                match alloc(&mut m, heads, &mut account, size) {
                    Ok(obj) => {
                        let class = CLASSES[class_of(size).unwrap()];
                        assert!(obj.is_multiple_of(64));
                        assert!(obj & 0xFFF >= HEADER_BYTES);
                        assert!((obj & 0xFFF) + class <= 4096);
                        for (&o, &(c, _)) in &live {
                            assert!(obj + class <= o || o + c <= obj, "chevauchement");
                        }
                        for w in 0..class / 8 {
                            assert_eq!(m.read(obj + 8 * w), 0);
                            m.write(obj + 8 * w, step);
                        }
                        live.insert(obj, (class, step));
                    }
                    Err(e) => assert_eq!(e, Error::QuotaExceeded),
                }
            } else {
                let k = rng.next() as usize % live.len();
                let obj = *live.keys().nth(k).unwrap();
                let (class, pattern) = live.remove(&obj).unwrap();
                // Aucun autre objet n'a écrit dans celui-ci.
                for w in 0..class / 8 {
                    assert_eq!(m.read(obj + 8 * w), pattern);
                }
                free_object(&mut m, heads, &mut account, obj);
            }
            assert_eq!(account.used, (base - m.free_frames()) as u64);
            assert!(account.is_consistent());
        }
        for obj in live.keys().copied().collect::<Vec<_>>() {
            free_object(&mut m, heads, &mut account, obj);
        }
        assert_eq!(account.used, 0);
        assert_eq!(m.free_frames(), base);
    }
}

#[test]
fn the_simulated_machine_refuses_reads_outside_taken_frames() {
    let mut m = SimMachine::new(2);
    let f = m.alloc_frame().unwrap();
    m.write(f + 8, 5);
    assert_eq!(m.read(f + 8), 5);
    m.free_frame(f);
    let g = m.alloc_frame().unwrap();
    assert_eq!(m.read(g + 8), 0, "trame rendue à zéro");
    let r = std::panic::catch_unwind(|| SimMachine::new(1).read(0x1000));
    assert!(r.is_err());
}

#[test]
fn the_simulated_machine_zeroes_one_page_and_nothing_else() {
    let mut m = SimMachine::new(2);
    let f = m.alloc_frame().unwrap();
    let g = m.alloc_frame().unwrap();
    m.write(f + 8, 1);
    m.write(g, 2);
    m.zero_frame(f);
    assert_eq!((m.read(f + 8), m.read(g)), (0, 2));
    // Plage déclarée : la page visée seulement, bornes comprises.
    m.add_ram(0x100_0000, 0x100_3000);
    for (addr, v) in [
        (0x100_0FF8, 1),
        (0x100_1000, 2),
        (0x100_1FF8, 3),
        (0x100_2000, 4),
    ] {
        m.write(addr, v);
    }
    m.zero_frame(0x100_1000);
    let got: std::vec::Vec<u64> = [0x100_0FF8, 0x100_1000, 0x100_1FF8, 0x100_2000]
        .iter()
        .map(|&a| m.read(a))
        .collect();
    assert_eq!(got, [1, 0, 0, 4]);
}

#[test]
fn the_snapshot_sees_frame_words_free_order_and_declared_ranges() {
    // Deux machines menées par les mêmes opérations : même photographie.
    let run = |second_word: u64, swap_frees: bool, extra: u64| {
        let mut m = SimMachine::new(4);
        m.add_ram(0x1000, 0x2000);
        let a = m.alloc_frame().unwrap();
        let b = m.alloc_frame().unwrap();
        let c = m.alloc_frame().unwrap();
        m.write(a + 8, 7);
        m.write(a + 16, second_word);
        m.write(0x1008, extra);
        if swap_frees {
            m.free_frame(c);
            m.free_frame(b);
        } else {
            m.free_frame(b);
            m.free_frame(c);
        }
        m.snapshot()
    };
    let base = run(9, false, 3);
    assert!(base == run(9, false, 3));
    // Un mot d'une trame prise, l'ordre des trames libres, un mot d'une
    // plage déclarée : chacun change la photographie.
    assert!(base != run(10, false, 3));
    assert!(base != run(9, true, 3));
    assert!(base != run(9, false, 4));
    // Le contenu d'une trame rendue n'est plus de l'état visible.
    let mut m = SimMachine::new(2);
    let a = m.alloc_frame().unwrap();
    let before = m.snapshot();
    m.write(a, 5);
    assert!(before != m.snapshot());
    m.free_frame(a);
    let mut n = SimMachine::new(2);
    let b = n.alloc_frame().unwrap();
    n.free_frame(b);
    assert!(m.snapshot() == n.snapshot());
}

#[test]
fn the_simulated_machine_gives_aligned_zeroed_blocks_of_free_frames() {
    use super::FrameSource;
    let mut m = SimMachine::new(64);
    // Une trame prise et salie au milieu de la première zone de 16 pages.
    let mut taken = Vec::new();
    while let Some(f) = m.alloc_frame() {
        taken.push(f);
        if f == super::sim::FIRST_FRAME + 5 * PAGE {
            break;
        }
    }
    for f in taken {
        if f != super::sim::FIRST_FRAME + 5 * PAGE {
            m.write(f, 7);
            m.free_frame(f);
        }
    }
    let free = m.free_frames();
    let block = m.alloc_block(4).unwrap();
    assert_eq!(block % (16 * PAGE), 0);
    assert_eq!(block, super::sim::FIRST_FRAME + 16 * PAGE);
    assert_eq!(m.free_frames(), free - 16);
    for i in 0..16 {
        assert!(m.is_taken(block + i * PAGE));
        assert_eq!(m.read(block + i * PAGE), 0);
    }
    // Plus de 64 pages : aucun bloc.
    assert_eq!(m.alloc_block(7), None);
    assert_eq!(m.free_frames(), free - 16);
}
