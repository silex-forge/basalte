//! Lecture d'exécutables ELF64 : le noyau pour le chargeur UEFI (`ET_EXEC`)
//! et, depuis le jalon 1.5, les exécutables statiques indépendants de la
//! position que le noyau charge (`init`, module [`pie`]).
//!
//! Seuls les exécutables x86-64 petit-boutistes sont acceptés. Toute lecture passe par des tranches vérifiées et toute
//! arithmétique d'offset est contrôlée : un fichier malformé produit une
//! [`ElfError`], jamais une panique.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

use basalte_arch::PAGE_SIZE;

pub mod pie;

#[cfg(test)]
mod tests;

const EHDR_SIZE: usize = 64;
const PHDR_SIZE: usize = 56;
const PT_LOAD: u32 = 1;
const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const EM_X86_64: u16 = 0x3E;
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const PF_R: u32 = 4;

/// Erreurs de lecture d'un fichier ELF.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ElfError {
    /// Fichier ou table des segments tronqué.
    TooShort,
    /// Signature `\x7fELF` absente.
    BadMagic,
    /// Classe autre que ELF64.
    Not64Bit,
    /// Codage autre que petit-boutiste.
    NotLittleEndian,
    /// Machine autre que x86-64.
    NotX86_64,
    /// Type autre que `ET_EXEC`.
    NotExecutable,
    /// Données d'un segment hors du fichier.
    SegmentOutOfBounds,
    /// Taille dans le fichier supérieure à la taille en mémoire.
    FileSizeExceedsMemSize,
    /// Adresse virtuelle non alignée sur une page de 4 Kio.
    MisalignedSegment,
    /// Point d'entrée hors de tout segment `PT_LOAD` exécutable.
    EntryOutsideCode,
    /// Type autre que `ET_DYN` pour un exécutable indépendant de la
    /// position.
    NotPositionIndependent,
    /// Segment à la fois inscriptible et exécutable.
    WritableAndExecutable,
    /// Pile exécutable, ou `PT_GNU_STACK` absent.
    ExecutableStack,
    /// Variables locales aux fils (`PT_TLS`) malformées : alignement,
    /// tailles, `.tdata` hors d'un segment chargé, deux `PT_TLS`
    /// (refusées toutes jusqu'à 0.10.x).
    ThreadLocal,
    /// Interpréteur (`PT_INTERP`) ou bibliothèque partagée demandés.
    Dynamic,
    /// Table dynamique malformée, ou relocation d'un autre type que
    /// `R_X86_64_RELATIVE`.
    UnsupportedRelocation,
    /// Relocation hors d'un segment inscriptible.
    RelocationOutOfBounds,
    /// Segments `PT_LOAD` non croissants, ou qui partagent une page.
    SegmentsOverlap,
    /// Image de plus de `MAX_SPAN` octets une fois chargée.
    SpanTooLarge,
    /// `PT_GNU_RELRO` hors d'un segment `PT_LOAD` inscriptible.
    RelroOutsideWritable,
}

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::TooShort => "ELF file too short",
            Self::BadMagic => "bad ELF magic",
            Self::Not64Bit => "not a 64-bit ELF",
            Self::NotLittleEndian => "not a little-endian ELF",
            Self::NotX86_64 => "not an x86-64 ELF",
            Self::NotExecutable => "not an executable ELF",
            Self::SegmentOutOfBounds => "segment out of file bounds",
            Self::FileSizeExceedsMemSize => "segment file size exceeds memory size",
            Self::MisalignedSegment => "segment address not page aligned",
            Self::EntryOutsideCode => "entry point outside executable segments",
            Self::NotPositionIndependent => "not a position-independent executable",
            Self::WritableAndExecutable => "segment both writable and executable",
            Self::ExecutableStack => "executable or undeclared stack",
            Self::ThreadLocal => "invalid thread-local storage segment",
            Self::Dynamic => "interpreter or shared library requested",
            Self::UnsupportedRelocation => "unsupported relocation",
            Self::RelocationOutOfBounds => "relocation outside writable segments",
            Self::SegmentsOverlap => "load segments not ascending or sharing a page",
            Self::SpanTooLarge => "image too large",
            Self::RelroOutsideWritable => "relro outside a writable segment",
        };
        f.write_str(text)
    }
}

/// Permissions d'un segment.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct SegmentFlags {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

/// Segment `PT_LOAD` à copier en mémoire.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Segment<'a> {
    /// Adresse virtuelle de chargement (alignée sur une page).
    pub virt_addr: u64,
    /// Taille en mémoire ; au-delà de `data`, la mémoire est mise à zéro.
    pub mem_size: u64,
    /// Octets présents dans le fichier.
    pub data: &'a [u8],
    pub flags: SegmentFlags,
}

impl Segment<'_> {
    /// Vrai si `addr` tombe dans `[virt_addr, virt_addr + mem_size)`, sans
    /// débordement.
    fn contains(&self, addr: u64) -> bool {
        addr.checked_sub(self.virt_addr)
            .is_some_and(|offset| offset < self.mem_size)
    }
}

/// Exécutable ELF64 validé, emprunté à ses octets.
#[derive(Debug, Clone, Copy)]
pub struct ElfFile<'a> {
    bytes: &'a [u8],
    entry: u64,
    phoff: usize,
    phentsize: usize,
    phnum: usize,
}

fn read_u16(bytes: &[u8], at: usize) -> Result<u16, ElfError> {
    let end = at.checked_add(2).ok_or(ElfError::TooShort)?;
    let raw = bytes.get(at..end).ok_or(ElfError::TooShort)?;
    Ok(u16::from_le_bytes(
        raw.try_into().map_err(|_| ElfError::TooShort)?,
    ))
}

fn read_u32(bytes: &[u8], at: usize) -> Result<u32, ElfError> {
    let end = at.checked_add(4).ok_or(ElfError::TooShort)?;
    let raw = bytes.get(at..end).ok_or(ElfError::TooShort)?;
    Ok(u32::from_le_bytes(
        raw.try_into().map_err(|_| ElfError::TooShort)?,
    ))
}

fn read_u64(bytes: &[u8], at: usize) -> Result<u64, ElfError> {
    let end = at.checked_add(8).ok_or(ElfError::TooShort)?;
    let raw = bytes.get(at..end).ok_or(ElfError::TooShort)?;
    Ok(u64::from_le_bytes(
        raw.try_into().map_err(|_| ElfError::TooShort)?,
    ))
}

impl<'a> ElfFile<'a> {
    /// Valide l'en-tête, tous les segments `PT_LOAD` et le point d'entrée
    /// (dans un segment `PT_LOAD` exécutable).
    pub fn parse(bytes: &'a [u8]) -> Result<Self, ElfError> {
        Self::parse_typed(bytes, ET_EXEC, ElfError::NotExecutable)
    }

    fn parse_typed(bytes: &'a [u8], ty: u16, wrong: ElfError) -> Result<Self, ElfError> {
        if bytes.len() < EHDR_SIZE {
            return Err(ElfError::TooShort);
        }
        if bytes.get(0..4) != Some(b"\x7fELF".as_slice()) {
            return Err(ElfError::BadMagic);
        }
        if bytes.get(4) != Some(&2) {
            return Err(ElfError::Not64Bit);
        }
        if bytes.get(5) != Some(&1) {
            return Err(ElfError::NotLittleEndian);
        }
        if read_u16(bytes, 16)? != ty {
            return Err(wrong);
        }
        if read_u16(bytes, 18)? != EM_X86_64 {
            return Err(ElfError::NotX86_64);
        }
        let entry = read_u64(bytes, 24)?;
        let phoff = usize::try_from(read_u64(bytes, 32)?).map_err(|_| ElfError::TooShort)?;
        let phentsize = usize::from(read_u16(bytes, 54)?);
        let phnum = usize::from(read_u16(bytes, 56)?);

        if phnum > 0 {
            if phentsize < PHDR_SIZE {
                return Err(ElfError::TooShort);
            }
            let table_len = phentsize.checked_mul(phnum).ok_or(ElfError::TooShort)?;
            let table_end = phoff.checked_add(table_len).ok_or(ElfError::TooShort)?;
            if table_end > bytes.len() {
                return Err(ElfError::TooShort);
            }
        }

        let file = Self {
            bytes,
            entry,
            phoff,
            phentsize,
            phnum,
        };
        for index in 0..phnum {
            file.segment_at(index)?;
        }
        if !file
            .segments()
            .any(|s| s.flags.execute && s.contains(entry))
        {
            return Err(ElfError::EntryOutsideCode);
        }
        Ok(file)
    }

    /// Adresse virtuelle du point d'entrée.
    pub fn entry(&self) -> u64 {
        self.entry
    }

    /// Segments `PT_LOAD`, dans l'ordre de la table.
    pub fn segments(&self) -> impl Iterator<Item = Segment<'a>> + '_ {
        // `parse` a validé chaque segment : aucune erreur ne peut survenir ici.
        (0..self.phnum).filter_map(|index| self.segment_at(index).ok().flatten())
    }

    /// En-tête de segment `index` brut : type, drapeaux, décalage dans le
    /// fichier, adresse, taille dans le fichier, taille en mémoire.
    fn header_at(&self, index: usize) -> Result<[u64; 6], ElfError> {
        let at = index
            .checked_mul(self.phentsize)
            .and_then(|rel| self.phoff.checked_add(rel))
            .ok_or(ElfError::TooShort)?;
        let field = |offset: usize| at.checked_add(offset).ok_or(ElfError::TooShort);
        Ok([
            u64::from(read_u32(self.bytes, at)?),
            u64::from(read_u32(self.bytes, field(4)?)?),
            read_u64(self.bytes, field(8)?)?,
            read_u64(self.bytes, field(16)?)?,
            read_u64(self.bytes, field(32)?)?,
            read_u64(self.bytes, field(40)?)?,
        ])
    }

    /// `p_align` de l'en-tête de segment `index`.
    fn align_at(&self, index: usize) -> Result<u64, ElfError> {
        let at = index
            .checked_mul(self.phentsize)
            .and_then(|rel| self.phoff.checked_add(rel))
            .and_then(|at| at.checked_add(48))
            .ok_or(ElfError::TooShort)?;
        read_u64(self.bytes, at)
    }

    /// Lit le segment `index` ; `None` s'il n'est pas de type `PT_LOAD`.
    fn segment_at(&self, index: usize) -> Result<Option<Segment<'a>>, ElfError> {
        let at = index
            .checked_mul(self.phentsize)
            .and_then(|rel| self.phoff.checked_add(rel))
            .ok_or(ElfError::TooShort)?;
        // Invariant établi par `parse` avant tout appel : `phentsize >=
        // PHDR_SIZE` et `phoff + phentsize * phnum <= bytes.len()`, donc
        // `at + PHDR_SIZE <= bytes.len()` pour tout `index < phnum` ; les
        // champs lus ci-dessous (décalages < `PHDR_SIZE`) sont dans le
        // fichier. Les décalages restent tout de même calculés par
        // `checked_add` : aucune panique possible, même sans l'invariant.
        let field = |offset: usize| at.checked_add(offset).ok_or(ElfError::TooShort);
        if read_u32(self.bytes, at)? != PT_LOAD {
            return Ok(None);
        }
        let flags = read_u32(self.bytes, field(4)?)?;
        let offset = read_u64(self.bytes, field(8)?)?;
        let virt_addr = read_u64(self.bytes, field(16)?)?;
        let file_size = read_u64(self.bytes, field(32)?)?;
        let mem_size = read_u64(self.bytes, field(40)?)?;

        if virt_addr % PAGE_SIZE != 0 {
            return Err(ElfError::MisalignedSegment);
        }
        if file_size > mem_size {
            return Err(ElfError::FileSizeExceedsMemSize);
        }
        let start = usize::try_from(offset).map_err(|_| ElfError::SegmentOutOfBounds)?;
        let len = usize::try_from(file_size).map_err(|_| ElfError::SegmentOutOfBounds)?;
        let end = start.checked_add(len).ok_or(ElfError::SegmentOutOfBounds)?;
        let data = self
            .bytes
            .get(start..end)
            .ok_or(ElfError::SegmentOutOfBounds)?;

        Ok(Some(Segment {
            virt_addr,
            mem_size,
            data,
            flags: SegmentFlags {
                read: flags & PF_R != 0,
                write: flags & PF_W != 0,
                execute: flags & PF_X != 0,
            },
        }))
    }
}
