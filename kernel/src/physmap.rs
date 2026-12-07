//! Tables de pages actives atteintes par la projection physique, et
//! contrôles de cette projection : aucun alias du texte ou des données
//! constantes du noyau n'y est inscriptible, aucun n'est exécutable ; une
//! adresse qui n'est pas de la mémoire vive n'y est pas projetée ; chaque
//! région `Usable` y est projetée.

use core::hint::black_box;
use core::sync::atomic::AtomicU8;

use silex_boot_info::{
    MemoryRegion, NonRamCheck, PHYS_OFFSET, first_unmapped_usable, non_ram_check,
};
use silex_paging::{
    PhysAddr, Table, TableAccess, VirtAddr, check_physmap_alias, range_is_mapped, translate,
};

/// Accès aux tables de pages par la projection physique. Ne se construit
/// que par `PhysmapTables::new`, dont le contrat rend sûre la méthode
/// `table`.
pub struct PhysmapTables {
    _contract: (),
}

impl PhysmapTables {
    /// # Safety
    ///
    /// Pendant toute la vie de la valeur :
    /// - seules des trames qui contiennent des tables de pages sont passées
    ///   à `table` : la racine active (tirée de `CR3`) et les tables qu'elle
    ///   désigne, toutes en mémoire `LOADER_DATA` que la projection physique
    ///   couvre en lecture et écriture (contrat de passage de relais) ;
    /// - aucun objet Rust ne possède ni n'emprunte ces trames par ailleurs
    ///   (noyau mono-fil, interruptions coupées).
    pub unsafe fn new() -> Self {
        Self { _contract: () }
    }
}

impl TableAccess for PhysmapTables {
    fn table(&mut self, frame: PhysAddr) -> &mut Table {
        // SAFETY: contrat de `PhysmapTables::new` : `frame` est une table de
        // pages, trame de 4 Kio alignée, donc un `[u64; 512]` valide et
        // aligné, projeté à `PHYS_OFFSET + frame` en lecture et écriture.
        // L'emprunt rendu est lié à `&mut self`, donc unique ; le processeur
        // lit ces tables mais n'est pas un objet Rust.
        unsafe { &mut *((PHYS_OFFSET + frame.as_u64()) as *mut Table) }
    }
}

/// Vrai si chaque page que touchent les `len` octets à partir de `start` est
/// projetée dans les tables actives de racine `root`. Les tables sont
/// parcourues sans lire la plage : une plage absente se constate sans
/// faute (voir `silex_paging::range_is_mapped`).
pub fn is_mapped(root: PhysAddr, start: u64, len: u64) -> bool {
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // parcourues (par `range_is_mapped`), en lecture ; rien d'autre ne les
    // emprunte pendant l'appel.
    let mut tables = unsafe { PhysmapTables::new() };
    range_is_mapped(&mut tables, root, start, len)
}

/// Échantillon de `.rodata` : statique sans mutabilité intérieure, non nul
/// pour qu'il ne puisse pas finir dans `.bss`.
static RODATA_SAMPLE: u8 = 0xA5;
/// Échantillon de `.data`/`.bss` : la mutabilité intérieure l'y place.
static DATA_SAMPLE: AtomicU8 = AtomicU8::new(0);

/// Contrôle, dans les tables actives de racine `root`, l'alias de la trame
/// d'une adresse de chaque partie du noyau : texte (`_start`) et données
/// constantes en lecture seule, données et pile inscriptibles ; tous en
/// pages de 4 Kio non exécutables. Panique en nommant l'alias fautif.
pub fn check_kernel_aliases(root: PhysAddr) {
    let stack_sample = 0u8;
    let samples: [(&str, u64, bool); 4] = [
        ("text", crate::_start as *const () as u64, false),
        ("rodata", &raw const RODATA_SAMPLE as u64, false),
        ("data", &raw const DATA_SAMPLE as u64, true),
        ("stack", black_box(&raw const stack_sample) as u64, true),
    ];
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // parcourues (par `check_physmap_alias`), en lecture ; rien d'autre ne
    // les emprunte pendant l'appel.
    let mut tables = unsafe { PhysmapTables::new() };
    for (name, addr, writable) in samples {
        let Ok(virt) = VirtAddr::new(addr) else {
            panic!("physmap alias of {name} ({addr:#x}): non-canonical address");
        };
        if let Err(err) = check_physmap_alias(&mut tables, root, PHYS_OFFSET, virt, writable) {
            panic!("physmap alias of {name} ({addr:#x}): {err}");
        }
    }
}

/// Adresse physique témoin d'un trou de la mémoire vive : début de la zone
/// VGA historique (`0xA0000`-`0xBFFFF`), jamais de la mémoire vive sur un
/// PC.
pub const NON_RAM_SAMPLE: u64 = 0xA_0000;

/// Contrôle, dans les tables actives de racine `root`, que l'alias de
/// `NON_RAM_SAMPLE` n'est pas projeté : la projection physique ne couvre
/// que la mémoire vive. Contrôle sauté si la carte transmise par le
/// chargeur (`regions`, `truncated`) ne permet pas de conclure (voir
/// `silex_boot_info::non_ram_check`) ; la décision est renvoyée. Panique si
/// l'alias est projeté.
pub fn check_non_ram_unmapped(
    root: PhysAddr,
    regions: &[MemoryRegion],
    truncated: bool,
) -> NonRamCheck {
    let decision = non_ram_check(regions, truncated, NON_RAM_SAMPLE);
    if decision != NonRamCheck::Check {
        return decision;
    }
    let Ok(alias) = VirtAddr::new(PHYS_OFFSET + NON_RAM_SAMPLE) else {
        panic!("physmap alias of {NON_RAM_SAMPLE:#x}: non-canonical address");
    };
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // parcourues (par `translate`), en lecture ; rien d'autre ne les
    // emprunte pendant l'appel.
    let mut tables = unsafe { PhysmapTables::new() };
    if translate(&mut tables, root, alias).is_some() {
        panic!("physmap maps {NON_RAM_SAMPLE:#x}, which is not RAM");
    }
    decision
}

/// Contrôle, dans les tables actives de racine `root`, que la première et
/// la dernière page de chaque région `Usable` de `regions` sont projetées
/// dans la projection physique, sur leur propre trame : la mémoire que le
/// noyau recevra comme utilisable lui est accessible. Les tables sont
/// parcourues par `translate`, sans jamais lire l'adresse contrôlée : une
/// page absente ne fait pas fauter, elle fait paniquer en nommant la
/// région.
pub fn check_usable_mapped(root: PhysAddr, regions: &[MemoryRegion]) {
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // parcourues (par `translate`), en lecture ; rien d'autre ne les
    // emprunte pendant l'appel.
    let mut tables = unsafe { PhysmapTables::new() };
    let unmapped = first_unmapped_usable(regions, |phys| {
        PHYS_OFFSET
            .checked_add(phys)
            .and_then(|virt| VirtAddr::new(virt).ok())
            .and_then(|virt| translate(&mut tables, root, virt))
            .is_some_and(|t| t.phys.as_u64() == phys)
    });
    if let Some(region) = unmapped {
        panic!(
            "usable region {:#x} ({} pages) not mapped",
            region.start, region.page_count
        );
    }
}
