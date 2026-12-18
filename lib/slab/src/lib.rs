//! Allocateur d'objets du noyau Basalte, par compte. Les objets ne vont pas
//! sur le tas du noyau (un processus pourrait l'épuiser seul) : chaque
//! compte a ses pages de slab, prises dans l'allocateur de trames, débitées
//! à ce compte et lues par la projection physique. Conception d'ensemble,
//! 4.2 (quotas) et 6.3 (décisions du jalon 1.4).
//!
//! La mémoire n'est vue que par mots de 64 bits à une adresse physique
//! ([`PhysMem`]) et les trames ne viennent que de [`FrameSource`] : la crate
//! reste sans `unsafe`, et les tests de l'hôte comme Miri l'exécutent sur
//! une machine simulée ([`sim`]).
//!
//! Disposition d'une page : un en-tête de 64 octets (liens de la liste des
//! pages partielles, tête des cases libres, nombre de cases prises, classe),
//! puis des cases de la taille de la classe, alignées sur 64 octets. Une
//! case libre porte dans son premier mot l'adresse de la case libre
//! suivante. Une page qui a au moins une case libre est dans la liste des
//! pages partielles de sa classe ; une page pleine en sort ; une page vide
//! est rendue aussitôt et remboursée.
#![no_std]
#![forbid(unsafe_code)]

pub use basalte_abi::Error;
pub use basalte_quota::Account;

/// Mémoire physique, par mots de 64 bits alignés. Le noyau l'implémente par
/// sa projection physique.
pub trait PhysMem {
    /// Mot à l'adresse physique `addr` (alignée sur 8).
    fn read(&self, addr: u64) -> u64;
    /// Écrit `value` à l'adresse physique `addr` (alignée sur 8).
    fn write(&mut self, addr: u64, value: u64);
}

/// Source de trames de 4 Kio.
pub trait FrameSource {
    /// Une trame mise à zéro ; `None` si l'allocateur est vide.
    fn alloc_frame(&mut self) -> Option<u64>;
    /// Rend une trame prise par [`FrameSource::alloc_frame`].
    fn free_frame(&mut self, frame: u64);
}

/// Taille d'une page.
pub const PAGE: u64 = 4096;
/// Tailles des classes d'objets, en octets.
pub const CLASSES: [u64; 6] = [64, 128, 256, 512, 1024, 2048];
/// Octets de l'en-tête d'une page de slab.
pub const HEADER_BYTES: u64 = 64;
/// Mots des têtes de listes d'un compte : une par classe.
pub const HEADS_WORDS: u64 = CLASSES.len() as u64;

// Mots de l'en-tête d'une page.
const NEXT: u64 = 0;
const PREV: u64 = 8;
const FREE: u64 = 16;
const USED: u64 = 24;
const CLASS: u64 = 32;

/// Classe d'un objet de `size` octets ; `None` pour 0 ou plus de 2 048.
pub const fn class_of(size: u64) -> Option<usize> {
    let mut c = 0;
    while c < CLASSES.len() {
        if size != 0 && size <= CLASSES[c] {
            return Some(c);
        }
        c += 1;
    }
    None
}

/// Cases d'une page de la classe `class`.
pub const fn slots_per_page(class: usize) -> u64 {
    (PAGE - HEADER_BYTES) / CLASSES[class]
}

/// Prend un objet de `size` octets, mis à zéro, aligné sur 64 octets, dans
/// les pages du compte dont les têtes de listes sont à `heads`
/// ([`HEADS_WORDS`] mots). Une page neuve est débitée à `account` :
/// `QuotaExceeded` sans quota, `OutOfMemory` (rien débité) sans trame ;
/// `InvalidArgument` pour une taille hors classe (faute du noyau).
pub fn alloc<M: PhysMem + FrameSource>(
    m: &mut M,
    heads: u64,
    account: &mut Account,
    size: u64,
) -> Result<u64, Error> {
    let class = class_of(size).ok_or(Error::InvalidArgument)?;
    let head = heads + 8 * class as u64;
    let mut page = m.read(head);
    if page == 0 {
        account.charge(1)?;
        let Some(frame) = m.alloc_frame() else {
            account.refund(1);
            return Err(Error::OutOfMemory);
        };
        page = frame;
        let size = CLASSES[class];
        let slots = slots_per_page(class);
        for k in 0..slots {
            let slot = page + HEADER_BYTES + k * size;
            let next = if k + 1 < slots { slot + size } else { 0 };
            m.write(slot, next);
        }
        m.write(page + FREE, page + HEADER_BYTES);
        m.write(page + CLASS, class as u64);
        push(m, head, page);
    }
    let slot = m.read(page + FREE);
    let next = m.read(slot);
    m.write(page + FREE, next);
    m.write(page + USED, m.read(page + USED) + 1);
    if next == 0 {
        unlink(m, head, page);
    }
    for w in 0..CLASSES[class] / 8 {
        m.write(slot + 8 * w, 0);
    }
    Ok(slot)
}

/// Rend l'objet `object` pris par [`alloc`] avec les mêmes `heads` ; sa page
/// est rendue et remboursée à `account` si elle devient vide.
pub fn free_object<M: PhysMem + FrameSource>(
    m: &mut M,
    heads: u64,
    account: &mut Account,
    object: u64,
) {
    let page = object & !(PAGE - 1);
    let class = m.read(page + CLASS);
    let head = heads + 8 * class;
    let was_full = m.read(page + FREE) == 0;
    m.write(object, m.read(page + FREE));
    m.write(page + FREE, object);
    let used = m.read(page + USED) - 1;
    m.write(page + USED, used);
    if used == 0 {
        if !was_full {
            unlink(m, head, page);
        }
        m.free_frame(page);
        account.refund(1);
    } else if was_full {
        push(m, head, page);
    }
}

/// Met `page` en tête de la liste `head`.
fn push(m: &mut impl PhysMem, head: u64, page: u64) {
    let first = m.read(head);
    m.write(page + NEXT, first);
    m.write(page + PREV, 0);
    if first != 0 {
        m.write(first + PREV, page);
    }
    m.write(head, page);
}

/// Retire `page` de la liste `head`.
fn unlink(m: &mut impl PhysMem, head: u64, page: u64) {
    let next = m.read(page + NEXT);
    let prev = m.read(page + PREV);
    if prev == 0 {
        m.write(head, next);
    } else {
        m.write(prev + NEXT, next);
    }
    if next != 0 {
        m.write(next + PREV, prev);
    }
    m.write(page + NEXT, 0);
    m.write(page + PREV, 0);
}

/// Machine simulée pour les tests de l'hôte : trames numérotées à partir de
/// 1 Mio, mémoire dans une table, toute lecture ou écriture hors d'une
/// trame prise (ou d'une plage déclarée par [`sim::SimMachine::add_ram`])
/// panique.
#[cfg(any(test, feature = "sim"))]
pub mod sim {
    // `alloc` et non `std` : avec la fonctionnalité unifiée dans un `cargo
    // clippy --workspace`, la crate est aussi compilée pour le noyau, qui
    // n'a pas `std` (il a un allocateur global).
    extern crate alloc;

    use alloc::collections::BTreeMap;
    use alloc::vec;
    use alloc::vec::Vec;

    use super::{FrameSource, PAGE, PhysMem};

    /// Première trame simulée.
    pub const FIRST_FRAME: u64 = 0x10_0000;

    /// État visible d'une [`SimMachine`], rendu par
    /// [`SimMachine::snapshot`] : seule l'égalité compte.
    #[derive(PartialEq, Eq)]
    pub struct Snapshot {
        taken: Vec<usize>,
        contents: Vec<u64>,
        free: Vec<u64>,
        extra: Vec<(u64, u64)>,
    }

    /// Machine simulée : les trames sont un tableau de mots (rapide sous
    /// Miri) ; les plages déclarées par [`SimMachine::add_ram`] vont dans
    /// une table à part.
    #[derive(Debug, Default)]
    pub struct SimMachine {
        frames: Vec<u64>,
        taken: Vec<bool>,
        free: Vec<u64>,
        extra: BTreeMap<u64, u64>,
        ram: Vec<(u64, u64)>,
    }

    impl SimMachine {
        /// Machine de `frames` trames libres.
        pub fn new(frames: usize) -> Self {
            let free = (0..frames as u64)
                .rev()
                .map(|i| FIRST_FRAME + i * PAGE)
                .collect();
            Self {
                frames: vec![0; frames * (PAGE as usize / 8)],
                taken: vec![false; frames],
                free,
                ..Self::default()
            }
        }

        /// Trames encore libres.
        pub fn free_frames(&self) -> usize {
            self.free.len()
        }

        /// Vrai si `frame` est prise.
        pub fn is_taken(&self, frame: u64) -> bool {
            self.frame_index(frame).is_some_and(|i| self.taken[i])
        }

        /// Déclare `[start, end)` lisible sans être une trame prise
        /// (mémoire du noyau, arène), hors des trames simulées.
        pub fn add_ram(&mut self, start: u64, end: u64) {
            self.ram.push((start, end));
        }

        /// Met à zéro la page `frame`, trame prise ou page d'une plage
        /// déclarée, d'un bloc (un `write` par mot serait lent sous Miri).
        pub fn zero_frame(&mut self, frame: u64) {
            let words = PAGE as usize / 8;
            match self.slot(frame) {
                Some(w) => self.frames[w..w + words].fill(0),
                None => {
                    let end = frame + PAGE;
                    let mut rest = self.extra.split_off(&frame);
                    let mut after = rest.split_off(&end);
                    self.extra.append(&mut after);
                }
            }
        }

        /// Deux trames contiguës, la première alignée sur 8 Kio, mises à
        /// zéro ; `None` s'il n'y en a pas.
        pub fn alloc_pair(&mut self) -> Option<u64> {
            let first = self
                .free
                .iter()
                .copied()
                .find(|&f| f.is_multiple_of(2 * PAGE) && self.free.contains(&(f + PAGE)))?;
            for frame in [first, first + PAGE] {
                self.free.retain(|&f| f != frame);
                let i = self.frame_index(frame).expect("trame simulée");
                self.taken[i] = true;
                let words = PAGE as usize / 8;
                self.frames[i * words..(i + 1) * words].fill(0);
            }
            Some(first)
        }

        /// `2^order` trames libres contiguës, alignées sur leur taille, la
        /// plus basse d'abord, mises à zéro (le bloc du buddy du noyau) ;
        /// `None` s'il n'y en a pas.
        pub fn alloc_block(&mut self, order: u32) -> Option<u64> {
            let count = 1usize << order;
            let align = (count as u64) * PAGE;
            let first = (0..self.taken.len())
                .filter(|&i| (FIRST_FRAME + i as u64 * PAGE).is_multiple_of(align))
                .find(|&i| {
                    i + count <= self.taken.len() && !self.taken[i..i + count].contains(&true)
                })?;
            let base = FIRST_FRAME + first as u64 * PAGE;
            let end = base + align;
            self.free.retain(|&f| f < base || f >= end);
            self.taken[first..first + count].fill(true);
            let words = PAGE as usize / 8;
            self.frames[first * words..(first + count) * words].fill(0);
            Some(base)
        }

        /// Photographie de l'état visible : contenu de chaque trame prise,
        /// ordre des trames libres, mots des plages déclarées. Deux machines
        /// menées par les mêmes opérations ont la même ; une écriture de
        /// plus ou de moins la change. Copie de blocs comparée par `==`
        /// (sans collision) : sous Miri, copies et comparaisons de blocs
        /// sont des primitives, alors qu'une empreinte mot à mot y coûtait
        /// près de 4 s par appel sur une machine de 4 096 trames.
        pub fn snapshot(&self) -> Snapshot {
            let words = PAGE as usize / 8;
            let taken: Vec<usize> = (0..self.taken.len()).filter(|&i| self.taken[i]).collect();
            let mut contents = Vec::with_capacity(taken.len() * words);
            for &i in &taken {
                contents.extend_from_slice(&self.frames[i * words..(i + 1) * words]);
            }
            Snapshot {
                taken,
                contents,
                free: self.free.clone(),
                extra: self.extra.iter().map(|(&a, &w)| (a, w)).collect(),
            }
        }

        fn frame_index(&self, addr: u64) -> Option<usize> {
            let i = usize::try_from(addr.checked_sub(FIRST_FRAME)? / PAGE).ok()?;
            (i < self.taken.len()).then_some(i)
        }

        /// Mot de trame à `addr` si elle est prise ; `None` pour une plage
        /// déclarée ; panique ailleurs.
        fn slot(&self, addr: u64) -> Option<usize> {
            assert!(addr.is_multiple_of(8), "accès non aligné à {addr:#x}");
            match self.frame_index(addr) {
                Some(i) if self.taken[i] => Some(((addr - FIRST_FRAME) / 8) as usize),
                _ => {
                    let ram = self.ram.iter().any(|&(s, e)| s <= addr && addr < e);
                    assert!(ram, "accès hors trame prise à {addr:#x}");
                    None
                }
            }
        }
    }

    impl PhysMem for SimMachine {
        fn read(&self, addr: u64) -> u64 {
            match self.slot(addr) {
                Some(w) => self.frames[w],
                None => self.extra.get(&addr).copied().unwrap_or(0),
            }
        }

        fn write(&mut self, addr: u64, value: u64) {
            match self.slot(addr) {
                Some(w) => self.frames[w] = value,
                None => {
                    self.extra.insert(addr, value);
                }
            }
        }
    }

    impl FrameSource for SimMachine {
        fn alloc_frame(&mut self) -> Option<u64> {
            let frame = self.free.pop()?;
            let i = self.frame_index(frame).expect("trame simulée");
            self.taken[i] = true;
            let words = PAGE as usize / 8;
            self.frames[i * words..(i + 1) * words].fill(0);
            Some(frame)
        }

        fn free_frame(&mut self, frame: u64) {
            let i = self.frame_index(frame).expect("trame simulée");
            assert!(self.taken[i], "trame {frame:#x} rendue deux fois");
            assert!(frame.is_multiple_of(PAGE), "trame {frame:#x} non alignée");
            self.taken[i] = false;
            // Le contenu reste jusqu'à la prochaine prise (mise à zéro à
            // l'allocation, comme le noyau) : une lecture après libération
            // panique, elle ne lit pas des zéros.
            self.free.push(frame);
        }
    }
}

#[cfg(test)]
mod tests;
