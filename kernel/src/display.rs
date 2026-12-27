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
    DisplayRegisters, bar_readable, display_registers, image_span, opregion_span, shares_page,
    stolen_in_bar, stolen_span,
};
use basalte_boot_info::{FramebufferInfo, MemoryKind, MemoryRegion, ScreenSpan, screen_span};

use crate::apic::TableWindow;
use crate::println;

/// Décalage de l'espace de configuration de la fonction 00:02.0 dans
/// l'ECAM du bus 0.
const DISPLAY_FUNCTION: u64 = (FUNCTION as u64) << 12;
/// La fonction 00:02.0 : bus, périphérique et fonction sur 16 bits.
pub const FUNCTION: u16 = 2 << 3;

/// Plages retenues : (OpRegion, mémoire volée), chacune `[début, fin)`.
#[derive(Clone, Copy, Default)]
pub struct Spans {
    pub opregion: Option<(u64, u64)>,
    pub stolen: Option<(u64, u64)>,
    /// Ce que la carte lit en mémoire pour l'image du micrologiciel, ouvert
    /// à elle seule par l'IOMMU (0.40.0) ; `None` : pas de carte intégrée.
    pub inherited: Option<[(u64, u64); 2]>,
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
            spans.opregion = judged("OpRegion", span).filter(|&range| {
                let shared = shares_firmware_page(acpi, range);
                if shared {
                    println!(
                        "devices: display OpRegion refused (shares a page with the FACS or an ACPI table)"
                    );
                }
                !shared
            });
        }
    }
    match registers
        .stolen
        .map(|(b, size)| stolen_span(b, size, regions))
    {
        None => println!("devices: display names no stolen memory"),
        Some(span) => spans.stolen = judged("stolen memory", span),
    }
    let in_bar = registers.bar.and_then(|bar| {
        if !bar_readable(bar, crate::objects::physical_width(), regions) {
            println!("devices: display registers at {bar:#x} refused (not where a device answers)");
            return None;
        }
        let found = stolen_in_bar(|at| TableWindow.read_register(bar + at));
        if found.is_none() {
            println!("devices: display registers name no stolen memory");
        }
        found.map(|(base, size)| (base, base.saturating_add(size)))
    });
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
    spans.inherited =
        Some([spans.stolen.or(in_bar), screen].map(|r| r.and_then(image).unwrap_or_default()));
    spans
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
