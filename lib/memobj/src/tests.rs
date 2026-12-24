extern crate std;

use std::collections::BTreeSet;
use std::vec::Vec;

use basalte_slab::sim::SimMachine;
use basalte_slab::{FrameSource, PhysMem};

use super::*;

#[test]
fn kinds_are_numbered() {
    for (k, n) in [
        (Kind::Anonymous, 0),
        (Kind::Window, 1),
        (Kind::Arena, 2),
        (Kind::Device, 3),
        (Kind::ReadOnlyRam, 4),
        (Kind::DeviceRoot, 5),
        (Kind::Pinned, 6),
        (Kind::Lent, 7),
    ] {
        assert_eq!(k as u64, n);
        assert_eq!(Kind::from_u64(n), Some(k));
    }
    assert_eq!(Kind::from_u64(8), None);
}

#[test]
fn the_device_root_only_derives_and_its_derivations_never_execute_nor_dma() {
    // La poignée de la racine : dériver et déléguer, rien d'autre.
    assert_eq!(
        DEVICE_ROOT_RIGHTS,
        Rights::DUPLICATE | Rights::TRANSFER | Rights::MANAGE
    );
    assert!(!DEVICE_ROOT_RIGHTS.contains(Rights::MAP));
    assert!(!DEVICE_ROOT_RIGHTS.contains(Rights::READ));
    assert!(!DEVICE_ROOT_RIGHTS.contains(Rights::WRITE));
    // Ce qu'une dérivée de la racine peut recevoir.
    assert_eq!(
        DEVICE_RIGHTS,
        Rights::READ
            | Rights::WRITE
            | Rights::MAP
            | Rights::DUPLICATE
            | Rights::TRANSFER
            | Rights::MANAGE
    );
    assert!(!DEVICE_RIGHTS.contains(Rights::EXECUTE));
    assert!(!DEVICE_RIGHTS.contains(Rights::DMA));
    // Modes de cache d'une dérivée de la racine : ceux d'un périphérique.
    assert_eq!(
        cache_for(Kind::DeviceRoot, Cache::Uncached, 0),
        Ok(Cache::Uncached)
    );
    assert_eq!(
        cache_for(Kind::DeviceRoot, Cache::Uncached, 1),
        Ok(Cache::WriteCombining)
    );
    assert_eq!(
        cache_for(Kind::DeviceRoot, Cache::Uncached, 2),
        Err(Error::InvalidArgument)
    );
}

#[test]
fn write_combining_is_for_device_memory_only() {
    use Cache::{Uncached, WriteBack, WriteCombining};
    // Une plage de périphérique garde le mode de sa source (0.37.0).
    assert_eq!(cache_for(Kind::Device, Uncached, 0), Ok(Uncached));
    assert_eq!(
        cache_for(Kind::Device, WriteCombining, 0),
        Ok(WriteCombining)
    );
    assert_eq!(
        cache_for(Kind::Device, WriteCombining, 1),
        Ok(WriteCombining)
    );
    assert_eq!(
        cache_for(Kind::Device, Uncached, 1),
        Err(Error::AccessDenied)
    );
    for inherited in [Uncached, WriteCombining] {
        assert_eq!(
            cache_for(Kind::Device, inherited, 2),
            Err(Error::InvalidArgument)
        );
    }
    for kind in [
        Kind::Anonymous,
        Kind::Window,
        Kind::Arena,
        Kind::Pinned,
        Kind::ReadOnlyRam,
    ] {
        assert_eq!(cache_for(kind, WriteBack, 0), Ok(WriteBack), "{kind:?}");
        assert_eq!(
            cache_for(kind, WriteBack, 1),
            Err(Error::InvalidArgument),
            "{kind:?}"
        );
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

/// Libère l'arbre pas à pas : chaque pas rend au plus `height + 1`
/// trames ; rend (pas, pages vues par `leaf`).
fn free_by_steps(m: &mut SimMachine, root: u64, h: u32) -> (u64, Vec<u64>) {
    let (mut cursor, mut steps, mut seen) = (Some(0), 0, Vec::new());
    while let Some(c) = cursor {
        let before = m.free_frames();
        cursor = free_step(m, root, h, c, |_, frame| seen.push(frame));
        assert!(m.free_frames() - before <= h as usize + 1, "pas {steps}");
        assert!(cursor.is_none_or(|n| n > c), "le curseur avance");
        assert!(steps < 1 << 16, "la libération finit");
        steps += 1;
    }
    (steps, seen)
}

/// La mort d'une mémoire se fait par pas bornés (jalon 1.5) : chaque pas
/// rend une page (et les nœuds qu'elle vide) ou saute un sous-arbre vide
/// d'un coup ; au bout, tout est rendu, racine vidée.
#[test]
fn freeing_by_steps_returns_everything_in_bounded_steps_and_skips_empty_subtrees() {
    for pages in [1, 2, 600, 512 * 512 + 1] {
        let mut m = SimMachine::new(64);
        let before = m.free_frames();
        let (root, h) = tree(&mut m, pages);
        let picked: Vec<u64> = [0, 5, 511, 512, pages / 2, pages - 1]
            .into_iter()
            .filter(|&i| i < pages)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut frames = Vec::new();
        for &i in &picked {
            frames.push(back(&mut m, root, h, i).unwrap());
        }
        let (steps, seen) = free_by_steps(&mut m, root, h);
        assert_eq!(seen, frames, "{pages} pages : chaque page vue une fois");
        assert_eq!(m.read(root), 0);
        assert_eq!(m.free_frames(), before - 1, "{pages} pages : tout rendu");
        // Une page par pas, plus un saut par sous-arbre vide de chaque
        // nœud traversé.
        assert!(
            steps <= picked.len() as u64 * (1 + 512 * u64::from(h)),
            "{steps} pas"
        );
    }
    // Arbre vide : rien à faire.
    let mut m = SimMachine::new(8);
    let (root, h) = tree(&mut m, 600);
    assert_eq!(free_step(&mut m, root, h, 0, |_, _| panic!()), None);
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

#[test]
fn an_access_needs_read_and_may_write_or_execute() {
    use basalte_abi::{ACCESS_EXECUTE as X, ACCESS_READ as R, ACCESS_WRITE as W};
    assert_eq!(check_access(R), Ok(()));
    assert_eq!(check_access(R | W), Ok(()));
    assert_eq!(check_access(0), Err(Error::InvalidArgument));
    assert_eq!(check_access(W), Err(Error::InvalidArgument));
    assert_eq!(check_access(R | 8), Err(Error::InvalidArgument));
    assert_eq!(check_access(R | X), Ok(()));
    // W^X (audit 0.28.0, A1).
    assert_eq!(check_access(R | W | X), Err(Error::InvalidArgument));
    assert_eq!(check_access(X), Err(Error::InvalidArgument));
    assert_eq!(rights_of_access(R), basalte_abi::Rights::READ);
    assert_eq!(
        rights_of_access(R | W),
        basalte_abi::Rights::READ | basalte_abi::Rights::WRITE
    );
}

#[test]
fn a_user_page_entry_is_present_user_executable_only_when_asked_and_carries_its_cache_mode() {
    use basalte_abi::{ACCESS_EXECUTE as X, ACCESS_READ as R, ACCESS_WRITE as W};
    let f = 0x1234_5000;
    // P (0), U (2) toujours ; W (1) et NX (63) selon l'accès.
    assert_eq!(pte(f, R, Cache::WriteBack), f | 1 | 4 | 1 << 63);
    assert_eq!(pte(f, R | W, Cache::WriteBack), f | 1 | 2 | 4 | 1 << 63);
    // Exécutable : sans NX (le sceau de `basalte-cap` exclut W et X ensemble).
    assert_eq!(pte(f, R | X, Cache::WriteBack), f | 1 | 4);
    // UC : PCD (4) et PWT (3), entrée 3 de la PAT.
    assert_eq!(pte(f, R, Cache::Uncached), f | 1 | 4 | 8 | 16 | 1 << 63);
    // WC : bit PAT d'une entrée de 4 Kio (7), entrée 4 de la PAT.
    assert_eq!(pte(f, R, Cache::WriteCombining), f | 1 | 4 | 128 | 1 << 63);
    // L'adresse est masquée à ce qu'une entrée peut désigner.
    assert_eq!(
        pte(u64::MAX, R, Cache::WriteBack) & PTE_ADDRESS,
        PTE_ADDRESS
    );
    assert_eq!(frame_of(pte(f, R | W, Cache::Uncached)), f);
    assert_eq!(
        cache_of(pte(f, R, Cache::WriteCombining)),
        Cache::WriteCombining
    );
    assert_eq!(cache_of(pte(f, R, Cache::Uncached)), Cache::Uncached);
    assert_eq!(cache_of(pte(f, R, Cache::WriteBack)), Cache::WriteBack);
}

#[test]
fn a_user_range_is_aligned_inside_the_user_half_without_overflow() {
    use basalte_abi::{USER_END, USER_START};
    assert_eq!(user_range(USER_START, 1), Ok(USER_START + 4096));
    assert_eq!(user_range(USER_END - 4096, 1), Ok(USER_END));
    assert_eq!(user_range(USER_END - 4096, 2), Err(Error::InvalidArgument));
    assert_eq!(
        user_range(USER_START - 4096, 1),
        Err(Error::InvalidArgument)
    );
    assert_eq!(user_range(USER_START + 1, 1), Err(Error::InvalidArgument));
    assert_eq!(user_range(USER_START, 0), Err(Error::InvalidArgument));
    let max = basalte_abi::MAX_MAP_PAGES;
    assert_eq!(user_range(USER_START, max), Ok(USER_START + max * 4096));
    // Sans borne de longueur (jalon 1.5) : le travail est borné par appel,
    // pas la plage.
    assert_eq!(
        user_range(USER_START, max + 1),
        Ok(USER_START + (max + 1) * 4096)
    );
    let all = (USER_END - USER_START) / 4096;
    assert_eq!(user_range(USER_START, all), Ok(USER_END));
    assert_eq!(
        user_range(USER_START, u64::MAX / 4096),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        user_range(USER_START, u64::MAX),
        Err(Error::InvalidArgument)
    );
}

// ---- Soustraction de plages (ECAM tirée de la mémoire réservée) ----

#[test]
fn a_range_without_holes_is_itself() {
    let parts: Vec<_> = without(0x1000, 0x5000, &[]).collect();
    assert_eq!(parts, [(0x1000, 0x5000)]);
    assert_eq!(without(5, 5, &[]).count(), 0);
}

#[test]
fn the_ecam_of_q35_removes_the_whole_reserved_region() {
    // OVMF : `EfiReservedMemoryType` de 0xE0000000 à 0xF0000000, la MCFG
    // désigne exactement cette plage.
    let ecam = [(0xe000_0000, 0xf000_0000)];
    assert_eq!(without(0xe000_0000, 0xf000_0000, &ecam).count(), 0);
    // La mémoire vive réservée, ailleurs, reste entière.
    let parts: Vec<_> = without(0x0fdd_a000, 0x0fe5_a000, &ecam).collect();
    assert_eq!(parts, [(0x0fdd_a000, 0x0fe5_a000)]);
}

#[test]
fn holes_cut_a_range_in_order_whatever_their_order() {
    let holes = [(70, 80), (10, 20), (15, 30), (95, 200), (0, 5)];
    let parts: Vec<_> = without(0, 100, &holes).collect();
    assert_eq!(parts, [(5, 10), (30, 70), (80, 95)]);
}

#[test]
fn subtraction_agrees_with_a_point_by_point_model() {
    // Toutes les plages et trous sur un petit domaine, comparés point par
    // point : un point est rendu si et seulement s'il est dans la plage et
    // hors de tout trou ; les morceaux rendus sont triés, disjoints, non
    // vides et non contigus.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let rounds = if cfg!(miri) { 40 } else { 4000 };
    for _ in 0..rounds {
        let (a, b) = (next(40), next(40));
        let (start, end) = (a.min(b), a.max(b));
        let holes: Vec<(u64, u64)> = (0..next(4))
            .map(|_| {
                let (x, y) = (next(40), next(40));
                (x.min(y), x.max(y))
            })
            .collect();
        let parts: Vec<_> = without(start, end, &holes).collect();
        for p in 0..40 {
            let kept = start <= p && p < end && !holes.iter().any(|&(s, e)| s <= p && p < e);
            let given = parts.iter().any(|&(s, e)| s <= p && p < e);
            assert_eq!(kept, given, "{start}..{end} {holes:?} {parts:?} {p}");
        }
        for w in parts.windows(2) {
            assert!(w[0].1 < w[1].0, "{parts:?}");
        }
        assert!(parts.iter().all(|&(s, e)| s < e));
    }
}
