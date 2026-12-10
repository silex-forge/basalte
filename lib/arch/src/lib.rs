//! Constantes de la machine : pagination x86_64 (taille des pages, entrées
//! d'une table, masque d'adresse des entrées) et périphérique de test
//! `isa-debug-exit` de QEMU (module [`qemu`]). Seule définition de chacune ;
//! aucune dépendance.
#![no_std]
#![forbid(unsafe_code)]

/// Taille d'une page (4 Kio).
pub const PAGE_SIZE: u64 = 4096;
/// Taille d'une grande page, feuille au niveau 2 (2 Mio).
pub const LARGE_PAGE_SIZE: u64 = 2 * 1024 * 1024;
/// Nombre d'entrées d'une table de pages.
pub const TABLE_ENTRIES: usize = 512;
/// Bits 12..=51 d'une entrée de table (ou de `CR3`) : adresse physique de
/// la trame désignée (52 bits d'adresse physique au plus).
pub const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// Périphérique de test `isa-debug-exit` de QEMU : un port d'E/S dont
/// l'écriture arrête la machine virtuelle.
pub mod qemu {
    /// Port d'E/S du périphérique, déclaré par `xtask` (`iobase`) et écrit
    /// par le noyau et `galet-testos` (Galet) pour arrêter la machine.
    pub const EXIT_PORT: u16 = 0xf4;
    /// Valeur écrite sur `EXIT_PORT` pour un arrêt réussi.
    pub const EXIT_SUCCESS: u32 = 0x10;
    /// Valeur écrite sur `EXIT_PORT` pour un arrêt en échec.
    pub const EXIT_FAILURE: u32 = 0x11;

    /// Code de sortie du processus QEMU après l'écriture de `value` sur
    /// `EXIT_PORT` : `(value << 1) | 1` (33 pour `EXIT_SUCCESS`, 35 pour
    /// `EXIT_FAILURE`).
    pub const fn exit_status(value: u32) -> i32 {
        ((value << 1) | 1) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paging_constants_are_those_of_x86_64() {
        assert_eq!(PAGE_SIZE, 1 << 12);
        assert_eq!(LARGE_PAGE_SIZE, PAGE_SIZE * TABLE_ENTRIES as u64);
        assert_eq!(TABLE_ENTRIES, 512);
        // Bits 12 à 51 inclus, ni plus ni moins.
        assert_eq!(ADDR_MASK.trailing_zeros(), 12);
        assert_eq!(ADDR_MASK.count_ones(), 40);
        assert_eq!(ADDR_MASK + PAGE_SIZE, 1 << 52);
    }

    #[test]
    fn qemu_exit_values_give_the_documented_process_codes() {
        assert_eq!(qemu::EXIT_PORT, 0xf4);
        assert_eq!(qemu::exit_status(qemu::EXIT_SUCCESS), 33);
        assert_eq!(qemu::exit_status(qemu::EXIT_FAILURE), 35);
    }
}
