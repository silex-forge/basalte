extern crate std;

use std::vec::Vec;

use super::*;

fn build(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let lens: Vec<usize> = entries.iter().map(|e| e.1.len()).collect();
    let mut out = std::vec![0u8; image_len(&lens)];
    write(entries, &mut out).unwrap();
    out
}

#[test]
fn an_image_round_trips_with_init_first_and_page_aligned_files() {
    let bytes = build(&[("init", b"\x7fELF init"), ("probe", &[7u8; 5000])]);
    assert_eq!(bytes.len(), 3 * 4096 + 4096);
    let image = Image::parse(&bytes).unwrap();
    assert_eq!(image.len(), 2);
    let init = image.entry(0).unwrap();
    assert_eq!(init.name, "init");
    assert_eq!(init.offset, 4096);
    assert_eq!(image.bytes(&init), b"\x7fELF init");
    let probe = image.find("probe").unwrap();
    assert_eq!(probe.offset, 2 * 4096);
    assert_eq!(image.bytes(&probe).len(), 5000);
    assert!(image.find("absent").is_none());
}

#[test]
fn the_header_is_checked() {
    let good = build(&[("init", b"x")]);
    let mut bad = good.clone();
    bad[0] = b'X';
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::BadMagic);
    let mut bad = good.clone();
    bad[8] = 9;
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::BadVersion);
    let mut bad = good.clone();
    bad[12] = 0;
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::BadCount);
    let mut bad = good.clone();
    bad[12] = MAX_ENTRIES as u8 + 1;
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::BadCount);
    assert_eq!(
        Image::parse(&good[..4095]).unwrap_err(),
        ImageError::Truncated
    );
    assert_eq!(
        Image::parse(&good[..10]).unwrap_err(),
        ImageError::Truncated
    );
}

#[test]
fn every_entry_lies_inside_the_image_aligned_and_without_overlap() {
    let good = build(&[("init", b"abc"), ("b", b"def")]);
    let entry = |i: usize| HEADER_SIZE + i * ENTRY_SIZE;
    let mut bad = good.clone();
    bad[entry(1) + 32..entry(1) + 40].copy_from_slice(&4097u64.to_le_bytes());
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::Misaligned);
    let mut bad = good.clone();
    bad[entry(1) + 32..entry(1) + 40].copy_from_slice(&4096u64.to_le_bytes());
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::Overlap);
    let mut bad = good.clone();
    bad[entry(1) + 40..entry(1) + 48].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::OutOfBounds);
    let mut bad = good.clone();
    bad[entry(0) + 32..entry(0) + 40].copy_from_slice(&0u64.to_le_bytes());
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::OutOfBounds);
}

#[test]
fn names_are_ascii_not_empty_and_the_first_is_init() {
    assert_eq!(
        Image::parse(&build(&[("sys", b"x")])).unwrap_err(),
        ImageError::NoInit
    );
    let good = build(&[("init", b"x")]);
    let mut bad = good.clone();
    bad[HEADER_SIZE] = 0;
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::BadName);
    let mut bad = good.clone();
    bad[HEADER_SIZE + 1] = 0xC3;
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::BadName);
    // Un octet après le premier NUL.
    let mut bad = good.clone();
    bad[HEADER_SIZE + 10] = b'x';
    assert_eq!(Image::parse(&bad).unwrap_err(), ImageError::BadName);
}

#[test]
fn writing_refuses_bad_input() {
    let mut out = [0u8; 8192];
    assert_eq!(write(&[], &mut out), Err(ImageError::BadCount));
    assert_eq!(
        write(&[("init", b"x")], &mut out[..100]),
        Err(ImageError::Truncated)
    );
    let long = "n".repeat(33);
    assert_eq!(
        write(&[("init", b"x"), (&long, b"y")], &mut [0u8; 12288]),
        Err(ImageError::BadName)
    );
}

#[test]
fn the_padding_after_the_image_must_be_zero() {
    let mut pages = std::vec![0u8; 8192];
    pages[..5000].fill(0xAA);
    assert!(padding_is_zero(&pages, 5000));
    pages[8191] = 1;
    assert!(!padding_is_zero(&pages, 5000));
    pages[8191] = 0;
    pages[5000] = 1;
    assert!(!padding_is_zero(&pages, 5000));
    assert!(padding_is_zero(&pages, 5001));
    assert!(padding_is_zero(&pages, 8192));
    assert!(!padding_is_zero(&pages, 8193));
}
