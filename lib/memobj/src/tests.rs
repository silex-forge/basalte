extern crate std;

use std::collections::BTreeSet;
use std::vec::Vec;

use silex_slab::sim::SimMachine;
use silex_slab::{FrameSource, PhysMem};

use super::*;

#[test]
fn kinds_are_numbered() {
    for (k, n) in [
        (Kind::Anonymous, 0),
        (Kind::Window, 1),
        (Kind::Arena, 2),
        (Kind::Device, 3),
        (Kind::ReadOnlyRam, 4),
    ] {
        assert_eq!(k as u64, n);
        assert_eq!(Kind::from_u64(n), Some(k));
    }
    assert_eq!(Kind::from_u64(5), None);
}

#[test]
fn write_combining_is_for_device_memory_only() {
    assert_eq!(cache_for(Kind::Device, 0), Ok(Cache::Uncached));
    assert_eq!(cache_for(Kind::Device, 1), Ok(Cache::WriteCombining));
    assert_eq!(cache_for(Kind::Device, 2), Err(Error::InvalidArgument));
    for kind in [
        Kind::Anonymous,
        Kind::Window,
        Kind::Arena,
        Kind::ReadOnlyRam,
    ] {
        assert_eq!(cache_for(kind, 0), Ok(Cache::WriteBack), "{kind:?}");
        assert_eq!(cache_for(kind, 1), Err(Error::InvalidArgument), "{kind:?}");
    }
}

#[test]
fn a_sub_range_stays_inside_its_source_without_overflow() {
    assert_eq!(sub_range(10, 0, 10), Ok(()));
    assert_eq!(sub_range(10, 9, 1), Ok(()));
    assert_eq!(sub_range(10, 10, 1), Err(Error::InvalidArgument));
    assert_eq!(sub_range(10, 0, 11), Err(Error::InvalidArgument));
    assert_eq!(sub_range(10, 3, 0), Err(Error::InvalidArgument));
    assert_eq!(sub_range(10, u64::MAX, 2), Err(Error::InvalidArgument));
    assert_eq!(sub_range(u64::MAX, u64::MAX - 1, 1), Ok(()));
}

#[test]
fn object_sizes_are_bounded() {
    assert_eq!(check_pages(0), Err(Error::InvalidArgument));
    assert_eq!(check_pages(1), Ok(()));
    assert_eq!(check_pages(MAX_PAGES), Ok(()));
    assert_eq!(check_pages(MAX_PAGES + 1), Err(Error::InvalidArgument));
    assert_eq!(MAX_PAGES, 1 << 24);
}

#[test]
fn the_page_tree_has_the_least_height_and_counts_its_nodes() {
    assert_eq!((height(1), nodes_for(1)), (0, 0));
    assert_eq!((height(2), nodes_for(2)), (1, 1));
    assert_eq!((height(512), nodes_for(512)), (1, 1));
    assert_eq!((height(513), nodes_for(513)), (2, 3));
    assert_eq!((height(512 * 512), nodes_for(512 * 512)), (2, 513));
    assert_eq!(
        (height(MAX_PAGES), nodes_for(MAX_PAGES)),
        (3, 32_768 + 64 + 1)
    );
}

/// Arbre de `pages` pages, racine dans un mot d'une trame de la machine.
fn tree(m: &mut SimMachine, pages: u64) -> (u64, u32) {
    let holder = m.alloc_frame().unwrap();
    (holder + 8, height(pages))
}

#[test]
fn every_page_backed_takes_exactly_its_frame_and_the_promised_nodes() {
    for pages in [1u64, 7, 512, 600, 1100] {
        let mut m = SimMachine::new(2048);
        let (root, h) = tree(&mut m, pages);
        let before = m.free_frames();
        let mut frames = BTreeSet::new();
        // Ordre mêlé, chaque page deux fois : la seconde rend la même trame.
        let order: Vec<u64> = (0..pages).map(|i| (i * 389) % pages).collect();
        for &i in order.iter().chain(order.iter()) {
            let f = back(&mut m, root, h, i).unwrap();
            assert_eq!(lookup(&m, root, h, i), Some(f));
            assert_eq!(m.read(f), 0, "trame mise à zéro");
            frames.insert(f);
        }
        assert_eq!(frames.len() as u64, pages);
        assert_eq!((before - m.free_frames()) as u64, pages + nodes_for(pages));
        free_all(&mut m, root, h);
        assert_eq!(m.free_frames(), before);
        assert_eq!(m.read(root), 0);
    }
}

#[test]
fn an_untouched_page_has_no_frame_and_out_of_range_lookups_find_nothing() {
    let mut m = SimMachine::new(64);
    let (root, h) = tree(&mut m, 600);
    assert_eq!(lookup(&m, root, h, 5), None);
    back(&mut m, root, h, 5).unwrap();
    assert_eq!(lookup(&m, root, h, 6), None);
    assert_eq!(lookup(&m, root, h, 599), None);
}

#[test]
fn backing_without_a_frame_is_out_of_memory_and_leaves_no_half_node() {
    let mut m = SimMachine::new(3);
    let (root, h) = tree(&mut m, 600);
    // Deux trames restent : un nœud de tête, un nœud feuille, pas la page.
    assert_eq!(back(&mut m, root, h, 0), Err(Error::OutOfMemory));
    free_all(&mut m, root, h);
    assert_eq!(m.free_frames(), 2);
}

#[test]
fn exclusions_are_merged_sorted_and_touched_at_their_edges() {
    let mut x = Exclusions::new();
    x.add(0x9000, 0xA000).unwrap();
    x.add(0x1000, 0x2000).unwrap();
    x.add(0x2000, 0x3000).unwrap(); // contiguë : fusionnée
    x.add(0x8000, 0x9800).unwrap(); // chevauchante : fusionnée
    x.add(0x5000, 0x5000).unwrap(); // vide : ignorée
    assert_eq!(x.ranges(), &[(0x1000, 0x3000), (0x8000, 0xA000)]);
    assert!(x.touches(0x0, 0x1001));
    assert!(!x.touches(0x0, 0x1000));
    assert!(x.touches(0x2FFF, 0x4000));
    assert!(!x.touches(0x3000, 0x8000));
    assert!(x.touches(0x7000, 0xB000));
    assert!(x.touches(0x9FFF, 0xA000));
    assert!(!x.touches(0xA000, u64::MAX));
    // Une plage qui enjambe deux exclusions les fusionne toutes.
    x.add(0x2800, 0x8800).unwrap();
    assert_eq!(x.ranges(), &[(0x1000, 0xA000)]);
}

#[test]
fn too_many_disjoint_exclusions_are_refused() {
    let mut x = Exclusions::new();
    for i in 0..EXCLUSIONS as u64 {
        x.add(i * 0x2000, i * 0x2000 + 0x1000).unwrap();
    }
    assert_eq!(x.add(u64::MAX - 0x1000, u64::MAX), Err(Error::Exhausted));
    // Une plage qui fusionne passe encore.
    assert_eq!(x.add(0x1000, 0x2000), Ok(()));
}
