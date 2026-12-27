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
/// Registre de commande PCI (bit 1 : la fonction répond en mémoire) et
/// premier BAR (64 bits, bits bas : attributs).
const COMMAND_REGISTER: usize = 0x04;
const COMMAND_MEMORY: u8 = 1 << 1;
const BAR_REGISTER: usize = 0x10;
/// Bits 2 à 0 d'un BAR : `100`, mémoire, sur 64 bits.
const BAR_KIND: u8 = 0b111;
const BAR_IS_64_BITS: u8 = 0b100;
/// Puces dont la mémoire volée ne se lit plus dans l'espace de
/// configuration (nul aux deux registres ci-dessus) mais dans les registres
/// du premier BAR.
const STOLEN_IN_BAR: [u16; 2] = [0x7D51, 0x7D55];
/// Ces registres, 32 bits chacun : contrôle graphique (même octet de taille
/// qu'en [`CONTROL_REGISTER`], et bits 7 à 6, taille de la table), base de
/// la mémoire volée, base de la table d'adresses.
const BAR_CONTROL: u64 = 0x10_8040;
const BAR_STOLEN: u64 = 0x10_80C0;
const BAR_TABLE: u64 = 0x10_8100;
/// Partie que la carte se réserve au sommet de la mémoire volée : posée (bit
/// 0), taille (bits 8 à 7 : 1, 2, 4 ou 8 Mio), base (bits 63 à 20).
const BAR_RESERVED: u64 = 0x10_82C0;
/// Vaut 1 si le micrologiciel a ouvert la mémoire volée au processeur.
const BAR_DIRECT_ACCESS: u64 = 0x13_8914;
/// Bits 7 à 6 du contrôle : table de 8 Mio, la seule taille de ces puces.
const TABLE_IS_8_MIB: u32 = 3 << 6;
const TABLE_BYTES: u64 = 8 << 20;

/// Ce que l'espace de configuration de la fonction d'affichage désigne.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayRegisters {
    /// Adresse de l'OpRegion, si le registre n'est pas nul.
    pub opregion: Option<u64>,
    /// Base et taille de la mémoire volée, si ni la base ni la taille ne
    /// sont nulles.
    pub stolen: Option<(u64, u64)>,
    /// Premier BAR (mémoire, 64 bits), si c'est là que se lit la mémoire
    /// volée ([`stolen_in_bar`], après [`bar_readable`]) : puce connue, et
    /// base nulle dans l'espace de configuration.
    pub bar: Option<u64>,
}

/// Ce que la carte tient en mémoire, d'après les registres de son premier
/// BAR : la table d'adresses, `[table, data)`, puis la mémoire volée,
/// `[data, end)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StolenLayout {
    pub table: u64,
    pub data: u64,
    pub end: u64,
    /// Fin de ce qu'un pilote peut tenir : le début de la partie que la carte
    /// se réserve au sommet. L'erreur dit pourquoi le processeur ne doit
    /// toucher ni la mémoire volée ni la table ; la carte les lit quand même.
    pub lendable: Result<u64, &'static str>,
}

/// Lit [`StolenLayout`] (`read` : 32 bits à ce décalage du BAR). `None` si un
/// registre qui situe la mémoire ne se lit pas, ou si l'ensemble n'a pas la
/// forme attendue.
pub fn stolen_in_bar(mut read: impl FnMut(u64) -> Option<u32>) -> Option<StolenLayout> {
    let direct = read(BAR_DIRECT_ACCESS) == Some(1);
    let control = read(BAR_CONTROL)?;
    let field = (control >> 8) as u8;
    let known = matches!(field, 1..=4 | 0xF0..=0xFE);
    if !known || control & TABLE_IS_8_MIB != TABLE_IS_8_MIB {
        return None;
    }
    let mut wide = |at: u64| {
        let (low, high) = (read(at)?, read(at + 4)?);
        Some(u64::from(high) << 32 | u64::from(low))
    };
    let (table, data) = (
        wide(BAR_TABLE)? & STOLEN_MASK,
        wide(BAR_STOLEN)? & STOLEN_MASK,
    );
    let end = data.checked_add(stolen_size(field))?;
    if table == 0 || table.checked_add(TABLE_BYTES) != Some(data) {
        return None;
    }
    // La partie réservée n'est crue que si elle est tout le sommet.
    let kept = wide(BAR_RESERVED).filter(|r| r & 1 != 0).and_then(|r| {
        let (start, size) = (r & STOLEN_MASK, (1 << 20) << (r >> 7 & 3));
        (start > data && start.checked_add(size) == Some(end)).then_some(start)
    });
    let lendable = if direct {
        kept.ok_or("reserved part unknown")
    } else {
        Err("closed to the processor")
    };
    Some(StolenLayout {
        table,
        data,
        end,
        lendable,
    })
}

/// Ce que ces registres occupent au début du premier BAR, plus large.
const BAR_REGISTERS: u64 = 2 << 20;

/// Vrai si le noyau peut lire les registres du premier BAR à `bar` : ils
/// tiennent dans les `width` bits d'adresse physique du processeur, et aucune
/// page n'est dans une région de la carte mémoire autre que des entrées et
/// sorties projetées.
pub fn bar_readable(bar: u64, width: u32, regions: &[MemoryRegion]) -> bool {
    bar.checked_add(BAR_REGISTERS).is_some_and(|end| {
        end <= 1 << width
            && matches!(
                span_within(bar, end, regions, &[MemoryKind::Reserved]),
                ScreenSpan::Device { .. }
            )
    })
}

/// Plage de l'image du micrologiciel à garder ouverte au DMA de la carte :
/// jugée comme [`stolen_span`], et de plus couverte d'un bout à l'autre par
/// la carte mémoire (`Invalid` sinon) : ce que nulle région ne décrit ne
/// s'ouvre pas. Une région d'entrées et sorties projetées suffit : des
/// micrologiciels y déclarent la mémoire volée, et la carte n'y fait que
/// lire.
pub fn image_span(base: u64, size: u64, regions: &[MemoryRegion]) -> ScreenSpan {
    let span = stolen_span(base, size, regions);
    if let ScreenSpan::Device { start, end } = span {
        let mut at = start;
        while at < end {
            let next = regions
                .iter()
                .map(|r| {
                    (
                        r.start,
                        r.start.saturating_add(r.page_count.saturating_mul(4096)),
                    )
                })
                .find(|&(s, e)| s <= at && at < e);
            let Some((_, region_end)) = next else {
                return ScreenSpan::Invalid;
            };
            at = region_end;
        }
    }
    span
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
        bar: (base == 0
            && config[BAR_REGISTER] & BAR_KIND == BAR_IS_64_BITS
            && STOLEN_IN_BAR.contains(&u16::from_le_bytes(word(config, 2)))
            && config[COMMAND_REGISTER] & COMMAND_MEMORY != 0)
            .then(|| u64::from_le_bytes(word(config, BAR_REGISTER)) & !0xF)
            .filter(|&bar| bar != 0 && bar.is_multiple_of(4096)),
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
                bar: None,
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
    fn recent_chips_name_their_stolen_memory_in_their_first_bar() {
        let mut c = config(V, 3, 0, 0, 0);
        c[2..4].copy_from_slice(&0x7D55u16.to_le_bytes());
        c[0x10..0x18].copy_from_slice(&0x5A_2800_0004u64.to_le_bytes());
        assert_eq!(display_registers(&c).unwrap().bar, None, "mémoire coupée");
        c[4] = 0x07;
        let regs = display_registers(&c).unwrap();
        assert_eq!((regs.bar, regs.stolen), (Some(0x5A_2800_0000), None));
        for kind in [0x00, 0x05, 0x06] {
            c[0x10] = kind;
            assert_eq!(display_registers(&c).unwrap().bar, None, "{kind:#x}");
        }
        c[0x10] = 0x0C;
        assert_eq!(display_registers(&c).unwrap().bar, Some(0x5A_2800_0000));
        c[0x5C..0x60].copy_from_slice(&0x7C00_0000u32.to_le_bytes());
        assert_eq!(display_registers(&c).unwrap().bar, None, "base connue");
        c[0x5C..0x60].fill(0);
        c[2..4].copy_from_slice(&0x9A49u16.to_le_bytes());
        assert_eq!(display_registers(&c).unwrap().bar, None, "autre puce");
    }

    /// Valeurs relevées sur la machine d'essai, le 27/12.
    fn bar_registers(at: u64) -> Option<u32> {
        Some(match at {
            0x10_8040 => 0x0000_04C0,
            0x10_80C0 => 0x6080_0000,
            0x10_8100 => 0x6000_0000,
            0x10_82C0 => 0x6840_0947,
            0x13_8914 => 1,
            _ => 0,
        })
    }

    #[test]
    fn the_registers_of_the_bar_give_the_table_and_the_stolen_memory() {
        let real = StolenLayout {
            table: 0x6000_0000,
            data: 0x6080_0000,
            end: 0x6880_0000,
            // 4 Mio réservés à la carte.
            lendable: Ok(0x6840_0000),
        };
        assert_eq!(stolen_in_bar(bar_registers), Some(real));
        let with = |changed: u64, value: Option<u32>| {
            stolen_in_bar(|at| match at == changed {
                true => value,
                false => bar_registers(at),
            })
        };
        assert_eq!(with(0x10_8100, Some(0)), None, "pas de table");
        assert_eq!(with(0x10_80C0, Some(0x6090_0000)), None, "pas à la suite");
        assert_eq!(with(0x10_80C4, Some(1)), None, "mot haut lu");
        for control in [0x00C0, 0x0480, 0x05C0, 0xFFC0, u32::MAX] {
            assert_eq!(with(0x10_8040, Some(control)), None, "{control:#x}");
        }
        // 8 Mio volés : la partie réservée relevée n'en est plus le sommet.
        let small = with(0x10_8040, Some(0xF1C0)).unwrap();
        assert_eq!((small.table, small.end), (0x6000_0000, 0x6100_0000));
        assert_eq!(small.lendable, Err("reserved part unknown"));
        // Un doute sur ce qui se prête n'ôte rien à ce que la carte lit.
        for (at, value, why) in [
            (0x13_8914, Some(0), "closed to the processor"),
            (0x13_8914, Some(u32::MAX), "closed to the processor"),
            (0x13_8914, None, "closed to the processor"),
            (0x10_82C0, Some(0x6840_0946), "reserved part unknown"),
            (0x10_82C0, Some(0x6840_08C7), "reserved part unknown"),
            (0x10_82C0, Some(0x6830_0947), "reserved part unknown"),
            (0x10_82C0, Some(u32::MAX), "reserved part unknown"),
            (0x10_82C0, None, "reserved part unknown"),
            (0x10_82C4, Some(1), "reserved part unknown"),
            (0x10_82C4, None, "reserved part unknown"),
        ] {
            let lendable = Err(why);
            assert_eq!(
                with(at, value),
                Some(StolenLayout { lendable, ..real }),
                "{at:#x} {value:x?}"
            );
        }
        for (reserved, start) in [
            (0x6870_0001, 0x6870_0000),
            (0x6860_0081, 0x6860_0000),
            (0x6800_0181, 0x6800_0000),
        ] {
            let lent = with(0x10_82C0, Some(reserved)).unwrap().lendable;
            assert_eq!(lent, Ok(start));
        }
        for at in [0x10_8040, 0x10_80C0, 0x10_80C4, 0x10_8100, 0x10_8104] {
            assert_eq!(with(at, None), None, "illisible");
        }
    }

    #[test]
    fn the_firmware_image_is_described_from_end_to_end() {
        const M: u64 = 1 << 20;
        // Relevé sur la machine d'essai : une région les porte toutes deux.
        let map = [region(0x5200_0000, 0x1_6800, FirmwareReserved)];
        let whole = ScreenSpan::Device {
            start: 0x6000_0000,
            end: 0x6880_0000,
        };
        assert_eq!(image_span(0x6000_0000, 136 * M, &map), whole);
        assert_eq!(image_span(0x6000_0000, 137 * M, &map), ScreenSpan::Invalid);
        // Deux régions qui se suivent, dans le désordre ; puis un trou, au
        // milieu ou au bout.
        let first = region(0x6000_0000, 0x800, FirmwareReserved);
        let second = region(0x6080_0000, 0x8000, Reserved);
        assert_eq!(image_span(0x6000_0000, 136 * M, &[second, first]), whole);
        assert_eq!(
            image_span(0x6000_0000, 136 * M, &[first]),
            ScreenSpan::Invalid
        );
        let late = region(0x6080_1000, 0x7FFF, FirmwareReserved);
        assert_eq!(
            image_span(0x6000_0000, 136 * M, &[first, late]),
            ScreenSpan::Invalid
        );
        let free = region(0x6080_0000, 0x8000, Usable);
        assert_eq!(
            image_span(0x6000_0000, 136 * M, &[first, free]),
            ScreenSpan::Touches(Usable)
        );
        // Un tampon d'écran dans un BAR n'est pas dans la carte mémoire.
        assert_eq!(image_span(0x5A_0000_0000, M, &map), ScreenSpan::Invalid);
    }

    #[test]
    fn registers_are_read_only_where_a_bar_can_be() {
        let map = [
            region(0x10_0000, 0x8_0000, Usable),
            region(0xE000_0000, 0x1_0000, Reserved),
        ];
        assert!(bar_readable(0x5A_2800_0000, 42, &map));
        assert!(bar_readable(0xE000_0000, 42, &map));
        assert!(!bar_readable(0x5A_2800_0000, 38, &map), "trop large");
        assert!(!bar_readable(0x4000_0000, 42, &map), "mémoire vive");
        assert!(!bar_readable(0xFFFF_FFFF_FFF0_0000, 52, &map), "déborde");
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
