//! Exécutables statiques indépendants de la position (jalon 1.5) : ce que
//! le noyau charge (`init`). Type `ET_DYN`, segments `PT_LOAD` alignés sur
//! 4 Kio, jamais inscriptibles et exécutables à la fois ; `PT_GNU_STACK`
//! exigé, non exécutable ; ni `PT_TLS`, ni `PT_INTERP` ; table dynamique
//! réduite à `DT_RELA` (relocations `R_X86_64_RELATIVE` seules, chacune
//! dans un segment inscriptible) ; `PT_GNU_RELRO` rendu pour être remis en
//! lecture seule après les relocations, contenu dans un segment `PT_LOAD`
//! inscriptible. Segments `PT_LOAD` croissants (ce que l'ELF exige), sans
//! page commune (sinon un alias inscriptible du code) ; image d'au plus
//! [`MAX_SPAN`] octets une fois chargée.
//!
//! Valeurs : System V ABI, AMD64 supplement (`R_X86_64_RELATIVE` = 8,
//! `Elf64_Rela` de 24 octets) ; `PT_GNU_STACK` 0x6474_E551,
//! `PT_GNU_RELRO` 0x6474_E552 ; étiquettes de `elf.h` (glibc).

use super::{ET_DYN, ElfError, ElfFile, Segment, read_u64};

const PT_LOAD: u64 = 1;

const PT_DYNAMIC: u64 = 2;
const PT_INTERP: u64 = 3;
const PT_TLS: u64 = 7;
const PT_GNU_STACK: u64 = 0x6474_E551;

/// Étendue maximale d'une image chargée (1 Gio) : `base + span` ne
/// déborde jamais et reste loin de `USER_TOP`.
pub const MAX_SPAN: u64 = 1 << 30;
const PT_GNU_RELRO: u64 = 0x6474_E552;

const DT_NULL: u64 = 0;
const DT_NEEDED: u64 = 1;
const DT_PLTRELSZ: u64 = 2;
const DT_RELA: u64 = 7;
const DT_RELASZ: u64 = 8;
const DT_RELAENT: u64 = 9;
const DT_REL: u64 = 17;
const DT_RELSZ: u64 = 18;
const DT_TEXTREL: u64 = 22;
const DT_JMPREL: u64 = 23;
const DT_RELRSZ: u64 = 35;
const DT_RELR: u64 = 36;

const RELA_SIZE: u64 = 24;
const R_X86_64_RELATIVE: u64 = 8;
const PF_X: u64 = 1;
const PF_W: u64 = 2;

/// Relocation `R_X86_64_RELATIVE` : écrire `base + addend` à `base +
/// offset` (mot de 8 octets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Relocation {
    pub offset: u64,
    pub addend: u64,
}

/// Exécutable indépendant de la position validé.
#[derive(Clone, Copy, Debug)]
pub struct Pie<'a> {
    file: ElfFile<'a>,
    /// Décalage dans le fichier et nombre des relocations.
    rela: (usize, usize),
    relro: Option<(u64, u64)>,
    span: u64,
}

impl<'a> Pie<'a> {
    /// Valide `bytes` (voir le module) et toutes ses relocations.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, ElfError> {
        let file = ElfFile::parse_typed(bytes, ET_DYN, ElfError::NotPositionIndependent)?;
        let mut stack = None;
        let mut dynamic = None;
        let mut relro = None;
        let mut span = 0u64;
        for index in 0..file.phnum {
            let [ty, flags, offset, vaddr, filesz, memsz] = file.header_at(index)?;
            match ty {
                PT_LOAD => {
                    if flags & PF_W != 0 && flags & PF_X != 0 {
                        return Err(ElfError::WritableAndExecutable);
                    }
                    let end = vaddr
                        .checked_add(memsz)
                        .ok_or(ElfError::SegmentOutOfBounds)?;
                    if vaddr < span {
                        return Err(ElfError::SegmentsOverlap);
                    }
                    span = end.next_multiple_of(4096);
                    if span > MAX_SPAN {
                        return Err(ElfError::SpanTooLarge);
                    }
                }
                PT_GNU_STACK => stack = Some(flags),
                PT_TLS => return Err(ElfError::ThreadLocal),
                PT_INTERP => return Err(ElfError::Dynamic),
                PT_DYNAMIC => dynamic = Some((offset, filesz)),
                PT_GNU_RELRO => {
                    let end = vaddr
                        .checked_add(memsz)
                        .ok_or(ElfError::SegmentOutOfBounds)?;
                    relro = Some((vaddr, end));
                }
                _ => {}
            }
        }
        if stack.is_none_or(|flags| flags & PF_X != 0) {
            return Err(ElfError::ExecutableStack);
        }
        if let Some((start, end)) = relro {
            let inside = file
                .segments()
                .any(|s| s.flags.write && start >= s.virt_addr && end <= s.virt_addr + s.mem_size);
            if !inside {
                return Err(ElfError::RelroOutsideWritable);
            }
        }
        let mut pie = Self {
            file,
            rela: (0, 0),
            relro,
            span,
        };
        if let Some((offset, size)) = dynamic {
            pie.rela = pie.read_dynamic(offset, size)?;
        }
        for r in pie.relocations_checked() {
            let r = r?;
            let writable = pie.segments().any(|s| {
                s.flags.write
                    && r.offset >= s.virt_addr
                    && r.offset
                        .checked_add(8)
                        .is_some_and(|end| end <= s.virt_addr + s.mem_size)
            });
            if !writable {
                return Err(ElfError::RelocationOutOfBounds);
            }
        }
        Ok(pie)
    }

    /// Décalage dans le fichier et nombre des relocations, d'après la table
    /// dynamique à `offset` (`size` octets).
    fn read_dynamic(&self, offset: u64, size: u64) -> Result<(usize, usize), ElfError> {
        let bytes = self.file.bytes;
        let bad = ElfError::UnsupportedRelocation;
        let (mut rela, mut relasz, mut relaent) = (None, 0u64, RELA_SIZE);
        let mut at = usize::try_from(offset).map_err(|_| bad)?;
        let end = at
            .checked_add(usize::try_from(size).map_err(|_| bad)?)
            .ok_or(bad)?;
        while at.checked_add(16).is_some_and(|e| e <= end) {
            let tag = read_u64(bytes, at)?;
            let value = read_u64(bytes, at + 8)?;
            match tag {
                DT_NULL => break,
                DT_RELA => rela = Some(value),
                DT_RELASZ => relasz = value,
                DT_RELAENT => relaent = value,
                DT_NEEDED | DT_TEXTREL => return Err(ElfError::Dynamic),
                DT_REL | DT_RELSZ | DT_JMPREL | DT_PLTRELSZ | DT_RELR | DT_RELRSZ if value != 0 => {
                    return Err(ElfError::Dynamic);
                }
                _ => {}
            }
            at += 16;
        }
        let Some(rela) = rela else {
            return Ok((0, 0));
        };
        if relaent != RELA_SIZE || relasz % RELA_SIZE != 0 {
            return Err(bad);
        }
        // Adresse de la table → décalage dans le fichier, par le segment
        // `PT_LOAD` dont les octets du fichier la contiennent entière.
        let file_offset = self
            .segments()
            .find_map(|s| {
                let rel = rela.checked_sub(s.virt_addr)?;
                let end = rel.checked_add(relasz)?;
                (end <= s.data.len() as u64).then(|| {
                    let base = s.data.as_ptr() as usize - bytes.as_ptr() as usize;
                    base + rel as usize
                })
            })
            .ok_or(bad)?;
        Ok((file_offset, (relasz / RELA_SIZE) as usize))
    }

    fn relocations_checked(&self) -> impl Iterator<Item = Result<Relocation, ElfError>> + '_ {
        let (start, count) = self.rela;
        (0..count).map(move |i| {
            let at = start + i * RELA_SIZE as usize;
            let offset = read_u64(self.file.bytes, at)?;
            let info = read_u64(self.file.bytes, at + 8)?;
            let addend = read_u64(self.file.bytes, at + 16)?;
            if info & 0xFFFF_FFFF != R_X86_64_RELATIVE {
                return Err(ElfError::UnsupportedRelocation);
            }
            Ok(Relocation { offset, addend })
        })
    }

    /// Point d'entrée, relatif à la base de chargement.
    pub fn entry(&self) -> u64 {
        self.file.entry()
    }

    /// Segments `PT_LOAD`, adresses relatives à la base.
    pub fn segments(&self) -> impl Iterator<Item = Segment<'a>> + '_ {
        self.file.segments()
    }

    /// Relocations, toutes validées par [`Pie::parse`].
    pub fn relocations(&self) -> impl Iterator<Item = Relocation> + '_ {
        self.relocations_checked().filter_map(Result::ok)
    }

    /// Plage `[début, fin)` à remettre en lecture seule après les
    /// relocations, s'il y en a une.
    pub fn relro(&self) -> Option<(u64, u64)> {
        self.relro
    }

    /// Étendue de l'image en mémoire, arrondie à la page : fin du plus haut
    /// segment.
    pub fn span(&self) -> u64 {
        self.span
    }
}

#[cfg(test)]
mod tests;
