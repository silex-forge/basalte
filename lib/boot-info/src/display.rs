//! Zones réservées de la fonction d'affichage (0.23.0, demande K5) : la
//! région d'échange avec le micrologiciel (« OpRegion » ACPI, où se lit la
//! table de description de l'affichage) et la mémoire que le micrologiciel
//! prend à la mémoire vive pour la carte (mémoire « volée »). Toutes deux
//! sont désignées par des registres de l'espace de configuration de la
//! fonction d'affichage intégrée (bus 0, périphérique 2, fonction 0), et
//! rangées dans de la mémoire que la racine des périphériques exclut.
//!
//! Sur le modèle de la fenêtre ECAM et du tampon d'écran (0.7.12) : chaque
//! plage, jugée contre la carte, est dérivable exactement, rien autour ; une
//! seule page dans une région d'un genre refusé et la plage entière l'est.

use crate::{MemoryKind, MemoryRegion, ScreenSpan, span_within};

/// Taille d'une OpRegion : 8 Kio (en-tête et boîtes aux lettres ; une
/// table étendue rangée ailleurs n'est pas suivie).
pub const OPREGION_BYTES: u64 = 8192;
/// Classe de base d'une fonction d'affichage (octet 0x0B de l'espace de
/// configuration).
pub const DISPLAY_CLASS: u8 = 0x03;
/// Identifiant du seul fabricant dont la fonction intégrée donne à ces
/// registres le sens lu ici ; toute autre fonction d'affichage (une carte
/// virtuelle, par exemple) n'en désigne rien.
pub const DISPLAY_VENDOR: u16 = 0x8086;
/// Registre de l'adresse de l'OpRegion (32 bits).
const OPREGION_REGISTER: usize = 0xFC;
/// Registre de contrôle graphique (16 bits) : la taille de la mémoire
/// volée, bits 15 à 8 (encodage des générations récentes : unités de
/// 32 Mio, ou de 4 Mio à partir de 0xF0).
const CONTROL_REGISTER: usize = 0x50;
/// Registres de la base de la mémoire volée : 32 bits (bits 31 à 20), ou,
/// s'il est nul, 64 bits (bits 63 à 20) sur les générations récentes.
const STOLEN_REGISTER: usize = 0x5C;
const STOLEN_REGISTER_64: usize = 0xC0;
const STOLEN_MASK: u64 = !0xF_FFFF;

/// Ce que l'espace de configuration de la fonction d'affichage désigne.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayRegisters {
    /// Adresse de l'OpRegion, si le registre n'est pas nul.
    pub opregion: Option<u64>,
    /// Base et taille de la mémoire volée, si ni la base ni la taille ne
    /// sont nulles.
    pub stolen: Option<(u64, u64)>,
}

fn word<const N: usize>(config: &[u8; 256], at: usize) -> [u8; N] {
    let mut out = [0; N];
    out.copy_from_slice(&config[at..at + N]);
    out
}

/// Taille de la mémoire volée d'après le champ de 8 bits du registre de
/// contrôle graphique.
fn stolen_size(field: u8) -> u64 {
    const MIB: u64 = 1 << 20;
    match field {
        0xF0..=0xFF => u64::from(field - 0xF0 + 1) * 4 * MIB,
        n => u64::from(n) * 32 * MIB,
    }
}

/// Lit les 256 premiers octets de l'espace de configuration d'une
/// fonction : `None` si elle est absente, n'est pas une fonction
/// d'affichage, ou vient d'un autre fabricant que [`DISPLAY_VENDOR`].
pub fn display_registers(config: &[u8; 256]) -> Option<DisplayRegisters> {
    let vendor = u16::from_le_bytes(word(config, 0));
    if vendor != DISPLAY_VENDOR || config[0x0B] != DISPLAY_CLASS {
        return None;
    }
    let opregion = u64::from(u32::from_le_bytes(word(config, OPREGION_REGISTER)));
    let low = u64::from(u32::from_le_bytes(word(config, STOLEN_REGISTER))) & STOLEN_MASK;
    let high = u64::from_le_bytes(word(config, STOLEN_REGISTER_64)) & STOLEN_MASK;
    let base = if low != 0 { low } else { high };
    let size = stolen_size(word::<2>(config, CONTROL_REGISTER)[1]);
    Some(DisplayRegisters {
        opregion: (opregion != 0).then_some(opregion),
        stolen: (base != 0 && size != 0).then_some((base, size)),
    })
}

/// Plage de l'OpRegion à `address` : de sa page à la fin de ses 8 Kio,
/// arrondie à la page. Dérivable si chaque page est hors carte, MMIO
/// déclarée, mémoire réservée par le micrologiciel ou mémoire non volatile
/// ACPI (où les micrologiciels la rangent d'ordinaire). L'appelant refuse
/// aussi une plage dont une page porte la FACS ou une table ACPI
/// ([`shares_page`]).
pub fn opregion_span(address: u64, regions: &[MemoryRegion]) -> ScreenSpan {
    let start = address & !0xFFF;
    let Some(end) = address
        .checked_add(OPREGION_BYTES)
        .and_then(|end| end.checked_next_multiple_of(4096))
    else {
        return ScreenSpan::Invalid;
    };
    if address == 0 {
        return ScreenSpan::Invalid;
    }
    span_within(
        start,
        end,
        regions,
        &[
            MemoryKind::Reserved,
            MemoryKind::FirmwareReserved,
            MemoryKind::AcpiNvs,
        ],
    )
}

/// Plage de la mémoire volée : `size` octets à `base`, et pas plus (la
/// région réservée qui la contient peut tenir autre chose après). `base`
/// doit être dans une région de la carte (`Invalid` sinon, ou si elle est
/// nulle, hors d'une page, ou si la plage déborde l'espace d'adressage) ;
/// chaque page dans de la mémoire réservée par le micrologiciel, ou hors
/// carte (`Touches` sinon).
pub fn stolen_span(base: u64, size: u64, regions: &[MemoryRegion]) -> ScreenSpan {
    let Some(end) = base.checked_add(size) else {
        return ScreenSpan::Invalid;
    };
    if base == 0 || !base.is_multiple_of(4096) || !size.is_multiple_of(4096) || size == 0 {
        return ScreenSpan::Invalid;
    }
    let mapped = regions.iter().any(|r| {
        let region_end = r.start.saturating_add(r.page_count.saturating_mul(4096));
        r.start <= base && base < region_end
    });
    if !mapped {
        return ScreenSpan::Invalid;
    }
    span_within(
        base,
        end,
        regions,
        &[MemoryKind::Reserved, MemoryKind::FirmwareReserved],
    )
}

/// Vrai si une page de `[start, end)` porte aussi un octet d'une des
/// plages `others` (la FACS, une table ACPI) : donner la page donnerait
/// aussi ce qu'elle porte. Les plages vides sont ignorées.
pub fn shares_page((start, end): (u64, u64), others: &[(u64, u64)]) -> bool {
    others
        .iter()
        .any(|&(s, e)| s < e && (s & !0xFFF) < end && start < e.saturating_add(0xFFF) & !0xFFF)
}

#[cfg(test)]
mod tests {
    use super::*;
    use MemoryKind::*;

    const V: u16 = DISPLAY_VENDOR;

    fn region(start: u64, pages: u64, kind: MemoryKind) -> MemoryRegion {
        MemoryRegion {
            start,
            page_count: pages,
            kind,
        }
    }

    fn config(vendor: u16, class: u8, opregion: u32, low: u32, high: u64) -> [u8; 256] {
        let mut c = [0u8; 256];
        c[0..2].copy_from_slice(&vendor.to_le_bytes());
        // 64 Mio de mémoire volée (deux unités de 32 Mio).
        c[0x50..0x52].copy_from_slice(&0x0200u16.to_le_bytes());
        c[0x0B] = class;
        c[0xFC..0x100].copy_from_slice(&opregion.to_le_bytes());
        c[0x5C..0x60].copy_from_slice(&low.to_le_bytes());
        c[0xC0..0xC8].copy_from_slice(&high.to_le_bytes());
        c
    }

    #[test]
    fn the_registers_of_a_display_function_are_read() {
        let regs = display_registers(&config(V, 3, 0x7A6E_4018, 0x7C00_0001, 0));
        assert_eq!(
            regs,
            Some(DisplayRegisters {
                opregion: Some(0x7A6E_4018),
                stolen: Some((0x7C00_0000, 64 << 20)),
            })
        );
        // Base de 32 bits nulle : celle de 64 bits.
        let regs = display_registers(&config(V, 3, 0, 0, 0x4_7C00_0007)).unwrap();
        assert_eq!(regs.stolen, Some((0x4_7C00_0000, 64 << 20)));
        assert_eq!(regs.opregion, None);
        let regs = display_registers(&config(V, 3, 0, 0, 0)).unwrap();
        assert_eq!(regs, DisplayRegisters::default());
    }

    #[test]
    fn the_size_of_stolen_memory_comes_from_the_graphics_control_register() {
        let with = |gms: u16| {
            let mut c = config(V, 3, 0, 0x7C00_0000, 0);
            c[0x50..0x52].copy_from_slice(&(gms << 8).to_le_bytes());
            display_registers(&c).unwrap().stolen
        };
        assert_eq!(with(0), None, "aucune mémoire volée");
        assert_eq!(with(1), Some((0x7C00_0000, 32 << 20)));
        assert_eq!(with(0x10), Some((0x7C00_0000, 512 << 20)));
        // Unités de 4 Mio au-delà de 0xF0.
        assert_eq!(with(0xF0), Some((0x7C00_0000, 4 << 20)));
        assert_eq!(with(0xFE), Some((0x7C00_0000, 60 << 20)));
    }

    #[test]
    fn an_absent_function_another_class_or_another_maker_names_nothing() {
        assert_eq!(display_registers(&config(0xFFFF, 3, 1, 1, 1)), None);
        assert_eq!(display_registers(&config(0, 3, 1, 1, 1)), None);
        assert_eq!(display_registers(&config(V, 2, 0x1000, 0, 0)), None);
        // Ces registres n'ont ce sens que chez un fabricant.
        assert_eq!(display_registers(&config(0x1AF4, 3, 0x1000, 0, 0)), None);
    }

    #[test]
    fn an_opregion_in_nvs_memory_is_derivable_exactly() {
        let map = [
            region(0x7A00_0000, 0x6E0, Usable),
            region(0x7A6E_0000, 16, AcpiNvs),
        ];
        // Non alignée : trois pages.
        assert_eq!(
            opregion_span(0x7A6E_4018, &map),
            ScreenSpan::Device {
                start: 0x7A6E_4000,
                end: 0x7A6E_7000
            }
        );
        // Alignée : deux pages.
        assert_eq!(
            opregion_span(0x7A6E_4000, &map),
            ScreenSpan::Device {
                start: 0x7A6E_4000,
                end: 0x7A6E_6000
            }
        );
        // Hors carte : dérivable.
        assert!(matches!(
            opregion_span(0x9000_0000, &map),
            ScreenSpan::Device { .. }
        ));
    }

    #[test]
    fn an_opregion_touching_another_kind_is_refused_whole() {
        let map = [
            region(0x7A6E_0000, 5, AcpiNvs),
            region(0x7A6E_5000, 16, Usable),
        ];
        // La dernière page tombe dans la mémoire utilisable.
        assert_eq!(
            opregion_span(0x7A6E_4018, &map),
            ScreenSpan::Touches(Usable)
        );
        for kind in [AcpiReclaimable, Loader, Kernel, Firmware, PreservedLog] {
            let map = [region(0x7A6E_0000, 16, kind)];
            assert_eq!(opregion_span(0x7A6E_4000, &map), ScreenSpan::Touches(kind));
        }
        assert_eq!(opregion_span(0, &map), ScreenSpan::Invalid);
        assert_eq!(opregion_span(u64::MAX - 10, &map), ScreenSpan::Invalid);
    }

    #[test]
    fn stolen_memory_is_its_size_and_no_more() {
        let map = [
            region(0x7B00_0000, 0x1000, FirmwareReserved),
            region(0x7C00_0000, 0x4000, FirmwareReserved),
        ];
        // La région réservée est plus longue : rien au-delà de la taille.
        assert_eq!(
            stolen_span(0x7C00_0000, 32 << 20, &map),
            ScreenSpan::Device {
                start: 0x7C00_0000,
                end: 0x7E00_0000
            }
        );
        // À cheval sur deux régions réservées : permis.
        assert_eq!(
            stolen_span(0x7B80_0000, 16 << 20, &map),
            ScreenSpan::Device {
                start: 0x7B80_0000,
                end: 0x7C80_0000
            }
        );
    }

    #[test]
    fn stolen_memory_outside_reserved_memory_is_refused() {
        let map = [
            region(0x7C00_0000, 0x4000, Usable),
            region(0x9000_0000, 0x10, AcpiNvs),
        ];
        const M: u64 = 1 << 20;
        assert_eq!(
            stolen_span(0x7C00_0000, M, &map),
            ScreenSpan::Touches(Usable)
        );
        assert_eq!(
            stolen_span(0x9000_0000, M, &map),
            ScreenSpan::Touches(AcpiNvs)
        );
        assert_eq!(stolen_span(0xA000_0000, M, &map), ScreenSpan::Invalid);
        assert_eq!(stolen_span(0, M, &map), ScreenSpan::Invalid);
        assert_eq!(stolen_span(0x7C00_0800, M, &map), ScreenSpan::Invalid);
        assert_eq!(stolen_span(!0xFFF, M, &map), ScreenSpan::Invalid);
        // Débordant de sa région réservée sur de la mémoire utilisable.
        let map = [
            region(0x7C00_0000, 0x100, FirmwareReserved),
            region(0x7C10_0000, 0x100, Usable),
        ];
        assert_eq!(
            stolen_span(0x7C00_0000, 2 * M, &map),
            ScreenSpan::Touches(Usable)
        );
    }

    #[test]
    fn a_range_sharing_a_page_with_the_facs_or_a_table_is_found() {
        let span = (0x7A6E_4000, 0x7A6E_7000);
        assert!(shares_page(span, &[(0x7A6E_6FC0, 0x7A6E_7000)]));
        assert!(shares_page(span, &[(0x7A6E_3F00, 0x7A6E_4100)]));
        assert!(!shares_page(span, &[(0x7A6E_3000, 0x7A6E_4000)]));
        assert!(!shares_page(span, &[(0x7A6E_7000, 0x7A6E_7040), (0, 0)]));
    }
}
