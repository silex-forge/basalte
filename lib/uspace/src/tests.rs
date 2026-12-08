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
