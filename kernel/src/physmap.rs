//! Tables de pages actives atteintes par la projection physique, et
//! contrôles de cette projection : aucun alias d'une page du texte ou des
//! données constantes du noyau n'y est inscriptible, aucun n'est exécutable ; une
//! adresse qui n'est pas de la mémoire vive n'y est pas projetée ; chaque
//! région `Usable` y est projetée.

use silex_arch::PAGE_SIZE;
use silex_boot_info::{
    KERNEL_STACK_PAGES, KERNEL_STACK_TOP, MemoryRegion, NonRamCheck, PHYS_OFFSET,
    first_unmapped_usable, non_ram_check,
};
use silex_paging::{
    PhysAddr, Table, TableAccess, VirtAddr, check_physmap_aliases, range_is_mapped, translate,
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

// Bornes des parties du noyau, posées par `kernel/linker.ld`. Seule leur
// adresse sert : elles ne sont jamais lues.
unsafe extern "C" {
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __bss_end: u8;
}

/// Contrôle, dans les tables actives de racine `root`, l'alias de chaque
/// page de 4 Kio de chaque partie du noyau : texte et données constantes en
/// lecture seule, données, `.bss` et pile inscriptibles ; tous en pages de
/// 4 Kio non exécutables, sur la trame de la page contrôlée. Renvoie le
/// nombre de pages contrôlées ; panique en nommant la partie et la page
/// fautives.
pub fn check_kernel_aliases(root: PhysAddr) -> u64 {
    let stack_bottom = KERNEL_STACK_TOP - KERNEL_STACK_PAGES * PAGE_SIZE;
    let parts: [(&str, u64, u64, bool); 4] = [
        (
            "text",
            &raw const __text_start as u64,
            &raw const __text_end as u64,
            false,
        ),
        (
            "rodata",
            &raw const __rodata_start as u64,
            &raw const __rodata_end as u64,
            false,
        ),
        (
            "data",
            &raw const __data_start as u64,
            &raw const __bss_end as u64,
            true,
        ),
        ("stack", stack_bottom, KERNEL_STACK_TOP, true),
    ];
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // parcourues (par `check_physmap_aliases`), en lecture ; rien d'autre ne
    // les emprunte pendant l'appel.
    let mut tables = unsafe { PhysmapTables::new() };
    let mut checked = 0;
    for (name, start, end, writable) in parts {
        match check_physmap_aliases(&mut tables, root, PHYS_OFFSET, start, end, writable) {
            Ok(pages) => checked += pages,
            Err((page, err)) => panic!("physmap alias of {name} ({page:#x}): {err}"),
        }
    }
    checked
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
