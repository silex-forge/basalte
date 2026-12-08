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
