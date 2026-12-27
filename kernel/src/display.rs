//! Zones réservées de la fonction d'affichage (0.23.0, demande K5) : le
//! noyau lit, dans l'espace de configuration de la fonction 00:02.0 du
//! segment 0, l'adresse de l'OpRegion et la base de la mémoire volée, et
//! juge chaque plage contre la carte (`basalte_boot_info::display`). Celles
//! qu'il retient sont percées dans les exclusions de la racine des
//! périphériques, exactement, comme la fenêtre ECAM et le tampon d'écran ;
//! le pilote graphique les dérive de la racine. Le journal dit chaque
//! décision.

use basalte_acpi::{AcpiTables, PageWindow};
use basalte_boot_info::display::{
    DisplayRegisters, StolenLayout, bar_readable, display_registers, image_span, opregion_span,
    shares_page, stolen_in_bar, stolen_span,
};
use basalte_boot_info::{FramebufferInfo, MemoryKind, MemoryRegion, ScreenSpan, screen_span};

use crate::apic::TableWindow;
use crate::println;

/// Décalage de l'espace de configuration de la fonction 00:02.0 dans
/// l'ECAM du bus 0.
const DISPLAY_FUNCTION: u64 = (FUNCTION as u64) << 12;
/// La fonction 00:02.0 : bus, périphérique et fonction sur 16 bits.
pub const FUNCTION: u16 = 2 << 3;

/// Plages retenues, chacune `[début, fin)`.
#[derive(Clone, Copy, Default)]
pub struct Spans {
    pub opregion: Option<(u64, u64)>,
    pub stolen: Option<(u64, u64)>,
    /// Table d'adresses de la carte (0.44.0), à ne prêter que si son DMA est
    /// traduit ([`Spans::without_open_table`]).
    pub table: Option<(u64, u64)>,
    /// Ce que la carte lit en mémoire pour l'image du micrologiciel, ouvert
    /// à elle seule par l'IOMMU (0.40.0) ; `None` : pas de carte intégrée.
    pub inherited: Option<[(u64, u64); 2]>,
}

impl Spans {
    /// Qui écrit la table d'adresses choisit ce que la carte lit et écrit en
    /// mémoire : sans traduction en marche, ce serait toute la mémoire vive.
    /// Appelée une fois l'IOMMU en service.
    pub fn without_open_table(mut self) -> Self {
        if self.table.is_some() && !crate::iommu::translated(FUNCTION) {
            println!("devices: display address table refused (the card's DMA is not confined)");
            self.table = None;
        }
        self
    }
}

/// Lit les registres de la fonction d'affichage, juge ses plages et le
/// dit au journal.
pub fn find(acpi: &AcpiTables, regions: &[MemoryRegion], framebuffer: &FramebufferInfo) -> Spans {
    let Some(registers) = registers(acpi, regions) else {
        println!("devices: no display function at 00:02.0");
        return Spans::default();
    };
    let mut spans = Spans::default();
    match registers.opregion.map(|a| opregion_span(a, regions)) {
        None => println!("devices: display names no OpRegion"),
        Some(span) => {
            spans.opregion = lendable(acpi, "OpRegion", span);
        }
    }
    let read_register = |at| match recorded::ENABLED {
        true => recorded::register(at),
        false => TableWindow.read_register(at),
    };
    let in_bar = simulated_layout(framebuffer, regions).or_else(|| {
        let bar = registers.bar?;
        if !bar_readable(bar, crate::objects::physical_width(), regions) {
            println!("devices: display registers at {bar:#x} refused (not where a device answers)");
            return None;
        }
        let found = stolen_in_bar(|at| read_register(bar + at));
        if found.is_none() {
            println!("devices: display registers name no stolen memory");
        }
        found
    });
    let stolen = registers
        .stolen
        .filter(|_| in_bar.is_none())
        .map(|(base, size)| stolen_span(base, size, regions));
    match (stolen, in_bar) {
        (Some(span), _) => spans.stolen = lendable(acpi, "stolen memory", span),
        (None, Some(layout)) => match layout.lendable {
            Ok(end) => {
                let within = |start, end: u64| image_span(start, end - start, regions);
                spans.table = lendable(acpi, "address table", within(layout.table, layout.data));
                spans.stolen = lendable(acpi, "stolen memory", within(layout.data, end));
            }
            Err(why) => println!("devices: display stolen memory refused ({why})"),
        },
        (None, None) => println!("devices: display names no stolen memory"),
    }
    let image = |(start, end): (u64, u64)| {
        judged(
            "firmware image",
            image_span(start, end.saturating_sub(start), regions),
        )
    };
    // Un tampon d'écran hors de la carte mémoire est dans un BAR : la carte
    // n'y fait pas de DMA.
    let screen = match screen_span(framebuffer, regions) {
        ScreenSpan::Device { start, end } => match stolen_span(start, end - start, regions) {
            ScreenSpan::Device { start, end } => Some((start, end)),
            _ => None,
        },
        _ => None,
    };
    // La carte lit tout, partie réservée comprise, prêté ou non.
    let read = match (in_bar, stolen) {
        (Some(layout), _) => Some((layout.table, layout.end)),
        (None, Some(ScreenSpan::Device { start, end })) => Some((start, end)),
        _ => None,
    };
    spans.inherited = Some([read, screen].map(|r| r.and_then(image).unwrap_or_default()));
    spans
}

/// Plage jugée, retenue si aucune de ses pages ne porte la FACS ni une table
/// ACPI ; le journal dit le refus.
fn lendable(acpi: &AcpiTables, what: &str, span: ScreenSpan) -> Option<(u64, u64)> {
    judged(what, span).filter(|&range| {
        let shared = shares_firmware_page(acpi, range);
        if shared {
            println!(
                "devices: display {what} refused (shares a page with the FACS or an ACPI table)"
            );
        }
        !shared
    })
}

/// Vrai si une page de `range` porte la FACS (son vecteur de réveil) ou
/// une table ACPI : la donner les rendrait inscriptibles.
fn shares_firmware_page(acpi: &AcpiTables, range: (u64, u64)) -> bool {
    let facs = acpi
        .facs
        .map_or((0, 0), |f| (f, f.saturating_add(FACS_BYTES)));
    let tables = crate::apic::table_ranges();
    shares_page(range, &[facs])
        || shares_page(
            range,
            &tables.map(|t| (t.addr, t.addr.saturating_add(t.len))),
        )
        || crate::apic::listed_pages().any(|t| shares_page(range, &[t]))
}

/// Longueur de la FACS (ACPI 6.5, 5.2.10, non lue).
const FACS_BYTES: u64 = 64;

/// Plage retenue, ou la raison du refus au journal.
fn judged(what: &str, span: ScreenSpan) -> Option<(u64, u64)> {
    match span {
        ScreenSpan::Device { start, end } => Some((start, end)),
        ScreenSpan::Touches(kind) => {
            println!(
                "devices: display {what} refused (inside a {} region)",
                kind_name(kind)
            );
            None
        }
        ScreenSpan::Invalid => {
            println!("devices: display {what} refused (not wholly in reserved memory)");
            None
        }
    }
}

fn kind_name(kind: MemoryKind) -> &'static str {
    crate::objects::kind_name(kind)
}

/// Registres de la fonction 00:02.0, lus par l'ECAM du segment 0 ; avec
/// `selftest-display-regions`, ceux d'une fonction simulée dont les
/// plages sont dans la carte de la machine d'essai.
fn registers(acpi: &AcpiTables, regions: &[MemoryRegion]) -> Option<DisplayRegisters> {
    if recorded::ENABLED {
        return display_registers(&recorded::config());
    }
    if cfg!(feature = "selftest-display-regions") {
        return Some(simulated(acpi, regions));
    }
    let (base, _) = acpi
        .mcfg
        .ecams()
        .iter()
        .find(|e| e.segment == 0)
        .and_then(|e| e.window())?;
    let mut config = [0u8; 256];
    if !TableWindow.read_in_page(base + DISPLAY_FUNCTION, 0, &mut config) {
        return None;
    }
    display_registers(&config)
}

/// Fonction d'affichage simulée (`selftest-display-regions`) : OpRegion à
/// 0x18 octets dans la première région ACPI NVS d'au moins trois pages,
/// mémoire volée : toute la première région de mémoire réservée hors de
/// toute ECAM (sous OVMF, de la mémoire vive réservée).
fn simulated(acpi: &AcpiTables, regions: &[MemoryRegion]) -> DisplayRegisters {
    let ecams = acpi.mcfg.ecams();
    let in_ecam = |at: u64| {
        ecams
            .iter()
            .filter_map(|e| e.window())
            .any(|(s, e)| s <= at && at < e)
    };
    DisplayRegisters {
        opregion: regions
            .iter()
            .find(|r| r.kind == MemoryKind::AcpiNvs && r.page_count >= 3)
            .map(|r| r.start + 0x18),
        stolen: regions
            .iter()
            .find(|r| r.kind == MemoryKind::FirmwareReserved && !in_ecam(r.start))
            .map(|r| (r.start, r.page_count * 4096)),
        bar: None,
    }
}

/// `selftest-display-regions`, quand le chargeur a rangé le tampon d'écran
/// dans de la mémoire réservée avec de la place autour : une table de 4
/// pages juste avant lui, puis la mémoire volée, qui commence par le tampon
/// et se poursuit 8 pages après, dont 4 que la carte se réserve.
fn simulated_layout(
    framebuffer: &FramebufferInfo,
    regions: &[MemoryRegion],
) -> Option<StolenLayout> {
    if !cfg!(feature = "selftest-display-regions") {
        return None;
    }
    let ScreenSpan::Device { start, end } = screen_span(framebuffer, regions) else {
        return None;
    };
    let around = image_span(start - 5 * 4096, end - start + 14 * 4096, regions);
    matches!(around, ScreenSpan::Device { .. }).then_some(StolenLayout {
        table: start - 4 * 4096,
        data: start,
        end: end + 8 * 4096,
        lendable: Ok(end + 4 * 4096),
    })
}

/// `selftest-display-registers` (0.44.1) : la fonction d'affichage de la
/// machine d'essai, telle que relevée le 27/12. Seules les lectures sont
/// remplacées ; leur décodage, leur jugement et ce qui en est prêté sont ceux
/// d'une vraie carte.
mod recorded {
    use super::{MemoryKind, MemoryRegion};

    pub const ENABLED: bool = cfg!(feature = "selftest-display-registers");
    const BAR: u64 = 0x5A_2800_0000;

    /// Espace de configuration : 8086:7d55, classe 03h, mémoire en service ;
    /// base et taille de la mémoire volée nulles, comme sur la machine.
    pub fn config() -> [u8; 256] {
        let mut config = [0; 256];
        config[..8].copy_from_slice(&[0x86, 0x80, 0x55, 0x7D, 0x07, 0, 0, 0]);
        config[0x0B] = 0x03;
        config[0x10..0x18].copy_from_slice(&(BAR | 0b100).to_le_bytes());
        config
    }

    /// Registre de 32 bits à l'adresse physique `at`.
    pub fn register(at: u64) -> Option<u32> {
        Some(match at.checked_sub(BAR)? {
            0x10_8040 => 0x0000_04C0,
            0x10_80C0 => 0x6080_0000,
            0x10_8100 => 0x6000_0000,
            0x10_82C0 => 0x6840_0947,
            0x13_8914 => 1,
            _ => 0,
        })
    }

    /// `regions`, et la région réservée où cette machine range la mémoire
    /// volée : un trou de la carte de QEMU, que rien ne lit ni n'écrit.
    pub fn regions(regions: &'static [MemoryRegion]) -> &'static [MemoryRegion] {
        if !ENABLED {
            return regions;
        }
        let mut all = regions.to_vec();
        all.push(MemoryRegion {
            start: 0x5200_0000,
            page_count: 0x1_6800,
            kind: MemoryKind::FirmwareReserved,
        });
        all.sort_unstable_by_key(|r| r.start);
        all.leak()
    }
}
pub use recorded::regions as with_recorded;
