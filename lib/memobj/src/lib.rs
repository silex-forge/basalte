//! Objets `Memory` du noyau Basalte : genres, règles de dérivation, modes
//! de cache (N1), liste des pages d'une mémoire anonyme en arbre, et
//! exclusions de la racine des périphériques. Conception d'ensemble, 4.2 ;
//! décisions du jalon 1.4 en 6.3.
//!
//! Comme `basalte-slab`, la crate ne voit la mémoire physique que par mots
//! ([`PhysMem`]) et ne prend ses trames que par [`FrameSource`] : sans
//! `unsafe`, testée sur l'hôte et sous Miri par la machine simulée.
#![no_std]
#![forbid(unsafe_code)]

pub use basalte_abi::Error;
use basalte_abi::{
    ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, CACHE_DEFAULT, CACHE_WRITE_COMBINING, Rights,
    USER_END, USER_START,
};
use basalte_slab::{FrameSource, PhysMem};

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
    /// La racine des périphériques : tout l'espace physique moins les
    /// exclusions. Elle ne se projette jamais ; elle ne sert qu'à dériver
    /// des `Device` (voir [`DEVICE_ROOT_RIGHTS`]).
    DeviceRoot = 5,
    /// Bloc DMA contigu pris à la demande hors de l'arène
    /// (`memory_create_dma`, 0.19.0) : débité au compte de son créateur,
    /// rendu à sa fin ; ne se dérive pas.
    Pinned = 6,
    /// Épingle d'une mémoire anonyme d'un autre processus (`memory_pin`,
    /// 0.22.0) : ses trames, toutes prises à l'épingle, restent tenues tant
    /// qu'elle vit ; ni projetée, ni dérivée, attachée page par page.
    Lent = 7,
}

/// Droits de la poignée de la racine des périphériques : dériver et
/// déléguer. Ni `READ`, ni `WRITE`, ni `MAP` : elle couvre la mémoire vive
/// (exclue, mais présente dans sa plage) et ne doit atteindre aucune table
/// de pages telle quelle.
pub const DEVICE_ROOT_RIGHTS: Rights = Rights::DUPLICATE
    .union(Rights::TRANSFER)
    .union(Rights::MANAGE);

/// Droits que peut recevoir une dérivée de la racine des périphériques :
/// une plage sûre (contrôlée contre les exclusions) se lit, s'écrit et se
/// projette ; jamais `EXECUTE` (un registre n'est pas du code), jamais
/// `DMA` (réservé à l'arène et aux blocs DMA).
pub const DEVICE_RIGHTS: Rights = Rights::READ
    .union(Rights::WRITE)
    .union(Rights::MAP)
    .union(DEVICE_ROOT_RIGHTS);

impl Kind {
    /// Genre de numéro `n`.
    pub const fn from_u64(n: u64) -> Option<Self> {
        Some(match n {
            0 => Self::Anonymous,
            1 => Self::Window,
            2 => Self::Arena,
            3 => Self::Device,
            4 => Self::ReadOnlyRam,
            5 => Self::DeviceRoot,
            6 => Self::Pinned,
            7 => Self::Lent,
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
    /// `UC` : registres de périphériques (défaut depuis la racine).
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

/// Mode de cache d'une dérivée d'une source de genre `kind` et de mode
/// `inherited`, pour la valeur `requested` de `memory_derive`. Le mode se
/// choisit depuis la racine des périphériques : 0 `UC`, 1 `WC`. Une dérivée
/// d'une plage de périphérique en hérite (0.37.0) : 0 garde le mode de la
/// source, 1 n'est accepté que si elle est `WC` (`AccessDenied` sinon) ;
/// deux projections d'une même page n'ont ainsi deux modes que si le
/// détenteur de la racine l'a voulu. Mémoire vive : 0 seul, `WB`. Toute
/// autre valeur : `InvalidArgument`.
pub const fn cache_for(kind: Kind, inherited: Cache, requested: u64) -> Result<Cache, Error> {
    match (kind, requested) {
        (Kind::DeviceRoot, CACHE_DEFAULT) => Ok(Cache::Uncached),
        (Kind::DeviceRoot, CACHE_WRITE_COMBINING) => Ok(Cache::WriteCombining),
        (Kind::Device, CACHE_DEFAULT) => Ok(inherited),
        (Kind::Device, CACHE_WRITE_COMBINING) => match inherited {
            Cache::WriteCombining => Ok(inherited),
            _ => Err(Error::AccessDenied),
        },
        (Kind::Device | Kind::DeviceRoot, _) => Err(Error::InvalidArgument),
        (_, CACHE_DEFAULT) => Ok(Cache::WriteBack),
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

/// Un pas de la libération de l'arbre de hauteur `height` dont la racine
/// est dans le mot `root`, à partir de la page `cursor` : la page `cursor`,
/// si elle a une trame, passe par `leaf` puis est rendue ; sinon le plus
/// grand sous-arbre vide qui la contient est sauté d'un coup. Les nœuds
/// dont toutes les pages sont passées sont rendus (la racine vidée en
/// dernier). Au plus `height + 1` trames rendues et `height + 1` mots lus
/// par pas. Rend le curseur suivant, `None` quand l'arbre est vide.
pub fn free_step<M: PhysMem + FrameSource>(
    m: &mut M,
    root: u64,
    height: u32,
    cursor: u64,
    mut leaf: impl FnMut(&mut M, u64),
) -> Option<u64> {
    if m.read(root) == 0 {
        return None;
    }
    // `words[l]` : mot de niveau `l` sur le chemin de `cursor` (il couvre
    // 512^l pages).
    let mut words = [0u64; 4];
    let (mut word, mut level, mut span) = (root, height, FANOUT.pow(height));
    let next = loop {
        words[level as usize] = word;
        let value = m.read(word);
        if value == 0 {
            break (cursor / span + 1) * span;
        }
        if level == 0 {
            leaf(m, value);
            m.free_frame(value);
            m.write(word, 0);
            break cursor + 1;
        }
        word = value + entry(level, cursor);
        level -= 1;
        span /= FANOUT;
    };
    // Nœuds au-dessus dont toutes les pages sont passées.
    for l in level + 1..=height {
        if !next.is_multiple_of(FANOUT.pow(l)) {
            break;
        }
        let w = words[l as usize];
        m.free_frame(m.read(w));
        m.write(w, 0);
    }
    (m.read(root) != 0).then_some(next)
}

/// Accès `access` d'une projection (`memory_map`, `memory_protect`) :
/// lecture exigée (une page x86 présente se lit toujours), écriture ou
/// exécution permises, jamais les deux ensemble (W^X : refusé ici depuis
/// 0.28.0, audit A1 ; `basalte-cap` ne le refusait pas quand la mémoire
/// n'avait encore aucun écrivain) ; tout autre bit `InvalidArgument`.
pub const fn check_access(access: u64) -> Result<(), Error> {
    let wx = ACCESS_WRITE | ACCESS_EXECUTE;
    if access & !(ACCESS_READ | wx) != 0 || access & ACCESS_READ == 0 || access & wx == wx {
        Err(Error::InvalidArgument)
    } else {
        Ok(())
    }
}

/// Droits d'une `Memory` qu'exige l'accès `access` (déjà vérifié).
pub const fn rights_of_access(access: u64) -> Rights {
    let mut r = Rights::READ;
    if access & ACCESS_WRITE != 0 {
        r = r.union(Rights::WRITE);
    }
    if access & ACCESS_EXECUTE != 0 {
        r = r.union(Rights::EXECUTE);
    }
    r
}

/// Fin (exclue) de la plage `[start, start + pages × 4096)` si elle est
/// alignée sur la page, non vide et dans `[USER_START, USER_END)`, sans
/// dépassement ; `InvalidArgument` sinon. Sa longueur n'est pas bornée :
/// le travail l'est, par appel (`basalte-cap`, jalon 1.5).
pub const fn user_range(start: u64, pages: u64) -> Result<u64, Error> {
    if pages == 0 || !start.is_multiple_of(4096) || start < USER_START {
        return Err(Error::InvalidArgument);
    }
    match pages.checked_mul(4096) {
        Some(len) => match start.checked_add(len) {
            Some(end) if end <= USER_END => Ok(end),
            _ => Err(Error::InvalidArgument),
        },
        None => Err(Error::InvalidArgument),
    }
}

/// Bits d'adresse d'une entrée de table (12 à 51).
pub const PTE_ADDRESS: u64 = 0x000F_FFFF_FFFF_F000;
const PTE_PRESENT: u64 = 1;
const PTE_WRITABLE: u64 = 1 << 1;
const PTE_USER: u64 = 1 << 2;
const PTE_PWT: u64 = 1 << 3;
const PTE_PCD: u64 = 1 << 4;
/// Bit PAT d'une entrée qui désigne une page de 4 Kio (SDM vol. 3A,
/// 14.12.3) ; bit 12 dans les entrées de pages plus grandes, jamais
/// employées ici.
const PTE_PAT_4K: u64 = 1 << 7;
const PTE_NO_EXECUTE: u64 = 1 << 63;
/// Entrée d'une table intermédiaire d'un espace utilisateur : présente,
/// inscriptible, utilisateur ; la feuille décide.
pub const PTE_TABLE: u64 = PTE_PRESENT | PTE_WRITABLE | PTE_USER;

/// Entrée de 4 Kio d'une page utilisateur vers `frame`, accès `access`
/// (déjà vérifié) : inscriptible avec `ACCESS_WRITE`, exécutable (sans
/// NX) avec `ACCESS_EXECUTE`. Mode de cache par l'indice
/// PAT = 4·PAT + 2·PCD + PWT (SDM vol. 3A, table 14-11) : `WB` entrée 0,
/// `UC` entrée 3 (`PCD|PWT`), `WC` entrée 4 (bit PAT, que le noyau
/// programme à `WC`).
pub const fn pte(frame: u64, access: u64, cache: Cache) -> u64 {
    let mut e = (frame & PTE_ADDRESS) | PTE_PRESENT | PTE_USER;
    if access & ACCESS_EXECUTE == 0 {
        e |= PTE_NO_EXECUTE;
    }
    if access & ACCESS_WRITE != 0 {
        e |= PTE_WRITABLE;
    }
    e | match cache {
        Cache::WriteBack => 0,
        Cache::Uncached => PTE_PCD | PTE_PWT,
        Cache::WriteCombining => PTE_PAT_4K,
    }
}

/// Trame désignée par l'entrée `e`.
pub const fn frame_of(e: u64) -> u64 {
    e & PTE_ADDRESS
}

/// Mode de cache d'une entrée écrite par [`pte`].
pub const fn cache_of(e: u64) -> Cache {
    if e & PTE_PAT_4K != 0 {
        Cache::WriteCombining
    } else if e & PTE_PCD != 0 {
        Cache::Uncached
    } else {
        Cache::WriteBack
    }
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

/// Morceaux de `[start, end)` hors de tout trou de `holes` (plages
/// `[début, fin)`, dans n'importe quel ordre, vides ou chevauchantes
/// permises), rendus dans l'ordre : triés, disjoints, non vides, non
/// contigus. Sans allocation ; quadratique en nombre de trous (le noyau en
/// passe au plus `basalte_acpi::MAX_ECAMS`).
pub fn without(start: u64, end: u64, holes: &[(u64, u64)]) -> Without<'_> {
    Without {
        cursor: start,
        end,
        holes,
    }
}

/// Itérateur de [`without`].
#[derive(Clone, Debug)]
pub struct Without<'a> {
    cursor: u64,
    end: u64,
    holes: &'a [(u64, u64)],
}

impl Iterator for Without<'_> {
    type Item = (u64, u64);

    fn next(&mut self) -> Option<(u64, u64)> {
        while self.cursor < self.end {
            // Le trou non vide qui touche le reste et commence le plus tôt.
            let next_hole = self
                .holes
                .iter()
                .filter(|&&(s, e)| s < e && e > self.cursor && s < self.end)
                .min_by_key(|&&(s, _)| s);
            let Some(&(s, e)) = next_hole else {
                let piece = (self.cursor, self.end);
                self.cursor = self.end;
                return Some(piece);
            };
            // Morceau avant le trou, vide si le trou couvre le curseur ;
            // `e > cursor` : le curseur avance à chaque tour.
            let piece = (self.cursor, s);
            self.cursor = e;
            if piece.0 < piece.1 {
                return Some(piece);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;
