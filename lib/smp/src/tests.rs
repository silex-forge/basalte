use super::*;

#[test]
fn topology_preserves_bsp_and_filters_siblings_by_physical_core() {
    assert_eq!(smt_shift(0x81, 2, 1 << 8), Some(1));
    assert_eq!(smt_shift(3, 0, 1 << 8), None);
    assert_eq!(smt_shift(3, 8, 2 << 8), None);
    let list = [0, 1, 2, 3, 300, 301, 3, 0, u32::MAX];
    let t = Topology::select(1, &list, true, 1, false);
    assert_eq!(t.ids(), &[1, 2, 300]);
    assert!(!t.siblings);
    let t = Topology::select(0, &list, false, 1, true);
    assert_eq!(t.ids(), &[0, 1, 2, 3]);
    assert!(t.siblings);
    let t = Topology::select(
        99,
        &core::array::from_fn::<_, 80, _>(|i| i as u32),
        true,
        0,
        false,
    );
    assert_eq!(t.ids().len(), 64);
    assert_eq!((t.ids()[0], t.ids()[63]), (99, 62));
}

#[test]
fn directed_ipis_encode_physical_ids_in_the_correct_half() {
    assert_eq!(Ipi::Init.icr(1, false), Some(0x0100_0000_0000_4500));
    assert_eq!(Ipi::Startup(0x87).icr(300, true), Some(300 << 32 | 0x4687));
    assert_eq!(Ipi::Fixed(252).icr(2, true), Some(2 << 32 | 0x40FC));
    assert_eq!(Ipi::StopOthers.icr(42, true), Some(0xC4400));
    // NMI dirigée : mode de livraison 4, destination physique, ni
    // raccourci ni diffusion.
    assert_eq!(Ipi::Nmi.icr(3, true), Some(3 << 32 | 0x4400));
    assert_eq!(Ipi::Nmi.icr(3, false), Some(0x0300_0000_0000_4400));
    assert_eq!(Ipi::Nmi.icr(u32::MAX, true), None);
    assert_eq!(Ipi::Nmi.icr(255, false), None);
    for cmd in [
        Ipi::Startup(0),
        Ipi::Startup(0x9F),
        Ipi::Fixed(32),
        Ipi::Fixed(255),
    ] {
        assert_eq!(cmd.icr(1, true), None);
    }
    assert_eq!(Ipi::Init.icr(255, false), None);
    assert_eq!(Ipi::Init.icr(u32::MAX, true), None);
}

fn region(page: u64, count: u64) -> MemoryRegion {
    MemoryRegion {
        start: page * PAGE,
        page_count: count,
        kind: MemoryKind::Usable,
    }
}

#[test]
fn five_whole_free_pages_excluding_the_bios_and_ebda() {
    let mut regions = [region(0, 4), region(0x9D, 50), region(2, 1)];
    regions[2].kind = MemoryKind::Loader;
    assert_eq!(LowPages::find(&regions), None);
    regions[0].page_count = 5;
    let low = LowPages::find(&regions).unwrap();
    assert_eq!(
        low,
        LowPages {
            code: PAGE,
            tables: [3 * PAGE, 4 * PAGE, 0x9D000, 0x9E000]
        }
    );
    let entries = low.identity();
    assert_eq!(entries[0], (3 * PAGE, 4 * PAGE + 3));
    assert_eq!(entries[3], (0x9E008, 0x1001));
    assert_eq!(LowPages::find(&[region(0x9F, 100)]), None);
}

#[test]
fn real_mode_operands_and_the_last_stack_share_only_read_only_parameters() {
    use trampoline::*;
    let low = LowPages::find(&[region(0x90, 5)]).unwrap();
    let mut page = [0xAA; 4096];
    let ids = core::array::from_fn::<_, MAX_CPUS, _>(|i| 4 * i as u32);
    prepare(&mut page, low, 1 << 34, u64::MAX - 15, 0x1F, &ids, |i| {
        0x1000 * (i as u64 + 1)
    });
    let word = |offset| u64::from_le_bytes(page[offset..offset + 8].try_into().unwrap());
    assert_eq!(word(ROOT), 1 << 34);
    assert_eq!(word(GDTR), 23 | (0x90000 + GDT as u64) << 16);
    assert_eq!(word(JUMP), 8 << 32 | 0x90100);
    assert_eq!(word(LEAF), 64 << 32 | 0x1F);
    assert_eq!(word(IDS + 62 * 4), 252 << 32 | 248);
    assert_eq!(word(STACKS + 63 * 8), 0x40000);
    assert!(page[..ROOT].iter().all(|&b| b == 0xAA));
}

#[test]
fn skew_tolerates_the_round_trip() {
    assert_eq!(skew(11, 10, 15), 1);
    assert_eq!(skew(11, 13, 15), 0);
    assert_eq!(skew(11, 17, 15), 2);
}

/// Le drapeau n'a pas de file : rendu, il revient au premier cœur qui le
/// voit libre, pas à un suivant désigné qui ne tourne peut-être pas.
#[test]
fn a_released_flag_goes_to_whoever_sees_it_free() {
    let f = SpinFlag::new();
    assert!(f.is_free());
    assert!(f.try_take());
    assert!(!f.is_free() && !f.try_take());
    f.release();
    assert!(f.is_free() && f.try_take());
}
