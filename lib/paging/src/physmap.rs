//! Projection de la mémoire physique : choix de la taille et des droits de
//! chaque page, pour que l'alias d'une trame du noyau n'ait jamais plus de
//! droits que le segment qui la contient.

use crate::addr::{PhysAddr, VirtAddr};
use basalte_arch::TABLE_ENTRIES;

use crate::mapper::{LOWER_HALF_ENTRIES, PageSize, TableAccess, translate, visit_tables};
use crate::segment::MapFailure;

/// Plage physique occupée par le noyau (segment ou pile).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KernelRange {
    /// Début (aligné sur 4 Kio).
    pub start: PhysAddr,
    /// Longueur en octets (multiple de 4 Kio).
    pub len: u64,
    /// Le segment est inscriptible.
    pub writable: bool,
}

/// Plage physique de mémoire vive (régions `Usable`, `Loader`, `Kernel`,
/// `AcpiReclaimable`, `AcpiNvs` de la carte du firmware) : ce que la
/// projection physique couvre, et rien d'autre.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RamRange {
    /// Début (aligné sur 4 Kio).
    pub start: PhysAddr,
    /// Longueur en octets (multiple de 4 Kio).
    pub len: u64,
}

impl RamRange {
    const fn new(start: u64, len: u64) -> Self {
        Self {
            start: PhysAddr::new(start),
            len,
        }
    }
}

/// Fin (exclue) de `range`, jusqu'à 2^64 compris.
fn end_of(range: &RamRange) -> u128 {
    u128::from(range.start.as_u64()) + u128::from(range.len)
}

/// Vrai si `[a, a + a_len)` et `[b, b + b_len)` ont au moins un octet en
/// commun (bornes calculées sans débordement).
fn overlaps(a: u64, a_len: u64, b: u64, b_len: u64) -> bool {
    a_len != 0 && b_len != 0 && ((a >= b && a - b < b_len) || (b >= a && b - a < a_len))
}

impl KernelRange {
    /// Vrai si la plage contient au moins un octet de `[start, start + len)`.
    fn overlaps(&self, start: u64, len: u64) -> bool {
        overlaps(self.start.as_u64(), self.len, start, len)
    }
}

impl RamRange {
    /// Vrai si la plage contient au moins un octet de `[start, start + len)`.
    fn overlaps(&self, start: u64, len: u64) -> bool {
        overlaps(self.start.as_u64(), self.len, start, len)
    }

    /// Octets couverts depuis `addr` jusqu'à la fin de la plage ; `None` si
    /// `addr` n'est pas dans la plage.
    fn covered_from(&self, addr: u64) -> Option<u64> {
        let offset = addr.checked_sub(self.start.as_u64())?;
        (offset < self.len).then(|| self.len - offset)
    }
}

/// Vrai si l'union des plages de `ram` couvre tout `[start, start + len)` ;
/// les plages peuvent être dans le désordre, se toucher ou se chevaucher.
fn ram_covers(ram: &[RamRange], start: u64, len: u64) -> bool {
    let (mut cursor, mut left) = (start, len);
    while left > 0 {
        // Plus longue avancée possible depuis `cursor` ; jamais nulle.
        let Some(advance) = ram.iter().filter_map(|r| r.covered_from(cursor)).max() else {
            return false;
        };
        if advance >= left {
            return true;
        }
        // `advance < left` : `cursor + advance < start + len`, sans débordement.
        cursor += advance;
        left -= advance;
    }
    true
}

/// Page de la projection physique à poser (ou non) à une adresse donnée ;
/// une page posée n'est jamais exécutable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PhysmapPage {
    /// Rien à projeter sur ces octets : aucune mémoire vive.
    Unmapped(PageSize),
    /// Une page de `size` octets, inscriptible ou non.
    Mapped { size: PageSize, writable: bool },
}

impl PhysmapPage {
    /// Octets que couvre cette décision : la décision suivante porte sur
    /// l'adresse qui les suit.
    pub const fn size(self) -> PageSize {
        match self {
            Self::Unmapped(size) | Self::Mapped { size, .. } => size,
        }
    }
}

/// Page à poser à `addr` dans la projection physique (`addr` est le début
/// d'un bloc de 2 Mio, ou d'une trame de 4 Kio dans un bloc découpé) :
/// - un bloc de 2 Mio sans aucun octet de mémoire vive n'est pas projeté ;
/// - un bloc entièrement en mémoire vive et sans trame du noyau est une
///   page de 2 Mio inscriptible ;
/// - tout autre bloc est découpé en pages de 4 Kio : une trame qui n'est
///   pas entièrement en mémoire vive (même si elle l'est en partie) n'est
///   pas projetée ; une trame du noyau n'est inscriptible que si sa plage
///   l'est ; les autres trames de mémoire vive le sont.
pub fn physmap_page(kernel: &[KernelRange], ram: &[RamRange], addr: PhysAddr) -> PhysmapPage {
    let (size_4k, size_2m) = (PageSize::Size4K.bytes(), PageSize::Size2M.bytes());
    let chunk = addr.as_u64() & !(size_2m - 1);
    if !ram.iter().any(|r| r.overlaps(chunk, size_2m)) {
        return PhysmapPage::Unmapped(PageSize::Size2M);
    }
    if ram_covers(ram, chunk, size_2m) && !kernel.iter().any(|r| r.overlaps(chunk, size_2m)) {
        return PhysmapPage::Mapped {
            size: PageSize::Size2M,
            writable: true,
        };
    }
    let frame = addr.as_u64() & !(size_4k - 1);
    if !ram_covers(ram, frame, size_4k) {
        return PhysmapPage::Unmapped(PageSize::Size4K);
    }
    // Toutes les plages qui contiennent la trame comptent, pas seulement la
    // première : avec des plages qui se chevauchent, une seule plage en
    // lecture seule suffit à retirer l'écriture.
    let writable = kernel
        .iter()
        .all(|r| !r.overlaps(frame, size_4k) || r.writable);
    PhysmapPage::Mapped {
        size: PageSize::Size4K,
        writable,
    }
}

/// Plus grand nombre de plages de mémoire vive retenues (après fusion des
/// plages contiguës ou qui se chevauchent).
pub const MAX_RAM_RANGES: usize = 256;

/// Plages de mémoire vive retenues par le chargeur pour la projection
/// physique, au plus `MAX_RAM_RANGES` : trames entières seulement, triées
/// par début, deux à deux disjointes et non contiguës (seule exception :
/// une union qui couvre les 2^64 octets, qu'aucune longueur `u64` ne
/// représente, est gardée en deux moitiés). Leur nombre est donc celui des
/// morceaux de l'union, quel que soit l'ordre d'ajout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RamRanges {
    ranges: [RamRange; MAX_RAM_RANGES],
    len: usize,
}

impl Default for RamRanges {
    fn default() -> Self {
        Self::new()
    }
}

impl RamRanges {
    pub const fn new() -> Self {
        Self {
            ranges: [RamRange {
                start: PhysAddr::new(0),
                len: 0,
            }; MAX_RAM_RANGES],
            len: 0,
        }
    }

    /// Ajoute les trames entières de `range` (début arrondi à la trame
    /// supérieure, fin à la trame inférieure : une trame qui n'est qu'en
    /// partie de la mémoire vive n'est pas retenue), à sa place dans l'ordre,
    /// fusionnées avec toutes les plages retenues qu'elles touchent ou
    /// chevauchent, d'un côté comme de l'autre ; une plage sans trame entière
    /// est ignorée. `TooManyRamRanges` (sans rien changer) s'il faudrait une
    /// plage de plus que `MAX_RAM_RANGES`. Ajoutées par début croissant (le
    /// chargeur trie la carte), les plages n'en occupent jamais plus que
    /// l'union finale.
    pub fn push(&mut self, range: RamRange) -> Result<(), MapFailure> {
        let page = PageSize::Size4K.bytes();
        let Some(start) = range.start.as_u64().checked_next_multiple_of(page) else {
            return Ok(());
        };
        let (start, end) = (u128::from(start), end_of(&range) & !u128::from(page - 1));
        if end <= start {
            return Ok(());
        }
        let held = self.as_slice();
        // Plages retenues qui touchent ou chevauchent `[start, end)` :
        // indices `first..last`, contigus puisqu'elles sont triées.
        let first = held.partition_point(|r| end_of(r) < start);
        let last = first
            + held[first..]
                .iter()
                .take_while(|r| u128::from(r.start.as_u64()) <= end)
                .count();
        let (start, end) = if first < last {
            (
                start.min(u128::from(held[first].start.as_u64())),
                end.max(end_of(&held[last - 1])),
            )
        } else {
            (start, end)
        };
        let half = 1u64 << 63;
        let (merged, count) = match u64::try_from(end - start) {
            // `start` vient d'adresses `u64` : la conversion est exacte.
            Ok(len) => ([RamRange::new(start as u64, len), RamRange::new(0, 0)], 1),
            // L'union couvre les 2^64 octets : deux moitiés.
            Err(_) => ([RamRange::new(0, half), RamRange::new(half, half)], 2),
        };
        let new_len = self.len - (last - first) + count;
        if new_len > MAX_RAM_RANGES {
            return Err(MapFailure::TooManyRamRanges);
        }
        self.ranges.copy_within(last..self.len, first + count);
        self.ranges[first..first + count].copy_from_slice(&merged[..count]);
        self.len = new_len;
        Ok(())
    }

    /// Plages retenues, triées par début.
    pub fn as_slice(&self) -> &[RamRange] {
        &self.ranges[..self.len]
    }

    /// Vrai si l'union des plages retenues couvre tout `[start, start +
    /// len)` (vrai si `len == 0`) : ce que la projection physique bâtie sur
    /// elles a projeté.
    pub fn covers(&self, start: u64, len: u64) -> bool {
        ram_covers(self.as_slice(), start, len)
    }
}

/// Mémoire vive que la projection physique couvre : les trames entières
/// des plages de mémoire vive (voir `RamRanges`) sous `limit`, fin (exclue)
/// des adresses physiques que la projection peut recevoir. Ce qui est
/// au-delà n'est ni retenu, ni parcouru, ni projeté, ni couvert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalMemory {
    ram: RamRanges,
    limit: u64,
}

impl PhysicalMemory {
    pub const fn new(limit: u64) -> Self {
        Self {
            ram: RamRanges::new(),
            limit,
        }
    }

    /// Retient la partie de `range` sous la limite (voir `RamRanges::push`).
    pub fn push(&mut self, range: RamRange) -> Result<(), MapFailure> {
        let start = range.start.as_u64();
        if start >= self.limit {
            return Ok(());
        }
        let len = range.len.min(self.limit - start);
        self.ram.push(RamRange::new(start, len))
    }

    /// Vrai si aucune trame de mémoire vive n'est retenue : rien à projeter.
    pub fn is_empty(&self) -> bool {
        self.ram.as_slice().is_empty()
    }

    /// Vrai si la projection couvre tout `[start, start + len)`.
    pub fn covers(&self, start: u64, len: u64) -> bool {
        self.ram.covers(start, len)
    }

    /// Décisions de la projection (voir `physmap_page`), par adresse
    /// croissante, pour les seuls blocs de 2 Mio qui contiennent de la
    /// mémoire vive retenue : d'une plage, le parcours saute au début du
    /// bloc où commence la suivante. Le nombre de pas dépend donc de la
    /// taille de la mémoire vive (au plus 512 par bloc), jamais de
    /// l'adresse la plus haute ni des trous.
    pub fn pages<'a>(&'a self, kernel: &'a [KernelRange]) -> PhysmapPages<'a> {
        PhysmapPages {
            kernel,
            ram: self.ram.as_slice(),
            next: Some(0),
        }
    }
}

/// Parcours de `PhysicalMemory::pages` : `(adresse, décision)`.
pub struct PhysmapPages<'a> {
    kernel: &'a [KernelRange],
    /// Triées, disjointes, non contiguës (invariant de `RamRanges`).
    ram: &'a [RamRange],
    /// Prochaine adresse à décider ; `None` une fois le sommet dépassé.
    next: Option<u64>,
}

impl Iterator for PhysmapPages<'_> {
    type Item = (PhysAddr, PhysmapPage);

    fn next(&mut self) -> Option<Self::Item> {
        let cursor = self.next?;
        // Première plage qui finit après `cursor` ; aucune : fini.
        let index = self
            .ram
            .partition_point(|r| end_of(r) <= u128::from(cursor));
        let Some(range) = self.ram.get(index) else {
            self.next = None;
            return None;
        };
        // Les octets entre `cursor` et le bloc où commence `range` ne sont
        // pas de la mémoire vive : sautés. Si `cursor` est déjà dans ce bloc
        // (pages de 4 Kio d'un bloc découpé), il reste où il est.
        let chunk_mask = !(PageSize::Size2M.bytes() - 1);
        let addr = cursor.max(range.start.as_u64() & chunk_mask);
        let page = physmap_page(self.kernel, self.ram, PhysAddr::new(addr));
        self.next = addr.checked_add(page.size().bytes());
        Some((PhysAddr::new(addr), page))
    }
}

/// Défaut de l'alias, dans la projection physique, d'une adresse du noyau.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AliasError {
    /// L'adresse contrôlée n'est elle-même pas projetée.
    Unmapped,
    /// `phys_offset + trame` déborde ou n'est pas canonique.
    AliasOutOfRange,
    /// L'alias n'est pas projeté.
    AliasUnmapped,
    /// L'alias désigne une autre trame que l'adresse contrôlée.
    AliasFrame,
    /// L'alias est une page plus grande que 4 Kio.
    AliasPageSize(PageSize),
    /// Droits de l'alias autres que ceux attendus (toujours NX ; écriture
    /// seulement si `expected_writable`).
    AliasRights {
        writable: bool,
        executable: bool,
        expected_writable: bool,
    },
}

impl core::fmt::Display for AliasError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Unmapped => f.write_str("address not mapped"),
            Self::AliasOutOfRange => f.write_str("alias outside the address space"),
            Self::AliasUnmapped => f.write_str("alias not mapped"),
            Self::AliasFrame => f.write_str("alias maps another frame"),
            Self::AliasPageSize(size) => {
                write!(f, "alias is a {} page, expected 4 KiB", size_text(*size))
            }
            Self::AliasRights {
                writable,
                executable,
                expected_writable,
            } => write!(
                f,
                "alias has W={} NX={}, expected W={} NX=1",
                u8::from(*writable),
                u8::from(!*executable),
                u8::from(*expected_writable),
            ),
        }
    }
}

fn size_text(size: PageSize) -> &'static str {
    match size {
        PageSize::Size4K => "4 KiB",
        PageSize::Size2M => "2 MiB",
    }
}

/// Contrôle, dans les tables de racine `root`, l'alias de `virt` dans la
/// projection physique (qui commence à `phys_offset`) : `virt` est traduite
/// en sa trame, puis `phys_offset + trame` doit être une feuille de 4 Kio
/// sur cette même trame, jamais exécutable, inscriptible si et seulement si
/// `writable`.
pub fn check_physmap_alias<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    phys_offset: u64,
    virt: VirtAddr,
    writable: bool,
) -> Result<(), AliasError> {
    let page_4k = PageSize::Size4K.bytes();
    let frame = translate(access, root, virt)
        .ok_or(AliasError::Unmapped)?
        .phys
        .as_u64()
        & !(page_4k - 1);
    let alias_virt = phys_offset
        .checked_add(frame)
        .and_then(|a| VirtAddr::new(a).ok())
        .ok_or(AliasError::AliasOutOfRange)?;
    let alias = translate(access, root, alias_virt).ok_or(AliasError::AliasUnmapped)?;
    if alias.size != PageSize::Size4K {
        return Err(AliasError::AliasPageSize(alias.size));
    }
    if alias.phys.as_u64() != frame {
        return Err(AliasError::AliasFrame);
    }
    if alias.flags.writable != writable || alias.flags.executable {
        return Err(AliasError::AliasRights {
            writable: alias.flags.writable,
            executable: alias.flags.executable,
            expected_writable: writable,
        });
    }
    Ok(())
}

/// Début de chaque page de 4 Kio que touche `[start, end)`, dans l'ordre :
/// de la page du premier octet à celle du dernier ; aucune si `end <= start`.
pub fn pages_touching(start: u64, end: u64) -> impl Iterator<Item = u64> {
    let page = PageSize::Size4K.bytes();
    let first = start & !(page - 1);
    // Dernière page : celle de `end - 1` ; `None` pour une plage vide.
    let last = (end > start).then(|| (end - 1) & !(page - 1));
    let mut next = last.map(|_| first);
    core::iter::from_fn(move || {
        let current = next?;
        // La dernière page rendue, plus rien : jamais de débordement.
        next = (Some(current) != last).then(|| current + page);
        Some(current)
    })
}

/// Contrôle l'alias (voir `check_physmap_alias`) de chaque page de 4 Kio
/// que touche `[start, end)`, attendu inscriptible si et seulement si
/// `writable` ; une adresse non canonique est `Unmapped`. Renvoie le nombre
/// de pages contrôlées, ou la première page fautive et son défaut.
pub fn check_physmap_aliases<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    phys_offset: u64,
    start: u64,
    end: u64,
    writable: bool,
) -> Result<u64, (u64, AliasError)> {
    let mut checked = 0;
    for page in pages_touching(start, end) {
        let virt = VirtAddr::new(page).map_err(|_| (page, AliasError::Unmapped))?;
        check_physmap_alias(access, root, phys_offset, virt, writable)
            .map_err(|err| (page, err))?;
        checked += 1;
    }
    Ok(checked)
}

/// Contrôle du chargeur avant le passage de relais : tout ce que le noyau
/// lit par la projection physique y est. La racine `root`, chaque table
/// atteinte depuis la moitié haute de la racine (la moitié basse, recopiée
/// du micrologiciel, disparaît à l'entrée du noyau) et chaque plage de
/// `kernel` (segments et pile) doivent être couvertes selon `covered`
/// (adresse physique, longueur), en pratique `PhysicalMemory::covers` ;
/// sinon `OutsidePhysicalMapping`.
pub fn check_reachable_by_kernel<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    kernel: &[KernelRange],
    covered: &mut impl FnMut(u64, u64) -> bool,
) -> Result<(), MapFailure> {
    let page = PageSize::Size4K.bytes();
    let mut reachable = covered(root.as_u64(), page);
    visit_tables(
        access,
        root,
        LOWER_HALF_ENTRIES..TABLE_ENTRIES,
        &mut |frame| reachable &= covered(frame.as_u64(), page),
    );
    reachable &= kernel
        .iter()
        .all(|range| covered(range.start.as_u64(), range.len));
    if reachable {
        Ok(())
    } else {
        Err(MapFailure::OutsidePhysicalMapping)
    }
}

#[cfg(test)]
mod tests {
    use std::string::ToString;
    use std::vec::Vec;

    use super::*;

    const MIB: u64 = 1024 * 1024;
    const UNMAPPED_2M: Option<(PageSize, bool)> = None;

    fn range(start: u64, len: u64, writable: bool) -> KernelRange {
        KernelRange {
            start: PhysAddr::new(start),
            len,
            writable,
        }
    }

    fn ram(start: u64, len: u64) -> RamRange {
        RamRange {
            start: PhysAddr::new(start),
            len,
        }
    }

    /// Toute la mémoire physique adressable est de la mémoire vive.
    const ALL_RAM: [RamRange; 1] = [RamRange {
        start: PhysAddr::new(0),
        len: 1 << 52,
    }];

    /// Décision à `addr` : `Some((taille, inscriptible))` si une page est
    /// posée, `None` sinon (la taille sautée est vérifiée à part).
    fn decide(addr: u64, kernel: &[KernelRange], ram: &[RamRange]) -> Option<(PageSize, bool)> {
        match physmap_page(kernel, ram, PhysAddr::new(addr)) {
            PhysmapPage::Mapped { size, writable } => Some((size, writable)),
            PhysmapPage::Unmapped(_) => None,
        }
    }

    fn page(addr: u64, kernel: &[KernelRange]) -> (PageSize, bool) {
        decide(addr, kernel, &ALL_RAM).expect("toute la mémoire est vive")
    }

    #[test]
    fn chunk_without_kernel_frame_is_a_writable_2m_page() {
        let kernel = [range(4 * MIB, 0x3000, false)];
        assert_eq!(page(0, &kernel), (PageSize::Size2M, true));
        assert_eq!(page(2 * MIB, &kernel), (PageSize::Size2M, true));
        assert_eq!(page(6 * MIB, &kernel), (PageSize::Size2M, true));
        assert_eq!(page(0, &[]), (PageSize::Size2M, true));
    }

    #[test]
    fn read_only_kernel_frames_lose_write_in_a_split_chunk() {
        let kernel = [range(4 * MIB + 0x1000, 0x2000, false)];
        assert_eq!(page(4 * MIB, &kernel), (PageSize::Size4K, true));
        assert_eq!(page(4 * MIB + 0x1000, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(4 * MIB + 0x2000, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(4 * MIB + 0x3000, &kernel), (PageSize::Size4K, true));
        assert_eq!(page(6 * MIB - 0x1000, &kernel), (PageSize::Size4K, true));
    }

    #[test]
    fn writable_kernel_frames_stay_writable() {
        let kernel = [range(4 * MIB, 0x1000, true)];
        assert_eq!(page(4 * MIB, &kernel), (PageSize::Size4K, true));
    }

    #[test]
    fn a_range_crossing_a_2m_boundary_splits_both_chunks() {
        let kernel = [range(4 * MIB - 0x1000, 0x2000, false)];
        assert_eq!(page(4 * MIB - 0x1000, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(2 * MIB, &kernel), (PageSize::Size4K, true));
        assert_eq!(page(4 * MIB, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(4 * MIB + 0x1000, &kernel), (PageSize::Size4K, true));
    }

    #[test]
    fn a_range_ending_on_a_2m_boundary_leaves_the_next_chunk_whole() {
        let kernel = [range(4 * MIB - 0x2000, 0x2000, false)];
        assert_eq!(page(4 * MIB - 0x1000, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(4 * MIB, &kernel), (PageSize::Size2M, true));
        // Et symétriquement : une plage qui commence sur la frontière ne
        // découpe pas le bloc d'avant.
        let kernel = [range(4 * MIB, 0x1000, false)];
        assert_eq!(page(2 * MIB, &kernel), (PageSize::Size2M, true));
    }

    #[test]
    fn overlapping_ranges_keep_a_frame_read_only_if_any_range_is() {
        let writable_first = [
            range(8 * MIB, 0x2000, true),
            range(8 * MIB + 0x1000, 0x1000, false),
        ];
        let read_only_first = [writable_first[1], writable_first[0]];
        for kernel in [writable_first, read_only_first] {
            assert_eq!(page(8 * MIB, &kernel), (PageSize::Size4K, true));
            assert_eq!(page(8 * MIB + 0x1000, &kernel), (PageSize::Size4K, false));
        }
    }

    #[test]
    fn several_ranges_each_keep_their_own_rights() {
        let kernel = [
            range(8 * MIB, 0x1000, false),
            range(8 * MIB + 0x1000, 0x1000, true),
            range(10 * MIB, 0x1000, false),
        ];
        assert_eq!(page(8 * MIB, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(8 * MIB + 0x1000, &kernel), (PageSize::Size4K, true));
        assert_eq!(page(10 * MIB, &kernel), (PageSize::Size4K, false));
    }

    #[test]
    fn empty_and_top_of_memory_ranges_do_not_overflow() {
        let kernel = [
            range(4 * MIB, 0, false),
            range(u64::MAX - 0xFFF, 0x1000, false),
        ];
        // Mémoire vive jusqu'au tout dernier octet adressable.
        let top_ram = [ram(0, u64::MAX), ram(u64::MAX - 0xFFF, 0x1000)];
        assert_eq!(
            decide(4 * MIB, &kernel, &top_ram),
            Some((PageSize::Size2M, true))
        );
        let top_chunk = u64::MAX - (2 * MIB - 1);
        assert_eq!(
            decide(top_chunk, &kernel, &top_ram),
            Some((PageSize::Size4K, true))
        );
        assert_eq!(
            decide(u64::MAX - 0xFFF, &kernel, &top_ram),
            Some((PageSize::Size4K, false))
        );
    }

    #[test]
    fn a_chunk_entirely_in_ram_is_one_2m_page() {
        let r = [ram(2 * MIB, 2 * MIB)];
        assert_eq!(decide(2 * MIB, &[], &r), Some((PageSize::Size2M, true)));
        // Couvert par l'union de plages contiguës, données dans le désordre
        // (une région `Usable` puis une région `Loader`, par exemple).
        let r = [ram(3 * MIB, MIB), ram(2 * MIB, MIB)];
        assert_eq!(decide(2 * MIB, &[], &r), Some((PageSize::Size2M, true)));
        // … ou qui se chevauchent.
        let r = [ram(2 * MIB, MIB + 0x1000), ram(3 * MIB, MIB)];
        assert_eq!(decide(2 * MIB, &[], &r), Some((PageSize::Size2M, true)));
    }

    #[test]
    fn a_chunk_without_ram_is_not_mapped_at_all() {
        let r = [ram(0, 2 * MIB), ram(6 * MIB, 2 * MIB)];
        for chunk in [2 * MIB, 4 * MIB, 8 * MIB] {
            assert_eq!(
                physmap_page(&[], &r, PhysAddr::new(chunk)),
                PhysmapPage::Unmapped(PageSize::Size2M),
                "{chunk:#x}"
            );
        }
        assert_eq!(decide(0, &[], &[]), UNMAPPED_2M);
    }

    #[test]
    fn a_chunk_straddling_a_hole_maps_only_its_ram_frames() {
        // Bloc 0 : mémoire vive sous 0xA0000, trou (VGA, ROM) jusqu'à
        // 0x100000, mémoire vive ensuite.
        let r = [ram(0, 0xA_0000), ram(0x10_0000, 8 * MIB)];
        assert_eq!(decide(0, &[], &r), Some((PageSize::Size4K, true)));
        assert_eq!(decide(0x9_F000, &[], &r), Some((PageSize::Size4K, true)));
        assert_eq!(
            physmap_page(&[], &r, PhysAddr::new(0xA_0000)),
            PhysmapPage::Unmapped(PageSize::Size4K)
        );
        assert_eq!(decide(0xF_F000, &[], &r), None);
        assert_eq!(decide(0x10_0000, &[], &r), Some((PageSize::Size4K, true)));
        // Le bloc suivant, entièrement vif, reste une page de 2 Mio.
        assert_eq!(decide(2 * MIB, &[], &r), Some((PageSize::Size2M, true)));
    }

    #[test]
    fn a_chunk_ending_in_a_hole_maps_up_to_the_last_ram_frame() {
        let r = [ram(0, 3 * MIB - 0x1000)];
        assert_eq!(decide(0, &[], &r), Some((PageSize::Size2M, true)));
        assert_eq!(
            decide(3 * MIB - 0x2000, &[], &r),
            Some((PageSize::Size4K, true))
        );
        assert_eq!(decide(3 * MIB - 0x1000, &[], &r), None);
        assert_eq!(decide(4 * MIB - 0x1000, &[], &r), None);
        assert_eq!(decide(4 * MIB, &[], &r), UNMAPPED_2M);
    }

    #[test]
    fn a_chunk_with_ram_and_kernel_text_is_split_with_per_frame_rights() {
        // Texte du noyau (lecture seule) dans un bloc vif sauf sa dernière
        // trame (réservée au firmware).
        let r = [ram(4 * MIB, 2 * MIB - 0x1000)];
        let kernel = [range(4 * MIB + 0x2000, 0x1000, false)];
        assert_eq!(decide(4 * MIB, &kernel, &r), Some((PageSize::Size4K, true)));
        assert_eq!(
            decide(4 * MIB + 0x2000, &kernel, &r),
            Some((PageSize::Size4K, false))
        );
        assert_eq!(
            decide(4 * MIB + 0x3000, &kernel, &r),
            Some((PageSize::Size4K, true))
        );
        assert_eq!(decide(6 * MIB - 0x1000, &kernel, &r), None);
        // Le même bloc entièrement vif : découpé à cause du noyau seul.
        let r = [ram(4 * MIB, 2 * MIB)];
        assert_eq!(
            decide(6 * MIB - 0x1000, &kernel, &r),
            Some((PageSize::Size4K, true))
        );
    }

    #[test]
    fn ram_boundaries_are_exact_to_the_frame() {
        // Une seule trame vive au milieu d'un bloc : elle seule est posée.
        let r = [ram(8 * MIB + 0x5000, 0x1000)];
        assert_eq!(decide(8 * MIB + 0x4000, &[], &r), None);
        assert_eq!(
            decide(8 * MIB + 0x5000, &[], &r),
            Some((PageSize::Size4K, true))
        );
        assert_eq!(decide(8 * MIB + 0x6000, &[], &r), None);
        // Une plage qui finit pile sur une frontière de 2 Mio ne fait pas
        // projeter le bloc suivant, et une plage qui commence pile sur une
        // frontière ne fait pas projeter le bloc précédent.
        let r = [ram(2 * MIB, 2 * MIB)];
        assert_eq!(decide(0, &[], &r), UNMAPPED_2M);
        assert_eq!(decide(2 * MIB, &[], &r), Some((PageSize::Size2M, true)));
        assert_eq!(decide(4 * MIB, &[], &r), UNMAPPED_2M);
        // Une plage vide ne compte pas.
        assert_eq!(decide(0, &[], &[ram(0x1000, 0)]), UNMAPPED_2M);
    }

    #[test]
    fn a_frame_only_partly_in_ram_is_not_mapped() {
        // Mémoire vive de 0x1800 à 0x3800 : seule la trame 0x2000 en est
        // entièrement ; les trames 0x1000 et 0x3000 n'en sont qu'en partie.
        let r = [ram(0x1800, 0x2000)];
        assert_eq!(decide(0x1000, &[], &r), None);
        assert_eq!(decide(0x2000, &[], &r), Some((PageSize::Size4K, true)));
        assert_eq!(decide(0x3000, &[], &r), None);
        // Couverte par deux plages dont aucune ne la couvre seule : posée.
        let r = [ram(0x1800, 0x800), ram(0x2000, 0x800)];
        assert_eq!(decide(0x1000, &[], &r), None);
        let r = [ram(0x1000, 0x800), ram(0x1800, 0x800)];
        assert_eq!(decide(0x1000, &[], &r), Some((PageSize::Size4K, true)));
        // Un bloc de 2 Mio couvert sauf son dernier octet est découpé, et sa
        // dernière trame n'est pas posée.
        let r = [ram(2 * MIB, 2 * MIB - 1)];
        assert_eq!(decide(2 * MIB, &[], &r), Some((PageSize::Size4K, true)));
        assert_eq!(decide(4 * MIB - 0x1000, &[], &r), None);
    }

    #[test]
    fn the_decision_size_tells_how_far_to_advance() {
        assert_eq!(
            PhysmapPage::Unmapped(PageSize::Size2M).size(),
            PageSize::Size2M
        );
        assert_eq!(
            PhysmapPage::Mapped {
                size: PageSize::Size4K,
                writable: false
            }
            .size(),
            PageSize::Size4K
        );
    }

    #[test]
    fn ram_ranges_merge_contiguous_ranges_and_skip_empty_ones() {
        let mut ranges = RamRanges::new();
        assert_eq!(ranges.push(ram(0, 0x1000)), Ok(()));
        assert_eq!(ranges.push(ram(0x1000, 0x2000)), Ok(()));
        assert_eq!(ranges.push(ram(0x8000, 0)), Ok(()));
        assert_eq!(ranges.push(ram(0x8000, 0x1000)), Ok(()));
        assert_eq!(ranges.as_slice(), &[ram(0, 0x3000), ram(0x8000, 0x1000)]);
        assert!(RamRanges::new().as_slice().is_empty());
    }

    #[test]
    fn ram_ranges_merge_a_range_ending_exactly_at_2_pow_64() {
        // Fin à 2^64 : la plage fusionnée a une longueur représentable.
        let mut top = RamRanges::new();
        top.push(ram(u64::MAX - 0x1FFF, 0x1000)).unwrap();
        top.push(ram(u64::MAX - 0xFFF, 0x1000)).unwrap();
        assert_eq!(top.as_slice(), &[ram(u64::MAX - 0x1FFF, 0x2000)]);
        assert!(top.covers(u64::MAX - 0xFFF, 0x1000));
    }

    #[test]
    fn ram_ranges_keep_two_ranges_when_their_union_is_the_whole_space() {
        // L'union couvrirait 2^64 octets : aucune longueur `u64` ne la
        // représente, elle est gardée en deux moitiés, qui couvrent tout.
        let half = 1 << 63;
        let mut all = RamRanges::new();
        all.push(ram(0, u64::MAX - 0xFFF)).unwrap();
        all.push(ram(u64::MAX - 0xFFF, 0x1000)).unwrap();
        assert_eq!(all.as_slice(), &[ram(0, half), ram(half, half)]);
        assert!(all.covers(u64::MAX - 0x1FFF, 0x2000));
        assert!(all.covers(0, u64::MAX));
        // Et le reste ainsi quand on ajoute encore.
        all.push(ram(0x1000, 0x1000)).unwrap();
        all.push(ram(half - 0x1000, 0x2000)).unwrap();
        assert_eq!(all.as_slice(), &[ram(0, half), ram(half, half)]);
    }

    #[test]
    fn ram_ranges_merge_whatever_the_order() {
        // Plages contiguës données à l'envers, puis une qui comble un trou
        // entre deux : une seule plage reste.
        let mut ranges = RamRanges::new();
        ranges.push(ram(0x4000, 0x1000)).unwrap();
        ranges.push(ram(0x3000, 0x1000)).unwrap();
        ranges.push(ram(0x0, 0x1000)).unwrap();
        assert_eq!(ranges.as_slice(), &[ram(0, 0x1000), ram(0x3000, 0x2000)]);
        ranges.push(ram(0x1000, 0x2000)).unwrap();
        assert_eq!(ranges.as_slice(), &[ram(0, 0x5000)]);
        // Une plage contenue dans une autre, ou qui en chevauche deux.
        ranges.push(ram(0x8000, 0x1000)).unwrap();
        ranges.push(ram(0x1000, 0x1000)).unwrap();
        assert_eq!(ranges.as_slice(), &[ram(0, 0x5000), ram(0x8000, 0x1000)]);
        ranges.push(ram(0x4000, 0x5000)).unwrap();
        assert_eq!(ranges.as_slice(), &[ram(0, 0x9000)]);
    }

    #[test]
    fn ram_ranges_count_only_real_fragmentation() {
        // Deux fois plus de plages que la capacité, deux à deux contiguës,
        // données dans un ordre quelconque mais en paires : la moitié reste.
        let mut ranges = RamRanges::new();
        let n = MAX_RAM_RANGES as u64;
        for i in (0..n).rev() {
            let base = i * 0x4000;
            assert_eq!(ranges.push(ram(base + 0x1000, 0x1000)), Ok(()));
            assert_eq!(ranges.push(ram(base, 0x1000)), Ok(()));
        }
        assert_eq!(ranges.as_slice().len(), MAX_RAM_RANGES);
        assert!(
            ranges
                .as_slice()
                .windows(2)
                .all(|w| w[0].start < w[1].start)
        );
        assert!(ranges.as_slice().iter().all(|r| r.len == 0x2000));
    }

    #[test]
    fn ram_ranges_round_partial_frames_away() {
        // Une trame en partie seulement de la mémoire vive n'est pas
        // retenue : début arrondi au-dessus, fin au-dessous.
        let mut ranges = RamRanges::new();
        ranges.push(ram(0x1800, 0x2000)).unwrap();
        assert_eq!(ranges.as_slice(), &[ram(0x2000, 0x1000)]);
        // Moins d'une trame entière : rien.
        ranges.push(ram(0x8100, 0xE00)).unwrap();
        ranges.push(ram(0x9800, 0x1000)).unwrap();
        assert_eq!(ranges.as_slice(), &[ram(0x2000, 0x1000)]);
        // Au sommet de la mémoire, sans débordement.
        ranges.push(ram(u64::MAX - 0x7FF, 0x800)).unwrap();
        ranges.push(ram(u64::MAX - 0x17FF, 0x1800)).unwrap();
        assert_eq!(
            ranges.as_slice(),
            &[ram(0x2000, 0x1000), ram(u64::MAX - 0xFFF, 0x1000)]
        );
    }

    #[test]
    fn ram_ranges_cover_what_their_union_covers() {
        let mut ranges = RamRanges::new();
        ranges.push(ram(0, 0xA_0000)).unwrap();
        ranges.push(ram(0x10_0000, 0x10_0000)).unwrap();
        ranges.push(ram(0x20_0000, 0x1000)).unwrap();
        assert!(ranges.covers(0, 0xA_0000));
        assert!(ranges.covers(0x9_F000, 0x1000));
        // Plages contiguës : couvertes ensemble.
        assert!(ranges.covers(0x10_0000, 0x10_1000));
        // Un octet de trop, de part ou d'autre.
        assert!(!ranges.covers(0, 0xA_0001));
        assert!(!ranges.covers(0xF_FFFF, 0x1000));
        assert!(!ranges.covers(0x10_0000, 0x10_1001));
        // Hors de toute plage.
        assert!(!ranges.covers(0xA_0000, 0x1000));
        assert!(!RamRanges::new().covers(0, 0x1000));
        // Rien à couvrir : vrai.
        assert!(RamRanges::new().covers(0x1234, 0));
    }

    /// Mémoire vive faite des plages `ram`, bornée par `limit`.
    fn memory(limit: u64, ranges: &[RamRange]) -> PhysicalMemory {
        let mut memory = PhysicalMemory::new(limit);
        for range in ranges {
            memory.push(*range).unwrap();
        }
        memory
    }

    /// Décisions du parcours, dans l'ordre : `(adresse, décision)`.
    fn walk(memory: &PhysicalMemory, kernel: &[KernelRange]) -> Vec<(u64, PhysmapPage)> {
        memory
            .pages(kernel)
            .map(|(addr, page)| (addr.as_u64(), page))
            .collect()
    }

    const MAPPED_2M: PhysmapPage = PhysmapPage::Mapped {
        size: PageSize::Size2M,
        writable: true,
    };

    #[test]
    fn the_walk_costs_steps_for_ram_not_for_holes() {
        // Deux plages de 4 Mio, l'une à 0, l'autre à 2^51 : quatre pas,
        // autant que pour 8 Mio de mémoire vive d'un seul tenant ; le trou
        // de 2^51 octets entre les deux ne coûte rien.
        let high = 1 << 51;
        let m = memory(1 << 52, &[ram(0, 4 * MIB), ram(high, 4 * MIB)]);
        assert_eq!(
            walk(&m, &[]),
            [
                (0, MAPPED_2M),
                (2 * MIB, MAPPED_2M),
                (high, MAPPED_2M),
                (high + 2 * MIB, MAPPED_2M),
            ]
        );
        let low = memory(1 << 52, &[ram(0, 8 * MIB)]);
        assert_eq!(low.pages(&[]).count(), 4);
        // Sans mémoire vive, ou avec une plage vide : aucun pas.
        assert!(memory(1 << 52, &[]).is_empty());
        let empty = memory(1 << 52, &[ram(0x10_0000, 0)]);
        assert!(empty.is_empty());
        assert_eq!(empty.pages(&[]).count(), 0);
    }

    #[test]
    fn a_range_above_the_window_costs_nothing_and_is_not_covered() {
        use basalte_boot_info::{MemoryKind, MemoryRegion, PHYSMAP_LIMIT, reserve_unmapped};
        // Une seule région de mémoire vive (descripteur fantaisiste), à
        // 2^51 : au-dessus de la fenêtre de la projection physique.
        let high = 1 << 51;
        assert!(high >= PHYSMAP_LIMIT);
        let m = memory(PHYSMAP_LIMIT, &[ram(high, 4 * MIB)]);
        assert!(m.is_empty(), "rien de projetable : no usable memory");
        assert_eq!(m.pages(&[]).count(), 0);
        assert!(!m.covers(high, 4 * MIB));
        // Avec de la mémoire vive basse en plus : seule celle-ci est
        // parcourue, et le noyau reçoit la région haute `Reserved`.
        let m = memory(PHYSMAP_LIMIT, &[ram(0, 2 * MIB), ram(high, 4 * MIB)]);
        assert!(!m.is_empty());
        assert_eq!(walk(&m, &[]), [(0, MAPPED_2M)]);
        let mut regions = [
            MemoryRegion {
                start: 0,
                page_count: 512,
                kind: MemoryKind::Usable,
            },
            MemoryRegion {
                start: high,
                page_count: 1024,
                kind: MemoryKind::Usable,
            },
        ];
        assert!(reserve_unmapped(&mut regions, |s, l| m.covers(s, l)));
        assert_eq!(regions[0].kind, MemoryKind::Usable);
        assert_eq!(regions[1].kind, MemoryKind::Reserved);
    }

    #[test]
    fn a_range_crossing_the_window_is_mapped_up_to_its_end_only() {
        use basalte_boot_info::PHYSMAP_LIMIT;
        let start = PHYSMAP_LIMIT - 2 * MIB - 0x1000;
        let m = memory(PHYSMAP_LIMIT, &[ram(start, 8 * MIB)]);
        let pages = walk(&m, &[]);
        // Le bloc où commence la plage est découpé (sa première trame vive
        // est sa dernière), le dernier bloc de la fenêtre est entier, rien
        // au-delà.
        assert_eq!(pages.last(), Some(&(PHYSMAP_LIMIT - 2 * MIB, MAPPED_2M)));
        assert!(
            pages
                .iter()
                .all(|(addr, page)| addr + page.size().bytes() <= PHYSMAP_LIMIT)
        );
        assert!(m.covers(start, 2 * MIB + 0x1000));
        assert!(!m.covers(start, 2 * MIB + 0x2000));
        assert!(!m.covers(PHYSMAP_LIMIT, 0x1000));
    }

    #[test]
    fn the_walk_decides_like_a_walk_over_every_block() {
        // Mêmes décisions que le parcours de tous les blocs depuis 0 (trous
        // compris) : trames du noyau et leurs droits, pages de 2 Mio ou de
        // 4 Kio, trames en partie vives jamais posées.
        let ranges = [
            ram(0, 0xA_0000),
            ram(0x10_0000, 7 * MIB),
            ram(8 * MIB + 0x1800, 0x3000),
            ram(12 * MIB, 4 * MIB - 0x1000),
            ram(20 * MIB, 2 * MIB),
        ];
        let kernel = [
            range(2 * MIB + 0x3000, 0x2000, false),
            range(2 * MIB + 0x5000, 0x1000, true),
            range(12 * MIB, 0x1000, false),
        ];
        let m = memory(1 << 47, &ranges);
        let mut every_block = Vec::new();
        let mut phys = 0;
        while phys < 24 * MIB {
            let page = physmap_page(&kernel, m.ram.as_slice(), PhysAddr::new(phys));
            if let PhysmapPage::Mapped { .. } = page {
                every_block.push((phys, page));
            }
            phys += page.size().bytes();
        }
        let mapped: Vec<_> = walk(&m, &kernel)
            .into_iter()
            .filter(|(_, page)| matches!(page, PhysmapPage::Mapped { .. }))
            .collect();
        assert_eq!(mapped, every_block);
        assert!(mapped.contains(&(
            2 * MIB + 0x3000,
            PhysmapPage::Mapped {
                size: PageSize::Size4K,
                writable: false
            }
        )));
        assert!(!mapped.iter().any(|(addr, _)| *addr == 8 * MIB + 0x1000));
        // Aucun pas dans les blocs sans mémoire vive (16 à 20 Mio).
        assert!(
            walk(&m, &kernel)
                .iter()
                .all(|(addr, _)| !(16 * MIB..20 * MIB).contains(addr))
        );
    }

    #[test]
    fn ram_ranges_refuse_more_than_their_capacity() {
        let mut ranges = RamRanges::new();
        for i in 0..MAX_RAM_RANGES as u64 {
            // Une trame sur deux : rien ne fusionne.
            assert_eq!(ranges.push(ram(i * 0x2000, 0x1000)), Ok(()));
        }
        let full = *ranges.as_slice().last().unwrap();
        let extra = ram(MAX_RAM_RANGES as u64 * 0x2000, 0x1000);
        let refused = ranges.push(extra);
        assert_eq!(refused, Err(MapFailure::TooManyRamRanges));
        assert_eq!(
            refused.unwrap_err().to_string(),
            "too many memory ranges",
            "message du chargeur : cannot map kernel: too many memory ranges"
        );
        // Refus sans rien changer, même pour une plage à placer au début.
        assert_eq!(ranges.as_slice().len(), MAX_RAM_RANGES);
        assert_eq!(*ranges.as_slice().last().unwrap(), full);
        assert_eq!(
            ranges.push(ram(u64::MAX - 0xFFF, 0x1000)),
            Err(MapFailure::TooManyRamRanges)
        );
        assert_eq!(ranges.as_slice()[0], ram(0, 0x1000));
        // Une plage contiguë à une plage retenue fusionne encore, même pleine.
        let last = ram((MAX_RAM_RANGES as u64 - 1) * 0x2000 + 0x1000, 0x1000);
        assert_eq!(ranges.push(last), Ok(()));
        assert_eq!(ranges.as_slice().last().unwrap().len, 0x2000);
        // Une plage qui comble un trou en libère une.
        assert_eq!(ranges.push(ram(0x1000, 0x1000)), Ok(()));
        assert_eq!(ranges.as_slice().len(), MAX_RAM_RANGES - 1);
        assert_eq!(ranges.as_slice()[0], ram(0, 0x3000));
        assert_eq!(ranges.push(extra), Ok(()));
    }
}
