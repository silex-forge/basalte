use std::vec::Vec;

use basalte_arch::{ADDR_MASK, PAGE_SIZE};

use crate::{
    AliasError, CPUID_EXTENDED_FEATURES, CPUID_NX, CR4_LA57, FrameAllocator, KernelMapRefusal,
    KernelRange, LOWER_HALF_ENTRIES, MapError, MapFailure, Mapper, PageFlags, PageSize, PhysAddr,
    ProtectError, Table, TableAccess, Translation, UnmapError, VirtAddr, check_physmap_alias,
    check_physmap_aliases, check_reachable_by_kernel, check_stack_guard, clear_lower_half,
    kernel_map_refusal, lower_half_is_clear, pages_touching, range_is_mapped, range_is_writable,
    root_from_cr3, set_page_writable, split_large_page, supports_no_execute,
    top_level_entry_present, translate, unmap, uses_five_level_paging, visit_tables,
};

/// Double de test (accès aux tables) : la trame `n` vit à l'adresse `n * PAGE_SIZE`.
/// La trame 0 est la racine, déjà à zéro ; les autres sont initialement « sales »
/// pour vérifier que le `Mapper` remet à zéro les tables qu'il alloue.
struct Arena {
    tables: Vec<Table>,
}

impl Arena {
    fn new(frames: usize) -> Self {
        let mut tables = std::vec![[0xDEAD_BEEF; 512]; frames];
        tables[0] = [0; 512];
        Self { tables }
    }
}

impl Arena {
    fn table(&mut self, frame: PhysAddr) -> &mut Table {
        &mut self.tables[(frame.as_u64() / PAGE_SIZE) as usize]
    }
}

impl TableAccess for Arena {
    fn read(&mut self, frame: PhysAddr, index: usize) -> u64 {
        self.table(frame)[index]
    }

    fn write(&mut self, frame: PhysAddr, index: usize, value: u64) {
        self.table(frame)[index] = value;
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
        Some(PhysAddr::new(frame as u64 * PAGE_SIZE))
    }
}

const ROOT: PhysAddr = PhysAddr::new(0);
const RX: PageFlags = PageFlags {
    writable: false,
    executable: true,
    user: false,
    global: false,
    uncached: false,
};
const RW: PageFlags = PageFlags {
    writable: true,
    executable: false,
    user: false,
    global: false,
    uncached: false,
};
const KERNEL: u64 = 0xFFFF_FFFF_8000_0000;

fn va(a: u64) -> VirtAddr {
    VirtAddr::new(a).unwrap()
}

/// Exécute `f` avec un `Mapper` sur `frames` trames (racine comprise) ;
/// rend les tables et le nombre de tables allouées en plus de la racine.
fn with_mapper(frames: usize, f: impl FnOnce(&mut Mapper<'_, Counter, Arena>)) -> (Arena, usize) {
    let mut access = Arena::new(frames);
    let mut alloc = Counter {
        next: 1,
        limit: frames,
    };
    let mut mapper = Mapper::new(ROOT, &mut alloc, &mut access);
    f(&mut mapper);
    (access, alloc.allocated())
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
            Some(Translation {
                phys: PhysAddr::new(0x20_0000),
                size: PageSize::Size4K,
                flags: RX,
            })
        );
    });
}

#[test]
fn translate_adds_the_offset_within_the_page() {
    with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
        let t = m.translate(va(KERNEL + 0x123)).unwrap();
        assert_eq!(t.phys, PhysAddr::new(0x20_0123));
    });
}

#[test]
fn translate_through_2m_mapping_adds_the_offset() {
    with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x40_0000), PageSize::Size2M, RW)
            .unwrap();
        let t = m.translate(va(KERNEL + 0x1_2345)).unwrap();
        assert_eq!(t.phys, PhysAddr::new(0x41_2345));
        assert_eq!(t.size, PageSize::Size2M);
        assert_eq!(t.flags, RW);
    });
}

#[test]
fn map_2m_uses_three_levels_only() {
    let (_, allocated) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x40_0000), PageSize::Size2M, RW)
            .unwrap();
    });
    assert_eq!(allocated, 2);
}

#[test]
fn map_4k_allocates_three_intermediate_tables() {
    let (_, allocated) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
    });
    assert_eq!(allocated, 3);
}

#[test]
fn non_executable_sets_bit_63() {
    let (arena, _) = with_mapper(8, |m| {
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
        uncached: false,
    };
    let (_, allocated) = with_mapper(8, |m| {
        let r = m.map(
            va(KERNEL),
            PhysAddr::new(0x20_0000),
            PageSize::Size4K,
            flags,
        );
        assert_eq!(r, Err(MapError::WritableExecutable));
    });
    assert_eq!(allocated, 0);
}

#[test]
fn map_rejects_misaligned_addresses() {
    let (_, allocated) = with_mapper(8, |m| {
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
    assert_eq!(allocated, 0);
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
            let phys = m.translate(va(KERNEL + off + 0x10)).unwrap().phys;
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
fn map_range_rejects_a_virtual_range_that_wraps_past_the_end() {
    // Dernière page au-delà de 2^64 : refusée avant toute projection.
    let (_, allocated) = with_mapper(8, |m| {
        let r = m.map_range(
            va(0xFFFF_FFFF_FFFF_E000),
            PhysAddr::new(0x20_0000),
            0x3000,
            PageSize::Size4K,
            RW,
        );
        assert_eq!(r, Err(MapError::Misaligned));
        assert_eq!(m.translate(va(0xFFFF_FFFF_FFFF_E000)), None);
    });
    assert_eq!(allocated, 0);
}

#[test]
fn map_range_rejects_a_range_crossing_the_canonical_hole_up_front() {
    // Début dans la moitié basse, dernière page dans la moitié haute :
    // toutes deux canoniques, mais le trou est entre elles.
    let start = 0x0000_7FFF_FFFF_F000;
    let len = 0xFFFF_8000_0000_0000 - start + 0x1000;
    let (_, allocated) = with_mapper(8, |m| {
        let r = m.map_range(va(start), PhysAddr::new(0), len, PageSize::Size4K, RW);
        assert_eq!(r, Err(MapError::Misaligned));
        assert_eq!(m.translate(va(start)), None);
    });
    assert_eq!(allocated, 0, "rien n'a été projeté avant le refus");
}

#[test]
fn map_range_accepts_a_range_ending_exactly_at_the_end_of_the_lower_half() {
    // Dernière page à 0x0000_7FFF_FFFF_F000 : la plage finit pile sur le
    // trou canonique, sans y entrer.
    let last = 0x0000_7FFF_FFFF_F000;
    with_mapper(8, |m| {
        let r = m.map_range(
            va(last - 0x1000),
            PhysAddr::new(0x5000),
            0x2000,
            PageSize::Size4K,
            RW,
        );
        assert_eq!(r, Ok(()));
        assert_eq!(m.translate(va(last)).unwrap().phys, PhysAddr::new(0x6000));
        assert_eq!(
            m.translate(va(last + 0xFFF)).unwrap().phys,
            PhysAddr::new(0x6FFF)
        );
    });
}

#[test]
fn map_range_accepts_a_range_ending_exactly_at_the_top_of_the_address_space() {
    // Dernière page de 4 Kio à 0xFFFF_FFFF_FFFF_F000 : fin à 2^64, que la
    // vérification calcule sans débordement.
    let top = 0xFFFF_FFFF_FFFF_F000;
    with_mapper(8, |m| {
        let r = m.map_range(
            va(top - 0x1000),
            PhysAddr::new(0x5000),
            0x2000,
            PageSize::Size4K,
            RW,
        );
        assert_eq!(r, Ok(()));
        assert_eq!(
            m.translate(va(u64::MAX)).unwrap().phys,
            PhysAddr::new(0x6FFF)
        );
    });
    // De même avec une page de 2 Mio.
    let top_2m = 0xFFFF_FFFF_FFE0_0000;
    with_mapper(8, |m| {
        let r = m.map_range(
            va(top_2m),
            PhysAddr::new(0x20_0000),
            0x20_0000,
            PageSize::Size2M,
            RW,
        );
        assert_eq!(r, Ok(()));
        assert_eq!(
            m.translate(va(u64::MAX)).unwrap().phys,
            PhysAddr::new(0x3F_FFFF)
        );
    });
}

#[test]
fn a_physical_address_at_or_above_2_pow_52_is_refused() {
    const LIMIT: u64 = 1 << 52;
    with_mapper(8, |m| {
        for (phys, size) in [
            (LIMIT, PageSize::Size4K),
            (LIMIT, PageSize::Size2M),
            (u64::MAX - 0xFFF, PageSize::Size4K),
        ] {
            assert_eq!(
                m.map(va(KERNEL), PhysAddr::new(phys), size, RW),
                Err(MapError::PhysAddrTooHigh),
                "{phys:#x}"
            );
        }
        // La plus haute page sous la limite est acceptée.
        m.map(
            va(KERNEL),
            PhysAddr::new(LIMIT - 0x1000),
            PageSize::Size4K,
            RW,
        )
        .unwrap();
        assert_eq!(
            m.translate(va(KERNEL)).unwrap().phys,
            PhysAddr::new(LIMIT - 0x1000)
        );
    });
    // Une plage qui franchit la limite est refusée avant toute projection.
    let (_, allocated) = with_mapper(8, |m| {
        let r = m.map_range(
            va(KERNEL),
            PhysAddr::new(LIMIT - 0x1000),
            0x2000,
            PageSize::Size4K,
            RW,
        );
        assert_eq!(r, Err(MapError::PhysAddrTooHigh));
    });
    assert_eq!(allocated, 0);
}

#[test]
fn user_flag_propagates_to_intermediate_entries() {
    let flags = PageFlags {
        writable: false,
        executable: false,
        user: true,
        global: false,
        uncached: false,
    };
    let (arena, _) = with_mapper(8, |m| {
        m.map(
            va(0x1000),
            PhysAddr::new(0x20_0000),
            PageSize::Size4K,
            flags,
        )
        .unwrap();
        assert_eq!(m.translate(va(0x1000)).unwrap().flags, flags);
    });
    for (table, index) in [(0usize, 0usize), (1, 0), (2, 0)] {
        assert_ne!(arena.tables[table][index] & 0b100, 0, "niveau {table}");
    }
    // Une projection sans bit utilisateur n'en pose pas sur ses tables.
    let (arena, _) = with_mapper(8, |m| {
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
        uncached: false,
    };
    // Racine → PDPT (trame 1) → PD (trame 2) → PT (trame 3), chaque fois à l'indice 1.
    let (arena, _) = with_mapper(8, |m| {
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
        uncached: false,
    };
    let (arena, _) = with_mapper(8, |m| {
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
fn an_uncached_page_sets_pcd_and_pwt_and_reads_back_uncached() {
    // Registres d'un périphérique : inscriptible, non exécutable, non
    // cachable. PWT (bit 3) et PCD (bit 4) choisissent l'entrée 3 de la
    // PAT (SDM vol. 3A, tableau 13-11) ; le bit PAT (7) reste nul.
    let mmio = PageFlags {
        writable: true,
        executable: false,
        user: false,
        global: true,
        uncached: true,
    };
    let (arena, _) = with_mapper(8, |m| {
        m.map(
            va(KERNEL),
            PhysAddr::new(0xFEE0_0000),
            PageSize::Size4K,
            mmio,
        )
        .unwrap();
        assert_eq!(
            m.translate(va(KERNEL)),
            Some(Translation {
                phys: PhysAddr::new(0xFEE0_0000),
                size: PageSize::Size4K,
                flags: mmio,
            })
        );
    });
    assert_eq!(arena.tables[3][0], 0x8000_0000_FEE0_011B, "PT : feuille UC");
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
fn no_execute_support_is_read_from_cpuid_extended_features() {
    assert_eq!(CPUID_EXTENDED_FEATURES, 0x8000_0001);
    assert_eq!(CPUID_NX, 1 << 20);
    assert!(supports_no_execute(0x8000_0001, CPUID_NX));
    assert!(supports_no_execute(0x8000_0008, u32::MAX));
    // Bit 20 absent (XD désactivé dans le micrologiciel) : refus, quels que
    // soient les autres bits (SYSCALL 11, LM 29).
    assert!(!supports_no_execute(0x8000_0008, 0));
    assert!(!supports_no_execute(0x8000_0008, !CPUID_NX));
    assert!(!supports_no_execute(0x8000_0008, (1 << 11) | (1 << 29)));
    // Feuille 0x8000_0001 absente : EDX ne vaut rien, refus même s'il a le
    // bit (valeur d'une autre feuille).
    assert!(!supports_no_execute(0x8000_0000, CPUID_NX));
    assert!(!supports_no_execute(0, u32::MAX));
}

#[test]
fn root_from_cr3_keeps_only_the_table_address() {
    // PCD (bit 4), PWT (bit 3) et un PCID (bits 0..=11) sont ignorés.
    assert_eq!(
        root_from_cr3(0x0000_0000_0123_4018),
        PhysAddr::new(0x0123_4000)
    );
    assert_eq!(root_from_cr3(0x8000_0000_0000_0FFF), PhysAddr::new(0));
    assert_eq!(root_from_cr3(u64::MAX), PhysAddr::new(ADDR_MASK));
}

#[test]
fn clearing_the_lower_half_keeps_the_upper_half() {
    let mut arena = Arena::new(1);
    *arena.table(ROOT) = [0x1003; 512];
    assert!(!lower_half_is_clear(&mut arena, ROOT));
    clear_lower_half(&mut arena, ROOT);
    assert_eq!(LOWER_HALF_ENTRIES, 256);
    let root = *arena.table(ROOT);
    assert!(root[..256].iter().all(|e| *e == 0));
    assert!(root[256..].iter().all(|e| *e == 0x1003));
    assert!(lower_half_is_clear(&mut arena, ROOT));
}

#[test]
fn a_single_lower_half_entry_is_detected() {
    let mut arena = Arena::new(1);
    arena.table(ROOT)[511] = 0x2003;
    assert!(
        lower_half_is_clear(&mut arena, ROOT),
        "la moitié haute ne compte pas"
    );
    arena.table(ROOT)[255] = 1;
    assert!(!lower_half_is_clear(&mut arena, ROOT));
    arena.table(ROOT)[255] = 0;
    arena.table(ROOT)[0] = 0x8000_0000_0000_0000;
    assert!(
        !lower_half_is_clear(&mut arena, ROOT),
        "toute valeur non nulle compte"
    );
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
    assert_eq!(
        MapError::PhysAddrTooHigh.to_string(),
        "physical address beyond 52 bits"
    );
}

#[test]
fn visit_tables_finds_every_table_of_the_upper_half_children_first() {
    const UPPER: u64 = 0xFFFF_8000_0000_0000;
    let (mut arena, allocated) = with_mapper(16, |m| {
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
    arena.tables[0][0] = (15 * PAGE_SIZE) | 1;
    let mut visited = Vec::new();
    visit_tables(&mut arena, ROOT, LOWER_HALF_ENTRIES..512, &mut |frame| {
        visited.push(frame.as_u64() / PAGE_SIZE)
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
            let child = (entry & ADDR_MASK) / PAGE_SIZE;
            let is_table = entry & 1 != 0 && entry & (1 << 7) == 0 && visited.contains(&child);
            if is_table {
                assert!(position(child) < position(*parent));
            }
        }
    }
}

#[test]
fn visit_tables_does_not_follow_leaves() {
    let (mut arena, _) = with_mapper(8, |m| {
        // Feuilles 4 Kio et 2 Mio qui désignent des trames « de table ».
        m.map(
            va(KERNEL),
            PhysAddr::new(5 * PAGE_SIZE),
            PageSize::Size4K,
            RX,
        )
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
        visited.push(frame.as_u64() / PAGE_SIZE)
    });
    visited.sort_unstable();
    assert_eq!(visited, [1, 2, 3], "PDPT, PD, PT ; ni trame 5 ni trame 0");
}

#[test]
fn free_translate_walks_any_root_and_reports_the_leaf_size() {
    let (mut arena, _) = with_mapper(16, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RX)
            .unwrap();
        m.map(
            va(KERNEL + 0x20_0000),
            PhysAddr::new(0x60_0000),
            PageSize::Size2M,
            RW,
        )
        .unwrap();
    });
    let small = translate(&mut arena, ROOT, va(KERNEL + 0x10)).unwrap();
    assert_eq!(small.phys, PhysAddr::new(0x20_0010));
    assert_eq!(small.size, PageSize::Size4K);
    let large = translate(&mut arena, ROOT, va(KERNEL + 0x20_1234)).unwrap();
    assert_eq!(large.phys, PhysAddr::new(0x60_1234));
    assert_eq!(large.size, PageSize::Size2M);
    assert_eq!(translate(&mut arena, ROOT, va(KERNEL + 0x1000)), None);
}

/// Début de la projection physique des tests d'alias.
const PHYS: u64 = 0xFFFF_8000_0000_0000;
/// Trame du noyau des tests d'alias.
const FRAME: u64 = 0x20_0000;

const NX_RO: PageFlags = PageFlags {
    writable: false,
    executable: false,
    user: false,
    global: false,
    uncached: false,
};

/// Noyau projeté à `KERNEL` sur `FRAME` (droits `kernel`), alias posé à
/// `PHYS + alias_phys` (taille `size`, droits `alias`) ; rend le résultat
/// du contrôle de l'alias de `KERNEL + 0x123` attendu `writable`.
fn alias_check(
    kernel: PageFlags,
    alias_phys: u64,
    size: PageSize,
    alias: PageFlags,
    writable: bool,
) -> Result<(), AliasError> {
    let (mut arena, _) = with_mapper(16, |m| {
        m.map(va(KERNEL), PhysAddr::new(FRAME), PageSize::Size4K, kernel)
            .unwrap();
        let target = alias_phys & !(size.bytes() - 1);
        m.map(va(PHYS + target), PhysAddr::new(target), size, alias)
            .unwrap();
    });
    check_physmap_alias(&mut arena, ROOT, PHYS, va(KERNEL + 0x123), writable)
}

#[test]
fn a_read_only_non_executable_4k_alias_of_text_is_accepted() {
    assert_eq!(
        alias_check(RX, FRAME, PageSize::Size4K, NX_RO, false),
        Ok(())
    );
}

#[test]
fn a_writable_alias_of_text_is_refused() {
    assert_eq!(
        alias_check(RX, FRAME, PageSize::Size4K, RW, false),
        Err(AliasError::AliasRights {
            writable: true,
            executable: false,
            expected_writable: false,
        })
    );
}

#[test]
fn an_executable_alias_is_refused() {
    assert_eq!(
        alias_check(RX, FRAME, PageSize::Size4K, RX, false),
        Err(AliasError::AliasRights {
            writable: false,
            executable: true,
            expected_writable: false,
        })
    );
}

#[test]
fn a_read_only_alias_of_data_is_refused_and_a_writable_one_accepted() {
    assert_eq!(alias_check(RW, FRAME, PageSize::Size4K, RW, true), Ok(()));
    assert_eq!(
        alias_check(RW, FRAME, PageSize::Size4K, NX_RO, true),
        Err(AliasError::AliasRights {
            writable: false,
            executable: false,
            expected_writable: true,
        })
    );
}

#[test]
fn a_2m_alias_is_refused_even_with_the_right_bits() {
    assert_eq!(
        alias_check(RX, FRAME, PageSize::Size2M, NX_RO, false),
        Err(AliasError::AliasPageSize(PageSize::Size2M))
    );
}

#[test]
fn a_missing_alias_is_refused() {
    // L'alias posé couvre une autre trame : celle du noyau n'en a pas.
    assert_eq!(
        alias_check(RX, FRAME + 0x1000, PageSize::Size4K, NX_RO, false),
        Err(AliasError::AliasUnmapped)
    );
}

#[test]
fn an_alias_of_another_frame_is_refused() {
    let (mut arena, _) = with_mapper(16, |m| {
        m.map(va(KERNEL), PhysAddr::new(FRAME), PageSize::Size4K, RX)
            .unwrap();
        m.map(
            va(PHYS + FRAME),
            PhysAddr::new(FRAME + 0x1000),
            PageSize::Size4K,
            NX_RO,
        )
        .unwrap();
    });
    assert_eq!(
        check_physmap_alias(&mut arena, ROOT, PHYS, va(KERNEL), false),
        Err(AliasError::AliasFrame)
    );
}

#[test]
fn an_unmapped_address_has_no_alias_to_check() {
    let (mut arena, _) = with_mapper(16, |_| {});
    assert_eq!(
        check_physmap_alias(&mut arena, ROOT, PHYS, va(KERNEL), false),
        Err(AliasError::Unmapped)
    );
}

#[test]
fn an_alias_beyond_the_address_space_is_refused() {
    let (mut arena, _) = with_mapper(16, |m| {
        m.map(va(KERNEL), PhysAddr::new(FRAME), PageSize::Size4K, RX)
            .unwrap();
    });
    // `phys_offset + trame` déborde de 64 bits, ou tombe dans le trou canonique.
    assert_eq!(
        check_physmap_alias(&mut arena, ROOT, u64::MAX - 0xFFF, va(KERNEL), false),
        Err(AliasError::AliasOutOfRange)
    );
    assert_eq!(
        check_physmap_alias(&mut arena, ROOT, 0x0000_7FFF_FFF0_0000, va(KERNEL), false),
        Err(AliasError::AliasOutOfRange)
    );
}

#[test]
fn pages_touching_a_range_are_every_4k_page_from_first_to_last_byte() {
    let pages = |start, end| pages_touching(start, end).collect::<Vec<u64>>();
    assert_eq!(pages(0x1000, 0x3000), [0x1000, 0x2000]);
    // Bornes non alignées : la page du premier octet et celle du dernier.
    assert_eq!(pages(0x1FFF, 0x2001), [0x1000, 0x2000]);
    assert_eq!(pages(0x1234, 0x1235), [0x1000]);
    // Plage vide ou renversée : aucune page.
    assert!(pages(0x2000, 0x2000).is_empty());
    assert!(pages(0x3000, 0x2000).is_empty());
    // Jusqu'au bout de l'espace d'adressage, sans débordement.
    assert_eq!(
        pages(u64::MAX - 0x1FFF, u64::MAX),
        [u64::MAX - 0x1FFF, u64::MAX - 0xFFF]
    );
}

/// Trois pages du noyau à `KERNEL` (trames `FRAME`, `FRAME + 0x1000`,
/// `FRAME + 0x2000`, droits `kernel`), chacune avec un alias de 4 Kio aux
/// droits `alias`, sauf la deuxième dont l'alias a les droits `middle`.
fn three_page_aliases(kernel: PageFlags, alias: PageFlags, middle: PageFlags) -> Arena {
    let (arena, _) = with_mapper(16, |m| {
        for page in 0..3 {
            let phys = FRAME + page * 0x1000;
            m.map(
                va(KERNEL + page * 0x1000),
                PhysAddr::new(phys),
                PageSize::Size4K,
                kernel,
            )
            .unwrap();
            let rights = if page == 1 { middle } else { alias };
            m.map(
                va(PHYS + phys),
                PhysAddr::new(phys),
                PageSize::Size4K,
                rights,
            )
            .unwrap();
        }
    });
    arena
}

#[test]
fn every_page_of_a_part_is_checked_and_counted() {
    let mut arena = three_page_aliases(RX, NX_RO, NX_RO);
    // Fin non alignée : la troisième page compte.
    assert_eq!(
        check_physmap_aliases(&mut arena, ROOT, PHYS, KERNEL, KERNEL + 0x2001, false),
        Ok(3)
    );
    assert_eq!(
        check_physmap_aliases(&mut arena, ROOT, PHYS, KERNEL + 0x10, KERNEL + 0x20, false),
        Ok(1)
    );
    assert_eq!(
        check_physmap_aliases(&mut arena, ROOT, PHYS, KERNEL, KERNEL, false),
        Ok(0)
    );
}

#[test]
fn a_single_bad_page_in_the_middle_of_a_part_is_found() {
    let mut arena = three_page_aliases(RX, NX_RO, RW);
    assert_eq!(
        check_physmap_aliases(&mut arena, ROOT, PHYS, KERNEL, KERNEL + 0x3000, false),
        Err((
            KERNEL + 0x1000,
            AliasError::AliasRights {
                writable: true,
                executable: false,
                expected_writable: false,
            }
        ))
    );
    // Une page au-delà de la partie, non projetée, est trouvée aussi.
    let mut arena = three_page_aliases(RW, RW, RW);
    assert_eq!(
        check_physmap_aliases(&mut arena, ROOT, PHYS, KERNEL, KERNEL + 0x4000, true),
        Err((KERNEL + 0x3000, AliasError::Unmapped))
    );
    // Une adresse non canonique n'est pas projetée.
    assert_eq!(
        check_physmap_aliases(
            &mut arena,
            ROOT,
            PHYS,
            0x0000_8000_0000_0000,
            0x0000_8000_0000_1000,
            true
        ),
        Err((0x0000_8000_0000_0000, AliasError::Unmapped))
    );
}

#[test]
fn alias_errors_have_short_english_texts() {
    use std::string::ToString;
    let cases = [
        (AliasError::Unmapped, "address not mapped"),
        (
            AliasError::AliasOutOfRange,
            "alias outside the address space",
        ),
        (AliasError::AliasUnmapped, "alias not mapped"),
        (AliasError::AliasFrame, "alias maps another frame"),
        (
            AliasError::AliasPageSize(PageSize::Size2M),
            "alias is a 2 MiB page, expected 4 KiB",
        ),
        (
            AliasError::AliasRights {
                writable: true,
                executable: false,
                expected_writable: false,
            },
            "alias has W=1 NX=1, expected W=0 NX=1",
        ),
        (
            AliasError::AliasRights {
                writable: true,
                executable: true,
                expected_writable: true,
            },
            "alias has W=1 NX=0, expected W=1 NX=1",
        ),
    ];
    for (err, text) in cases {
        assert_eq!(err.to_string(), text);
    }
}

/// Tables d'essai : `KERNEL` et `KERNEL + 0x1000` projetées en 4 Kio, trou
/// à `KERNEL + 0x2000`, `KERNEL + 0x3000` projetée, puis une page de 2 Mio
/// à `KERNEL + 0x20_0000`.
fn holed_tables() -> Arena {
    let (arena, _) = with_mapper(8, |m| {
        for off in [0, 0x1000, 0x3000] {
            m.map(
                va(KERNEL + off),
                PhysAddr::new(0x10_0000 + off),
                PageSize::Size4K,
                RW,
            )
            .unwrap();
        }
        m.map(
            va(KERNEL + 0x20_0000),
            PhysAddr::new(0x40_0000),
            PageSize::Size2M,
            RW,
        )
        .unwrap();
    });
    arena
}

#[test]
fn a_range_is_mapped_when_every_page_it_touches_is() {
    let mut t = holed_tables();
    assert!(range_is_mapped(&mut t, ROOT, KERNEL, 0x2000));
    // Octets à cheval sur deux pages projetées.
    assert!(range_is_mapped(&mut t, ROOT, KERNEL + 0xFF8, 16));
    assert!(range_is_mapped(&mut t, ROOT, KERNEL + 0x3000, 0x1000));
    // Toutes les pages de 4 Kio d'une page de 2 Mio.
    assert!(range_is_mapped(&mut t, ROOT, KERNEL + 0x20_0000, 0x20_0000));
    // Rien à lire : vrai, quelle que soit l'adresse.
    assert!(range_is_mapped(&mut t, ROOT, 0, 0));
}

#[test]
fn a_range_is_writable_only_when_every_page_it_touches_is_writable() {
    let mut t = holed_tables();
    assert!(range_is_writable(&mut t, ROOT, KERNEL, 0x2000));
    assert!(range_is_writable(
        &mut t,
        ROOT,
        KERNEL + 0x20_0000,
        0x20_0000
    ));
    assert!(range_is_writable(&mut t, ROOT, 0, 0));
    // Une page absente au milieu.
    assert!(!range_is_writable(&mut t, ROOT, KERNEL, 0x4000));
    // Une page en lecture seule.
    let (mut ro, _) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x10_0000), PageSize::Size4K, RW)
            .unwrap();
        m.map(
            va(KERNEL + 0x1000),
            PhysAddr::new(0x10_1000),
            PageSize::Size4K,
            RX,
        )
        .unwrap();
    });
    assert!(range_is_writable(&mut ro, ROOT, KERNEL, 0x1000));
    assert!(!range_is_writable(&mut ro, ROOT, KERNEL + 0xFF8, 16));
    // Débordement de 2^64 : faux.
    assert!(!range_is_writable(&mut ro, ROOT, u64::MAX, 2));
}

#[test]
fn a_range_touching_an_unmapped_page_is_not_mapped() {
    let mut t = holed_tables();
    // Le trou au milieu, ou un seul octet dans le trou.
    assert!(!range_is_mapped(&mut t, ROOT, KERNEL, 0x4000));
    assert!(!range_is_mapped(&mut t, ROOT, KERNEL + 0x1FFF, 2));
    assert!(!range_is_mapped(&mut t, ROOT, KERNEL + 0x2FFF, 1));
    // Dernier octet juste après une page de 2 Mio.
    assert!(!range_is_mapped(
        &mut t,
        ROOT,
        KERNEL + 0x20_0000,
        0x20_0001
    ));
    // Jamais projetée.
    assert!(!range_is_mapped(&mut t, ROOT, 0xFFFF_8000_0000_0000, 8));
}

#[test]
fn a_range_that_overflows_or_is_not_canonical_is_not_mapped() {
    let mut t = holed_tables();
    assert!(!range_is_mapped(&mut t, ROOT, u64::MAX - 7, 16));
    assert!(!range_is_mapped(&mut t, ROOT, KERNEL, u64::MAX));
    assert!(!range_is_mapped(&mut t, ROOT, 0x0000_8000_0000_0000, 8));
}

/// Projection physique d'essai : les quatre premières trames seulement.
const REACHABLE_LIMIT: u64 = 4 * PAGE_SIZE;

fn below_reachable_limit(start: u64, len: u64) -> bool {
    start
        .checked_add(len)
        .is_some_and(|end| end <= REACHABLE_LIMIT)
}

#[test]
fn kernel_tables_and_ranges_inside_the_physical_mapping_are_accepted() {
    // Une page à `KERNEL` : racine (trame 0) et trois tables (trames 1 à
    // 3), toutes sous la limite.
    let (mut t, allocated) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x1000), PageSize::Size4K, RW)
            .unwrap();
    });
    assert_eq!(allocated, 3);
    let kernel = [KernelRange {
        start: PhysAddr::new(0x2000),
        len: 0x2000,
        writable: true,
    }];
    assert_eq!(
        check_reachable_by_kernel(&mut t, ROOT, &kernel, &mut below_reachable_limit),
        Ok(())
    );
    // La moitié basse, recopiée du micrologiciel, n'est pas parcourue : une
    // table au-delà de la limite y est permise.
    t.write(ROOT, 0, (7 * PAGE_SIZE) | 1);
    assert_eq!(
        check_reachable_by_kernel(&mut t, ROOT, &kernel, &mut below_reachable_limit),
        Ok(())
    );
}

#[test]
fn a_kernel_table_outside_the_physical_mapping_is_refused() {
    // Deux pages éloignées : la seconde demande deux tables de plus
    // (trames 4 et 5), au-delà de la limite.
    let (mut t, allocated) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x1000), PageSize::Size4K, RW)
            .unwrap();
        m.map(
            va(KERNEL + 0x4000_0000),
            PhysAddr::new(0x1000),
            PageSize::Size4K,
            RW,
        )
        .unwrap();
    });
    assert_eq!(allocated, 5);
    assert_eq!(
        check_reachable_by_kernel(&mut t, ROOT, &[], &mut below_reachable_limit),
        Err(MapFailure::OutsidePhysicalMapping)
    );
}

#[test]
fn a_root_or_kernel_range_outside_the_physical_mapping_is_refused() {
    let (mut t, _) = with_mapper(8, |_| {});
    // Racine seule, non couverte.
    assert_eq!(
        check_reachable_by_kernel(&mut t, ROOT, &[], &mut |start, _| start != 0),
        Err(MapFailure::OutsidePhysicalMapping)
    );
    // Plage du noyau qui déborde la limite d'une page.
    let kernel = [KernelRange {
        start: PhysAddr::new(REACHABLE_LIMIT - 0x1000),
        len: 0x2000,
        writable: false,
    }];
    assert_eq!(
        check_reachable_by_kernel(&mut t, ROOT, &kernel, &mut below_reachable_limit),
        Err(MapFailure::OutsidePhysicalMapping)
    );
}

/// Tables écrites à la main : racine, et une table de niveau 3 (trame 1)
/// désignée par l'entrée de la racine qui couvre `virt`, toute à zéro.
fn tables_with_level3_for(virt: u64) -> Arena {
    const PRESENT_WRITABLE: u64 = 0b11;
    let mut t = Arena::new(4);
    let level3 = PhysAddr::new(PAGE_SIZE);
    for idx in 0..512 {
        t.write(level3, idx, 0);
    }
    let root_idx = ((virt >> 39) & 0x1FF) as usize;
    t.write(ROOT, root_idx, level3.as_u64() | PRESENT_WRITABLE);
    t
}

/// `check_stack_guard` sur les tables `t` (aucune trame à allouer).
fn stack_guard_check(t: &mut Arena, guard: u64) -> Result<(), MapFailure> {
    let mut alloc = Counter { next: 4, limit: 4 };
    let mut mapper = Mapper::new(ROOT, &mut alloc, t);
    check_stack_guard(&mut mapper, va(guard))
}

#[test]
fn the_stack_guard_check_refuses_a_1_gib_page_covering_the_guard() {
    const GUARD: u64 = KERNEL + 0x10_0000;
    // Entrée de niveau 3 « page de 1 Gio » (présente, HUGE, inscriptible).
    const HUGE_1G: u64 = 0x4000_0000 | 0x83;
    let level3 = PhysAddr::new(PAGE_SIZE);
    let idx = ((GUARD >> 30) & 0x1FF) as usize;
    let mut t = tables_with_level3_for(GUARD);
    assert_eq!(stack_guard_check(&mut t, GUARD), Ok(()));
    // Une page de 1 Gio voisine ne couvre pas la garde.
    t.write(level3, idx - 1, HUGE_1G);
    assert_eq!(stack_guard_check(&mut t, GUARD), Ok(()));
    t.write(level3, idx, HUGE_1G);
    assert_eq!(
        stack_guard_check(&mut t, GUARD),
        Err(MapFailure::StackGuardMapped)
    );
}

#[test]
fn the_stack_guard_check_refuses_a_huge_root_entry_covering_the_guard() {
    const GUARD: u64 = KERNEL + 0x10_0000;
    // Bit HUGE dans la racine : réservé par le processeur, mais une entrée
    // présente couvre l'adresse ; le contrôle ne la croit pas vide.
    let mut t = Arena::new(4);
    let root_idx = ((GUARD >> 39) & 0x1FF) as usize;
    t.write(ROOT, root_idx, 0x83);
    assert_eq!(
        stack_guard_check(&mut t, GUARD),
        Err(MapFailure::StackGuardMapped)
    );
}

#[test]
fn the_stack_guard_check_refuses_a_mapped_guard_page() {
    const GUARD: u64 = KERNEL + 0x10_0000;
    with_mapper(8, |m| {
        // Pile juste au-dessus de la garde, page juste en dessous : la garde
        // elle-même reste vide.
        m.map_range(
            va(GUARD + 0x1000),
            PhysAddr::new(0x20_0000),
            0x4000,
            PageSize::Size4K,
            RW,
        )
        .unwrap();
        m.map(
            va(GUARD - 0x1000),
            PhysAddr::new(0x30_0000),
            PageSize::Size4K,
            RX,
        )
        .unwrap();
        assert_eq!(check_stack_guard(m, va(GUARD)), Ok(()));
        m.map(va(GUARD), PhysAddr::new(0x40_0000), PageSize::Size4K, RW)
            .unwrap();
        assert_eq!(
            check_stack_guard(m, va(GUARD)),
            Err(MapFailure::StackGuardMapped)
        );
    });
    // Une page de 2 Mio qui couvre la garde compte aussi.
    with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x40_0000), PageSize::Size2M, RW)
            .unwrap();
        assert_eq!(
            check_stack_guard(m, va(GUARD)),
            Err(MapFailure::StackGuardMapped)
        );
    });
}

#[test]
fn unmap_removes_a_4k_page_and_returns_its_frame() {
    let (mut arena, tables) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x10_0000), PageSize::Size4K, RW)
            .unwrap();
        m.map(
            va(KERNEL + 0x1000),
            PhysAddr::new(0x10_1000),
            PageSize::Size4K,
            RW,
        )
        .unwrap();
    });
    assert_eq!(
        unmap(&mut arena, ROOT, va(KERNEL)),
        Ok(PhysAddr::new(0x10_0000))
    );
    assert_eq!(translate(&mut arena, ROOT, va(KERNEL)), None);
    // La voisine reste projetée.
    assert_eq!(
        translate(&mut arena, ROOT, va(KERNEL + 0x1000)).map(|t| t.phys),
        Some(PhysAddr::new(0x10_1000))
    );
    // Une seconde fois : plus rien à retirer.
    assert_eq!(
        unmap(&mut arena, ROOT, va(KERNEL)),
        Err(UnmapError::NotMapped)
    );
    // Les tables intermédiaires restent : une nouvelle projection au même
    // endroit n'en alloue aucune.
    assert_eq!(tables, 3);
    let mut alloc = Counter { next: 8, limit: 8 };
    Mapper::new(ROOT, &mut alloc, &mut arena)
        .map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RW)
        .unwrap();
}

#[test]
fn unmap_takes_the_page_of_an_address_inside_it() {
    let (mut arena, _) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x10_0000), PageSize::Size4K, RW)
            .unwrap();
    });
    assert_eq!(
        unmap(&mut arena, ROOT, va(KERNEL + 0x123)),
        Ok(PhysAddr::new(0x10_0000))
    );
}

#[test]
fn unmap_refuses_what_is_not_a_4k_leaf() {
    let (mut arena, _) = with_mapper(8, |m| {
        m.map(
            va(KERNEL + 0x20_0000),
            PhysAddr::new(0x40_0000),
            PageSize::Size2M,
            RW,
        )
        .unwrap();
    });
    // Une page de 2 Mio n'est pas retirée page par page.
    assert_eq!(
        unmap(&mut arena, ROOT, va(KERNEL + 0x20_0000)),
        Err(UnmapError::LargePage)
    );
    assert!(translate(&mut arena, ROOT, va(KERNEL + 0x20_0000)).is_some());
    // Jamais projetée, à chaque niveau : racine vide, table de niveau 2
    // sans l'entrée, table de pages sans l'entrée.
    assert_eq!(
        unmap(&mut arena, ROOT, va(0xFFFF_8000_0000_0000)),
        Err(UnmapError::NotMapped)
    );
    assert_eq!(
        unmap(&mut arena, ROOT, va(KERNEL + 0x60_0000)),
        Err(UnmapError::NotMapped)
    );
    let (mut small, _) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x10_0000), PageSize::Size4K, RW)
            .unwrap();
    });
    assert_eq!(
        unmap(&mut small, ROOT, va(KERNEL + 0x1000)),
        Err(UnmapError::NotMapped)
    );
}

#[test]
fn a_kernel_mapping_may_not_be_executable() {
    let (mut arena, _) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x10_0000), PageSize::Size4K, RW)
            .unwrap();
    });
    // Entrée de niveau 4 présente : seul le droit d'exécution est refusé.
    assert_eq!(
        kernel_map_refusal(&mut arena, ROOT, va(KERNEL + 0x1000), RX),
        Some(KernelMapRefusal::Executable)
    );
    assert_eq!(
        kernel_map_refusal(&mut arena, ROOT, va(KERNEL + 0x1000), RW),
        None
    );
}

#[test]
fn a_kernel_mapping_may_not_create_an_upper_half_top_level_entry() {
    use std::string::ToString;

    let (mut arena, _) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x10_0000), PageSize::Size4K, RW)
            .unwrap();
    });
    // `KERNEL` est sous l'entrée 511 de la racine ; 0xFFFF_8000_0000_0000
    // sous l'entrée 256, absente.
    assert!(top_level_entry_present(&mut arena, ROOT, va(KERNEL)));
    assert!(top_level_entry_present(
        &mut arena,
        ROOT,
        va(KERNEL + 0x4000_0000)
    ));
    assert!(!top_level_entry_present(
        &mut arena,
        ROOT,
        va(0xFFFF_8000_0000_0000)
    ));
    assert_eq!(
        kernel_map_refusal(&mut arena, ROOT, va(0xFFFF_8000_0000_0000), RW),
        Some(KernelMapRefusal::NewUpperHalfTopLevelEntry)
    );
    // Une adresse sous une entrée présente, même loin de la page déjà
    // projetée (tables de niveaux 3 à 1 à créer), est acceptée.
    assert_eq!(
        kernel_map_refusal(&mut arena, ROOT, va(KERNEL + 0x4000_0000), RW),
        None
    );
    // La règle ne vaut que pour la moitié haute.
    assert_eq!(kernel_map_refusal(&mut arena, ROOT, va(0x1000), RW), None);
    assert_eq!(
        KernelMapRefusal::Executable.to_string(),
        "executable kernel mapping"
    );
    assert_eq!(
        KernelMapRefusal::NewUpperHalfTopLevelEntry.to_string(),
        "new upper-half level-4 entry"
    );
}

// ---- Feuilles d'une moitié de racine (jalon 1.5, tâche 3) ----

#[test]
fn every_leaf_is_visited_with_its_address_size_and_word() {
    let mut arena = Arena::new(16);
    let mut alloc = Counter { next: 1, limit: 16 };
    let root = PhysAddr::new(0);
    let top = VirtAddr::new(0xFFFF_FFFF_8000_0000).unwrap();
    let low = VirtAddr::new(0x40_0000).unwrap();
    let flags = PageFlags {
        writable: false,
        executable: true,
        user: false,
        global: true,
        uncached: false,
    };
    let mut m = Mapper::new(root, &mut alloc, &mut arena);
    m.map(top, PhysAddr::new(0x5000), PageSize::Size4K, flags)
        .unwrap();
    m.map(low, PhysAddr::new(0x20_0000), PageSize::Size2M, flags)
        .unwrap();
    let mut seen = Vec::new();
    crate::visit_leaves(&mut arena, root, 256..512, &mut |va, size, entry, _| {
        seen.push((va, size, entry & 0x1FF));
    });
    assert_eq!(seen, [(top.as_u64(), 4096, 0x101)]);
    let mut seen = Vec::new();
    crate::visit_leaves(&mut arena, root, 0..512, &mut |va, size, _, _| {
        seen.push((va, size))
    });
    assert_eq!(seen, [(0x40_0000, 0x20_0000), (top.as_u64(), 4096)]);
}

#[test]
fn a_leaf_word_can_be_rewritten_by_the_visitor() {
    let mut arena = Arena::new(16);
    let mut alloc = Counter { next: 1, limit: 16 };
    let root = PhysAddr::new(0);
    let top = VirtAddr::new(0xFFFF_FFFF_8000_0000).unwrap();
    let flags = PageFlags {
        writable: true,
        executable: false,
        user: false,
        global: true,
        uncached: false,
    };
    Mapper::new(root, &mut alloc, &mut arena)
        .map(top, PhysAddr::new(0x5000), PageSize::Size4K, flags)
        .unwrap();
    crate::visit_leaves(&mut arena, root, 256..512, &mut |_, _, entry, slot| {
        *slot = Some(entry & !(1 << 8));
    });
    assert!(!translate(&mut arena, root, top).unwrap().flags.global);
}

// ---- Droit d'écriture d'une page de la projection physique (sceau) ----

/// Une page de 2 Mio inscriptible, globale, non exécutable, en `KERNEL`.
fn large_rw_global() -> (Arena, Counter) {
    let mut access = Arena::new(8);
    let mut alloc = Counter { next: 1, limit: 8 };
    let flags = PageFlags { global: true, ..RW };
    Mapper::new(ROOT, &mut alloc, &mut access)
        .map(
            va(KERNEL),
            PhysAddr::new(0x40_0000),
            PageSize::Size2M,
            flags,
        )
        .unwrap();
    (access, alloc)
}

/// Relecture du jalon 1.5 (noyau, M3) : la découpe ne change aucun
/// droit (seule la taille change, avant `invlpg`), et le droit ne change
/// jamais sur une grande page.
#[test]
fn a_split_keeps_every_right_and_a_large_page_refuses_a_right_change() {
    let (mut access, mut alloc) = large_rw_global();
    let before = alloc.allocated();
    assert_eq!(
        set_page_writable(&mut access, ROOT, va(KERNEL + 0x3000), false),
        Err(ProtectError::Large)
    );
    let t = translate(&mut access, ROOT, va(KERNEL + 0x3000)).unwrap();
    assert_eq!((t.size, t.flags.writable), (PageSize::Size2M, true));
    assert_eq!(
        split_large_page(&mut access, &mut alloc, ROOT, va(KERNEL + 0x3000)),
        Ok(true)
    );
    assert_eq!(alloc.allocated(), before + 1, "une table de 4 Kio prise");
    for page in [0, 0x2000, 0x3000, 0x4000, 0x1F_F000] {
        let t = translate(&mut access, ROOT, va(KERNEL + page)).unwrap();
        assert_eq!(t.phys, PhysAddr::new(0x40_0000 + page));
        assert_eq!(t.size, PageSize::Size4K);
        assert!(t.flags.writable && t.flags.global && !t.flags.executable);
    }
    // Déjà découpée : rien à faire.
    assert_eq!(
        split_large_page(&mut access, &mut alloc, ROOT, va(KERNEL + 0x5000)),
        Ok(false)
    );
    assert_eq!(alloc.allocated(), before + 1);
}

#[test]
fn removing_write_after_a_split_keeps_every_other_page() {
    let (mut access, mut alloc) = large_rw_global();
    split_large_page(&mut access, &mut alloc, ROOT, va(KERNEL + 0x3000)).unwrap();
    set_page_writable(&mut access, ROOT, va(KERNEL + 0x3000), false).unwrap();
    let sealed = translate(&mut access, ROOT, va(KERNEL + 0x3000)).unwrap();
    assert_eq!(sealed.phys, PhysAddr::new(0x40_3000));
    assert!(!sealed.flags.writable);
    assert!(sealed.flags.global && !sealed.flags.executable);
    for page in [0, 0x2000, 0x4000, 0x1F_F000] {
        let t = translate(&mut access, ROOT, va(KERNEL + page)).unwrap();
        assert!(t.flags.writable);
    }
    set_page_writable(&mut access, ROOT, va(KERNEL + 0x3000), true).unwrap();
    assert!(
        translate(&mut access, ROOT, va(KERNEL + 0x3000))
            .unwrap()
            .flags
            .writable
    );
}

#[test]
fn a_split_keeps_the_pat_bit_at_its_small_page_place() {
    let (mut access, mut alloc) = large_rw_global();
    // Bit PAT d'une feuille de 2 Mio (12) : il passe au bit 7 en 4 Kio.
    let pdpt = PhysAddr::new(access.read(ROOT, 511) & ADDR_MASK);
    let pd = PhysAddr::new(access.read(pdpt, 510) & ADDR_MASK);
    let large = access.read(pd, 0);
    access.write(pd, 0, large | (1 << 12));
    split_large_page(&mut access, &mut alloc, ROOT, va(KERNEL)).unwrap();
    let table = PhysAddr::new(access.read(pd, 0) & ADDR_MASK);
    let small = access.read(table, 1);
    assert_eq!(small & ADDR_MASK, 0x40_1000);
    assert_ne!(small & (1 << 7), 0, "PAT au bit 7");
    assert_ne!(small & (1 << 8), 0, "globale gardée");
    assert_ne!(small & (1 << 63), 0, "NX gardé");
}

#[test]
fn a_split_without_a_frame_changes_nothing() {
    let (mut access, mut alloc) = large_rw_global();
    alloc.limit = alloc.next;
    assert_eq!(
        split_large_page(&mut access, &mut alloc, ROOT, va(KERNEL + 0x3000)),
        Err(ProtectError::OutOfFrames)
    );
    let t = translate(&mut access, ROOT, va(KERNEL + 0x3000)).unwrap();
    assert_eq!(t.size, PageSize::Size2M);
    assert!(t.flags.writable);
}

#[test]
fn a_small_page_changes_in_place_and_an_absent_page_is_refused() {
    let (mut access, _) = with_mapper(8, |m| {
        m.map(va(KERNEL), PhysAddr::new(0x20_0000), PageSize::Size4K, RW)
            .unwrap();
    });
    set_page_writable(&mut access, ROOT, va(KERNEL), false).unwrap();
    assert!(
        !translate(&mut access, ROOT, va(KERNEL))
            .unwrap()
            .flags
            .writable
    );
    assert_eq!(
        set_page_writable(&mut access, ROOT, va(KERNEL + 0x1000), false),
        Err(ProtectError::NotMapped)
    );
}
