//! Tables de pages actives atteintes par la projection physique, et contrôle
//! de l'alias du noyau dans cette projection : aucun alias de son texte ou
//! de ses données constantes n'y est inscriptible, aucun n'est exécutable.

use core::hint::black_box;
use core::sync::atomic::AtomicU8;

use silex_boot_info::PHYS_OFFSET;
use silex_paging::{PhysAddr, Table, TableAccess, VirtAddr, check_physmap_alias};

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
