use std::vec::Vec;

use crate::{
    CR4_LA57, FrameAllocator, LOWER_HALF_ENTRIES, MapError, Mapper, PageFlags, PageSize, PhysAddr,
    Table, TableAccess, VirtAddr, clear_lower_half, lower_half_is_clear, root_from_cr3,
    uses_five_level_paging, visit_tables,
};

/// Double de test (accès aux tables) : la trame `n` vit à l'adresse `n * 4096`.
/// La trame 0 est la racine, déjà à zéro ; les autres sont initialement « sales »
/// pour vérifier que le `Mapper` remet à zéro les tables qu'il alloue.
struct Arena {
    tables: Vec<Table>,
    allocated: usize,
}

impl Arena {
    fn new(frames: usize) -> Self {
        let mut tables = std::vec![[0xDEAD_BEEF; 512]; frames];
        tables[0] = [0; 512];
        Self {
            tables,
            allocated: 0,
        }
    }
}

impl TableAccess for Arena {
    fn table(&mut self, frame: PhysAddr) -> &mut Table {
        &mut self.tables[(frame.as_u64() / 4096) as usize]
    }
}

/// Allocateur séquentiel (séparé de `Arena` : le `Mapper` emprunte les deux
/// en même temps). La trame 0 est réservée à la racine.
struct Counter {
    next: usize,
    limit: usize,
}

impl Counter {
    /// Nombre de tables allouées en plus de la racine.
    fn allocated(&self) -> usize {
        self.next - 1
    }
}

impl FrameAllocator for Counter {
    fn allocate_frame(&mut self) -> Option<PhysAddr> {
        if self.next >= self.limit {
            return None;
        }
        let frame = self.next;
        self.next += 1;
        Some(PhysAddr::new(frame as u64 * 4096))
    }
}

const ROOT: PhysAddr = PhysAddr::new(0);
const RX: PageFlags = PageFlags {
    writable: false,
    executable: true,
    user: false,
    global: false,
};
const RW: PageFlags = PageFlags {
    writable: true,
    executable: false,
    user: false,
    global: false,
};
const KERNEL: u64 = 0xFFFF_FFFF_8000_0000;

fn va(a: u64) -> VirtAddr {
    VirtAddr::new(a).unwrap()
}

/// Exécute `f` avec un `Mapper` sur `frames` trames (racine comprise) ;
/// rend les tables et le nombre de tables allouées.
fn with_mapper(frames: usize, f: impl FnOnce(&mut Mapper<'_, Counter, Arena>)) -> Arena {
    let mut access = Arena::new(frames);
    let mut alloc = Counter {
        next: 1,
        limit: frames,
    };
    let mut mapper = Mapper::new(ROOT, &mut alloc, &mut access);
    f(&mut mapper);
    let allocated = alloc.allocated();
    access.allocated = allocated;
    access
}

#[test]
fn virt_addr_rejects_non_canonical() {
    assert!(VirtAddr::new(0x0000_8000_0000_0000).is_err());
    assert!(VirtAddr::new(0x0000_7FFF_FFFF_FFFF).is_ok());
    assert!(VirtAddr::new(0xFFFF_8000_0000_0000).is_ok());
    assert!(VirtAddr::new(0xFFFF_7FFF_FFFF_FFFF).is_err());
}

#[test]
fn map_4k_then_translate_returns_same_frame_and_flags() {
    with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
        assert_eq!(
            m.translate(va(KERNEL)),
            Some((PhysAddr::new(0x20_0000), RX))
        );
    });
}

#[test]
fn translate_adds_the_offset_within_the_page() {
    with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
        let (phys, _) = m.translate(va(KERNEL + 0x123)).unwrap();
        assert_eq!(phys, PhysAddr::new(0x20_0123));
    });
}

#[test]
fn translate_through_2m_mapping_adds_the_offset() {
    with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x40_0000), PageSize::Size2M, RW)
            .unwrap();
        let (phys, flags) = m.translate(va(KERNEL + 0x1_2345)).unwrap();
        assert_eq!(phys, PhysAddr::new(0x41_2345));
        assert_eq!(flags, RW);
    });
}

#[test]
fn map_2m_uses_three_levels_only() {
    let arena = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x40_0000), PageSize::Size2M, RW)
            .unwrap();
    });
    assert_eq!(arena.allocated, 2);
}

#[test]
fn map_4k_allocates_three_intermediate_tables() {
    let arena = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
    });
    assert_eq!(arena.allocated, 3);
}

#[test]
fn non_executable_sets_bit_63() {
    let arena = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RW)
            .unwrap();
        m.map(
            va(KERNEL + 0x1000),
            PhysAddr::new(0x21_0000),
            PageSize::Size4K,
            RX,
        )
        .unwrap();
    });
    // Racine → PDPT (1) → PD (2) → PT (3) ; indices 0 et 1 dans la table de pages.
    let pt = &arena.tables[3];
    assert_ne!(pt[0] & (1 << 63), 0, "la page RW doit être NX");
    assert_ne!(pt[0] & 0b10, 0, "la page RW est inscriptible");
    assert_eq!(pt[1] & (1 << 63), 0, "la page RX n'est pas NX");
    assert_eq!(pt[1] & 0b10, 0, "la page RX n'est pas inscriptible");
    assert_eq!(pt[0] & 1, 1, "présente");
}

#[test]
fn map_rejects_writable_executable() {
    let flags = PageFlags {
        writable: true,
        executable: true,
        user: false,
        global: false,
    };
    let arena = with_mapper(8, |m| {
        let r = m.map(
            va(KERNEL),
            PhysAddr::new(0x20_0000),
            PageSize::Size4K,
            flags,
        );
        assert_eq!(r, Err(MapError::WritableExecutable));
    });
    assert_eq!(arena.allocated, 0);
}

#[test]
fn map_rejects_misaligned_addresses() {
    let arena = with_mapper(8, |m| {
        let r = m.map(
            va(KERNEL + 0x10),
            PhysAddr::new(0x20_0000),
            PageSize::Size4K,
            RX,
        );
        assert_eq!(r, Err(MapError::Misaligned));
        let r = m.map(va(KERNEL), PhysAddr::new(0x20_0010), PageSize::Size4K, RX);
        assert_eq!(r, Err(MapError::Misaligned));
        let r = m.map(
            va(KERNEL + 0x1000),
            PhysAddr::new(0x20_0000),
            PageSize::Size2M,
            RX,
        );
        assert_eq!(r, Err(MapError::Misaligned));
        let r = m.map(va(KERNEL), PhysAddr::new(0x20_1000), PageSize::Size2M, RX);
        assert_eq!(r, Err(MapError::Misaligned));
    });
    assert_eq!(arena.allocated, 0);
}

#[test]
fn map_twice_is_already_mapped() {
    with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
        let r = m.map(va(KERNEL), PhysAddr::new(0x30_0000), PageSize::Size4K, RX);
        assert_eq!(r, Err(MapError::AlreadyMapped));
    });
}

#[test]
fn huge_page_conflicts_are_already_mapped() {
    with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x40_0000), PageSize::Size2M, RW)
            .unwrap();
        // Une page 4K sous une page 2M existante.
        let r = m.map(
            va(KERNEL + 0x1000),
            PhysAddr::new(0x20_0000),
            PageSize::Size4K,
            RX,
        );
        assert_eq!(r, Err(MapError::AlreadyMapped));
    });
    with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
        // Une page 2M par-dessus une table de pages existante.
        let r = m.map(va(KERNEL), PhysAddr::new(0x40_0000), PageSize::Size2M, RW);
        assert_eq!(r, Err(MapError::AlreadyMapped));
    });
}

#[test]
fn map_reports_out_of_frames() {
    with_mapper(1, |m| {
        let r = m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX);
        assert_eq!(r, Err(MapError::OutOfFrames));
    });
}

#[test]
fn map_range_covers_every_page() {
    with_mapper(8, |m| {
        let len = 3 * 0x20_0000;
        m.map_range(
            va(KERNEL),
            PhysAddr::new(0x4000_0000),
            len,
            PageSize::Size2M,
            RW,
        )
        .unwrap();
        for i in 0..3u64 {
            let off = i * 0x20_0000;
            let (phys, _) = m.translate(va(KERNEL + off + 0x10)).unwrap();
            assert_eq!(phys, PhysAddr::new(0x4000_0000 + off + 0x10));
        }
        assert_eq!(m.translate(va(KERNEL + len)), None);
    });
}

#[test]
fn map_range_rejects_unaligned_len_and_accepts_zero() {
    with_mapper(8, |m| {
        let r = m.map_range(
            va(KERNEL),
            PhysAddr::new(0x20_0000),
            0x1800,
            PageSize::Size4K,
            RX,
        );
        assert_eq!(r, Err(MapError::Misaligned));
        let r = m.map_range(
            va(KERNEL),
            PhysAddr::new(0x20_0000),
            0,
            PageSize::Size4K,
            RX,
        );
        assert_eq!(r, Ok(()));
    });
}

#[test]
fn map_range_rejects_wrapping_ranges() {
    with_mapper(8, |m| {
        let r = m.map_range(
            va(0xFFFF_FFFF_FFFF_F000),
            PhysAddr::new(0x20_0000),
            0x2000,
            PageSize::Size4K,
            RX,
        );
        assert_eq!(r, Err(MapError::Misaligned));
        let r = m.map_range(
            va(KERNEL),
            PhysAddr::new(u64::MAX - 0xFFF),
            0x2000,
            PageSize::Size4K,
            RX,
        );
        assert_eq!(r, Err(MapError::Misaligned));
    });
}

#[test]
fn user_flag_propagates_to_intermediate_entries() {
    let flags = PageFlags {
        writable: false,
        executable: false,
        user: true,
        global: false,
    };
    let arena = with_mapper(8, |m| {
        m.map(
            va(0x1000),
            PhysAddr::new(0x20_0000),
            PageSize::Size4K,
            flags,
        )
        .unwrap();
        assert_eq!(m.translate(va(0x1000)).unwrap().1, flags);
    });
    for (table, index) in [(0usize, 0usize), (1, 0), (2, 0)] {
        assert_ne!(arena.tables[table][index] & 0b100, 0, "niveau {table}");
    }
    // Une projection sans bit utilisateur n'en pose pas sur ses tables.
    let arena = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
    });
    assert_eq!(arena.tables[0][511] & 0b100, 0);
}

#[test]
fn translate_of_unmapped_is_none() {
    with_mapper(8, |m| {
        assert_eq!(m.translate(va(KERNEL)), None);
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
        assert_eq!(m.translate(va(KERNEL + 0x1000)), None);
    });
}

#[test]
fn raw_entries_match_the_x86_64_layout() {
    let rw = PageFlags {
        writable: true,
        executable: false,
        user: false,
        global: false,
    };
    // Racine → PDPT (trame 1) → PD (trame 2) → PT (trame 3), chaque fois à l'indice 1.
    let arena = with_mapper(8, |m| {
        m.map(
            va(0x0000_0080_4020_1000),
            PhysAddr::new(0x30_0000),
            PageSize::Size4K,
            rw,
        )
        .unwrap();
    });
    assert_eq!(arena.tables[0][1], 0x1000 | 0x3, "PML4[1] -> PDPT");
    assert_eq!(arena.tables[1][1], 0x2000 | 0x3, "PDPT[1] -> PD");
    assert_eq!(arena.tables[2][1], 0x3000 | 0x3, "PD[1] -> PT");
    assert_eq!(arena.tables[3][1], 0x8000_0000_0030_0003, "PT[1] : feuille");

    // Page de 2 Mio : présente (0), grande (7), globale (8), sans NX.
    let rx_global = PageFlags {
        writable: false,
        executable: true,
        user: false,
        global: true,
    };
    let arena = with_mapper(8, |m| {
        m.map(
            va(KERNEL),
            PhysAddr::new(0x40_0000),
            PageSize::Size2M,
            rx_global,
        )
        .unwrap();
    });
    // KERNEL : indice PD 0 dans la trame 2.
    assert_eq!(
        arena.tables[2][0], 0x0000_0000_0040_0181,
        "PD : feuille 2 Mio"
    );
}

#[test]
fn five_level_paging_is_detected_from_cr4_la57() {
    assert_eq!(CR4_LA57, 1 << 12);
    assert!(uses_five_level_paging(CR4_LA57));
    assert!(uses_five_level_paging(CR4_LA57 | 0x20 | (1 << 7)));
    assert!(!uses_five_level_paging(0));
    // PAE (bit 5) et PGE (bit 7) seuls : 4 niveaux.
    assert!(!uses_five_level_paging(0x20 | (1 << 7)));
}

#[test]
fn root_from_cr3_keeps_only_the_table_address() {
    // PCD (bit 4), PWT (bit 3) et un PCID (bits 0..=11) sont ignorés.
    assert_eq!(
        root_from_cr3(0x0000_0000_0123_4018),
        PhysAddr::new(0x0123_4000)
    );
    assert_eq!(root_from_cr3(0x8000_0000_0000_0FFF), PhysAddr::new(0));
    assert_eq!(
        root_from_cr3(u64::MAX),
        PhysAddr::new(0x000F_FFFF_FFFF_F000)
    );
}

#[test]
fn clearing_the_lower_half_keeps_the_upper_half() {
    let mut root: Table = [0x1003; 512];
    assert!(!lower_half_is_clear(&root));
    clear_lower_half(&mut root);
    assert_eq!(LOWER_HALF_ENTRIES, 256);
    assert!(root[..256].iter().all(|e| *e == 0));
    assert!(root[256..].iter().all(|e| *e == 0x1003));
    assert!(lower_half_is_clear(&root));
}

#[test]
fn a_single_lower_half_entry_is_detected() {
    let mut root: Table = [0; 512];
    root[511] = 0x2003;
    assert!(lower_half_is_clear(&root), "la moitié haute ne compte pas");
    root[255] = 1;
    assert!(!lower_half_is_clear(&root));
    root[255] = 0;
    root[0] = 0x8000_0000_0000_0000;
    assert!(!lower_half_is_clear(&root), "toute valeur non nulle compte");
}

#[test]
fn map_errors_have_short_english_texts() {
    use std::string::ToString;
    assert_eq!(
        MapError::OutOfFrames.to_string(),
        "out of page-table frames"
    );
    assert_eq!(MapError::AlreadyMapped.to_string(), "page already mapped");
    assert_eq!(
        MapError::Misaligned.to_string(),
        "misaligned or out-of-range address"
    );
    assert_eq!(
        MapError::WritableExecutable.to_string(),
        "writable and executable page"
    );
}

#[test]
fn visit_tables_finds_every_table_of_the_upper_half_children_first() {
    const UPPER: u64 = 0xFFFF_8000_0000_0000;
    let mut arena = with_mapper(16, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x40_0000), PageSize::Size4K, RX)
            .unwrap();
        m.map(
            va(KERNEL + 0x20_0000),
            PhysAddr::new(0x40_1000),
            PageSize::Size4K,
            RW,
        )
        .unwrap();
        m.map(va(UPPER), PhysAddr::new(0), PageSize::Size2M, RW)
            .unwrap();
    });
    // Moitié basse « du firmware » : une table hors du compte du `Mapper`.
    arena.tables[0][0] = (15 * 4096) | 1;
    let allocated = arena.allocated;
    let mut visited = Vec::new();
    visit_tables(&mut arena, ROOT, LOWER_HALF_ENTRIES..512, &mut |frame| {
        visited.push(frame.as_u64() / 4096)
    });
    let mut sorted = visited.clone();
    sorted.sort_unstable();
    let expected: Vec<u64> = (1..=allocated as u64).collect();
    assert_eq!(sorted, expected, "chaque table allouée, une seule fois");
    // Chaque table est visitée après les tables qu'elle désigne (les
    // feuilles désignent des trames hors de l'arène : aucune confusion).
    let position = |f: u64| visited.iter().position(|v| *v == f).unwrap();
    for parent in &visited {
        for entry in arena.tables[*parent as usize] {
            let child = (entry & 0x000F_FFFF_FFFF_F000) / 4096;
            let is_table = entry & 1 != 0 && entry & (1 << 7) == 0 && visited.contains(&child);
            if is_table {
                assert!(position(child) < position(*parent));
            }
        }
    }
}

#[test]
fn visit_tables_does_not_follow_leaves() {
    let mut arena = with_mapper(8, |m| {
        // Feuilles 4 Kio et 2 Mio qui désignent des trames « de table ».
        m.map(va(KERNEL), PhysAddr::new(5 * 4096), PageSize::Size4K, RX)
            .unwrap();
        m.map(
            va(KERNEL + 0x20_0000),
            PhysAddr::new(0),
            PageSize::Size2M,
            RW,
        )
        .unwrap();
    });
    let mut visited = Vec::new();
    visit_tables(&mut arena, ROOT, LOWER_HALF_ENTRIES..512, &mut |frame| {
        visited.push(frame.as_u64() / 4096)
    });
    visited.sort_unstable();
    assert_eq!(visited, [1, 2, 3], "PDPT, PD, PT ; ni trame 5 ni trame 0");
}
