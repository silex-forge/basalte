//! Objets `Memory` du noyau Silex : genres, règles de dérivation, modes
//! de cache (N1), liste des pages d'une mémoire anonyme en arbre, et
//! exclusions de la racine des périphériques. Conception d'ensemble, 4.2 ;
//! décisions du jalon 1.4 en 6.3.
//!
//! Comme `silex-slab`, la crate ne voit la mémoire physique que par mots
//! ([`PhysMem`]) et ne prend ses trames que par [`FrameSource`] : sans
//! `unsafe`, testée sur l'hôte et sous Miri par la machine simulée.
#![no_std]
#![forbid(unsafe_code)]

pub use silex_abi::Error;
use silex_abi::{CACHE_UNCACHED, CACHE_WRITE_COMBINING};
use silex_slab::{FrameSource, PhysMem};

/// Genre d'un objet `Memory`.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Mémoire vive, trames prises à la première utilisation, débitées à
    /// la création.
    Anonymous = 0,
    /// Sous-plage d'une `Anonymous` qui partage ses trames et la garde en
    /// vie.
    Window = 1,
    /// L'arène DMA et ses dérivées : contiguë, jamais débitée.
    Arena = 2,
    /// Fenêtre physique hors mémoire vive, sans trame possédée, avec un
    /// mode de cache.
    Device = 3,
    /// Pages de mémoire vive données en lecture seule.
    ReadOnlyRam = 4,
}

impl Kind {
    /// Genre de numéro `n`.
    pub const fn from_u64(n: u64) -> Option<Self> {
        Some(match n {
            0 => Self::Anonymous,
            1 => Self::Window,
            2 => Self::Arena,
            3 => Self::Device,
            4 => Self::ReadOnlyRam,
            _ => return None,
        })
    }
}

/// Mode de cache d'une projection.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cache {
    /// Mémoire vive : toujours `WB`.
    WriteBack = 0,
    /// `UC` : registres de périphériques (défaut de `memory_derive`).
    Uncached = 1,
    /// `WC` : tampons d'image, sur une mémoire de périphérique seulement.
    WriteCombining = 2,
}

impl Cache {
    /// Mode de numéro interne `n`.
    pub const fn from_u64(n: u64) -> Option<Self> {
        Some(match n {
            0 => Self::WriteBack,
            1 => Self::Uncached,
            2 => Self::WriteCombining,
            _ => return None,
        })
    }
}

/// Mode de cache d'une dérivée de genre `kind` pour la valeur `requested`
/// de `memory_derive` : sur `Device`, 0 `UC` ou 1 `WC` ; ailleurs, 0 seul
/// (la mémoire vive est toujours `WB`). `InvalidArgument` sinon.
pub const fn cache_for(kind: Kind, requested: u64) -> Result<Cache, Error> {
    match (kind, requested) {
        (Kind::Device, CACHE_UNCACHED) => Ok(Cache::Uncached),
        (Kind::Device, CACHE_WRITE_COMBINING) => Ok(Cache::WriteCombining),
        (Kind::Device, _) => Err(Error::InvalidArgument),
        (_, CACHE_UNCACHED) => Ok(Cache::WriteBack),
        _ => Err(Error::InvalidArgument),
    }
}

/// Plus grand nombre de pages d'un objet (64 Gio).
pub const MAX_PAGES: u64 = 1 << 24;

/// Taille d'un objet en pages : de 1 à [`MAX_PAGES`].
pub const fn check_pages(pages: u64) -> Result<(), Error> {
    if pages == 0 || pages > MAX_PAGES {
        Err(Error::InvalidArgument)
    } else {
        Ok(())
    }
}

/// `[offset, offset + pages)` non vide et inclus dans `[0, total)`, sans
/// dépassement arithmétique.
pub const fn sub_range(total: u64, offset: u64, pages: u64) -> Result<(), Error> {
    match offset.checked_add(pages) {
        Some(end) if pages != 0 && end <= total => Ok(()),
        _ => Err(Error::InvalidArgument),
    }
}

/// Entrées d'un nœud de l'arbre des pages.
const FANOUT: u64 = 512;

/// Hauteur de l'arbre des pages d'un objet de `pages` pages : 0 pour une
/// seule page (la trame est dans l'objet), sinon le moins de niveaux de
/// 512 entrées qui les couvrent (3 au plus).
pub const fn height(pages: u64) -> u32 {
    let mut h = 0;
    let mut covered = 1;
    while covered < pages {
        covered *= FANOUT;
        h += 1;
    }
    h
}

/// Nœuds de l'arbre quand toutes les pages sont prises : débités à la
/// création avec les pages, pris à la demande.
pub const fn nodes_for(pages: u64) -> u64 {
    let mut total = 0;
    let mut level = 1;
    let mut span = FANOUT;
    while level <= height(pages) {
        total += pages.div_ceil(span);
        span *= FANOUT;
        level += 1;
    }
    total
}

/// Décalage, dans le nœud de niveau `level` (1 = feuilles), de l'entrée de
/// la page `index`.
const fn entry(level: u32, index: u64) -> u64 {
    8 * ((index >> (9 * (level - 1))) % FANOUT)
}

/// Trame de la page `index` de l'arbre de hauteur `height` dont la racine
/// est dans le mot `root` ; `None` si la page n'a pas encore été prise.
pub fn lookup(m: &impl PhysMem, root: u64, height: u32, index: u64) -> Option<u64> {
    let mut word = root;
    let mut level = height;
    loop {
        let value = m.read(word);
        if value == 0 {
            return None;
        }
        if level == 0 {
            return Some(value);
        }
        word = value + entry(level, index);
        level -= 1;
    }
}

/// Trame de la page `index`, prise (mise à zéro) à la première demande
/// avec les nœuds qui manquent. Les trames sont déjà débitées (promises à
/// la création) : `OutOfMemory` ne peut venir que d'un invariant global
/// violé ; les nœuds déjà pris restent dans l'arbre.
pub fn back<M: PhysMem + FrameSource>(
    m: &mut M,
    root: u64,
    height: u32,
    index: u64,
) -> Result<u64, Error> {
    let mut word = root;
    let mut level = height;
    loop {
        let mut value = m.read(word);
        if value == 0 {
            value = m.alloc_frame().ok_or(Error::OutOfMemory)?;
            m.write(word, value);
        }
        if level == 0 {
            return Ok(value);
        }
        word = value + entry(level, index);
        level -= 1;
    }
}

/// Rend toutes les trames et tous les nœuds de l'arbre, et vide sa
/// racine. Récursion bornée par la hauteur (3).
pub fn free_all<M: PhysMem + FrameSource>(m: &mut M, root: u64, height: u32) {
    let value = m.read(root);
    if value == 0 {
        return;
    }
    if height > 0 {
        for i in 0..FANOUT {
            free_all(m, value + 8 * i, height - 1);
        }
    }
    m.free_frame(value);
    m.write(root, 0);
}

/// Plages exclues au plus de la racine des périphériques.
pub const EXCLUSIONS: usize = 128;

/// Plages physiques `[début, fin)` exclues de la racine des
/// périphériques : triées, disjointes, non contiguës (fusionnées).
#[derive(Clone, Debug)]
pub struct Exclusions {
    ranges: [(u64, u64); EXCLUSIONS],
    len: usize,
}

impl Default for Exclusions {
    fn default() -> Self {
        Self::new()
    }
}

impl Exclusions {
    /// Aucune exclusion.
    pub const fn new() -> Self {
        Self {
            ranges: [(0, 0); EXCLUSIONS],
            len: 0,
        }
    }

    /// Les plages, triées.
    pub fn ranges(&self) -> &[(u64, u64)] {
        &self.ranges[..self.len]
    }

    /// Exclut `[start, end)`, fusionné avec toute plage qu'il touche ou
    /// prolonge ; `Exhausted` s'il faudrait plus de [`EXCLUSIONS`] plages.
    pub fn add(&mut self, mut start: u64, mut end: u64) -> Result<(), Error> {
        if start >= end {
            return Ok(());
        }
        // Plages fusionnées : celles qui chevauchent ou touchent.
        let first = self.ranges().partition_point(|&(_, e)| e < start);
        let last = self.ranges().partition_point(|&(s, _)| s <= end);
        if first == last && self.len == EXCLUSIONS {
            return Err(Error::Exhausted);
        }
        if first < last {
            start = start.min(self.ranges[first].0);
            end = end.max(self.ranges[last - 1].1);
        }
        // Remplace `ranges[first..last]` par la seule plage fusionnée.
        let removed = last - first;
        if removed == 0 {
            self.ranges.copy_within(first..self.len, first + 1);
        } else {
            self.ranges.copy_within(last..self.len, first + 1);
        }
        self.len = self.len + 1 - removed;
        self.ranges[first] = (start, end);
        Ok(())
    }

    /// Vrai si `[start, end)` touche une plage exclue.
    pub fn touches(&self, start: u64, end: u64) -> bool {
        let i = self.ranges().partition_point(|&(_, e)| e <= start);
        i < self.len && self.ranges[i].0 < end
    }
}

#[cfg(test)]
mod tests;
