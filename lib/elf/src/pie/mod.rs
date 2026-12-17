//! Exécutables statiques indépendants de la position (jalon 1.5) : ce que
//! le noyau charge (`init`). Type `ET_DYN`, segments `PT_LOAD` alignés sur
//! 4 Kio, jamais inscriptibles et exécutables à la fois ; `PT_GNU_STACK`
//! exigé, non exécutable ; pas de `PT_INTERP` ; table dynamique
//! réduite à `DT_RELA` (relocations `R_X86_64_RELATIVE` seules, chacune
//! dans un segment inscriptible) ; `PT_GNU_RELRO` rendu pour être remis en
//! lecture seule après les relocations, contenu dans un segment `PT_LOAD`
//! inscriptible. Segments `PT_LOAD` croissants (ce que l'ELF exige), sans
//! page commune (sinon un alias inscriptible du code) ; image d'au plus
//! [`MAX_SPAN`] octets une fois chargée.
//!
//! Variables locales aux fils (0.11.0, exigence A3 de Pyrite) : un
//! `PT_TLS` au plus, alignement puissance de deux d'au plus 4 Kio (0 vaut
//! 1), `p_memsz ≥ p_filesz`, au plus [`MAX_TLS_SIZE`] octets, `.tdata`
//! entière dans les octets du fichier d'un segment `PT_LOAD`, aucune
//! relocation à cheval sur sa fin ; sinon [`ElfError::ThreadLocal`].
//! [`Pie::write_tls_block`] prépare le bloc du fil initial (variante II
//! d'x86-64) : `.tdata` relogée, `.tbss` à zéro, sous le pointeur de fil,
//! puis le bloc de contrôle (TCB) de [`TCB_SIZE`] octets à ce pointeur :
//! `fs:0` le pointeur lui-même, `fs:8` l'adresse de `PT_GNU_EH_FRAME`
//! (`.eh_frame_hdr`, 0 sans lui), `fs:16` sa taille, `fs:24` zéro
//! (réservé). `PT_GNU_EH_FRAME` (0x6474_E550), s'il existe, est contenu
//! dans un segment `PT_LOAD`.
//!
//! Valeurs : System V ABI, AMD64 supplement (`R_X86_64_RELATIVE` = 8,
//! `Elf64_Rela` de 24 octets) ; `PT_GNU_STACK` 0x6474_E551,
//! `PT_GNU_RELRO` 0x6474_E552 ; étiquettes de `elf.h` (glibc).

use super::{ET_DYN, ElfError, ElfFile, Segment, read_u64};

const PT_LOAD: u64 = 1;

const PT_DYNAMIC: u64 = 2;
const PT_INTERP: u64 = 3;
const PT_TLS: u64 = 7;
const PT_GNU_EH_FRAME: u64 = 0x6474_E550;
const PT_GNU_STACK: u64 = 0x6474_E551;

/// Taille maximale des variables locales d'un fil (`p_memsz` de `PT_TLS`).
pub const MAX_TLS_SIZE: u64 = 1 << 20;
/// Alignement maximal de `PT_TLS` : une page, celle du bloc.
pub const MAX_TLS_ALIGN: u64 = 4096;
/// Taille du bloc de contrôle (TCB) au pointeur de fil : quatre mots.
pub const TCB_SIZE: u64 = 32;
/// Alignement minimal du pointeur de fil.
const TP_ALIGN: u64 = 16;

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

/// Segment `PT_TLS` validé : modèle des variables locales d'un fil,
/// adresses relatives à la base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tls {
    /// Adresse de `.tdata` (modèle copié dans chaque bloc).
    pub vaddr: u64,
    /// Octets de `.tdata` ; le reste jusqu'à `mem_size`, `.tbss`, à zéro.
    pub file_size: u64,
    pub mem_size: u64,
    /// Puissance de deux, de 1 à [`MAX_TLS_ALIGN`].
    pub align: u64,
}

impl Tls {
    /// Distance du début des variables au pointeur de fil (variante II) :
    /// `mem_size` arrondi pour que `tp - offset ≡ vaddr (mod align)` avec
    /// `tp` aligné (règle de musl ; ce que suppose `x@tpoff`).
    pub const fn offset(&self) -> u64 {
        let pad = 0u64.wrapping_sub(self.mem_size).wrapping_sub(self.vaddr) & (self.align - 1);
        self.mem_size + pad
    }

    /// Position du pointeur de fil dans un bloc aligné sur une page.
    pub const fn thread_pointer(&self) -> u64 {
        let a = if self.align > TP_ALIGN {
            self.align
        } else {
            TP_ALIGN
        };
        self.offset().next_multiple_of(a)
    }

    /// Taille du bloc d'un fil : variables, puis bloc de contrôle.
    pub const fn block_size(&self) -> u64 {
        self.thread_pointer() + TCB_SIZE
    }
}

/// Exécutable indépendant de la position validé.
#[derive(Clone, Copy, Debug)]
pub struct Pie<'a> {
    file: ElfFile<'a>,
    /// Décalage dans le fichier et nombre des relocations.
    rela: (usize, usize),
    relro: Option<(u64, u64)>,
    span: u64,
    tls: Option<Tls>,
    /// `PT_GNU_EH_FRAME` : adresse et taille.
    eh_frame: Option<(u64, u64)>,
}

impl<'a> Pie<'a> {
    /// Valide `bytes` (voir le module) et toutes ses relocations.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, ElfError> {
        let file = ElfFile::parse_typed(bytes, ET_DYN, ElfError::NotPositionIndependent)?;
        let mut stack = None;
        let mut dynamic = None;
        let mut relro = None;
        let mut tls = None;
        let mut eh_frame = None;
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
                PT_TLS if tls.is_some() => return Err(ElfError::ThreadLocal),
                PT_TLS => tls = Some(Tls::checked(vaddr, filesz, memsz, file.align_at(index)?)?),
                PT_GNU_EH_FRAME => eh_frame = Some((vaddr, memsz)),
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
        if let Some(t) = tls {
            let tdata = vaddr_range(t.vaddr, t.file_size).ok_or(ElfError::ThreadLocal)?;
            let inside = t.file_size == 0
                || file.segments().any(|s| {
                    tdata.0 >= s.virt_addr && tdata.1 <= s.virt_addr + s.data.len() as u64
                });
            if !inside {
                return Err(ElfError::ThreadLocal);
            }
        }
        if let Some((start, size)) = eh_frame {
            let (start, end) = vaddr_range(start, size).ok_or(ElfError::SegmentOutOfBounds)?;
            let inside = file
                .segments()
                .any(|s| start >= s.virt_addr && end <= s.virt_addr + s.mem_size);
            if !inside {
                return Err(ElfError::SegmentOutOfBounds);
            }
        }
        let mut pie = Self {
            file,
            rela: (0, 0),
            relro,
            span,
            tls,
            eh_frame,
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
            // Une relocation dans `.tdata` y est tout entière : le bloc
            // d'un fil la reçoit comme l'image.
            if let Some(t) = pie.tls.filter(|t| t.file_size > 0) {
                let cuts = |edge: u64| r.offset < edge && r.offset + 8 > edge;
                if cuts(t.vaddr) || cuts(t.vaddr + t.file_size) {
                    return Err(ElfError::ThreadLocal);
                }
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

    /// Page du fichier où commence `seg` (un segment de [`Pie::segments`])
    /// s'il peut être projeté tel quel depuis le fichier, sans copie
    /// (0.17.0, A1) : ni inscriptible (aucune relocation ne l'atteint,
    /// [`Pie::parse`] les refuse ailleurs), au début d'une page du fichier,
    /// et tout entier dans le fichier (aucun zéro à ajouter). `None` : à
    /// copier. Les octets du fichier qui suivent le segment dans sa
    /// dernière page sont projetés avec lui, en lecture seule.
    pub fn projectable(&self, seg: &Segment<'_>) -> Option<u64> {
        if seg.flags.write || seg.data.len() as u64 != seg.mem_size {
            return None;
        }
        // `seg.data` est une tranche de `self.file.bytes` (`segment_at`) :
        // son décalage est l'écart des deux adresses.
        let offset = seg
            .data
            .as_ptr()
            .addr()
            .checked_sub(self.file.bytes.as_ptr().addr())?;
        if offset > self.file.bytes.len() || !offset.is_multiple_of(4096) {
            return None;
        }
        Some(offset as u64 / 4096)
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

    /// Modèle des variables locales aux fils, s'il y a un `PT_TLS`.
    pub fn tls(&self) -> Option<Tls> {
        self.tls
    }

    /// `PT_GNU_EH_FRAME` (`.eh_frame_hdr`) : adresse relative à la base
    /// et taille, s'il existe.
    pub fn eh_frame(&self) -> Option<(u64, u64)> {
        self.eh_frame
    }

    /// Écrit le bloc des variables locales du fil initial dans `block`,
    /// qui sera à `block_va` (aligné sur une page) chez le programme
    /// chargé à `base` : `.tdata` relogée, `.tbss` à zéro, bloc de
    /// contrôle (voir le module). Rend le pointeur de fil, la valeur de
    /// `FS` ; `None` sans `PT_TLS` ou si `block` est plus court que
    /// [`Tls::block_size`] (rien d'écrit alors). Les octets de `block`
    /// au-delà de cette taille ne sont pas touchés.
    pub fn write_tls_block(&self, block: &mut [u8], block_va: u64, base: u64) -> Option<u64> {
        let t = self.tls?;
        let block = block.get_mut(..usize::try_from(t.block_size()).ok()?)?;
        block.fill(0);
        let tp_at = t.thread_pointer();
        let start = (tp_at - t.offset()) as usize;
        let (tdata_start, tdata_end) = (t.vaddr, t.vaddr + t.file_size);
        if t.file_size > 0 {
            let data = self.segments().find_map(|s| {
                let rel = usize::try_from(tdata_start.checked_sub(s.virt_addr)?).ok()?;
                s.data.get(rel..rel + t.file_size as usize)
            })?;
            block[start..start + data.len()].copy_from_slice(data);
        }
        for r in self
            .relocations()
            .filter(|r| (tdata_start..tdata_end).contains(&r.offset))
        {
            let at = start + (r.offset - tdata_start) as usize;
            block[at..at + 8].copy_from_slice(&base.wrapping_add(r.addend).to_le_bytes());
        }
        let tp = block_va + tp_at;
        let (eh, eh_size) = self.eh_frame.map_or((0, 0), |(va, size)| (base + va, size));
        let tcb = tp_at as usize;
        for (i, value) in [tp, eh, eh_size, 0].into_iter().enumerate() {
            block[tcb + 8 * i..tcb + 8 * i + 8].copy_from_slice(&value.to_le_bytes());
        }
        Some(tp)
    }
}

impl Tls {
    /// `PT_TLS` validé (voir le module).
    fn checked(vaddr: u64, file_size: u64, mem_size: u64, align: u64) -> Result<Self, ElfError> {
        let align = align.max(1);
        let ok = align.is_power_of_two()
            && align <= MAX_TLS_ALIGN
            && file_size <= mem_size
            && mem_size <= MAX_TLS_SIZE
            && vaddr_range(vaddr, mem_size).is_some();
        if !ok {
            return Err(ElfError::ThreadLocal);
        }
        Ok(Self {
            vaddr,
            file_size,
            mem_size,
            align,
        })
    }
}

/// `[start, start + size)`, `None` s'il déborde.
fn vaddr_range(start: u64, size: u64) -> Option<(u64, u64)> {
    Some((start, start.checked_add(size)?))
}

#[cfg(test)]
mod tests;
