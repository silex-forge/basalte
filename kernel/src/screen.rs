//! Écran du noyau : le tampon d'écran laissé par le chargeur, projeté sans
//! allocateur pour que les lignes du démarrage — et une panique, même
//! avant la carte mémoire — se voient sur une machine sans port série.
//!
//! La projection passe par un répertoire de pages **statique** (pages de
//! 2 Mio), accroché à une entrée libre de la table des 512 derniers Gio :
//! ni trame à allouer, ni verrou des tables. Les points sont écrits,
//! jamais relus ; le type de cache est celui que le micrologiciel a fixé
//! (MTRR), la PAT par défaut n'y change rien.
//!
//! Le noyau n'écrit sur l'écran que jusqu'à l'entrée d'`init`, à qui le
//! tampon revient (un seul propriétaire) ; la projection reste pour
//! l'écran de panique.

use core::cell::UnsafeCell;

use basalte_boot_info::{BootInfo, PHYS_OFFSET, is_boot_info_address, is_valid_header};
use basalte_paging::{PhysAddr, TableAccess, VirtAddr, translate};
use basalte_screen::{FORMAT_BGR, Geometry, Pixels, Refusal};

use crate::physmap::{self, PhysmapTables};
use crate::{cpu, takeover};

/// Fenêtre de l'écran : 1 Gio à l'entrée 508 de la table de niveau 3 de la
/// dernière entrée de la racine, sous l'image du noyau (entrée 510) et sa
/// pile, que rien d'autre n'emploie.
pub const WINDOW_BASE: u64 = 0xFFFF_FFFF_0000_0000;
const WINDOW_SLOT: usize = 508;
const LAST_ROOT_ENTRY: usize = 511;
const LARGE_PAGE: u64 = 2 << 20;

const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const LARGE: u64 = 1 << 7;
const NO_EXECUTE: u64 = 1 << 63;
const ADDRESS: u64 = 0x000F_FFFF_FFFF_F000;

/// Répertoire de pages de la fenêtre.
#[repr(C, align(4096))]
struct Directory(UnsafeCell<[u64; 512]>);

// SAFETY: écrit seulement par `map`, sous le verrou de la console ou dans
// la panique (un seul cœur, interruptions masquées) ; lu ensuite par le
// processeur seul.
unsafe impl Sync for Directory {}

static DIRECTORY: Directory = Directory(UnsafeCell::new([0; 512]));

/// Pourquoi le noyau n'a pas d'écran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoScreen {
    /// Le tampon décrit par le chargeur est refusé.
    Refused(Refusal),
    /// Le tampon dépasse les adresses physiques du processeur.
    BeyondPhysicalAddresses,
    /// Les tables actives n'ont pas la forme attendue (entrée de la
    /// fenêtre prise, dernière entrée de la racine absente).
    Tables,
}

/// Tampon d'écran projeté : où écrire, et combien de points.
#[derive(Clone, Copy)]
pub struct Surface {
    base: usize,
    len: usize,
}

impl Surface {
    /// Aucun écran : rien n'est écrit.
    pub const NONE: Self = Self { base: 0, len: 0 };

    pub const fn is_some(&self) -> bool {
        self.len != 0
    }
}

impl Pixels for Surface {
    fn put(&mut self, index: usize, value: u32) {
        if index < self.len {
            // SAFETY: `base` est le début de la fenêtre projetée par `map`
            // sur `len` points de 4 octets, inscriptible, jamais retirée ;
            // `index` est dans les bornes ; mémoire de périphérique :
            // écriture volatile, aucune lecture.
            unsafe { (self.base as *mut u32).add(index).write_volatile(value) };
        }
    }
}

/// Valide le tampon d'écran décrit par le chargeur (champs bruts) et le
/// projette. Ne panique jamais : s'emploie aussi depuis la panique.
pub fn open(
    addr: u64,
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
) -> Result<(Geometry, Surface), NoScreen> {
    let geometry = Geometry::new(addr, width, height, stride, format).map_err(NoScreen::Refused)?;
    let base = map(addr, geometry.bytes() as u64)?;
    Ok((
        geometry,
        Surface {
            base: base as usize,
            len: geometry.pixels(),
        },
    ))
}

/// Projette les `bytes` octets physiques à `phys` dans la fenêtre ; rend
/// l'adresse virtuelle du premier.
fn map(phys: u64, bytes: u64) -> Result<u64, NoScreen> {
    // Au-delà de la largeur d'adresse physique du processeur, une entrée
    // porterait des bits réservés : faute à la première écriture.
    let physical_bits = cpu::cpuid(0x8000_0008).eax & 0xFF;
    let physical_bits = physical_bits.clamp(32, 52);
    let end = phys
        .checked_add(bytes)
        .ok_or(NoScreen::BeyondPhysicalAddresses)?;
    if end > 1 << physical_bits {
        return Err(NoScreen::BeyondPhysicalAddresses);
    }
    let first = phys & !(LARGE_PAGE - 1);
    let pages = (end - first).div_ceil(LARGE_PAGE) as usize;
    if pages > 512 {
        return Err(NoScreen::Tables);
    }
    let root = takeover::active_root();
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // lues et écrites, par la projection physique ; un seul cœur,
    // interruptions masquées (verrou de la console ou panique). Dans la
    // panique, le code interrompu tenait peut-être le verrou des tables :
    // il ne reprendra jamais, et seule une entrée absente est écrite.
    let mut tables = unsafe { PhysmapTables::new() };
    let directory = DIRECTORY.0.get() as u64;
    let directory_phys = VirtAddr::new(directory)
        .ok()
        .and_then(|virt| translate(&mut tables, root, virt))
        .map(|t| t.phys.as_u64())
        .ok_or(NoScreen::Tables)?;
    let last = tables.read(root, LAST_ROOT_ENTRY);
    if last & PRESENT == 0 || last & LARGE != 0 {
        return Err(NoScreen::Tables);
    }
    let level3 = PhysAddr::new(last & ADDRESS);
    let slot = tables.read(level3, WINDOW_SLOT);
    let ours = directory_phys | PRESENT | WRITABLE | NO_EXECUTE;
    if slot & PRESENT != 0 && slot & ADDRESS != directory_phys {
        return Err(NoScreen::Tables);
    }
    for page in 0..pages {
        let entry = (first + page as u64 * LARGE_PAGE) | PRESENT | WRITABLE | LARGE | NO_EXECUTE;
        // SAFETY: `DIRECTORY` n'est écrit qu'ici (voir `Sync`) ; l'entrée
        // est dans le tableau. Une entrée déjà posée reçoit la même valeur.
        unsafe {
            (DIRECTORY.0.get() as *mut u64)
                .add(page)
                .write_volatile(entry)
        };
    }
    if slot & PRESENT == 0 {
        // Entrée absente rendue présente : aucune traduction à invalider.
        tables.write(level3, WINDOW_SLOT, ours);
    }
    Ok(WINDOW_BASE + (phys - first))
}

/// Adresse du `BootInfo` reçu par `_start`, gardée pour la panique.
static BOOT_INFO: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Garde l'adresse reçue du chargeur, avant toute vérification.
pub fn remember_boot_info(ptr: *const BootInfo) {
    BOOT_INFO.store(ptr as u64, core::sync::atomic::Ordering::Relaxed);
}

/// Champs bruts du tampon d'écran du `BootInfo` gardé : adresse, largeur,
/// hauteur, pas, code du format. `None` si l'adresse, la projection, la
/// signature ou la version ne sont pas celles d'un `BootInfo`. Ne panique
/// jamais et ne forme aucune référence à la structure : tout motif de
/// bits y est lu comme des entiers.
pub fn raw_framebuffer() -> Option<(u64, u32, u32, u32, u32)> {
    let ptr = BOOT_INFO.load(core::sync::atomic::Ordering::Relaxed) as *const BootInfo;
    if !is_boot_info_address(ptr as u64)
        || !physmap::is_mapped(
            takeover::active_root(),
            ptr as u64,
            size_of::<BootInfo>() as u64,
        )
    {
        return None;
    }
    // SAFETY: `ptr` est aligné, la structure entière est dans la
    // projection physique et chacune de ses pages est projetée (vérifié
    // ci-dessus) ; lectures brutes d'entiers, champ par champ, sans
    // référence à la structure : le champ `format`, une énumération dans
    // le type, est lu comme le `u32` qu'il occupe.
    unsafe {
        if !is_valid_header(
            (&raw const (*ptr).magic).read(),
            (&raw const (*ptr).version).read(),
        ) {
            return None;
        }
        let fb = &raw const (*ptr).framebuffer;
        Some((
            (&raw const (*fb).addr).read(),
            (&raw const (*fb).width).read(),
            (&raw const (*fb).height).read(),
            (&raw const (*fb).stride).read(),
            (&raw const (*fb).format).cast::<u32>().read(),
        ))
    }
}

/// Comme [`open`] sur le `BootInfo` gardé, pour la panique : un format
/// inconnu n'empêche pas d'écrire (blanc sur noir se lit dans tout format
/// à 32 bits ; seule la teinte de l'alerte peut changer).
pub fn open_for_panic() -> Option<(Geometry, Surface)> {
    let (addr, width, height, stride, format) = raw_framebuffer()?;
    match open(addr, width, height, stride, format) {
        Ok(screen) => Some(screen),
        Err(NoScreen::Refused(Refusal::Format)) => {
            open(addr, width, height, stride, FORMAT_BGR).ok()
        }
        Err(_) => None,
    }
}

// `PHYS_OFFSET` borne la fenêtre par le bas : elle est dans la moitié
// haute, au-dessus de la projection physique.
const _: () = assert!(WINDOW_BASE > PHYS_OFFSET);
