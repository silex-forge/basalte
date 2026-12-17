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
    /// `p_align` de `PT_TLS` (les autres segments : 4 Kio).
    tls_align: u64,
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
            tls_align: 16,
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
            let align = if p.p_type == PT_TLS {
                self.tls_align
            } else {
                0x1000
            };
            put(&mut b, at + 48, &align.to_le_bytes());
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
fn an_interpreter_is_refused() {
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

// Variables locales aux fils (0.11.0, exigence A3 de Pyrite).

const PT_GNU_EH_FRAME: u32 = 0x6474_E550;
/// `.tdata` : les deux mots relogés du constructeur, puis une marque.
const TDATA: u64 = DATA + 0x800;
const MARK: u64 = 0xABCD_0123_4567_89EF;
const BASE: u64 = 0x40_0000_0000;
const BLOCK_VA: u64 = 0x70_0000_0000;

fn tls(vaddr: u64, filesz: u64, memsz: u64) -> Phdr {
    Phdr {
        p_type: PT_TLS,
        flags: R,
        offset: vaddr,
        vaddr,
        filesz,
        memsz,
    }
}

fn with_tls(phdr: Phdr) -> Vec<u8> {
    let mut b = Builder::new();
    b.phdrs.push(phdr);
    let mut bytes = b.build();
    put(&mut bytes, (TDATA + 0x10) as usize, &MARK.to_le_bytes());
    bytes
}

fn word(block: &[u8], at: u64) -> u64 {
    let at = at as usize;
    u64::from_le_bytes(block[at..at + 8].try_into().unwrap())
}

#[test]
fn a_pie_without_tls_has_no_block() {
    let bytes = Builder::new().build();
    let pie = Pie::parse(&bytes).unwrap();
    assert_eq!(pie.tls(), None);
    assert_eq!(pie.eh_frame(), None);
    assert_eq!(pie.write_tls_block(&mut [0; 4096], BLOCK_VA, BASE), None);
}

#[test]
fn the_initial_block_copies_tdata_relocated_zeroes_tbss_and_points_to_itself() {
    let bytes = with_tls(tls(TDATA, 0x18, 0x40));
    let pie = Pie::parse(&bytes).unwrap();
    let t = pie.tls().unwrap();
    assert_eq!(
        t,
        Tls {
            vaddr: TDATA,
            file_size: 0x18,
            mem_size: 0x40,
            align: 16
        }
    );
    assert_eq!(t.offset(), 0x40);
    assert_eq!(t.thread_pointer(), 0x40);
    assert_eq!(t.block_size(), 0x40 + TCB_SIZE);
    let mut block = std::vec![0xAAu8; t.block_size() as usize + 8];
    let tp = pie.write_tls_block(&mut block, BLOCK_VA, BASE).unwrap();
    assert_eq!(tp, BLOCK_VA + 0x40);
    // `.tdata` relogée (les relocations y tombent), puis la marque.
    assert_eq!(word(&block, 0), BASE + 0x10);
    assert_eq!(word(&block, 8), BASE + 0x1010);
    assert_eq!(word(&block, 16), MARK);
    // `.tbss` à zéro.
    assert!(block[0x18..0x40].iter().all(|b| *b == 0));
    // TCB : `fs:0` pointe sur lui-même, pas de `PT_GNU_EH_FRAME`.
    assert_eq!(word(&block, 0x40), tp);
    assert_eq!(
        [word(&block, 0x48), word(&block, 0x50), word(&block, 0x58)],
        [0; 3]
    );
    // Rien d'écrit au-delà du bloc.
    assert!(block[0x60..].iter().all(|b| *b == 0xAA));
    // Bloc trop court : refusé, rien d'écrit.
    let mut short = std::vec![0xAAu8; t.block_size() as usize - 1];
    assert_eq!(pie.write_tls_block(&mut short, BLOCK_VA, BASE), None);
    assert!(short.iter().all(|b| *b == 0xAA));
}

#[test]
fn variant_two_puts_each_variable_at_its_alignment_below_an_aligned_thread_pointer() {
    // `tp - offset ≡ vaddr (mod align)`, `tp` aligné : ce que suppose
    // l'éditeur de liens pour `x@tpoff` (variante II, règle de musl).
    for align in [0u64, 1, 2, 8, 16, 64, 4096] {
        for (vaddr, memsz) in [
            (TDATA, 0x40),
            (TDATA + 8, 0x30),
            (TDATA + 3, 1),
            (TDATA, 0x1000),
        ] {
            let mut b = Builder::new();
            b.tls_align = align;
            b.phdrs.push(tls(vaddr, 0, memsz));
            let bytes = b.build();
            let pie = Pie::parse(&bytes).unwrap();
            let t = pie.tls().unwrap();
            let a = align.max(1);
            assert_eq!(t.align, a);
            assert!(t.offset() >= memsz && t.offset() < memsz + a);
            assert!(t.thread_pointer() >= t.offset());
            let mut block = std::vec![0xAAu8; t.block_size() as usize];
            let tp = pie.write_tls_block(&mut block, BLOCK_VA, BASE).unwrap();
            assert_eq!(tp % a, 0, "align {align}");
            assert_eq!(
                (tp - t.offset()) % a,
                vaddr % a,
                "align {align}, vaddr {vaddr:#x}"
            );
            assert_eq!(tp % 16, 0);
            let start = (tp - BLOCK_VA - t.offset()) as usize;
            assert!(block[start..start + memsz as usize].iter().all(|b| *b == 0));
        }
    }
}

#[test]
fn hostile_tls_segments_are_refused() {
    let refused = |phdr: Phdr, align: u64| {
        let mut b = Builder::new();
        b.tls_align = align;
        b.phdrs.push(phdr);
        Pie::parse(&b.build()).unwrap_err()
    };
    // Alignement qui n'est pas une puissance de deux, ou au-delà de 4 Kio.
    assert_eq!(refused(tls(TDATA, 0, 8), 3), ElfError::ThreadLocal);
    assert_eq!(refused(tls(TDATA, 0, 8), 8192), ElfError::ThreadLocal);
    assert_eq!(refused(tls(TDATA, 0, 8), 1 << 63), ElfError::ThreadLocal);
    // `p_memsz < p_filesz`.
    assert_eq!(refused(tls(TDATA, 0x10, 8), 8), ElfError::ThreadLocal);
    // Taille au-delà du plafond.
    assert_eq!(
        refused(tls(TDATA, 0, MAX_TLS_SIZE + 1), 8),
        ElfError::ThreadLocal
    );
    assert_eq!(refused(tls(TDATA, 0, u64::MAX), 8), ElfError::ThreadLocal);
    // `.tdata` hors des octets d'un segment chargé : après la fin du
    // fichier du segment de données (sa `.bss`), avant le texte, à cheval.
    assert_eq!(refused(tls(DATA + 0x1000, 8, 8), 8), ElfError::ThreadLocal);
    assert_eq!(refused(tls(DATA + 0xFFC, 8, 8), 8), ElfError::ThreadLocal);
    assert_eq!(refused(tls(u64::MAX - 4, 8, 8), 8), ElfError::ThreadLocal);
    assert_eq!(refused(tls(0x9000, 8, 8), 8), ElfError::ThreadLocal);
    // Deux `PT_TLS`.
    let mut b = Builder::new();
    b.phdrs.push(tls(TDATA, 0, 8));
    b.phdrs.push(tls(TDATA, 0, 8));
    assert_eq!(Pie::parse(&b.build()).unwrap_err(), ElfError::ThreadLocal);
    // Relocation à cheval sur la fin de `.tdata`.
    assert_eq!(refused(tls(TDATA, 0xC, 0x40), 8), ElfError::ThreadLocal);
    // Au plafond : accepté.
    let mut b = Builder::new();
    b.phdrs.push(tls(TDATA, 0x18, MAX_TLS_SIZE));
    assert!(Pie::parse(&b.build()).is_ok());
}

#[test]
fn eh_frame_hdr_is_noted_in_the_control_block() {
    let mut b = Builder::new();
    b.phdrs.push(Phdr {
        p_type: PT_GNU_EH_FRAME,
        flags: R,
        offset: 0x200,
        vaddr: 0x200,
        filesz: 0x40,
        memsz: 0x40,
    });
    b.phdrs.push(tls(TDATA, 0, 8));
    let bytes = b.build();
    let pie = Pie::parse(&bytes).unwrap();
    assert_eq!(pie.eh_frame(), Some((0x200, 0x40)));
    let t = pie.tls().unwrap();
    let mut block = std::vec![0u8; t.block_size() as usize];
    let tp = pie.write_tls_block(&mut block, BLOCK_VA, BASE).unwrap();
    let tcb = tp - BLOCK_VA;
    assert_eq!(word(&block, tcb), tp);
    assert_eq!(word(&block, tcb + 8), BASE + 0x200);
    assert_eq!(word(&block, tcb + 16), 0x40);
    assert_eq!(word(&block, tcb + 24), 0);
    // Hors de tout segment chargé : refusé.
    let mut b = Builder::new();
    b.phdrs.push(Phdr {
        p_type: PT_GNU_EH_FRAME,
        flags: R,
        offset: 0,
        vaddr: 0x3FF0,
        filesz: 0x20,
        memsz: 0x20,
    });
    assert_eq!(
        Pie::parse(&b.build()).unwrap_err(),
        ElfError::SegmentOutOfBounds
    );
}

/// A1 (0.17.0) : un segment se projette tel quel depuis le fichier, sans
/// copie, s'il n'est pas inscriptible (aucune relocation ne l'atteint),
/// commence au début d'une page du fichier et y est tout entier ; sinon il
/// est copié.
#[test]
fn a_read_only_segment_whole_in_the_file_is_projected_from_its_page() {
    let bytes = Builder::new().build();
    let pie = Pie::parse(&bytes).unwrap();
    let segs: Vec<Segment<'_>> = pie.segments().collect();
    assert_eq!(pie.projectable(&segs[0]), Some(0), "texte : page 0");
    assert_eq!(pie.projectable(&segs[1]), None, "données : copiées");

    // Texte en page 1 du fichier, données en page 0 : la page suit le
    // fichier, pas l'adresse.
    let mut b = Builder::new();
    b.phdrs.remove(2);
    b.phdrs[0].offset = 0x1000;
    b.phdrs[1].offset = 0;
    let bytes = b.build();
    let pie = Pie::parse(&bytes).unwrap();
    let text = pie.segments().next().unwrap();
    assert_eq!(pie.projectable(&text), Some(1));

    // Inscriptible, même tout entier dans le fichier : copié (ses
    // relocations, et l'enfant y écrit).
    let mut b = Builder::new();
    b.phdrs[1].memsz = 0x1000;
    let bytes = b.build();
    let pie = Pie::parse(&bytes).unwrap();
    let data = pie.segments().nth(1).unwrap();
    assert_eq!(data.data.len() as u64, data.mem_size);
    assert_eq!(pie.projectable(&data), None);

    // Zéros au-delà du fichier : la page du fichier ne les a pas.
    let mut b = Builder::new();
    b.phdrs[0].filesz = 0x800;
    let bytes = b.build();
    let pie = Pie::parse(&bytes).unwrap();
    assert_eq!(pie.projectable(&pie.segments().next().unwrap()), None);

    // Décalage hors du début d'une page.
    let mut b = Builder::new();
    b.phdrs[0].offset = 0x10;
    let bytes = b.build();
    let pie = Pie::parse(&bytes).unwrap();
    assert_eq!(pie.projectable(&pie.segments().next().unwrap()), None);
}
