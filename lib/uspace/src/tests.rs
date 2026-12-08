use super::*;

#[test]
fn a_range_inside_the_user_half_is_valid() {
    assert_eq!(user_range(USER_MIN, 4096), Some(USER_MIN + 4096));
    assert_eq!(user_range(USER_TOP - 8, 8), Some(USER_TOP));
    assert_eq!(user_range(0x40_0123, 3), Some(0x40_0126));
}

#[test]
fn an_empty_range_is_valid_anywhere_inside_the_bounds() {
    assert_eq!(user_range(USER_MIN, 0), Some(USER_MIN));
    assert_eq!(user_range(USER_TOP, 0), Some(USER_TOP));
    assert_eq!(user_range(USER_MIN - 1, 0), None);
    assert_eq!(user_range(USER_TOP + 1, 0), None);
}

#[test]
fn a_range_below_the_first_64_kib_is_refused() {
    assert_eq!(user_range(0, 1), None);
    assert_eq!(user_range(USER_MIN - 1, 1), None);
    assert_eq!(user_range(USER_MIN - 1, 2), None);
}

#[test]
fn a_range_crossing_user_top_is_refused() {
    assert_eq!(user_range(USER_TOP - 8, 9), None);
    assert_eq!(user_range(USER_TOP, 1), None);
    // La moitié haute, et les adresses non canoniques.
    assert_eq!(user_range(0xFFFF_8000_0000_0000, 8), None);
    assert_eq!(user_range(0x0000_8000_0000_0000, 8), None);
}

#[test]
fn an_overflowing_range_is_refused() {
    assert_eq!(user_range(USER_MIN, u64::MAX), None);
    assert_eq!(user_range(u64::MAX, 2), None);
    assert_eq!(user_range(USER_TOP - 1, u64::MAX), None);
}

#[test]
fn the_bounds_are_those_of_the_abi() {
    assert_eq!(USER_MIN, 0x1_0000);
    assert_eq!(USER_TOP, 0x0000_7FFF_FFFF_F000);
}

#[test]
fn user_addresses_are_inside_the_bounds() {
    assert!(is_user_address(USER_MIN));
    assert!(is_user_address(USER_TOP - 1));
    assert!(!is_user_address(USER_TOP));
    assert!(!is_user_address(USER_MIN - 1));
    assert!(!is_user_address(0xFFFF_FFFF_8000_0000));
}

// ---- Table triée des projections (jalon 1.5, tâche 5) ----

#[test]
fn lower_bound_finds_the_first_key_not_below() {
    let keys = [0x1_0000u64, 0x2_0000, 0x5_0000, 0x9_0000];
    let at = |i: usize| keys[i];
    assert_eq!(lower_bound(4, 0, at), 0);
    assert_eq!(lower_bound(4, 0x1_0000, at), 0);
    assert_eq!(lower_bound(4, 0x1_0001, at), 1);
    assert_eq!(lower_bound(4, 0x5_0000, at), 2);
    assert_eq!(lower_bound(4, 0x8_0000, at), 3);
    assert_eq!(lower_bound(4, u64::MAX, at), 4);
    assert_eq!(lower_bound(0, 7, |_| unreachable!()), 0);
}

#[test]
fn a_search_among_max_mappings_takes_at_most_13_comparisons() {
    // 4 097 réponses possibles (avant la première, …, après la dernière) :
    // ⌈log2(4097)⌉ = 13 comparaisons au moins dans le pire cas.
    assert_eq!(MAX_MAPPINGS, 4096);
    let n = MAX_MAPPINGS as usize;
    for key in [0, 1, 4095 * 2, 4096 * 2 + 1, 2 * 2047 + 1, u64::MAX] {
        let mut comparisons = 0;
        let i = lower_bound(n, key, |i| {
            comparisons += 1;
            i as u64 * 2
        });
        assert!(comparisons <= 13, "{comparisons} comparaisons pour {key}");
        assert_eq!(i, (key.div_ceil(2) as usize).min(n));
    }
}

// ---- PCID (jalon 1.5, tâche 3) ----

#[test]
fn a_space_gets_a_pcid_once_and_keeps_it_while_in_the_cache() {
    let mut c = PcidCache::new();
    assert_eq!(
        c.assign(0x1000),
        Pcid {
            pcid: 1,
            fresh: true
        }
    );
    assert_eq!(
        c.assign(0x3000),
        Pcid {
            pcid: 2,
            fresh: true
        }
    );
    assert_eq!(
        c.assign(0x1000),
        Pcid {
            pcid: 1,
            fresh: false
        }
    );
}

#[test]
fn the_least_recently_used_slot_is_taken_back() {
    let mut c = PcidCache::new();
    for i in 0..PCID_SLOTS as u64 {
        assert_eq!(c.assign(0x10_0000 + i * 0x2000).pcid, i as u16 + 1);
    }
    // La première est reprise récemment : la deuxième est la plus ancienne.
    assert!(!c.assign(0x10_0000).fresh);
    let taken = c.assign(0x99_0000);
    assert_eq!(
        taken,
        Pcid {
            pcid: 2,
            fresh: true
        }
    );
    assert!(c.assign(0x10_2000).fresh);
}

#[test]
fn an_invalidated_space_is_fresh_again() {
    let mut c = PcidCache::new();
    c.assign(0x1000);
    c.invalidate(0x1000);
    assert!(c.assign(0x1000).fresh);
    // Invalider un espace absent ne change rien.
    c.invalidate(0x5000);
    assert!(!c.assign(0x1000).fresh);
}

#[test]
fn the_user_view_of_a_fresh_slot_is_flushed_once() {
    let mut c = PcidCache::new();
    assert_eq!(c.user_view(0x1000), None);
    c.assign(0x1000);
    assert_eq!(
        c.user_view(0x1000),
        Some(Pcid {
            pcid: 1,
            fresh: true
        })
    );
    assert_eq!(
        c.user_view(0x1000),
        Some(Pcid {
            pcid: 1,
            fresh: false
        })
    );
    // Une reprise du même espace ne vide rien.
    c.assign(0x1000);
    assert!(!c.user_view(0x1000).is_some_and(|p| p.fresh));
    // Page retirée sans `INVPCID` : la prochaine sortie vide.
    c.flush_user_view(0x1000);
    assert!(c.user_view(0x1000).is_some_and(|p| p.fresh));
    // Espace absent : rien.
    c.flush_user_view(0x5000);
    assert_eq!(c.user_view(0x5000), None);
}

#[test]
fn an_inactive_space_unmapped_comes_back_fresh_in_both_views() {
    let mut c = PcidCache::new();
    c.assign(0x1000);
    let _ = c.user_view(0x1000);
    c.assign(0x3000);
    // Retrait dans 0x1000 inactif : sa case est évincée.
    c.invalidate(0x1000);
    assert_eq!(c.pcid_of(0x1000), None);
    let back = c.assign(0x1000);
    assert!(back.fresh);
    assert!(c.user_view(0x1000).is_some_and(|p| p.fresh));
}

#[test]
fn a_kernel_mapping_change_evicts_every_space_but_the_active_one() {
    let mut c = PcidCache::new();
    c.assign(0x1000);
    c.assign(0x3000);
    c.assign(0x5000);
    let _ = c.user_view(0x5000);
    c.invalidate_all_but(0x5000);
    assert_eq!(c.pcid_of(0x1000), None);
    assert_eq!(c.pcid_of(0x3000), None);
    assert_eq!(c.pcid_of(0x5000), Some(3));
    assert!(!c.assign(0x5000).fresh);
    assert!(c.assign(0x1000).fresh);
}

#[test]
fn a_pcid_of_a_space_not_in_the_cache_is_none() {
    let mut c = PcidCache::new();
    assert_eq!(c.pcid_of(0x1000), None);
    c.assign(0x1000);
    assert_eq!(c.pcid_of(0x1000), Some(1));
}

// ---- Vue utilisateur des tables du noyau ----

fn regions() -> [ViewRegion; 2] {
    [
        ViewRegion {
            start: 0xFFFF_FFFF_8000_0000,
            end: 0xFFFF_FFFF_8000_2000,
            writable: false,
            executable: true,
        },
        ViewRegion {
            start: 0xFFFF_FFFF_E400_0000,
            end: 0xFFFF_FFFF_E400_6000,
            writable: true,
            executable: false,
        },
    ]
}

fn leaf(va: u64) -> Leaf {
    Leaf {
        va,
        size: 4096,
        user: false,
        writable: false,
        executable: false,
        global: false,
    }
}

#[test]
fn a_supervisor_page_of_a_listed_region_is_allowed() {
    let r = regions();
    assert!(entry_view_allowed(&r, &leaf(0xFFFF_FFFF_8000_1000)));
    let exec = Leaf {
        executable: true,
        global: true,
        ..leaf(0xFFFF_FFFF_8000_0000)
    };
    assert!(entry_view_allowed(&r, &exec));
    let rw = Leaf {
        writable: true,
        ..leaf(0xFFFF_FFFF_E400_5000)
    };
    assert!(entry_view_allowed(&r, &rw));
}

#[test]
fn any_other_kernel_page_is_refused() {
    let r = regions();
    assert!(!entry_view_allowed(&r, &leaf(0xFFFF_FFFF_8000_2000)));
    assert!(!entry_view_allowed(&r, &leaf(0xFFFF_8000_0000_0000)));
    // Page qui déborde de la région (grande page).
    let big = Leaf {
        size: 0x20_0000,
        ..leaf(0xFFFF_FFFF_8000_0000)
    };
    assert!(!entry_view_allowed(&r, &big));
    // Utilisateur, exécutable ou globale hors du texte, inscriptible dans le texte.
    for bad in [
        Leaf {
            user: true,
            ..leaf(0xFFFF_FFFF_8000_0000)
        },
        Leaf {
            executable: true,
            ..leaf(0xFFFF_FFFF_E400_0000)
        },
        Leaf {
            global: true,
            ..leaf(0xFFFF_FFFF_E400_0000)
        },
        Leaf {
            writable: true,
            ..leaf(0xFFFF_FFFF_8000_0000)
        },
    ] {
        assert!(!entry_view_allowed(&r, &bad), "{bad:?}");
    }
}

const GIB: u64 = 1 << 30;

#[test]
fn the_init_image_lies_on_2_mib_in_4_to_64_gib() {
    for r in [0, 1, 12_345, u64::MAX / 3, u64::MAX] {
        let l = init_layout(r, r, 10 * 4096).unwrap();
        assert_eq!(l.base % (2 << 20), 0);
        assert!(l.base >= 4 * GIB && l.base + 10 * 4096 <= 64 * GIB, "{l:?}");
    }
    // La dernière base possible reste sous 64 Gio, image comprise.
    let span = GIB;
    let slots = (60 * GIB - span) / (2 << 20) + 1;
    let last = init_layout(slots - 1, 0, span).unwrap();
    assert_eq!(last.base + span, 64 * GIB);
    assert_eq!(init_layout(slots, 0, span).unwrap().base, 4 * GIB);
}

#[test]
fn the_init_stack_lies_in_64_to_128_gib_above_a_guard_page() {
    for r in [0, 7, u64::MAX / 5, u64::MAX] {
        let l = init_layout(0, r, 4096).unwrap();
        assert_eq!(l.stack_top % 4096, 0);
        let bottom = l.stack_top - INIT_STACK_PAGES * 4096;
        // La page de garde, sous la pile, est encore dans la plage.
        assert!(bottom - 4096 >= 64 * GIB, "{l:?}");
        assert!(l.stack_top <= 128 * GIB, "{l:?}");
    }
    assert_eq!(INIT_STACK_PAGES * 4096, 256 * 1024);
}

#[test]
fn an_init_image_too_large_for_its_range_is_refused() {
    assert!(init_layout(0, 0, GIB).is_some());
    assert_eq!(init_layout(0, 0, GIB + 1), None);
    assert_eq!(init_layout(0, 0, 0), None);
    assert_eq!(init_layout(0, 0, u64::MAX), None);
}
