//! Tests du chargement d'un exécutable indépendant de la position : un ELF
//! `ET_DYN` minimal fabriqué à la main.

extern crate std;

use std::vec::Vec;

use super::*;

const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;
const PT_TLS: u32 = 7;
const PT_GNU_STACK: u32 = 0x6474_E551;
const PT_GNU_RELRO: u32 = 0x6474_E552;
const R: u32 = 4;
const W: u32 = 2;
const X: u32 = 1;

#[derive(Clone)]
struct Phdr {
    p_type: u32,
    flags: u32,
    offset: u64,
    vaddr: u64,
    filesz: u64,
    memsz: u64,
}

fn put(bytes: &mut Vec<u8>, at: usize, value: &[u8]) {
    if bytes.len() < at + value.len() {
        bytes.resize(at + value.len(), 0);
    }
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// Fichier de 3 pages : texte (page 0 : en-têtes et code), données (page
/// 1, avec la table dynamique et les relocations), `.bss` en plus.
struct Builder {
    phdrs: Vec<Phdr>,
    dynamic: Vec<(i64, u64)>,
    relocs: Vec<(u64, u64, i64)>,
    entry: u64,
}

const DATA: u64 = 0x1000;
const DYN_AT: u64 = 0x1000;
const RELA_AT: u64 = 0x1400;

impl Builder {
    fn new() -> Self {
        let relocs = std::vec![(DATA + 0x800, 8, 0x10), (DATA + 0x808, 8, 0x1010)];
        Self {
            phdrs: std::vec![
                Phdr {
                    p_type: 1,
                    flags: R | X,
                    offset: 0,
                    vaddr: 0,
                    filesz: 0x1000,
                    memsz: 0x1000
                },
                Phdr {
                    p_type: 1,
                    flags: R | W,
                    offset: 0x1000,
                    vaddr: DATA,
                    filesz: 0x1000,
                    memsz: 0x3000
                },
                Phdr {
                    p_type: PT_DYNAMIC,
                    flags: R | W,
                    offset: DYN_AT,
                    vaddr: DYN_AT,
                    filesz: 0x100,
                    memsz: 0x100
                },
                Phdr {
                    p_type: PT_GNU_RELRO,
                    flags: R,
                    offset: 0x1000,
                    vaddr: DATA,
                    filesz: 0x800,
                    memsz: 0x800
                },
                Phdr {
                    p_type: PT_GNU_STACK,
                    flags: R | W,
                    offset: 0,
                    vaddr: 0,
                    filesz: 0,
                    memsz: 0
                },
            ],
            dynamic: std::vec![(7, RELA_AT), (8, 48), (9, 24), (0x6fff_fff9, 2)],
            relocs,
            entry: 0x100,
        }
    }

    fn build(&self) -> Vec<u8> {
        let mut b = std::vec![0u8; 0x2000];
        b[0..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[6] = 1;
        put(&mut b, 16, &3u16.to_le_bytes());
        put(&mut b, 18, &0x3Eu16.to_le_bytes());
        put(&mut b, 24, &self.entry.to_le_bytes());
        put(&mut b, 32, &64u64.to_le_bytes());
        put(&mut b, 54, &56u16.to_le_bytes());
        put(&mut b, 56, &(self.phdrs.len() as u16).to_le_bytes());
        for (i, p) in self.phdrs.iter().enumerate() {
            let at = 64 + i * 56;
            put(&mut b, at, &p.p_type.to_le_bytes());
            put(&mut b, at + 4, &p.flags.to_le_bytes());
            put(&mut b, at + 8, &p.offset.to_le_bytes());
            put(&mut b, at + 16, &p.vaddr.to_le_bytes());
            put(&mut b, at + 32, &p.filesz.to_le_bytes());
            put(&mut b, at + 40, &p.memsz.to_le_bytes());
        }
        let mut at = DYN_AT as usize;
        for &(tag, val) in self.dynamic.iter().chain([(0, 0)].iter()) {
            put(&mut b, at, &tag.to_le_bytes());
            put(&mut b, at + 8, &val.to_le_bytes());
            at += 16;
        }
        let mut at = RELA_AT as usize;
        for &(off, ty, addend) in &self.relocs {
            put(&mut b, at, &off.to_le_bytes());
            put(&mut b, at + 8, &ty.to_le_bytes());
            put(&mut b, at + 16, &addend.to_le_bytes());
            at += 24;
        }
        b
    }
}

#[test]
fn a_static_pie_is_parsed_with_its_relative_relocations() {
    let bytes = Builder::new().build();
    let pie = Pie::parse(&bytes).unwrap();
    assert_eq!(pie.entry(), 0x100);
    assert_eq!(pie.span(), 0x4000);
    assert_eq!(pie.relro(), Some((DATA, DATA + 0x800)));
    let relocs: Vec<Relocation> = pie.relocations().collect();
    assert_eq!(
        relocs,
        [
            Relocation {
                offset: DATA + 0x800,
                addend: 0x10
            },
            Relocation {
                offset: DATA + 0x808,
                addend: 0x1010
            },
        ]
    );
    assert_eq!(pie.segments().count(), 2);
}

#[test]
fn an_executable_of_type_exec_is_not_a_pie() {
    let mut bytes = Builder::new().build();
    bytes[16] = 2;
    assert_eq!(
        Pie::parse(&bytes).unwrap_err(),
        ElfError::NotPositionIndependent
    );
}

#[test]
fn a_writable_and_executable_segment_is_refused() {
    let mut b = Builder::new();
    b.phdrs[1].flags = R | W | X;
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::WritableAndExecutable
    );
}

#[test]
fn the_stack_must_be_declared_and_not_executable() {
    let mut b = Builder::new();
    b.phdrs[4].flags = R | W | X;
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::ExecutableStack
    );
    b.phdrs.remove(4);
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::ExecutableStack
    );
}

#[test]
fn thread_local_storage_and_an_interpreter_are_refused() {
    let mut b = Builder::new();
    b.phdrs.push(Phdr {
        p_type: PT_TLS,
        flags: R,
        offset: 0x1000,
        vaddr: DATA,
        filesz: 0,
        memsz: 8,
    });
    assert_eq!(Pie::parse(&b.build()).unwrap_err(), ElfError::ThreadLocal);
    let mut b = Builder::new();
    b.phdrs.push(Phdr {
        p_type: PT_INTERP,
        flags: R,
        offset: 0x200,
        vaddr: 0x200,
        filesz: 8,
        memsz: 8,
    });
    assert_eq!(Pie::parse(&b.build()).unwrap_err(), ElfError::Dynamic);
}

#[test]
fn only_relative_relocations_inside_writable_segments_are_accepted() {
    let mut b = Builder::new();
    b.relocs[1].1 = 1; // R_X86_64_64
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::UnsupportedRelocation
    );
    let mut b = Builder::new();
    b.relocs[0].0 = 0x100; // dans le texte
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::RelocationOutOfBounds
    );
    let mut b = Builder::new();
    b.relocs[0].0 = DATA + 0x3000 - 4; // déborde du segment
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::RelocationOutOfBounds
    );
}

#[test]
fn a_dynamic_table_asking_for_more_than_rela_is_refused() {
    for tag in [1i64, 17, 23, 22, 36] {
        let mut b = Builder::new();
        b.dynamic.push((tag, 0x10));
        assert_eq!(
            Pie::parse(&b.build()).unwrap_err(),
            ElfError::Dynamic,
            "tag {tag}"
        );
    }
    let mut b = Builder::new();
    b.dynamic[2].1 = 16; // DT_RELAENT
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::UnsupportedRelocation
    );
    let mut b = Builder::new();
    b.dynamic[1].1 = 0x1_0000; // DT_RELASZ hors du fichier
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::UnsupportedRelocation
    );
}

#[test]
fn a_pie_without_dynamic_table_has_no_relocation() {
    let mut b = Builder::new();
    b.phdrs.remove(2);
    let bytes = b.build();
    let pie = Pie::parse(&bytes).unwrap();
    assert_eq!(pie.relocations().count(), 0);
}

#[test]
fn the_entry_must_be_in_the_text() {
    let mut b = Builder::new();
    b.entry = DATA + 8;
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::EntryOutsideCode
    );
}

#[test]
fn load_segments_must_rise_without_sharing_a_page() {
    // Relecture du jalon 1.5, mineur 10 : texte et données dans une même
    // page donneraient un alias inscriptible du code.
    let mut b = Builder::new();
    b.phdrs[1].vaddr = 0x800;
    b.phdrs[1].offset = 0x800;
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::MisalignedSegment
    );
    let mut b = Builder::new();
    b.phdrs[0].memsz = 0x1001;
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::SegmentsOverlap
    );
    // Ordre décroissant : refusé aussi (l'ELF les veut croissants).
    let mut b = Builder::new();
    b.phdrs.swap(0, 1);
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::SegmentsOverlap
    );
}

#[test]
fn the_image_span_is_bounded() {
    let mut b = Builder::new();
    b.phdrs[1].memsz = MAX_SPAN - DATA;
    assert!(Pie::parse(&b.build()).is_ok());
    b.phdrs[1].memsz = MAX_SPAN - DATA + 1;
    assert_eq!(Pie::parse(&b.build()).unwrap_err(), ElfError::SpanTooLarge);
}

#[test]
fn relro_must_lie_inside_a_writable_load_segment() {
    let mut b = Builder::new();
    b.phdrs[3].vaddr = 0;
    b.phdrs[3].memsz = 0x800;
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::RelroOutsideWritable
    );
    let mut b = Builder::new();
    b.phdrs[3].memsz = 0x3001;
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::RelroOutsideWritable
    );
    b.phdrs[3].memsz = 0x3000;
    assert!(Pie::parse(&b.build()).is_ok());
}
