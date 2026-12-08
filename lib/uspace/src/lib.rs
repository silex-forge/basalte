//! Espace utilisateur, sans matériel : bornes de l'espace d'un processus et
//! validation de toute plage `(adresse, longueur)` venue de lui, avant que
//! le noyau ne la copie (`kernel/src/usercopy.rs`, seul module qui touche
//! la mémoire utilisateur). Plan du jalon 1.5, « Mémoire utilisateur ».
#![no_std]
#![forbid(unsafe_code)]

/// Première adresse utilisateur : les 64 premiers Kio ne sont jamais
/// projetés (un pointeur nul, même décalé, est une faute).
pub const USER_MIN: u64 = silex_abi::USER_START;

/// Fin (exclue) de l'espace utilisateur : la dernière page sous 2⁴⁷ n'est
/// jamais projetable, si bien qu'un `syscall` placé tout en haut ne peut
/// pas rendre un `rcx` hors de la moitié basse (`SYSRET` lève `#GP` à
/// l'anneau 0 si `rcx` n'est pas canonique, SDM vol. 2B, « 64-Bit Mode
/// Exceptions »).
pub const USER_TOP: u64 = silex_abi::USER_END;

/// Fin (exclue) de la plage `[addr, addr + len)` si elle ne déborde pas et
/// reste dans `[USER_MIN, USER_TOP]` ; une longueur nulle est permise.
pub const fn user_range(addr: u64, len: u64) -> Option<u64> {
    if addr < USER_MIN {
        return None;
    }
    match addr.checked_add(len) {
        Some(end) if end <= USER_TOP => Some(end),
        _ => None,
    }
}

/// Vrai si `addr` est une adresse de l'espace utilisateur.
pub const fn is_user_address(addr: u64) -> bool {
    addr >= USER_MIN && addr < USER_TOP
}

/// Cases du cache de PCID d'un cœur.
pub const PCID_SLOTS: usize = 8;

/// PCID donné à un espace : 1 à 8 (vue du noyau ; la vue utilisateur
/// ajoute 0x800), et s'il vient d'être pris (le TLB peut encore tenir des
/// traductions d'un autre espace sous ce PCID : à vider).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pcid {
    pub pcid: u16,
    pub fresh: bool,
}

/// Cache de PCID d'un cœur : 8 cases, la moins récemment servie reprise.
/// Un espace est désigné par sa racine.
#[derive(Clone, Debug)]
pub struct PcidCache {
    roots: [u64; PCID_SLOTS],
    used: [u64; PCID_SLOTS],
    clock: u64,
}

impl Default for PcidCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PcidCache {
    pub const fn new() -> Self {
        Self {
            roots: [0; PCID_SLOTS],
            used: [0; PCID_SLOTS],
            clock: 0,
        }
    }

    /// PCID de l'espace `root` (non nul), case reprise s'il n'en a pas.
    pub fn assign(&mut self, root: u64) -> Pcid {
        self.clock += 1;
        let (slot, fresh) = match self.roots.iter().position(|&r| r == root) {
            Some(i) => (i, false),
            None => {
                let oldest = (0..PCID_SLOTS).min_by_key(|&i| self.used[i]).unwrap_or(0);
                self.roots[oldest] = root;
                (oldest, true)
            }
        };
        self.used[slot] = self.clock;
        Pcid {
            pcid: slot as u16 + 1,
            fresh,
        }
    }

    /// PCID de `root`, s'il est en case.
    pub fn pcid_of(&self, root: u64) -> Option<u16> {
        self.roots
            .iter()
            .position(|&r| r == root)
            .map(|i| i as u16 + 1)
    }

    /// Retire `root` du cache : sa prochaine reprise prendra une case
    /// neuve, à vider.
    pub fn invalidate(&mut self, root: u64) {
        for i in 0..PCID_SLOTS {
            if self.roots[i] == root {
                self.roots[i] = 0;
                self.used[i] = 0;
            }
        }
    }
}

/// Région permise dans la vue utilisateur des tables du noyau.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewRegion {
    pub start: u64,
    pub end: u64,
    pub writable: bool,
    /// Texte d'entrée : seule région exécutable ou globale.
    pub executable: bool,
}

/// Feuille trouvée dans la vue utilisateur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub va: u64,
    pub size: u64,
    pub user: bool,
    pub writable: bool,
    pub executable: bool,
    pub global: bool,
}

/// Vrai si `leaf` est permise : superviseur, entière dans une région de
/// `regions`, inscriptible seulement dans une région inscriptible,
/// exécutable ou globale seulement dans le texte d'entrée.
pub fn entry_view_allowed(regions: &[ViewRegion], leaf: &Leaf) -> bool {
    let Some(end) = leaf.va.checked_add(leaf.size) else {
        return false;
    };
    !leaf.user
        && regions.iter().any(|r| {
            r.start <= leaf.va
                && end <= r.end
                && (!leaf.writable || r.writable)
                && (!(leaf.executable || leaf.global) || r.executable)
        })
}

#[cfg(test)]
mod tests;
