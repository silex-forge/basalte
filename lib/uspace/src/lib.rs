//! Espace utilisateur, sans matériel : bornes de l'espace d'un processus et
//! validation de toute plage `(adresse, longueur)` venue de lui, avant que
//! le noyau ne la copie (`kernel/src/usercopy.rs`, seul module qui touche
//! la mémoire utilisateur). Plan du jalon 1.5, « Mémoire utilisateur ».
#![no_std]
#![forbid(unsafe_code)]

/// Première adresse utilisateur : les 64 premiers Kio ne sont jamais
/// projetés (un pointeur nul, même décalé, est une faute).
pub const USER_MIN: u64 = basalte_abi::USER_START;

/// Fin (exclue) de l'espace utilisateur : la dernière page sous 2⁴⁷ n'est
/// jamais projetable, si bien qu'un `syscall` placé tout en haut ne peut
/// pas rendre un `rcx` hors de la moitié basse (`SYSRET` lève `#GP` à
/// l'anneau 0 si `rcx` n'est pas canonique, SDM vol. 2B, « 64-Bit Mode
/// Exceptions »).
pub const USER_TOP: u64 = basalte_abi::USER_END;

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

/// Pages de la pile d'`init` (256 Kio), sous lesquelles une page de garde
/// reste sans projection.
pub const INIT_STACK_PAGES: u64 = 64;

/// Plus grande étendue d'`init` acceptée : 1 Gio (borne aussi `base +
/// étendue`, qui ne peut pas déborder).
pub const INIT_MAX_SPAN: u64 = 1 << 30;

const GIB: u64 = 1 << 30;
const PAGE: u64 = 4096;
const BIG_PAGE: u64 = 2 << 20;
const IMAGE_RANGE: (u64, u64) = (4 * GIB, 64 * GIB);
const STACK_RANGE: (u64, u64) = (64 * GIB, 128 * GIB);

/// Placement d'`init` (plan du jalon 1.5, « Placement aléatoire »).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InitLayout {
    /// Base de l'image, alignée sur 2 Mio, dans `[4 Gio, 64 Gio)`.
    pub base: u64,
    /// Sommet de la pile (aligné sur une page), dans `[64 Gio, 128 Gio)` ;
    /// la pile fait [`INIT_STACK_PAGES`] pages, une page de garde dessous,
    /// le tampon de messages sous la garde, les trois dans une même page
    /// de 2 Mio (0.30.1).
    pub stack_top: u64,
}

impl InitLayout {
    /// Page du tampon de messages du fil initial (plan du jalon 1.5,
    /// « Image de démarrage ») : sous la page de garde de la pile, dans la
    /// même plage.
    pub const fn messages(&self) -> u64 {
        self.stack_top - INIT_STACK_PAGES * PAGE - 2 * PAGE
    }
}

/// Ce qui sert au placement aléatoire d'`init` (0.36.0, constat E-1 de
/// l'audit) : deux tirages de chaque générateur du processeur, s'il répond,
/// et des lectures du TSC.
#[derive(Debug, Clone, Copy, Default)]
pub struct Entropy {
    pub rdrand: Option<(u64, u64)>,
    pub rdseed: Option<(u64, u64)>,
    pub tsc: [u64; 2],
}

/// Deux mots pour [`init_layout`], et les générateurs qui y ont contribué.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mixed {
    pub words: (u64, u64),
    pub rdrand: bool,
    pub rdseed: bool,
}

/// Bijection de 64 bits où chaque bit de l'entrée touche chaque bit de la
/// sortie (finale de SplitMix64).
const fn scramble(mut x: u64) -> u64 {
    x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ x >> 31
}

impl Entropy {
    /// Mélange tout ce qui a répondu. Un générateur qui rend deux fois la
    /// même valeur est en panne (cas connus : succès annoncé, valeur
    /// constante) : il ne compte pas. Aucune source, même mauvaise, n'ôte
    /// ce qu'une autre apporte.
    pub fn mix(&self) -> Mixed {
        let sound = |draw: Option<(u64, u64)>| draw.filter(|(a, b)| a != b);
        let (rdrand, rdseed) = (sound(self.rdrand), sound(self.rdseed));
        let mut state = 0x9E37_79B9_7F4A_7C15;
        let pair = |draw: Option<(u64, u64)>| draw.map_or([0, 0], |(a, b)| [a, b]);
        for word in [pair(rdrand), pair(rdseed), self.tsc].into_iter().flatten() {
            state = scramble(state ^ word).wrapping_add(0x9E37_79B9_7F4A_7C15);
        }
        // Le second mot reçoit en plus le second tirage : deux mots de 64
        // bits d'aléa, pas un mot et sa transformée.
        let second = pair(rdrand)[1] ^ pair(rdseed)[1].rotate_left(32);
        Mixed {
            words: (scramble(state), scramble(state.rotate_left(29) ^ second)),
            rdrand: rdrand.is_some(),
            rdseed: rdseed.is_some(),
        }
    }
}

/// Placement d'une image d'`init` de `span` octets d'après deux mots
/// aléatoires : `image` choisit la base, `stack` le sommet de la pile.
/// `None` pour une étendue nulle ou au-delà de [`INIT_MAX_SPAN`].
pub const fn init_layout(image: u64, stack: u64, span: u64) -> Option<InitLayout> {
    if span == 0 || span > INIT_MAX_SPAN {
        return None;
    }
    let image_slots = (IMAGE_RANGE.1 - IMAGE_RANGE.0 - span) / BIG_PAGE + 1;
    let base = IMAGE_RANGE.0 + image % image_slots * BIG_PAGE;
    // Tampon de messages et page de garde sous la pile, le tout dans une
    // seule page de 2 Mio (0.30.1) : une seule table de pages les couvre,
    // prise dès le premier appel du fil. Sinon la pile, en passant plus
    // tard une frontière de 2 Mio, débite une table de plus au processus,
    // gardée jusqu'à sa mort : son compte bouge sans qu'il ait rien
    // demandé. 447 places par page de 2 Mio, à la page près.
    let span = (INIT_STACK_PAGES + 2) * PAGE;
    let per_big = (BIG_PAGE - span) / PAGE + 1;
    let slots = (STACK_RANGE.1 - STACK_RANGE.0) / BIG_PAGE * per_big;
    let slot = stack % slots;
    let low = STACK_RANGE.0 + slot / per_big * BIG_PAGE + slot % per_big * PAGE;
    Some(InitLayout {
        base,
        stack_top: low + span,
    })
}

/// Projections d'un processus au plus (au-delà : `Exhausted`).
pub const MAX_MAPPINGS: u64 = 4096;

/// Premier indice `i` de `[0, len)` dont la clé `key_at(i)` n'est pas
/// inférieure à `key` (`len` si aucune), les clés croissantes. Au plus
/// ⌈log2(len + 1)⌉ appels de `key_at` : 13 pour [`MAX_MAPPINGS`]. Table
/// triée des projections d'un espace (clé : adresse de début).
pub fn lower_bound(len: usize, key: u64, mut key_at: impl FnMut(usize) -> u64) -> usize {
    let (mut low, mut high) = (0, len);
    while low < high {
        let mid = low + (high - low) / 2;
        if key_at(mid) < key {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low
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
///
/// Chaque case porte aussi « vue utilisateur à vider » (tables isolées :
/// le PCID utilisateur est `pcid | 0x800`) : levé quand la case est prise
/// neuve ou qu'une page de l'espace actif est retirée sans `INVPCID`,
/// baissé par la sortie qui vide.
#[derive(Clone, Debug)]
pub struct PcidCache {
    roots: [u64; PCID_SLOTS],
    used: [u64; PCID_SLOTS],
    user_flush: [bool; PCID_SLOTS],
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
            user_flush: [false; PCID_SLOTS],
            clock: 0,
        }
    }

    /// Case de `root` (jamais 0 : 0 marque une case libre).
    fn slot(&self, root: u64) -> Option<usize> {
        if root == 0 {
            return None;
        }
        self.roots.iter().position(|&r| r == root)
    }

    /// PCID de l'espace `root` (non nul), case reprise s'il n'en a pas.
    pub fn assign(&mut self, root: u64) -> Pcid {
        self.clock += 1;
        let (slot, fresh) = match self.slot(root) {
            Some(i) => (i, false),
            None => {
                let oldest = (0..PCID_SLOTS).min_by_key(|&i| self.used[i]).unwrap_or(0);
                self.roots[oldest] = root;
                self.user_flush[oldest] = true;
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
        self.slot(root).map(|i| i as u16 + 1)
    }

    /// PCID de `root` pour la sortie vers sa vue utilisateur, et s'il faut
    /// la vider (marque baissée) ; `None` hors du cache.
    pub fn user_view(&mut self, root: u64) -> Option<Pcid> {
        let i = self.slot(root)?;
        let fresh = core::mem::replace(&mut self.user_flush[i], false);
        Some(Pcid {
            pcid: i as u16 + 1,
            fresh,
        })
    }

    /// La prochaine sortie vers `root` vide sa vue utilisateur.
    pub fn flush_user_view(&mut self, root: u64) {
        if let Some(i) = self.slot(root) {
            self.user_flush[i] = true;
        }
    }

    /// Retire `root` du cache : sa prochaine reprise prendra une case
    /// neuve, à vider.
    pub fn invalidate(&mut self, root: u64) {
        if let Some(i) = self.slot(root) {
            self.roots[i] = 0;
            self.used[i] = 0;
        }
    }

    /// Retire du cache tout espace sauf `active` (projection du noyau
    /// changée : ses pages, non globales sous tables isolées, peuvent être
    /// en cache sous chaque PCID ; celui de l'espace actif est l'affaire
    /// d'`invlpg`).
    pub fn invalidate_all_but(&mut self, active: u64) {
        for i in 0..PCID_SLOTS {
            if self.roots[i] != active {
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

pub mod lock;

#[cfg(test)]
mod lock_tests;
#[cfg(test)]
mod tests;

/// Nom qu'un lanceur donne à son enfant (`process_name`, 0.32.0), tiré de
/// son premier argument : dernier élément du chemin, sans extension,
/// majuscules en minuscules, espace et souligné en tiret, tout autre
/// octet hors de l'alphabet (minuscules, chiffres, tiret) retiré, sans
/// tiret en tête, 15 octets au plus. Longueur 0 : rien ne reste, l'enfant
/// n'est pas nommé.
pub fn process_name_of(arg: &str) -> ([u8; 15], usize) {
    let base = arg.rsplit('/').next().unwrap_or("");
    let stem = match base.rfind('.') {
        Some(dot) if dot > 0 => &base[..dot],
        _ => base,
    };
    let mut out = [0u8; 15];
    let mut len = 0;
    for b in stem.bytes() {
        let c = match b {
            b'a'..=b'z' | b'0'..=b'9' | b'-' => b,
            b'A'..=b'Z' => b.to_ascii_lowercase(),
            b' ' | b'_' => b'-',
            _ => continue,
        };
        if (c == b'-' && len == 0) || len == out.len() {
            continue;
        }
        out[len] = c;
        len += 1;
    }
    (out, len)
}
