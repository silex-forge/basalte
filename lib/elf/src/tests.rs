//! Tests de `basalte-elf` : un ELF64 minimal est fabriqué à la main.

extern crate std;

use super::*;
use std::vec::Vec;

const R: u32 = PF_R;
const W: u32 = PF_W;
const X: u32 = PF_X;

/// Type de segment que `basalte-elf` ignore (seul `PT_LOAD` compte).
const PT_NOTE: u32 = 4;

struct TestSegment {
    p_type: u32,
    vaddr: u64,
    data: &'static [u8],
    mem_size: u64,
    flags: u32,
}

fn seg(vaddr: u64, data: &'static [u8], mem_size: u64, flags: u32) -> TestSegment {
    TestSegment {
        p_type: PT_LOAD,
        vaddr,
        data,
        mem_size,
        flags,
    }
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// Fabrique un ELF64 : en-tête, table des segments, puis les données.
fn elf(segments: &[TestSegment]) -> Vec<u8> {
    let mut bytes = std::vec![0u8; EHDR_SIZE + PHDR_SIZE * segments.len()];
    put(&mut bytes, 0, b"\x7fELF");
    bytes[4] = 2; // EI_CLASS = 64 bits
    bytes[5] = 1; // EI_DATA = petit-boutiste
    bytes[6] = 1; // EI_VERSION
    put(&mut bytes, 16, &2u16.to_le_bytes()); // ET_EXEC
    put(&mut bytes, 18, &0x3Eu16.to_le_bytes()); // EM_X86_64
    put(&mut bytes, 20, &1u32.to_le_bytes());
    let entry = segments.first().map_or(0, |s| s.vaddr);
    put(&mut bytes, 24, &entry.to_le_bytes());
    put(&mut bytes, 32, &(EHDR_SIZE as u64).to_le_bytes()); // e_phoff
    put(&mut bytes, 52, &(EHDR_SIZE as u16).to_le_bytes()); // e_ehsize
    put(&mut bytes, 54, &(PHDR_SIZE as u16).to_le_bytes()); // e_phentsize
    put(&mut bytes, 56, &(segments.len() as u16).to_le_bytes()); // e_phnum
    for (i, s) in segments.iter().enumerate() {
        let at = EHDR_SIZE + i * PHDR_SIZE;
        let offset = bytes.len() as u64;
        put(&mut bytes, at, &s.p_type.to_le_bytes());
        put(&mut bytes, at + 4, &s.flags.to_le_bytes());
        put(&mut bytes, at + 8, &offset.to_le_bytes());
        put(&mut bytes, at + 16, &s.vaddr.to_le_bytes());
        put(&mut bytes, at + 24, &s.vaddr.to_le_bytes());
        put(&mut bytes, at + 32, &(s.data.len() as u64).to_le_bytes());
        put(&mut bytes, at + 40, &s.mem_size.to_le_bytes());
        put(&mut bytes, at + 48, &0x1000u64.to_le_bytes());
        bytes.extend_from_slice(s.data);
    }
    bytes
}

/// Décalage d'un champ du premier en-tête de segment.
fn phdr_field(offset: usize) -> usize {
    EHDR_SIZE + offset
}

fn one_segment() -> Vec<u8> {
    elf(&[seg(0xFFFF_FFFF_8000_0000, b"code", 0x1000, R | X)])
}

#[test]
fn parses_entry_and_load_segments() {
    let bytes = elf(&[
        seg(0xFFFF_FFFF_8000_0000, b"code", 0x1000, R | X),
        seg(0xFFFF_FFFF_8000_1000, b"da", 0x2000, R | W),
    ]);
    let f = ElfFile::parse(&bytes).unwrap();
    assert_eq!(f.entry(), 0xFFFF_FFFF_8000_0000);
    let s: Vec<_> = f.segments().collect();
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].virt_addr, 0xFFFF_FFFF_8000_0000);
    assert_eq!(s[0].data, b"code");
    assert!(s[0].flags.read && !s[0].flags.write && s[0].flags.execute);
    assert_eq!(
        (s[1].data, s[1].mem_size, s[1].flags.write),
        (&b"da"[..], 0x2000, true)
    );
    assert!(s[1].flags.read && !s[1].flags.execute);
}

#[test]
fn empty_input_is_too_short() {
    assert_eq!(ElfFile::parse(&[]).err(), Some(ElfError::TooShort));
}

#[test]
fn rejects_bad_magic() {
    let mut bytes = one_segment();
    bytes[0] = 0x7e;
    assert_eq!(ElfFile::parse(&bytes).err(), Some(ElfError::BadMagic));
}

#[test]
fn rejects_32_bit() {
    let mut bytes = one_segment();
    bytes[4] = 1;
    assert_eq!(ElfFile::parse(&bytes).err(), Some(ElfError::Not64Bit));
}

#[test]
fn rejects_big_endian() {
    let mut bytes = one_segment();
    bytes[5] = 2;
    assert_eq!(
        ElfFile::parse(&bytes).err(),
        Some(ElfError::NotLittleEndian)
    );
}

#[test]
fn rejects_other_machine() {
    let mut bytes = one_segment();
    put(&mut bytes, 18, &0xB7u16.to_le_bytes());
    assert_eq!(ElfFile::parse(&bytes).err(), Some(ElfError::NotX86_64));
}

#[test]
fn rejects_shared_object() {
    let mut bytes = one_segment();
    put(&mut bytes, 16, &3u16.to_le_bytes()); // ET_DYN
    assert_eq!(ElfFile::parse(&bytes).err(), Some(ElfError::NotExecutable));
}

#[test]
fn rejects_segment_past_end() {
    let mut bytes = one_segment();
    put(&mut bytes, phdr_field(32), &0x2000u64.to_le_bytes()); // p_filesz
    put(&mut bytes, phdr_field(40), &0x2000u64.to_le_bytes()); // p_memsz
    assert_eq!(
        ElfFile::parse(&bytes).err(),
        Some(ElfError::SegmentOutOfBounds)
    );
}

#[test]
fn rejects_segment_offset_overflow() {
    let mut bytes = one_segment();
    put(&mut bytes, phdr_field(8), &u64::MAX.to_le_bytes()); // p_offset
    assert_eq!(
        ElfFile::parse(&bytes).err(),
        Some(ElfError::SegmentOutOfBounds)
    );
}

#[test]
fn rejects_filesz_above_memsz() {
    let mut bytes = one_segment();
    put(&mut bytes, phdr_field(40), &2u64.to_le_bytes()); // p_memsz < 4
    assert_eq!(
        ElfFile::parse(&bytes).err(),
        Some(ElfError::FileSizeExceedsMemSize)
    );
}

#[test]
fn rejects_unaligned_segment() {
    let bytes = elf(&[seg(0xFFFF_FFFF_8000_0010, b"code", 0x1000, R | X)]);
    assert_eq!(
        ElfFile::parse(&bytes).err(),
        Some(ElfError::MisalignedSegment)
    );
}

#[test]
fn truncated_program_header_table_is_too_short() {
    let mut bytes = one_segment();
    let past_end = bytes.len() as u64 + 8;
    put(&mut bytes, 32, &past_end.to_le_bytes()); // e_phoff
    assert_eq!(ElfFile::parse(&bytes).err(), Some(ElfError::TooShort));
}

#[test]
fn a_program_header_entry_below_56_bytes_is_too_short() {
    for phentsize in [0u16, 1, 55] {
        let mut bytes = one_segment();
        put(&mut bytes, 54, &phentsize.to_le_bytes()); // e_phentsize
        assert_eq!(
            ElfFile::parse(&bytes).err(),
            Some(ElfError::TooShort),
            "e_phentsize = {phentsize}"
        );
    }
}

#[test]
fn the_largest_program_header_table_is_too_short_without_overflowing() {
    // `e_phentsize * e_phnum` au maximum (deux `u16`) : ne déborde pas un
    // `usize` de 64 bits, et dépasse le fichier.
    let mut bytes = one_segment();
    put(&mut bytes, 54, &u16::MAX.to_le_bytes()); // e_phentsize
    put(&mut bytes, 56, &u16::MAX.to_le_bytes()); // e_phnum
    assert_eq!(ElfFile::parse(&bytes).err(), Some(ElfError::TooShort));
    // `e_phoff + e_phentsize * e_phnum` qui déborde.
    let mut bytes = one_segment();
    put(&mut bytes, 32, &(u64::MAX - 8).to_le_bytes()); // e_phoff
    assert_eq!(ElfFile::parse(&bytes).err(), Some(ElfError::TooShort));
}

#[test]
fn ignores_non_load_segments() {
    let mut note = seg(0, b"note", 4, R);
    note.p_type = PT_NOTE;
    let bytes = elf(&[seg(0xFFFF_FFFF_8000_0000, b"code", 0x1000, R | X), note]);
    let f = ElfFile::parse(&bytes).unwrap();
    assert_eq!(f.segments().count(), 1);
}

/// Remplace `e_entry`.
fn with_entry(mut bytes: Vec<u8>, entry: u64) -> Vec<u8> {
    put(&mut bytes, 24, &entry.to_le_bytes());
    bytes
}

fn code_and_data() -> Vec<u8> {
    elf(&[
        seg(0xFFFF_FFFF_8000_0000, b"code", 0x2000, R | X),
        seg(0xFFFF_FFFF_8000_2000, b"da", 0x1000, R | W),
    ])
}

#[test]
fn entry_anywhere_inside_an_executable_segment_is_accepted() {
    for entry in [
        0xFFFF_FFFF_8000_0000,
        0xFFFF_FFFF_8000_1234,
        0xFFFF_FFFF_8000_1FFF,
    ] {
        let bytes = with_entry(code_and_data(), entry);
        assert_eq!(ElfFile::parse(&bytes).unwrap().entry(), entry);
    }
}

#[test]
fn entry_outside_every_executable_segment_is_rejected() {
    // Juste après le texte (dans les données, non exécutables), avant lui,
    // et très loin.
    for entry in [0xFFFF_FFFF_8000_2000, 0xFFFF_FFFF_7FFF_FFFF, 0] {
        let bytes = with_entry(code_and_data(), entry);
        assert_eq!(
            ElfFile::parse(&bytes).err(),
            Some(ElfError::EntryOutsideCode),
            "entrée {entry:#x}"
        );
    }
}

#[test]
fn entry_requires_an_executable_load_segment() {
    let mut note = seg(0xFFFF_FFFF_8000_0000, b"note", 0x1000, R | X);
    note.p_type = PT_NOTE;
    assert_eq!(
        ElfFile::parse(&elf(&[note])).err(),
        Some(ElfError::EntryOutsideCode)
    );
    assert_eq!(
        ElfFile::parse(&elf(&[])).err(),
        Some(ElfError::EntryOutsideCode)
    );
}

#[test]
fn entry_check_does_not_overflow_at_the_top_of_memory() {
    let top = 0xFFFF_FFFF_FFFF_F000;
    let bytes = elf(&[seg(top, b"code", u64::MAX, R | X)]);
    assert_eq!(ElfFile::parse(&bytes).unwrap().entry(), top);
}

#[test]
fn display_texts_are_short_english() {
    use std::string::ToString;
    assert_eq!(ElfError::BadMagic.to_string(), "bad ELF magic");
    assert_eq!(ElfError::TooShort.to_string(), "ELF file too short");
    assert_eq!(
        ElfError::EntryOutsideCode.to_string(),
        "entry point outside executable segments"
    );
}
