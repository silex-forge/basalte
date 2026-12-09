//! Tables de pages actives atteintes par la projection physique, et
//! contrôles de cette projection : aucun alias d'une page du texte ou des
//! données constantes du noyau n'y est inscriptible, aucun n'est exécutable ; une
//! adresse qui n'est pas de la mémoire vive n'y est pas projetée ; chaque
//! région `Usable` y est projetée.

use basalte_arch::{PAGE_SIZE, TABLE_ENTRIES};
use basalte_boot_info::{
    KERNEL_STACK_PAGES, KERNEL_STACK_TOP, MemoryRegion, NonRamCheck, PHYS_OFFSET,
    first_unmapped_usable, non_ram_check,
};
use basalte_paging::{
    PhysAddr, TableAccess, VirtAddr, check_physmap_aliases, range_is_mapped, range_is_writable,
    translate,
};

/// Accès aux tables de pages par la projection physique, entrée par
/// entrée, par des accès volatils à travers un pointeur brut : jamais de
/// référence à une table, car les tables sont actives (`CR3`) et le
/// processeur y écrit les bits « accédé » et « modifié ». Ne se construit
/// que par `PhysmapTables::new`, dont le contrat rend sûres les méthodes
/// `read` et `write`.
pub struct PhysmapTables {
    _contract: (),
}

impl PhysmapTables {
    /// # Safety
    ///
    /// Pendant toute la vie de la valeur :
    /// - seules des trames qui contiennent des tables de pages sont passées
    ///   à `read` et `write` : la racine active (tirée de `CR3`) et les tables qu'elle
    ///   désigne, toutes en mémoire que la projection physique couvre en
    ///   lecture et écriture — `LOADER_DATA` pour celles du chargeur
    ///   (contrat de passage de relais), trames `Usable` données par
    ///   l'allocateur de trames pour celles que le noyau ajoute ;
    /// - aucun objet Rust ne possède ni n'emprunte ces trames par ailleurs
    ///   (noyau mono-fil, interruptions coupées).
    pub unsafe fn new() -> Self {
        Self { _contract: () }
    }
}

impl PhysmapTables {
    /// Adresse, dans la projection physique, de l'entrée `index` de la
    /// table de la trame `frame` ; panique si `index` sort de la table.
    fn entry(frame: PhysAddr, index: usize) -> *mut u64 {
        assert!(index < TABLE_ENTRIES, "page-table index out of range");
        ((PHYS_OFFSET + frame.as_u64()) as *mut u64).wrapping_add(index)
    }
}

impl TableAccess for PhysmapTables {
    fn read(&mut self, frame: PhysAddr, index: usize) -> u64 {
        // SAFETY: contrat de `PhysmapTables::new` : `frame` est une table de
        // pages, trame de 4 Kio alignée, projetée à `PHYS_OFFSET + frame` ;
        // `index < TABLE_ENTRIES` (vérifié par `entry`), l'entrée est un
        // `u64` aligné dans la trame. Lecture volatile par pointeur brut,
        // sans référence : le processeur écrit les bits « accédé » et
        // « modifié » de ces tables actives à tout moment.
        unsafe { Self::entry(frame, index).read_volatile() }
    }

    fn write(&mut self, frame: PhysAddr, index: usize, value: u64) {
        // SAFETY: comme `read` ; la projection physique couvre la trame en
        // écriture (contrat de passage de relais). Écriture volatile d'une
        // entrée entière : le processeur ne voit jamais d'entrée à moitié
        // écrite (écriture alignée de 64 bits).
        unsafe { Self::entry(frame, index).write_volatile(value) }
    }
}

/// Vrai si chaque page que touchent les `len` octets à partir de `start` est
/// projetée dans les tables actives de racine `root`. Les tables sont
/// parcourues sans lire la plage : une plage absente se constate sans
/// faute (voir `basalte_paging::range_is_mapped`).
pub fn is_mapped(root: PhysAddr, start: u64, len: u64) -> bool {
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // parcourues (par `range_is_mapped`), en lecture ; rien d'autre ne les
    // emprunte pendant l'appel.
    let mut tables = unsafe { PhysmapTables::new() };
    range_is_mapped(&mut tables, root, start, len)
}

/// Comme `is_mapped`, et chaque page est en plus inscriptible : une
/// écriture dans la plage ne peut pas fauter.
pub fn is_writable(root: PhysAddr, start: u64, len: u64) -> bool {
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // parcourues (par `range_is_writable`), en lecture ; rien d'autre ne
    // les emprunte pendant l'appel.
    let mut tables = unsafe { PhysmapTables::new() };
    range_is_writable(&mut tables, root, start, len)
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

/// Première page du noyau dont la trame est dans la plage physique
/// `[start, end)` : texte, données constantes, données et `.bss`, pile
/// (chaque page traduite par les tables actives de racine `root`), racine
/// et chaque table de pages qu'elle désigne. Rend le nom de la partie.
/// Sert à refuser une image de démarrage qui couvrirait de la mémoire
/// `Loader` du noyau.
pub fn kernel_frame_in(root: PhysAddr, start: u64, end: u64) -> Option<&'static str> {
    let inside = |frame: u64| (start..end).contains(&frame);
    let stack_bottom = KERNEL_STACK_TOP - KERNEL_STACK_PAGES * PAGE_SIZE;
    let parts: [(&'static str, u64, u64); 4] = [
        (
            "text",
            &raw const __text_start as u64,
            &raw const __text_end as u64,
        ),
        (
            "rodata",
            &raw const __rodata_start as u64,
            &raw const __rodata_end as u64,
        ),
        (
            "data",
            &raw const __data_start as u64,
            &raw const __bss_end as u64,
        ),
        ("stack", stack_bottom, KERNEL_STACK_TOP),
    ];
    // SAFETY: seules la racine active et les tables qu'elle désigne sont
    // parcourues (par `translate` et `visit_tables`), en lecture ; rien
    // d'autre ne les emprunte pendant l'appel.
    let mut tables = unsafe { PhysmapTables::new() };
    for (name, from, to) in parts {
        for va in (from & !(PAGE_SIZE - 1)..to).step_by(PAGE_SIZE as usize) {
            let frame = VirtAddr::new(va)
                .ok()
                .and_then(|v| translate(&mut tables, root, v))
                .map(|t| t.phys.as_u64() & !(PAGE_SIZE - 1));
            if frame.is_some_and(inside) {
                return Some(name);
            }
        }
    }
    if inside(root.as_u64()) {
        return Some("page tables");
    }
    let mut hit = false;
    basalte_paging::visit_tables(&mut tables, root, 0..TABLE_ENTRIES, &mut |t| {
        hit |= inside(t.as_u64());
    });
    hit.then_some("page tables")
}

/// Adresse physique témoin d'un trou de la mémoire vive : début de la zone
/// VGA historique (`0xA0000`-`0xBFFFF`), jamais de la mémoire vive sur un
/// PC.
pub const NON_RAM_SAMPLE: u64 = 0xA_0000;

/// Contrôle, dans les tables actives de racine `root`, que l'alias de
/// `NON_RAM_SAMPLE` n'est pas projeté : la projection physique ne couvre
/// que la mémoire vive. Contrôle sauté si la carte transmise par le
/// chargeur (`regions`, `truncated`) ne permet pas de conclure (voir
/// `basalte_boot_info::non_ram_check`) ; la décision est renvoyée. Panique si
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
