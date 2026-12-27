//! Fenêtres du noyau projetées **sans allocateur** : des tables de pages
//! statiques, accrochées à des entrées libres de la table des 512 derniers
//! Gio. Ni trame à allouer, ni verrou des tables : elles servent dès les
//! premières lignes du démarrage et dans la panique, même avant la carte
//! mémoire.
//!
//! - l'écran ([`map_large`]) : jusqu'à 1 Gio en pages de 2 Mio ;
//! - le journal préservé ([`map_small`]) : jusqu'à 2 Mio en pages de
//!   4 Kio, exactement les pages demandées (aucune page voisine n'est
//!   rendue inscriptible par cette fenêtre).
//!
//! Toutes les entrées sont inscriptibles, non exécutables, non globales,
//! réservées au noyau. Une fenêtre projetée ne l'est jamais deux fois sur
//! des adresses différentes : la redemander rend la même projection.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use basalte_arch::PAGE_SIZE;
use basalte_paging::{PhysAddr, TableAccess, VirtAddr, translate};

use crate::physmap::PhysmapTables;
use crate::{cpu, takeover};

/// Entrée de la table de niveau 3 (dernière entrée de la racine) de la
/// fenêtre de l'écran : `0xFFFF_FFFF_0000_0000`, sous l'image du noyau
/// (entrée 510) et sa pile, que rien d'autre n'emploie.
const SCREEN_SLOT: usize = 508;
/// Entrée de la fenêtre du journal préservé : `0xFFFF_FFFE_C000_0000`.
const LOG_SLOT: usize = 507;
const LAST_ROOT_ENTRY: usize = 511;
/// Début des 512 derniers Gio.
const LAST_ROOT_BASE: u64 = 0xFFFF_FF80_0000_0000;
const LARGE_PAGE: u64 = 2 << 20;
const ENTRIES: usize = 512;

const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
/// Droit d'écriture des pages de l'écran. Le noyau du scénario
/// `screen-fault` les projette en lecture seule : la première écriture
/// d'un point faute, quelle que soit la largeur d'adresse physique du
/// processeur (jusqu'à 0.7.2 la faute venait du bit 51 de l'adresse,
/// qui n'est pas réservé sur un processeur à 52 bits).
const SCREEN_WRITE: u64 = if cfg!(feature = "selftest-screen-fault") {
    0
} else {
    WRITABLE
};
const LARGE: u64 = 1 << 7;
/// Bit PAT d'une page de 2 Mio, `PCD` et `PWT` nuls : entrée 4, écriture
/// combinée une fois programmée (`apic::enable_write_combining`).
const COMBINING: u64 = 1 << 12;
const WRITE_THROUGH: u64 = 1 << 3;
const CACHE_DISABLE: u64 = 1 << 4;
const NO_EXECUTE: u64 = 1 << 63;
const ADDRESS: u64 = 0x000F_FFFF_FFFF_F000;

/// Une table de pages statique.
#[repr(C, align(4096))]
struct Table(UnsafeCell<[u64; ENTRIES]>);

// SAFETY: écrites seulement par ce module, sous le verrou de la console ou
// dans la panique (un seul cœur, interruptions masquées) ; lues ensuite
// par le processeur seul.
unsafe impl Sync for Table {}

impl Table {
    const fn new() -> Self {
        Self(UnsafeCell::new([0; ENTRIES]))
    }

    fn address(&self) -> u64 {
        self.0.get() as u64
    }

    fn get(&self, index: usize) -> u64 {
        // SAFETY: comme `set`.
        unsafe { (self.0.get() as *const u64).add(index).read_volatile() }
    }

    fn set(&self, index: usize, entry: u64) {
        // SAFETY: voir `Sync` ; `index < ENTRIES` (vérifié par les
        // appelants, qui bornent le nombre de pages).
        unsafe { (self.0.get() as *mut u64).add(index).write_volatile(entry) };
    }
}

/// Répertoire de la fenêtre de l'écran (entrées de 2 Mio).
static SCREEN_DIRECTORY: Table = Table::new();
/// Répertoire de la fenêtre du journal : une entrée, vers [`LOG_PAGES`].
static LOG_DIRECTORY: Table = Table::new();
/// Table des pages de 4 Kio du journal.
static LOG_PAGES: Table = Table::new();

/// Pourquoi une fenêtre n'est pas projetée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowError {
    /// La plage dépasse les adresses physiques du processeur, ou la
    /// taille de la fenêtre.
    Range,
    /// Les tables actives n'ont pas la forme attendue (entrée de la
    /// fenêtre prise par un autre, dernière entrée de la racine absente,
    /// table statique introuvable).
    Tables,
}

/// Vrai si `[phys, phys + bytes)` tient sous la largeur d'adresse physique
/// du processeur : au-delà, une entrée porterait des bits réservés et la
/// première écriture fauterait.
fn is_addressable(phys: u64, bytes: u64) -> bool {
    let bits = if cpu::cpuid(0x8000_0000).eax >= 0x8000_0008 {
        cpu::cpuid(0x8000_0008).eax & 0xFF
    } else {
        36
    };
    phys.checked_add(bytes)
        .is_some_and(|end| end <= 1 << bits.clamp(32, 52))
}

/// Accroche `directory` à l'entrée `slot` de la table de niveau 3 de la
/// dernière entrée de la racine active, si elle est libre ou déjà la
/// sienne.
fn hook(tables: &mut PhysmapTables, slot: usize, directory: &Table) -> Result<(), WindowError> {
    let root = takeover::active_root();
    let directory_phys = physical(tables, root, directory).ok_or(WindowError::Tables)?;
    let last = tables.read(root, LAST_ROOT_ENTRY);
    if last & PRESENT == 0 || last & LARGE != 0 {
        return Err(WindowError::Tables);
    }
    let level3 = PhysAddr::new(last & ADDRESS);
    let entry = tables.read(level3, slot);
    if entry & PRESENT == 0 {
        // Entrée absente rendue présente : aucune traduction à invalider.
        tables.write(
            level3,
            slot,
            directory_phys | PRESENT | WRITABLE | NO_EXECUTE,
        );
        Ok(())
    } else if entry & ADDRESS == directory_phys {
        Ok(())
    } else {
        Err(WindowError::Tables)
    }
}

/// Adresse physique d'une table statique, par les tables actives.
fn physical(tables: &mut PhysmapTables, root: PhysAddr, table: &Table) -> Option<u64> {
    let virt = VirtAddr::new(table.address()).ok()?;
    translate(tables, root, virt).map(|t| t.phys.as_u64())
}

/// Accès aux tables actives.
fn tables() -> PhysmapTables {
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // lues et écrites, par la projection physique ; un seul cœur,
    // interruptions masquées (verrou de la console ou panique). Dans la
    // panique, le code interrompu tenait peut-être le verrou des tables :
    // il ne reprendra jamais, et seules des entrées absentes sont écrites.
    unsafe { PhysmapTables::new() }
}

/// Vrai une fois l'entrée 4 de la PAT programmée : l'écran se projette alors
/// en écriture combinée, comme chez les services qui le tiennent.
static SCREEN_COMBINES: AtomicBool = AtomicBool::new(false);

/// Passe la fenêtre de l'écran, si elle est ouverte, en écriture combinée
/// (0.44.0) : le type que ses autres détenteurs emploient, deux types sur une
/// même page n'étant pas permis. Appelée une fois, par le premier cœur, la
/// PAT programmée et avant les autres cœurs ; sur ceux-ci, l'entrée 4 vaut
/// jusqu'à leur propre programmation son type d'origine, sans danger.
pub fn combine_screen() {
    SCREEN_COMBINES.store(true, Ordering::Release);
    for page in 0..ENTRIES {
        let entry = SCREEN_DIRECTORY.get(page);
        if entry & PRESENT != 0 {
            SCREEN_DIRECTORY.set(page, entry | COMBINING);
        }
    }
    takeover::flush_tlb();
    cpu::write_back_and_invalidate_caches();
}

/// Vrai si la fenêtre de l'écran est ouverte dans les tables actives, et
/// toute en écriture combinée : chaque entrée désigne l'entrée 4 de la PAT
/// (`PCD` et `PWT` nuls), que ce cœur a programmée à `WC`. Ce type l'emporte
/// alors sur celui des MTRR (SDM vol. 3A, tableau 14-7). Faux si rien n'est
/// projeté.
pub fn screen_combines() -> bool {
    let first = SCREEN_DIRECTORY.get(0);
    let reached = VirtAddr::new(LAST_ROOT_BASE + ((SCREEN_SLOT as u64) << 30))
        .ok()
        .and_then(|virt| translate(&mut tables(), takeover::active_root(), virt))
        .is_some_and(|t| t.phys.as_u64() == first & ADDRESS & !(LARGE_PAGE - 1));
    first & PRESENT != 0
        && reached
        && (0..ENTRIES)
            .map(|page| SCREEN_DIRECTORY.get(page))
            .filter(|entry| entry & PRESENT != 0)
            .all(|entry| entry & (COMBINING | CACHE_DISABLE | WRITE_THROUGH) == COMBINING)
        && crate::apic::write_combining_enabled()
}

/// Projette les `bytes` octets physiques à `phys` dans la fenêtre de
/// l'écran, en pages de 2 Mio ; rend l'adresse virtuelle du premier.
pub fn map_large(phys: u64, bytes: u64) -> Result<u64, WindowError> {
    if !is_addressable(phys, bytes) {
        return Err(WindowError::Range);
    }
    let first = phys & !(LARGE_PAGE - 1);
    let pages = (phys + bytes - first).div_ceil(LARGE_PAGE) as usize;
    if pages > ENTRIES {
        return Err(WindowError::Range);
    }
    let cache = if SCREEN_COMBINES.load(Ordering::Acquire) {
        COMBINING
    } else {
        0
    };
    for page in 0..pages {
        // Une entrée déjà posée reçoit la même valeur.
        SCREEN_DIRECTORY.set(
            page,
            (first + page as u64 * LARGE_PAGE)
                | PRESENT
                | SCREEN_WRITE
                | LARGE
                | NO_EXECUTE
                | cache,
        );
    }
    hook(&mut tables(), SCREEN_SLOT, &SCREEN_DIRECTORY)?;
    Ok(LAST_ROOT_BASE + ((SCREEN_SLOT as u64) << 30) + (phys - first))
}

/// Projette les `pages` pages physiques à `phys` (aligné) dans la fenêtre
/// du journal, en pages de 4 Kio ; rend l'adresse virtuelle de la
/// première.
pub fn map_small(phys: u64, pages: u64) -> Result<u64, WindowError> {
    if !phys.is_multiple_of(PAGE_SIZE)
        || pages as usize > ENTRIES
        || !is_addressable(phys, pages * PAGE_SIZE)
    {
        return Err(WindowError::Range);
    }
    let mut tables = tables();
    let pages_phys =
        physical(&mut tables, takeover::active_root(), &LOG_PAGES).ok_or(WindowError::Tables)?;
    for page in 0..pages {
        LOG_PAGES.set(
            page as usize,
            (phys + page * PAGE_SIZE) | PRESENT | WRITABLE | NO_EXECUTE,
        );
    }
    LOG_DIRECTORY.set(0, pages_phys | PRESENT | WRITABLE | NO_EXECUTE);
    hook(&mut tables, LOG_SLOT, &LOG_DIRECTORY)?;
    Ok(LAST_ROOT_BASE + ((LOG_SLOT as u64) << 30))
}
