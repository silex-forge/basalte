//! Allocateur de trames physiques par compagnons (buddy binaire), ordres 0
//! à `MAX_ORDER` (4 Kio à 4 Mio).
//!
//! L'allocateur n'a aucune mémoire propre et ne lit jamais une trame : ses
//! métadonnées — un `FrameMeta` par trame, soit un octet d'état et deux
//! liens qui chaînent les listes libres par indice de trame — vivent dans
//! un tampon fourni par l'appelant. La trame d'indice `i` est l'adresse
//! physique `i * PAGE_SIZE` ; le tampon couvre les trames `0..len`.
//!
//! Un bloc d'ordre `k` est fait de `2^k` trames contiguës et commence sur
//! un indice multiple de `2^k` ; son compagnon est le bloc d'indice
//! `i ^ 2^k`. Seule la première trame d'un bloc porte son état (libre ou
//! alloué, et son ordre) ; les autres sont « intérieures ». Une trame
//! jamais donnée reste « réservée » et ne fusionne jamais.
#![no_std]
#![forbid(unsafe_code)]

use silex_arch::PAGE_SIZE;
use silex_paging::PhysAddr;

/// Plus grand ordre : un bloc de `2^10` trames, 4 Mio.
pub const MAX_ORDER: usize = 10;
/// Nombre d'ordres (0 à `MAX_ORDER`).
pub const ORDERS: usize = MAX_ORDER + 1;
/// Nombre maximal de trames couvertes : les indices tiennent sur 32 bits,
/// `u32::MAX` marquant la fin d'une liste (16 Tio de mémoire physique).
pub const MAX_FRAMES: u64 = u32::MAX as u64;

/// Fin d'une liste libre.
const NONE: u32 = u32::MAX;
/// Trame jamais donnée à l'allocateur (état initial du tampon).
const STATE_RESERVED: u8 = 0;
/// Trame intérieure d'un bloc (libre ou alloué) : l'état est sur la
/// première trame du bloc.
const STATE_INNER: u8 = 1;
/// Première trame d'un bloc libre ; l'ordre est dans les bits bas.
const STATE_FREE: u8 = 0x40;
/// Première trame d'un bloc alloué ; l'ordre est dans les bits bas.
const STATE_ALLOCATED: u8 = 0x80;

/// Métadonnées d'une trame : état et liens de la liste libre de son ordre
/// (significatifs seulement pour la première trame d'un bloc libre).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct FrameMeta {
    next: u32,
    prev: u32,
    state: u8,
}

impl FrameMeta {
    /// Trame jamais donnée : la valeur dont l'appelant remplit le tampon
    /// avant de le confier à `FrameAllocator::new` (qui la réécrit de toute
    /// façon).
    pub const RESERVED: Self = Self {
        next: NONE,
        prev: NONE,
        state: STATE_RESERVED,
    };
}

/// Refus de l'allocateur.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FrameError {
    /// Adresse qui n'est pas un multiple de `PAGE_SIZE`.
    Misaligned,
    /// Trame au-delà des métadonnées (ou tampon trop long à la création).
    OutOfRange,
    /// Région dont une trame a déjà été donnée à l'allocateur.
    AlreadyGiven,
    /// Ordre au-delà de `MAX_ORDER`.
    OrderTooLarge,
    /// Aucun bloc libre assez grand.
    OutOfFrames,
    /// Libération d'un bloc qui n'est pas alloué à cet ordre (double
    /// libération, trame intérieure, trame jamais donnée, mauvais ordre).
    NotAllocated,
}

impl core::fmt::Display for FrameError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Misaligned => "misaligned frame address",
            Self::OutOfRange => "frame beyond the allocator metadata",
            Self::AlreadyGiven => "frame already given to the allocator",
            Self::OrderTooLarge => "order too large",
            Self::OutOfFrames => "out of frames",
            Self::NotAllocated => "block not allocated at this order",
        })
    }
}

/// Allocateur par compagnons sur le tampon de métadonnées `meta`.
pub struct FrameAllocator<'m> {
    meta: &'m mut [FrameMeta],
    /// Tête de la liste libre de chaque ordre.
    heads: [u32; ORDERS],
    /// Trames dans les listes libres.
    free: u64,
    /// Trames données par `add_region`.
    total: u64,
}

/// Nombre de trames d'un bloc d'ordre `order`.
const fn block_frames(order: usize) -> usize {
    1 << order
}

impl<'m> FrameAllocator<'m> {
    /// Vrai si un tampon de `len` métadonnées est accepté par `new` : au
    /// plus `MAX_FRAMES` trames.
    pub fn accepts_len(len: usize) -> bool {
        len as u64 <= MAX_FRAMES
    }

    /// Allocateur vide sur `meta`, qui couvre les trames `0..meta.len()` :
    /// toutes réservées, aucune libre. Refuse un tampon de plus de
    /// `MAX_FRAMES` entrées (`OutOfRange`).
    pub fn new(meta: &'m mut [FrameMeta]) -> Result<Self, FrameError> {
        if !Self::accepts_len(meta.len()) {
            return Err(FrameError::OutOfRange);
        }
        meta.fill(FrameMeta::RESERVED);
        Ok(Self {
            meta,
            heads: [NONE; ORDERS],
            free: 0,
            total: 0,
        })
    }

    /// Donne à l'allocateur les `pages` trames qui commencent à `start`.
    /// Refuse, sans rien changer, une adresse non alignée (`Misaligned`),
    /// une région qui dépasse les métadonnées (`OutOfRange`) ou dont une
    /// trame a déjà été donnée (`AlreadyGiven`).
    pub fn add_region(&mut self, start: PhysAddr, pages: u64) -> Result<(), FrameError> {
        if !start.as_u64().is_multiple_of(PAGE_SIZE) {
            return Err(FrameError::Misaligned);
        }
        if pages == 0 {
            return Ok(());
        }
        let first = start.as_u64() / PAGE_SIZE;
        let end = first
            .checked_add(pages)
            .filter(|end| *end <= self.meta.len() as u64)
            .ok_or(FrameError::OutOfRange)?;
        // Bornes sous `meta.len()` : elles tiennent dans un `usize`.
        let (first, end) = (first as usize, end as usize);
        if self.meta[first..end]
            .iter()
            .any(|m| m.state != STATE_RESERVED)
        {
            return Err(FrameError::AlreadyGiven);
        }
        let mut index = first;
        while index < end {
            // Plus grand bloc aligné sur `index` qui tient dans la région.
            let mut order = MAX_ORDER;
            while !index.is_multiple_of(block_frames(order)) || index + block_frames(order) > end {
                order -= 1;
            }
            for inner in &mut self.meta[index + 1..index + block_frames(order)] {
                inner.state = STATE_INNER;
            }
            self.release(index, order);
            index += block_frames(order);
        }
        self.total += pages;
        Ok(())
    }

    /// Alloue un bloc de `2^order` trames, aligné sur sa taille ; renvoie
    /// l'adresse de sa première trame. Le contenu des trames n'est ni lu ni
    /// écrit : à l'appelant de les mettre à zéro.
    pub fn allocate(&mut self, order: usize) -> Result<PhysAddr, FrameError> {
        if order > MAX_ORDER {
            return Err(FrameError::OrderTooLarge);
        }
        let mut k = (order..ORDERS)
            .find(|k| self.heads[*k] != NONE)
            .ok_or(FrameError::OutOfFrames)?;
        let index = self.heads[k] as usize;
        self.unlink(index, k);
        // Découpage : la moitié haute de chaque niveau reste libre.
        while k > order {
            k -= 1;
            self.push(index + block_frames(k), k);
        }
        self.meta[index].state = STATE_ALLOCATED | order as u8;
        self.free -= block_frames(order) as u64;
        Ok(PhysAddr::new(index as u64 * PAGE_SIZE))
    }

    /// Rend le bloc d'ordre `order` qui commence à `frame`, et le fusionne
    /// avec ses compagnons libres. Refuse, sans rien changer, un ordre trop
    /// grand, une adresse non alignée, une trame hors des métadonnées, et
    /// tout ce qui n'est pas un bloc alloué à cet ordre (`NotAllocated` :
    /// double libération comprise).
    pub fn free(&mut self, frame: PhysAddr, order: usize) -> Result<(), FrameError> {
        if order > MAX_ORDER {
            return Err(FrameError::OrderTooLarge);
        }
        if !frame.as_u64().is_multiple_of(PAGE_SIZE) {
            return Err(FrameError::Misaligned);
        }
        let index = frame.as_u64() / PAGE_SIZE;
        if index >= self.meta.len() as u64 {
            return Err(FrameError::OutOfRange);
        }
        let index = index as usize;
        if self.meta[index].state != STATE_ALLOCATED | order as u8 {
            return Err(FrameError::NotAllocated);
        }
        self.release(index, order);
        Ok(())
    }

    /// Trames libres.
    pub fn free_frames(&self) -> u64 {
        self.free
    }

    /// Trames données à l'allocateur (libres ou allouées).
    pub fn total_frames(&self) -> u64 {
        self.total
    }

    /// Met le bloc `index` d'ordre `order` (première trame encore marquée
    /// réservée ou allouée, trames intérieures marquées) dans les listes
    /// libres, fusionné avec ses compagnons libres de même ordre.
    fn release(&mut self, mut index: usize, mut order: usize) {
        self.free += block_frames(order) as u64;
        while order < MAX_ORDER {
            let buddy = index ^ block_frames(order);
            if buddy >= self.meta.len() || self.meta[buddy].state != STATE_FREE | order as u8 {
                break;
            }
            self.unlink(buddy, order);
            let (low, high) = (index.min(buddy), index.max(buddy));
            self.meta[high].state = STATE_INNER;
            index = low;
            order += 1;
        }
        self.push(index, order);
    }

    /// Ajoute le bloc `index` en tête de la liste libre de l'ordre `order`.
    fn push(&mut self, index: usize, order: usize) {
        let head = self.heads[order];
        if head != NONE {
            self.meta[head as usize].prev = index as u32;
        }
        self.meta[index] = FrameMeta {
            next: head,
            prev: NONE,
            state: STATE_FREE | order as u8,
        };
        self.heads[order] = index as u32;
    }

    /// Retire le bloc libre `index` de la liste de l'ordre `order` (son
    /// état est ensuite réécrit par l'appelant).
    fn unlink(&mut self, index: usize, order: usize) {
        let FrameMeta { next, prev, .. } = self.meta[index];
        if prev == NONE {
            self.heads[order] = next;
        } else {
            self.meta[prev as usize].next = next;
        }
        if next != NONE {
            self.meta[next as usize].prev = prev;
        }
        self.meta[index].state = STATE_INNER;
    }

    /// Longueur de la liste libre de l'ordre `order`.
    #[cfg(test)]
    fn free_list_len(&self, order: usize) -> u64 {
        let mut len = 0;
        let mut index = self.heads[order];
        while index != NONE {
            len += 1;
            index = self.meta[index as usize].next;
        }
        len
    }
}

/// Plage de trames physiques : `pages` trames à partir de l'adresse
/// `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRange {
    pub start: u64,
    pub pages: u64,
}

/// Amorçage de l'allocateur, décidé d'après les régions de mémoire libre :
/// trames couvertes et emplacement des métadonnées.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bootstrap {
    /// Trames couvertes par les métadonnées : jusqu'à la plus haute trame
    /// libre, `MAX_FRAMES` au plus.
    pub frames: u64,
    /// Adresse physique des métadonnées : début de la première région
    /// libre, alignée, qui les contient.
    pub meta_start: u64,
    /// Pages occupées par les métadonnées.
    pub meta_pages: u64,
}

impl Bootstrap {
    /// Part de la région libre `region` à donner à l'allocateur : rognée
    /// aux trames couvertes, et privée des métadonnées si elle les porte ;
    /// `None` s'il ne reste rien. Une région non alignée est rendue telle
    /// quelle : `add_region` la refusera.
    pub fn handed_over(&self, region: FrameRange) -> Option<FrameRange> {
        if !region.start.is_multiple_of(PAGE_SIZE) {
            return Some(region);
        }
        let mut first = region.start / PAGE_SIZE;
        let mut pages = region.pages.min(self.frames.saturating_sub(first));
        if region.start == self.meta_start {
            first += self.meta_pages;
            pages = pages.saturating_sub(self.meta_pages);
        }
        (pages > 0).then_some(FrameRange {
            start: first * PAGE_SIZE,
            pages,
        })
    }
}

/// Plan d'amorçage pour les régions libres `usable` : métadonnées pour
/// chaque trame jusqu'à la plus haute trame libre (`MAX_FRAMES` au plus),
/// placées au début de la première région alignée assez grande. `None` si
/// aucune région ne peut les recevoir.
pub fn plan_bootstrap(usable: impl Iterator<Item = FrameRange> + Clone) -> Option<Bootstrap> {
    let frames = usable
        .clone()
        .map(|r| r.start.saturating_add(r.pages.saturating_mul(PAGE_SIZE)) / PAGE_SIZE)
        .max()?
        .min(MAX_FRAMES);
    let meta_pages = (frames * size_of::<FrameMeta>() as u64).div_ceil(PAGE_SIZE);
    let mut plan = Bootstrap {
        frames,
        meta_start: 0,
        meta_pages,
    };
    let holder = usable
        .filter(|r| r.start.is_multiple_of(PAGE_SIZE))
        .find(|r| {
            let covered = r.pages.min(frames.saturating_sub(r.start / PAGE_SIZE));
            meta_pages > 0 && covered >= meta_pages
        })?;
    plan.meta_start = holder.start;
    Some(plan)
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
