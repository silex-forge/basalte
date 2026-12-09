//! Construction des tables de pages x86_64 à 4 niveaux.

use basalte_arch::{ADDR_MASK, LARGE_PAGE_SIZE, PAGE_SIZE, TABLE_ENTRIES};

use crate::addr::{PhysAddr, VirtAddr};

const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
/// `PWT` et `PCD` : entrée 3 de la PAT, non cachable (`PageFlags::uncached`).
const UNCACHED: u64 = (1 << 3) | (1 << 4);
const HUGE: u64 = 1 << 7;
const GLOBAL: u64 = 1 << 8;
const NO_EXECUTE: u64 = 1 << 63;

const SIZE_4K: u64 = PAGE_SIZE;
const SIZE_2M: u64 = LARGE_PAGE_SIZE;
/// Première adresse physique qu'une entrée ne peut plus désigner (bits 12
/// à 51 de `ADDR_MASK` : 2^52).
const PHYS_LIMIT: u64 = ADDR_MASK + PAGE_SIZE;

/// Bit `LA57` de `CR4` : pagination à 5 niveaux active.
pub const CR4_LA57: u64 = 1 << 12;

/// Vrai si la valeur `cr4` indique une pagination à 5 niveaux, que ce
/// constructeur de tables à 4 niveaux ne sait pas prolonger.
pub const fn uses_five_level_paging(cr4: u64) -> bool {
    cr4 & CR4_LA57 != 0
}

/// Feuille `CPUID` des fonctions étendues, dont `EDX` dit si le bit NX des
/// entrées est disponible.
pub const CPUID_EXTENDED_FEATURES: u32 = 0x8000_0001;
/// Bit `NX` (ou `XD`) d'`EDX` de la feuille `CPUID_EXTENDED_FEATURES`.
pub const CPUID_NX: u32 = 1 << 20;

/// Vrai si le processeur offre le bit NX des entrées (sans lui, activer
/// `EFER.NXE` est une faute) : la plus haute feuille étendue,
/// `max_extended_leaf` (`EAX` de la feuille `0x8000_0000`), atteint
/// `CPUID_EXTENDED_FEATURES`, et `extended_features_edx` (son `EDX`) porte
/// `CPUID_NX`.
pub const fn supports_no_execute(max_extended_leaf: u32, extended_features_edx: u32) -> bool {
    max_extended_leaf >= CPUID_EXTENDED_FEATURES && extended_features_edx & CPUID_NX != 0
}

/// Une table de pages : `TABLE_ENTRIES` entrées de 64 bits.
pub type Table = [u64; TABLE_ENTRIES];

/// Entrées de la table racine qui couvrent la moitié basse (canonique
/// positive) de l'espace d'adressage.
pub const LOWER_HALF_ENTRIES: usize = 256;

/// Table racine désignée par une valeur de `CR3` (bits de contrôle ignorés,
/// adresse prise par `basalte_arch::ADDR_MASK`) : le chargeur et le noyau
/// lisent `CR3` par cette seule fonction.
pub const fn root_from_cr3(cr3: u64) -> PhysAddr {
    frame_of(cr3)
}

/// Appelle `visit` sur chaque table (niveaux 3 à 1) atteinte depuis les
/// entrées `root_entries` de la racine `root` (indices hors de la table
/// ignorés), chaque table après celles qu'elle désigne ; ni la racine ni
/// les pages feuilles (4 Kio, 2 Mio, 1 Gio) ne sont visitées. Sert à rendre
/// les trames des tables quand une construction échoue.
pub fn visit_tables<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    root_entries: core::ops::Range<usize>,
    visit: &mut impl FnMut(PhysAddr),
) {
    for idx in root_entries.take_while(|idx| *idx < TABLE_ENTRIES) {
        let entry = access.read(root, idx);
        visit_subtree(access, entry, 3, visit);
    }
}

/// Visite la table de niveau `level` que désigne `entry`, si c'en est une.
fn visit_subtree<T: TableAccess>(
    access: &mut T,
    entry: u64,
    level: u32,
    visit: &mut impl FnMut(PhysAddr),
) {
    if entry & PRESENT == 0 || entry & HUGE != 0 {
        return;
    }
    let table = frame_of(entry);
    if level > 1 {
        for idx in 0..TABLE_ENTRIES {
            let child = access.read(table, idx);
            visit_subtree(access, child, level - 1, visit);
        }
    }
    visit(table);
}

/// Appelle `visit(va, taille, entrée, remplacement)` sur chaque feuille
/// présente (4 Kio, 2 Mio, 1 Gio) atteinte depuis les entrées
/// `root_entries` de la racine `root`, par adresses croissantes ; `va` est
/// canonique (bits hauts recopiés du bit 47). Si le visiteur pose
/// `remplacement`, l'entrée est réécrite avec cette valeur.
pub fn visit_leaves<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    root_entries: core::ops::Range<usize>,
    visit: &mut impl FnMut(u64, u64, u64, &mut Option<u64>),
) {
    for idx in root_entries.take_while(|idx| *idx < TABLE_ENTRIES) {
        let base = (idx as u64) << 39;
        let va = if base & (1 << 47) != 0 {
            base | 0xFFFF_0000_0000_0000
        } else {
            base
        };
        leaves_of(access, root, idx, va, 4, visit);
    }
}

fn leaves_of<T: TableAccess>(
    access: &mut T,
    table: PhysAddr,
    idx: usize,
    va: u64,
    level: u32,
    visit: &mut impl FnMut(u64, u64, u64, &mut Option<u64>),
) {
    let entry = access.read(table, idx);
    if entry & PRESENT == 0 {
        return;
    }
    let size = 1u64 << (12 + 9 * (level - 1));
    if level == 1 || entry & HUGE != 0 && level <= 3 {
        let mut replacement = None;
        visit(va, size, entry, &mut replacement);
        if let Some(word) = replacement {
            access.write(table, idx, word);
        }
        return;
    }
    let child = frame_of(entry);
    let step = 1u64 << (12 + 9 * (level - 2));
    for i in 0..TABLE_ENTRIES {
        leaves_of(access, child, i, va + i as u64 * step, level - 1, visit);
    }
}

/// Retire toute la moitié basse : entrées 0 à 255 de la table racine
/// `root` à zéro, une à une.
pub fn clear_lower_half<T: TableAccess>(access: &mut T, root: PhysAddr) {
    for idx in 0..LOWER_HALF_ENTRIES {
        access.write(root, idx, 0);
    }
}

/// Vrai si aucune entrée de la moitié basse de la table racine `root`
/// n'est renseignée (toute valeur non nulle compte, présente ou non).
pub fn lower_half_is_clear<T: TableAccess>(access: &mut T, root: PhysAddr) -> bool {
    (0..LOWER_HALF_ENTRIES).all(|idx| access.read(root, idx) == 0)
}

/// Fournit des trames physiques de 4 Kio.
pub trait FrameAllocator {
    /// Alloue une trame, ou `None` si la mémoire est épuisée.
    fn allocate_frame(&mut self) -> Option<PhysAddr>;
}

/// Donne accès, entrée par entrée, aux tables de pages à partir de leur
/// adresse physique. Jamais de référence à une table entière : une table
/// active (atteinte depuis `CR3`) est aussi écrite par le processeur, qui
/// y pose les bits « accédé » et « modifié » ; une implémentation lit et
/// écrit chaque entrée par un accès volatil à travers un pointeur brut.
pub trait TableAccess {
    /// Entrée `index` (`< TABLE_ENTRIES`) de la table de la trame `frame`.
    fn read(&mut self, frame: PhysAddr, index: usize) -> u64;
    /// Écrit `value` dans l'entrée `index` (`< TABLE_ENTRIES`) de la table
    /// de la trame `frame`.
    fn write(&mut self, frame: PhysAddr, index: usize, value: u64);
}

/// Droits d'une projection (la lecture est toujours permise).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PageFlags {
    /// Écriture permise.
    pub writable: bool,
    /// Exécution permise (sinon bit NX).
    pub executable: bool,
    /// Accessible en mode utilisateur.
    pub user: bool,
    /// Entrée globale (survit aux changements d'espace d'adressage).
    pub global: bool,
    /// Mémoire non cachable : bits `PCD` et `PWT`, qui choisissent l'entrée
    /// 3 de la PAT (UC après la réinitialisation, SDM vol. 3A, 13.12.4 ;
    /// le noyau vérifie qu'elle l'est restée). Pour les registres d'un
    /// périphérique, jamais pour la mémoire vive.
    pub uncached: bool,
}

/// Taille d'une page projetée.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PageSize {
    /// 4 Kio (feuille au niveau 1).
    Size4K,
    /// 2 Mio (feuille au niveau 2).
    Size2M,
}

impl PageSize {
    /// Taille en octets.
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Size4K => SIZE_4K,
            Self::Size2M => SIZE_2M,
        }
    }
}

/// Échec d'une projection.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum MapError {
    /// Plus de trame disponible pour une table intermédiaire.
    OutOfFrames,
    /// La page (ou une page plus grande qui la couvre) est déjà projetée.
    AlreadyMapped,
    /// Adresse, longueur ou plage non conforme à la taille de page.
    Misaligned,
    /// Page à la fois inscriptible et exécutable.
    WritableExecutable,
    /// Adresse physique (ou fin de plage) au-delà de 2^52 : hors de ce
    /// qu'une entrée de table peut désigner.
    PhysAddrTooHigh,
}

impl core::fmt::Display for MapError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::OutOfFrames => "out of page-table frames",
            Self::AlreadyMapped => "page already mapped",
            Self::Misaligned => "misaligned or out-of-range address",
            Self::WritableExecutable => "writable and executable page",
            Self::PhysAddrTooHigh => "physical address beyond 52 bits",
        })
    }
}

/// Construit les tables de pages à partir d'une racine (PML4) : neuve et
/// mise à zéro (chargeur), ou active (noyau) — les tables présentes sont
/// reprises telles quelles, seules les manquantes sont allouées.
pub struct Mapper<'a, A: FrameAllocator, T: TableAccess> {
    root: PhysAddr,
    alloc: &'a mut A,
    access: &'a mut T,
}

/// Indice dans la table du niveau `level` (4 = PML4 ... 1 = table de pages).
const fn index(virt: VirtAddr, level: u32) -> usize {
    ((virt.as_u64() >> (12 + 9 * (level - 1))) & 0x1FF) as usize
}

const fn frame_of(entry: u64) -> PhysAddr {
    PhysAddr::new(entry & ADDR_MASK)
}

fn leaf_entry(phys: PhysAddr, size: PageSize, flags: PageFlags) -> u64 {
    let mut e = (phys.as_u64() & ADDR_MASK) | PRESENT;
    if size == PageSize::Size2M {
        e |= HUGE;
    }
    if flags.writable {
        e |= WRITABLE;
    }
    if flags.user {
        e |= USER;
    }
    if flags.global {
        e |= GLOBAL;
    }
    if flags.uncached {
        e |= UNCACHED;
    }
    if !flags.executable {
        e |= NO_EXECUTE;
    }
    e
}

fn flags_of(entry: u64) -> PageFlags {
    PageFlags {
        writable: entry & WRITABLE != 0,
        executable: entry & NO_EXECUTE == 0,
        user: entry & USER != 0,
        global: entry & GLOBAL != 0,
        uncached: entry & UNCACHED == UNCACHED,
    }
}

impl<'a, A: FrameAllocator, T: TableAccess> Mapper<'a, A, T> {
    /// `root` désigne une table racine valide : neuve et mise à zéro, ou
    /// déjà en service.
    pub fn new(root: PhysAddr, alloc: &'a mut A, access: &'a mut T) -> Self {
        Self {
            root,
            alloc,
            access,
        }
    }

    /// Descend d'un niveau depuis `table` ; crée la table suivante si besoin.
    fn next_table(
        &mut self,
        table: PhysAddr,
        idx: usize,
        user: bool,
    ) -> Result<PhysAddr, MapError> {
        let entry = self.access.read(table, idx);
        if entry & PRESENT != 0 {
            if entry & HUGE != 0 {
                return Err(MapError::AlreadyMapped);
            }
            if user && entry & USER == 0 {
                self.access.write(table, idx, entry | USER);
            }
            return Ok(frame_of(entry));
        }
        let frame = self.alloc.allocate_frame().ok_or(MapError::OutOfFrames)?;
        for child in 0..TABLE_ENTRIES {
            self.access.write(frame, child, 0);
        }
        let mut e = (frame.as_u64() & ADDR_MASK) | PRESENT | WRITABLE;
        if user {
            e |= USER;
        }
        self.access.write(table, idx, e);
        Ok(frame)
    }

    /// Projette une page de `size` octets de `virt` vers `phys` ; refuse
    /// une page qui finirait au-delà de 2^52 (`PhysAddrTooHigh`).
    pub fn map(
        &mut self,
        virt: VirtAddr,
        phys: PhysAddr,
        size: PageSize,
        flags: PageFlags,
    ) -> Result<(), MapError> {
        if flags.writable && flags.executable {
            return Err(MapError::WritableExecutable);
        }
        if !virt.as_u64().is_multiple_of(size.bytes())
            || !phys.as_u64().is_multiple_of(size.bytes())
        {
            return Err(MapError::Misaligned);
        }
        if !phys_range_fits(phys, size.bytes()) {
            return Err(MapError::PhysAddrTooHigh);
        }
        let pdpt = self.next_table(self.root, index(virt, 4), flags.user)?;
        let pd = self.next_table(pdpt, index(virt, 3), flags.user)?;
        let (leaf_table, leaf_idx) = match size {
            PageSize::Size2M => (pd, index(virt, 2)),
            PageSize::Size4K => {
                let pt = self.next_table(pd, index(virt, 2), flags.user)?;
                (pt, index(virt, 1))
            }
        };
        if self.access.read(leaf_table, leaf_idx) & PRESENT != 0 {
            return Err(MapError::AlreadyMapped);
        }
        self.access
            .write(leaf_table, leaf_idx, leaf_entry(phys, size, flags));
        Ok(())
    }

    /// Projette `len` octets (multiple de `size`) page par page.
    ///
    /// Vérifie d'abord toute la plage : longueur multiple de `size`, plage
    /// virtuelle sans débordement et dans une seule moitié canonique (sans
    /// franchir le trou), plage physique sous 2^52. Une erreur ensuite, en
    /// cours de route (`OutOfFrames`, `AlreadyMapped`), laisse projetées les
    /// pages déjà posées : à l'appelant de défaire ou d'abandonner les
    /// tables.
    pub fn map_range(
        &mut self,
        virt: VirtAddr,
        phys: PhysAddr,
        len: u64,
        size: PageSize,
        flags: PageFlags,
    ) -> Result<(), MapError> {
        let step = size.bytes();
        if !len.is_multiple_of(step) {
            return Err(MapError::Misaligned);
        }
        if len == 0 {
            return Ok(());
        }
        // Aucun débordement ni franchissement du trou canonique avant de
        // commencer : début et dernière page canoniques, dans la même moitié
        // (bit 63 identique ; entre deux, toutes les adresses le sont).
        let last = len - step;
        let last_virt = virt
            .as_u64()
            .checked_add(last)
            .ok_or(MapError::Misaligned)?;
        VirtAddr::new(last_virt).map_err(|_| MapError::Misaligned)?;
        if (virt.as_u64() ^ last_virt) >> 63 != 0 {
            return Err(MapError::Misaligned);
        }
        phys.as_u64().checked_add(len).ok_or(MapError::Misaligned)?;
        if !phys_range_fits(phys, len) {
            return Err(MapError::PhysAddrTooHigh);
        }
        let mut offset = 0;
        while offset < len {
            let v = VirtAddr::new(virt.as_u64() + offset).map_err(|_| MapError::Misaligned)?;
            self.map(v, PhysAddr::new(phys.as_u64() + offset), size, flags)?;
            offset += step;
        }
        Ok(())
    }

    /// Traduction de `virt` dans les tables de ce `Mapper` (voir `translate`).
    pub fn translate(&mut self, virt: VirtAddr) -> Option<Translation> {
        translate(self.access, self.root, virt)
    }

    /// Vrai si une entrée de ces tables couvre `virt` (voir `is_covered`).
    pub fn is_covered(&mut self, virt: VirtAddr) -> bool {
        is_covered(self.access, self.root, virt)
    }
}

/// Vrai si une entrée présente des tables de racine `root` projette `virt`,
/// quelle que soit la taille de sa page : feuille de 4 Kio, page de 2 Mio
/// ou de 1 Gio, et même une entrée de la racine marquée `HUGE` (bit
/// réservé, mais l'entrée est présente). Contrairement à `translate`,
/// aucune page n'est laissée de côté : un contrôle « rien n'est projeté
/// ici » s'appuie sur cette fonction.
fn is_covered<T: TableAccess>(access: &mut T, root: PhysAddr, virt: VirtAddr) -> bool {
    let mut table = root;
    for level in [4, 3, 2, 1] {
        let entry = access.read(table, index(virt, level));
        if entry & PRESENT == 0 {
            return false;
        }
        if level == 1 || entry & HUGE != 0 {
            return true;
        }
        table = frame_of(entry);
    }
    // Le niveau 1 rend toujours la main dans la boucle.
    false
}

/// Vrai si `[phys, phys + len)` est sous `PHYS_LIMIT` (sans débordement).
fn phys_range_fits(phys: PhysAddr, len: u64) -> bool {
    phys.as_u64()
        .checked_add(len)
        .is_some_and(|end| end <= PHYS_LIMIT)
}

/// Résultat de `translate`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Translation {
    /// Adresse physique de `virt` (début de la feuille + décalage).
    pub phys: PhysAddr,
    /// Taille de la feuille qui couvre `virt`.
    pub size: PageSize,
    /// Droits de cette feuille.
    pub flags: PageFlags,
}

/// Adresse physique, taille de feuille et droits de la page qui couvre
/// `virt` dans les tables de racine `root`, si elle existe. Les droits sont
/// ceux de la feuille seule (les niveaux intermédiaires posés par le
/// `Mapper` permettent tout). Les pages de 1 Gio ne sont pas gérées (`None`).
pub fn translate<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    virt: VirtAddr,
) -> Option<Translation> {
    let mut table = root;
    for level in [4, 3] {
        let entry = access.read(table, index(virt, level));
        if entry & PRESENT == 0 || entry & HUGE != 0 {
            return None;
        }
        table = frame_of(entry);
    }
    let entry = access.read(table, index(virt, 2));
    if entry & PRESENT == 0 {
        return None;
    }
    if entry & HUGE != 0 {
        let offset = virt.as_u64() & (SIZE_2M - 1);
        let base = entry & ADDR_MASK & !(SIZE_2M - 1);
        return Some(Translation {
            phys: PhysAddr::new(base + offset),
            size: PageSize::Size2M,
            flags: flags_of(entry),
        });
    }
    let entry = access.read(frame_of(entry), index(virt, 1));
    if entry & PRESENT == 0 {
        return None;
    }
    let offset = virt.as_u64() & (SIZE_4K - 1);
    Some(Translation {
        phys: PhysAddr::new(frame_of(entry).as_u64() + offset),
        size: PageSize::Size4K,
        flags: flags_of(entry),
    })
}

/// Refus de `unmap`.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum UnmapError {
    /// Aucune page ne couvre l'adresse.
    NotMapped,
    /// L'adresse est dans une page de 2 Mio ou de 1 Gio, que `unmap` ne
    /// découpe pas.
    LargePage,
}

impl core::fmt::Display for UnmapError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NotMapped => "page not mapped",
            Self::LargePage => "address inside a large page",
        })
    }
}

/// Refus d'une projection du noyau dans son propre espace d'adressage,
/// décidé avant `Mapper::map` par les règles de l'étape 1.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum KernelMapRefusal {
    /// Page exécutable : les projections exécutables du noyau attendent
    /// leur règle (jalon 1.5 : aucune trame exécutable inscriptible par un
    /// autre alias, celui de la projection physique compris).
    Executable,
    /// Il faudrait créer une entrée de niveau 4 dans la moitié haute : ces
    /// entrées sont figées à la fin du démarrage, et les espaces
    /// d'adressage à venir les partageront telles quelles.
    NewUpperHalfTopLevelEntry,
}

impl core::fmt::Display for KernelMapRefusal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Executable => "executable kernel mapping",
            Self::NewUpperHalfTopLevelEntry => "new upper-half level-4 entry",
        })
    }
}

/// Vrai si l'entrée de la racine `root` (niveau 4) qui couvre `virt` est
/// présente.
pub fn top_level_entry_present<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    virt: VirtAddr,
) -> bool {
    access.read(root, index(virt, 4)) & PRESENT != 0
}

/// Refus, par les règles de l'étape 1, de projeter `virt` avec les droits
/// `flags` dans les tables du noyau de racine `root` ; `None` si la
/// projection peut être confiée à `Mapper::map` (qui garde ses propres
/// refus). Refusées : une page exécutable, et une page de la moitié haute
/// dont l'entrée de niveau 4 n'existe pas encore.
pub fn kernel_map_refusal<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    virt: VirtAddr,
    flags: PageFlags,
) -> Option<KernelMapRefusal> {
    if flags.executable {
        return Some(KernelMapRefusal::Executable);
    }
    if index(virt, 4) >= LOWER_HALF_ENTRIES && !top_level_entry_present(access, root, virt) {
        return Some(KernelMapRefusal::NewUpperHalfTopLevelEntry);
    }
    None
}

/// Retire la page de 4 Kio qui couvre `virt` des tables de racine `root`
/// (entrée de niveau 1 mise à zéro) et renvoie sa trame. Les tables
/// intermédiaires restent en place. Rien n'est changé en cas de refus.
///
/// L'entrée peut encore être dans la TLB : à l'appelant de l'invalider
/// (`invlpg`) avant de réutiliser la trame ou l'adresse.
pub fn unmap<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    virt: VirtAddr,
) -> Result<PhysAddr, UnmapError> {
    let mut table = root;
    for level in [4, 3, 2] {
        let entry = access.read(table, index(virt, level));
        if entry & PRESENT == 0 {
            return Err(UnmapError::NotMapped);
        }
        if entry & HUGE != 0 {
            return Err(UnmapError::LargePage);
        }
        table = frame_of(entry);
    }
    let idx = index(virt, 1);
    let entry = access.read(table, idx);
    if entry & PRESENT == 0 {
        return Err(UnmapError::NotMapped);
    }
    access.write(table, idx, 0);
    Ok(frame_of(entry))
}

/// Refus de `split_large_page` et de `set_page_writable`.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ProtectError {
    /// Aucune page ne couvre l'adresse (ou une page de 1 Gio, non gérée).
    NotMapped,
    /// Plus de trame pour la table qui découpe une page de 2 Mio.
    OutOfFrames,
    /// Page de 2 Mio : à découper (et invalider) avant tout changement de
    /// droit.
    Large,
}

/// Bit `PAT` d'une feuille de 2 Mio ; celui d'une feuille de 4 Kio est le
/// bit 7 (`HUGE` aux niveaux supérieurs).
const LARGE_PAT: u64 = 1 << 12;

/// Table de niveau 2 et indice de l'entrée qui couvre `virt` dans les
/// tables de racine `root`, et cette entrée (présente).
fn pd_entry<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    virt: VirtAddr,
) -> Result<(PhysAddr, usize, u64), ProtectError> {
    let mut table = root;
    for level in [4, 3] {
        let entry = access.read(table, index(virt, level));
        if entry & PRESENT == 0 || entry & HUGE != 0 {
            return Err(ProtectError::NotMapped);
        }
        table = frame_of(entry);
    }
    let pd_index = index(virt, 2);
    let entry = access.read(table, pd_index);
    if entry & PRESENT == 0 {
        return Err(ProtectError::NotMapped);
    }
    Ok((table, pd_index, entry))
}

/// Découpe la page de 2 Mio qui couvre `virt` (tables de racine `root`) en
/// 512 pages de 4 Kio de **mêmes** droits et mêmes trames (table prise à
/// `alloc`, jamais refusionnée) ; vrai si elle l'a fait, faux si `virt`
/// est déjà dans une page de 4 Kio. Rien n'est changé si la table manque.
/// Aucun droit ne change : la grande page restée dans la TLB et les
/// petites qui la remplacent ne diffèrent que par la taille (Intel, SDM
/// vol. 3A, 4.10.2.3 : deux tailles aux attributs différents sont à
/// proscrire ; Linux, `__split_large_page`). À l'appelant d'invalider la
/// page (`invlpg`) avant de changer un droit ([`set_page_writable`]).
pub fn split_large_page<A: FrameAllocator, T: TableAccess>(
    access: &mut T,
    alloc: &mut A,
    root: PhysAddr,
    virt: VirtAddr,
) -> Result<bool, ProtectError> {
    let (table, pd_index, entry) = pd_entry(access, root, virt)?;
    if entry & HUGE == 0 {
        return Ok(false);
    }
    let small = alloc.allocate_frame().ok_or(ProtectError::OutOfFrames)?;
    let base = entry & ADDR_MASK & !(SIZE_2M - 1);
    // Droits de la grande page (bits 0 à 11 sans `HUGE`, et 52 à 63),
    // `PAT` ramené à sa place d'une feuille de 4 Kio.
    let mut flags = entry & !(ADDR_MASK | HUGE);
    if entry & LARGE_PAT != 0 {
        flags |= HUGE;
    }
    for i in 0..TABLE_ENTRIES {
        access.write(small, i, (base + i as u64 * SIZE_4K) | flags);
    }
    // Les niveaux intermédiaires permettent tout (comme le `Mapper`) : la
    // feuille seule décide.
    access.write(
        table,
        pd_index,
        (small.as_u64() & ADDR_MASK) | PRESENT | WRITABLE,
    );
    Ok(true)
}

/// Pose (`writable`) ou retire le droit d'écriture de la seule page de
/// 4 Kio qui couvre `virt` dans les tables de racine `root`. Une page de
/// 2 Mio qui la couvre est refusée (`Large`) sans rien changer : elle se
/// découpe d'abord ([`split_large_page`]), puis s'invalide, pour que la
/// taille et le droit ne changent jamais dans la même écriture. Le
/// changement de droit peut rester dans la TLB : à l'appelant
/// d'invalider la page (`invlpg`) avant de compter sur le nouveau droit.
pub fn set_page_writable<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    virt: VirtAddr,
    writable: bool,
) -> Result<(), ProtectError> {
    let (_, _, entry) = pd_entry(access, root, virt)?;
    if entry & HUGE != 0 {
        return Err(ProtectError::Large);
    }
    let table = frame_of(entry);
    let idx = index(virt, 1);
    let entry = access.read(table, idx);
    if entry & PRESENT == 0 {
        return Err(ProtectError::NotMapped);
    }
    let entry = if writable {
        entry | WRITABLE
    } else {
        entry & !WRITABLE
    };
    access.write(table, idx, entry);
    Ok(())
}

/// Vrai si chaque page de 4 Kio que touche `[start, start + len)` est
/// projetée dans les tables de racine `root` (vrai si `len == 0`) ; faux si
/// la plage déborde 2^64 ou touche une adresse non canonique. Les tables
/// sont seulement parcourues (`translate`) : aucun octet de la plage n'est
/// lu, si bien qu'une plage absente se constate sans faute.
pub fn range_is_mapped<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    start: u64,
    len: u64,
) -> bool {
    every_page(access, root, start, len, |_| true)
}

/// Comme `range_is_mapped`, et chaque page touchée est en plus inscriptible :
/// une écriture dans la plage ne peut pas fauter.
pub fn range_is_writable<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    start: u64,
    len: u64,
) -> bool {
    every_page(access, root, start, len, |t| t.flags.writable)
}

/// Vrai si chaque page de 4 Kio que touche `[start, start + len)` est
/// projetée et que sa traduction satisfait `accept` (vrai si `len == 0`) ;
/// faux si la plage déborde 2^64 ou touche une adresse non canonique.
fn every_page<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    start: u64,
    len: u64,
    accept: impl Fn(&Translation) -> bool,
) -> bool {
    let Some(last) = len.checked_sub(1).map(|n| start.checked_add(n)) else {
        return true;
    };
    let Some(last) = last else {
        return false;
    };
    let mut page = start & !(SIZE_4K - 1);
    loop {
        let accepted = VirtAddr::new(page)
            .ok()
            .and_then(|virt| translate(access, root, virt))
            .is_some_and(|t| accept(&t));
        if !accepted {
            return false;
        }
        // `last >= page` : la dernière page est-elle atteinte ?
        if last - page < SIZE_4K {
            return true;
        }
        page += SIZE_4K;
    }
}
