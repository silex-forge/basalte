//! Image de démarrage de Silex (`\silex\boot.img`, jalon 1.5) : les
//! programmes que le noyau trouve en mémoire au démarrage, `init` d'abord.
//!
//! Format, petit-boutiste :
//! - en-tête de 64 octets : `SILEXIMG`, version (`u32`, 1), nombre
//!   d'entrées (`u32`, 1 à [`MAX_ENTRIES`]), longueur totale (`u64`), le
//!   reste à zéro ;
//! - entrées de 64 octets : nom ASCII imprimable de 1 à 32 octets complété
//!   par des zéros, décalage (`u64`, aligné sur 4 Kio, après la table),
//!   longueur (`u64`), le reste à zéro ;
//! - fichiers, chacun au début d'une page, sans chevauchement.
//!
//! La lecture ([`Image::parse`]) valide tout avant de rendre quoi que ce
//! soit ; un fichier malformé produit une [`ImageError`], jamais une
//! panique. L'écriture ([`write`]) sert à `xtask`.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

#[cfg(test)]
mod tests;

/// Signature de l'en-tête.
pub const MAGIC: &[u8; 8] = b"SILEXIMG";
/// Version du format.
pub const VERSION: u32 = 1;
/// Taille de l'en-tête.
pub const HEADER_SIZE: usize = 64;
/// Taille d'une entrée.
pub const ENTRY_SIZE: usize = 64;
/// Entrées au plus.
pub const MAX_ENTRIES: usize = 64;
/// Longueur maximale d'un nom.
pub const NAME_SIZE: usize = 32;
/// Alignement des fichiers.
pub const ALIGN: usize = 4096;

/// Erreurs de lecture ou d'écriture d'une image.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ImageError {
    /// Image plus courte que son en-tête, sa table ou sa longueur
    /// annoncée ; tampon d'écriture trop court.
    Truncated,
    /// Signature absente.
    BadMagic,
    /// Version inconnue.
    BadVersion,
    /// Aucune entrée, ou plus de [`MAX_ENTRIES`].
    BadCount,
    /// Nom vide, trop long, non ASCII imprimable, ou octet après le zéro
    /// final.
    BadName,
    /// Première entrée autre que `init`.
    NoInit,
    /// Décalage non aligné sur 4 Kio.
    Misaligned,
    /// Fichier hors de l'image ou dans la table.
    OutOfBounds,
    /// Deux fichiers se chevauchent.
    Overlap,
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "boot image truncated",
            Self::BadMagic => "bad boot image magic",
            Self::BadVersion => "unknown boot image version",
            Self::BadCount => "bad boot image entry count",
            Self::BadName => "bad boot image entry name",
            Self::NoInit => "first boot image entry is not init",
            Self::Misaligned => "boot image entry not page aligned",
            Self::OutOfBounds => "boot image entry out of bounds",
            Self::Overlap => "boot image entries overlap",
        })
    }
}

/// Entrée validée.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Entry<'a> {
    pub name: &'a str,
    /// Décalage depuis le début de l'image.
    pub offset: u64,
    pub len: u64,
}

/// Image validée, empruntée à ses octets.
#[derive(Debug, Clone, Copy)]
pub struct Image<'a> {
    bytes: &'a [u8],
    count: usize,
}

/// Fin de la table pour `count` entrées, arrondie à la page : premier
/// décalage permis à un fichier.
fn table_end(count: usize) -> usize {
    (HEADER_SIZE + count * ENTRY_SIZE).next_multiple_of(ALIGN)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// Nom d'une entrée : ASCII imprimable (0x21 à 0x7E), 1 à 32 octets, puis
/// des zéros seulement.
fn name_of(raw: &[u8]) -> Result<&str, ImageError> {
    let len = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let (name, rest) = raw.split_at(len);
    if name.is_empty()
        || !name.iter().all(|b| (0x21..=0x7E).contains(b))
        || rest.iter().any(|&b| b != 0)
    {
        return Err(ImageError::BadName);
    }
    core::str::from_utf8(name).map_err(|_| ImageError::BadName)
}

impl<'a> Image<'a> {
    /// Valide en-tête, table et fichiers. `bytes` peut dépasser la longueur
    /// annoncée (pages entières) : seule celle-ci compte.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, ImageError> {
        if bytes.len() < HEADER_SIZE {
            return Err(ImageError::Truncated);
        }
        if bytes.get(..8) != Some(MAGIC.as_slice()) {
            return Err(ImageError::BadMagic);
        }
        if u32_at(bytes, 8) != Some(VERSION) {
            return Err(ImageError::BadVersion);
        }
        let count = u32_at(bytes, 12).ok_or(ImageError::Truncated)? as usize;
        if count == 0 || count > MAX_ENTRIES {
            return Err(ImageError::BadCount);
        }
        let total = u64_at(bytes, 16).ok_or(ImageError::Truncated)?;
        let total = usize::try_from(total).map_err(|_| ImageError::Truncated)?;
        if total > bytes.len() || total < table_end(count) {
            return Err(ImageError::Truncated);
        }
        let image = Self {
            bytes: &bytes[..total],
            count,
        };
        let mut spans = [(0u64, 0u64); MAX_ENTRIES];
        for (i, span) in spans.iter_mut().enumerate().take(count) {
            let e = image.read_entry(i)?;
            if e.offset % ALIGN as u64 != 0 {
                return Err(ImageError::Misaligned);
            }
            let end = e.offset.checked_add(e.len).ok_or(ImageError::OutOfBounds)?;
            if e.offset < table_end(count) as u64 || end > total as u64 {
                return Err(ImageError::OutOfBounds);
            }
            *span = (e.offset, end);
        }
        for (i, a) in spans[..count].iter().enumerate() {
            // Un fichier vide occupe tout de même sa page : deux entrées ne
            // partagent jamais un décalage.
            let a_end = a.1.max(a.0 + 1);
            for b in &spans[i + 1..count] {
                if a.0 < b.1.max(b.0 + 1) && b.0 < a_end {
                    return Err(ImageError::Overlap);
                }
            }
        }
        if image.read_entry(0)?.name != "init" {
            return Err(ImageError::NoInit);
        }
        Ok(image)
    }

    fn read_entry(&self, i: usize) -> Result<Entry<'a>, ImageError> {
        let at = HEADER_SIZE + i * ENTRY_SIZE;
        let raw = self
            .bytes
            .get(at..at + ENTRY_SIZE)
            .ok_or(ImageError::Truncated)?;
        Ok(Entry {
            name: name_of(&raw[..NAME_SIZE])?,
            offset: u64_at(raw, 32).ok_or(ImageError::Truncated)?,
            len: u64_at(raw, 40).ok_or(ImageError::Truncated)?,
        })
    }

    /// Nombre d'entrées (au moins 1 : `init`).
    pub fn len(&self) -> usize {
        self.count
    }

    /// Toujours faux : une image valide contient `init`.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Longueur totale de l'image.
    pub fn total_len(&self) -> usize {
        self.bytes.len()
    }

    /// Entrée `i`, validée par [`Image::parse`].
    pub fn entry(&self, i: usize) -> Option<Entry<'a>> {
        (i < self.count).then(|| self.read_entry(i).ok()).flatten()
    }

    /// Entrée nommée `name`.
    pub fn find(&self, name: &str) -> Option<Entry<'a>> {
        (0..self.count)
            .filter_map(|i| self.entry(i))
            .find(|e| e.name == name)
    }

    /// Octets du fichier de `entry` (une entrée de cette image).
    pub fn bytes(&self, entry: &Entry<'_>) -> &'a [u8] {
        let start = entry.offset as usize;
        self.bytes
            .get(start..start.saturating_add(entry.len as usize))
            .unwrap_or(&[])
    }
}

/// Vrai si les octets de `pages` après les `len` premiers (fin de la
/// dernière page de l'image) sont tous nuls : le texte d'`init` est
/// projeté depuis les pages de l'image, sans copie, et rien de la mémoire
/// du chargeur ne doit y paraître (le chargeur les met à zéro). `false` si
/// `len` dépasse `pages`.
pub fn padding_is_zero(pages: &[u8], len: usize) -> bool {
    pages
        .get(len..)
        .is_some_and(|tail| tail.iter().all(|&b| b == 0))
}

/// Longueur d'une image dont les fichiers ont les longueurs `lens`.
pub fn image_len(lens: &[usize]) -> usize {
    table_end(lens.len())
        + lens
            .iter()
            .map(|&l| l.max(1).next_multiple_of(ALIGN))
            .sum::<usize>()
}

/// Écrit dans `out` (au moins [`image_len`] octets) l'image des fichiers
/// `entries` (nom, octets), dans l'ordre donné.
pub fn write(entries: &[(&str, &[u8])], out: &mut [u8]) -> Result<(), ImageError> {
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return Err(ImageError::BadCount);
    }
    let lens = entries.iter().map(|e| e.1.len());
    let total = table_end(entries.len())
        + lens
            .map(|l| l.max(1).next_multiple_of(ALIGN))
            .sum::<usize>();
    if out.len() < total {
        return Err(ImageError::Truncated);
    }
    for (name, _) in entries {
        if name.len() > NAME_SIZE {
            return Err(ImageError::BadName);
        }
        let mut raw = [0u8; NAME_SIZE];
        raw[..name.len()].copy_from_slice(name.as_bytes());
        name_of(&raw)?;
    }
    let out = &mut out[..total];
    out.fill(0);
    out[..8].copy_from_slice(MAGIC);
    out[8..12].copy_from_slice(&VERSION.to_le_bytes());
    out[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
    out[16..24].copy_from_slice(&(total as u64).to_le_bytes());
    let mut offset = table_end(entries.len());
    for (i, (name, data)) in entries.iter().enumerate() {
        let at = HEADER_SIZE + i * ENTRY_SIZE;
        out[at..at + name.len()].copy_from_slice(name.as_bytes());
        out[at + 32..at + 40].copy_from_slice(&(offset as u64).to_le_bytes());
        out[at + 40..at + 48].copy_from_slice(&(data.len() as u64).to_le_bytes());
        out[offset..offset + data.len()].copy_from_slice(data);
        offset += data.len().max(1).next_multiple_of(ALIGN);
    }
    Ok(())
}
