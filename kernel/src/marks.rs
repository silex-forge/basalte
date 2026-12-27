//! Jalons du passage de relais, côté noyau : trois pavés de couleur peints
//! en bas à droite de l'écran, à la suite des cinq du chargeur
//! (`basalte_boot_info::handoff`), par la fenêtre du tampon d'image que le
//! chargeur a posée dans les tables du noyau. Rien n'est projeté ici, ni
//! table, ni allocateur, ni verrou : le premier pavé se peint dès l'entrée,
//! avant même les tables du noyau, et dit à l'écran d'une machine sans
//! port série que le noyau a été atteint.
//!
//! Sans le drapeau `BOOT_INFO_SCREEN_MAPPED` (chargeur plus ancien, pas
//! d'écran), rien n'est peint ni relu.

use basalte_boot_info::handoff::{
    MARK_COLOURS, MARK_KERNEL_TRAPS, SCREEN_WINDOW_BYTES, handoff_mark, screen_window_address,
};
use basalte_screen::Geometry;

use crate::{bootraw, println};

/// Un pavé dans la fenêtre du chargeur : adresse de son premier pixel,
/// côté, pixels d'une ligne à la suivante, valeur du pixel.
struct Target {
    first: *mut u32,
    side: usize,
    stride: usize,
    pixel: u32,
}

/// Pavé du jalon `step`, si le chargeur a projeté le tampon d'image et que
/// l'écran décrit par le contrat (lu brut, validé comme pour la console)
/// tient dans sa fenêtre.
fn target(step: usize) -> Option<Target> {
    if crate::screen::QUIET || !bootraw::screen_is_mapped() {
        return None;
    }
    let (addr, width, height, stride, format) = bootraw::framebuffer()?;
    let geometry = Geometry::new(addr, width, height, stride, format).ok()?;
    let base = screen_window_address(addr);
    let end = (base - screen_window_address(0)).checked_add(geometry.bytes() as u64)?;
    if end > SCREEN_WINDOW_BYTES {
        return None;
    }
    let mark = handoff_mark(geometry.width(), geometry.height(), step)?;
    let &(r, g, b) = MARK_COLOURS.get(step)?;
    Some(Target {
        // Dans l'image : `mark.y + side <= height`, `mark.x + side <= width
        // <= stride`.
        first: (base as usize + (mark.y * geometry.stride() + mark.x) * 4) as *mut u32,
        side: mark.side,
        stride: geometry.stride(),
        pixel: geometry.color(r, g, b),
    })
}

/// Peint le jalon `step` ; rien sans fenêtre du chargeur.
pub fn paint(step: usize) {
    let Some(target) = target(step) else {
        return;
    };
    for row in 0..target.side {
        for column in 0..target.side {
            // SAFETY: le chargeur a projeté, inscriptibles, les
            // `stride × height × 4` octets du tampon d'image à partir de
            // `screen_window_address(addr)` (drapeau
            // `BOOT_INFO_SCREEN_MAPPED`) ; le pavé tient dans l'image
            // (`handoff_mark`), donc dans ces octets ; adresse alignée sur
            // 4 (tampon aligné sur une page). Écriture volatile : mémoire
            // de périphérique.
            unsafe {
                target
                    .first
                    .add(row * target.stride + column)
                    .write_volatile(target.pixel);
            }
        }
    }
}

/// Nombre de jalons, parmi ceux peints avant l'ouverture de l'écran par
/// la console, dont le point central, relu à l'écran, porte la couleur
/// attendue ; `None` sans fenêtre du chargeur.
fn visible() -> Option<usize> {
    target(0)?;
    Some(
        (0..=MARK_KERNEL_TRAPS)
            .filter(|&step| {
                target(step).is_some_and(|target| {
                    let centre = target.side / 2 * (target.stride + 1);
                    // SAFETY: comme `paint` ; lecture d'un point du pavé.
                    let read = unsafe { target.first.add(centre).read_volatile() };
                    read & 0x00FF_FFFF == target.pixel & 0x00FF_FFFF
                })
            })
            .count(),
    )
}

/// Dit combien de jalons se relisent à l'écran : les cinq du chargeur et
/// les deux du noyau sur une machine dont le tampon d'image se relit. Au
/// journal seulement — l'écran n'est pas encore ouvert.
pub fn report() {
    if let Some(seen) = visible() {
        println!(
            "start: handoff marks: {seen} of {} visible",
            MARK_KERNEL_TRAPS + 1
        );
    }
}
