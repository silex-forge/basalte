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

use basalte_arch::PAGE_SIZE;
use basalte_paging::PhysAddr;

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

    /// Nombre de blocs libres de chaque ordre, en parcourant les listes
    /// libres : une fois tout rendu, la même suite qu'avant prouve que
    /// toutes les fusions ont eu lieu.
    pub fn free_blocks(&self) -> [u64; ORDERS] {
        let mut counts = [0; ORDERS];
        for (order, count) in counts.iter_mut().enumerate() {
            let mut index = self.heads[order];
            while index != NONE {
                *count += 1;
                index = self.meta[index as usize].next;
            }
        }
        counts
    }

    /// Vérifie, pour les tests, l'intégrité des listes libres : chaque
    /// tête sans prédécesseur, liens `prev`/`next` symétriques, chaque bloc
    /// marqué libre de l'ordre de sa liste et aligné sur sa taille, aucune
    /// boucle, et `Σ 2^k × (blocs d'ordre k) == free_frames()`.
    #[cfg(test)]
    fn check_lists(&self) {
        let mut frames = 0;
        for order in 0..ORDERS {
            let mut prev = NONE;
            let mut index = self.heads[order];
            let mut steps = 0;
            while index != NONE {
                let m = self.meta[index as usize];
                assert_eq!(m.prev, prev, "ordre {order}, bloc {index} : lien prev");
                assert_eq!(
                    m.state,
                    STATE_FREE | order as u8,
                    "ordre {order}, bloc {index} : état"
                );
                assert!(
                    (index as usize).is_multiple_of(block_frames(order)),
                    "ordre {order}, bloc {index} : alignement"
                );
                steps += 1;
                assert!(steps <= self.meta.len(), "ordre {order} : boucle");
                frames += block_frames(order) as u64;
                prev = index;
                index = m.next;
            }
        }
        assert_eq!(frames, self.free, "trames des listes et compteur");
    }
}

/// Plage de trames physiques : `pages` trames à partir de l'adresse
/// `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRange {
    pub start: u64,
    pub pages: u64,
}

/// Fin de la mémoire basse (1 Mio). Les trames libres en dessous ne sont
/// jamais données à l'allocateur général et n'y portent jamais ses
/// métadonnées : elles restent en réserve pour le démarrage des autres
/// cœurs (jalon 1.8, dont le code d'entrée en mode réel doit être sous
/// 1 Mio).
pub const LOW_MEMORY_END: u64 = 0x10_0000;

/// Trames entières `[first, end)` de la région libre `region` que
/// l'allocateur général peut gérer : arrondie vers l'intérieur aux pages
/// (début vers le haut, fin vers le bas), privée de ce qui est sous
/// `LOW_MEMORY_END` ; `None` s'il ne reste aucune trame.
fn managed_frames(region: FrameRange) -> Option<(u64, u64)> {
    let end = region
        .start
        .saturating_add(region.pages.saturating_mul(PAGE_SIZE))
        / PAGE_SIZE;
    let first = region
        .start
        .div_ceil(PAGE_SIZE)
        .max(LOW_MEMORY_END / PAGE_SIZE);
    (first < end).then_some((first, end))
}

/// Amorçage de l'allocateur, décidé d'après les régions de mémoire libre :
/// trames couvertes et emplacement des métadonnées.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bootstrap {
    /// Trames couvertes par les métadonnées (indices `0..frames`) : jusqu'à
    /// la plus haute trame libre, `MAX_FRAMES` au plus, moins les plus
    /// hautes régions si les métadonnées n'auraient tenu nulle part.
    pub frames: u64,
    /// Adresse physique des métadonnées : première trame entière, au-dessus
    /// de `LOW_MEMORY_END`, de la première région libre qui les contient.
    pub meta_start: u64,
    /// Pages occupées par les métadonnées.
    pub meta_pages: u64,
    /// Trames libres gérables (au-dessus de `LOW_MEMORY_END`) laissées hors
    /// de l'allocateur parce qu'elles sont au-delà de `frames`.
    pub unmanaged: u64,
    /// Plage contiguë découpée avant l'amorçage (l'arène DMA du jalon
    /// 1.4), jamais donnée à l'allocateur ; voir [`Bootstrap::with_arena`].
    pub arena: Option<FrameRange>,
}

impl Bootstrap {
    /// Part de la région libre `region` à donner à l'allocateur : arrondie
    /// vers l'intérieur aux pages, privée de la mémoire basse, rognée aux
    /// trames couvertes, et privée des métadonnées si elle les porte ;
    /// `None` s'il ne reste rien.
    pub fn handed_over(&self, region: FrameRange) -> Option<FrameRange> {
        let (mut first, end) = managed_frames(region)?;
        let end = end.min(self.frames);
        if first * PAGE_SIZE == self.meta_start {
            first += self.meta_pages;
        }
        (first < end).then(|| FrameRange {
            start: first * PAGE_SIZE,
            pages: end - first,
        })
    }

    /// Le même plan, avec une plage de `bytes` octets alignée sur `align`
    /// (puissance de deux, multiple de la page) découpée dans la première
    /// part donnée à l'allocateur ([`Bootstrap::handed_over`]) qui la
    /// contient, à sa plus basse adresse alignée : jamais sous 1 Mio, jamais
    /// sur les métadonnées. `None` si aucune région n'a la place.
    pub fn with_arena(
        &self,
        usable: impl Iterator<Item = FrameRange>,
        bytes: u64,
        align: u64,
    ) -> Option<Self> {
        let arena = usable
            .filter_map(|r| self.handed_over(r))
            .find_map(|part| {
                let start = part.start.checked_next_multiple_of(align)?;
                let end = part.start + part.pages * PAGE_SIZE;
                (start.checked_add(bytes)? <= end).then_some(FrameRange {
                    start,
                    pages: bytes / PAGE_SIZE,
                })
            })?;
        Some(Self {
            arena: Some(arena),
            ..*self
        })
    }

    /// Morceaux de la région libre `region` à donner à l'allocateur : la
    /// part de [`Bootstrap::handed_over`], privée de l'arène si elle la
    /// porte (deux morceaux au plus, celui d'avant puis celui d'après).
    pub fn pieces(&self, region: FrameRange) -> [Option<FrameRange>; 2] {
        let Some(part) = self.handed_over(region) else {
            return [None, None];
        };
        let end = part.start + part.pages * PAGE_SIZE;
        match self.arena {
            Some(a) if a.start >= part.start && a.start < end => {
                let a_end = a.start + a.pages * PAGE_SIZE;
                let piece = |s: u64, e: u64| {
                    (s < e).then_some(FrameRange {
                        start: s,
                        pages: (e - s) / PAGE_SIZE,
                    })
                };
                [piece(part.start, a.start), piece(a_end, end)]
            }
            _ => [Some(part), None],
        }
    }
}

/// Plan d'amorçage pour les régions libres `usable` (disjointes) :
/// métadonnées pour chaque trame jusqu'à la plus haute trame gérable
/// (`MAX_FRAMES` au plus), placées au début de la première région assez
/// grande (trames entières au-dessus de `LOW_MEMORY_END`). Si aucune ne
/// peut les recevoir, les plus hautes régions sont laissées hors de
/// l'allocateur, une à une, jusqu'à ce que les métadonnées tiennent
/// (`Bootstrap::unmanaged`). `None` s'il ne reste rien qui tienne.
pub fn plan_bootstrap(usable: impl Iterator<Item = FrameRange> + Clone) -> Option<Bootstrap> {
    let spans = usable.filter_map(managed_frames);
    // Couvertures essayées : la fin de chaque région, de la plus haute à
    // la plus basse.
    let mut limit = u64::MAX;
    loop {
        let frames = spans
            .clone()
            .map(|(_, end)| end.min(MAX_FRAMES))
            .filter(|end| *end < limit)
            .max()?;
        if let Some(meta_start) = place_metadata(spans.clone(), frames) {
            let unmanaged = spans
                .map(|(first, end)| end.saturating_sub(first.max(frames)))
                .sum();
            return Some(Bootstrap {
                frames,
                meta_start,
                meta_pages: meta_pages(frames),
                unmanaged,
                arena: None,
            });
        }
        limit = frames;
    }
}

/// Pages de métadonnées pour `frames` trames.
fn meta_pages(frames: u64) -> u64 {
    (frames * size_of::<FrameMeta>() as u64).div_ceil(PAGE_SIZE)
}

/// Adresse de la première trame de la première région de `spans` dont la
/// part couverte (sous `frames`) peut recevoir les métadonnées de `frames`
/// trames.
fn place_metadata(mut spans: impl Iterator<Item = (u64, u64)>, frames: u64) -> Option<u64> {
    let pages = meta_pages(frames);
    spans
        .find(|(first, end)| end.min(&frames).saturating_sub(*first) >= pages)
        .map(|(first, _)| first * PAGE_SIZE)
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
