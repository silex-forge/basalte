//! Écran du noyau : le tampon d'écran laissé par le chargeur, projeté sans
//! allocateur, dès l'entrée du noyau, pour que les lignes du démarrage —
//! et une panique, même avant la carte mémoire — se voient sur une
//! machine sans port série.
//!
//! La projection passe par une fenêtre à tables statiques (`window`,
//! pages de 2 Mio) : ni trame à allouer, ni verrou des tables. Les points
//! sont écrits, jamais relus ; le type de cache est celui que le
//! micrologiciel a fixé (MTRR), la PAT par défaut n'y change rien.
//!
//! Le noyau n'écrit sur l'écran que jusqu'à l'entrée d'`init`, à qui le
//! tampon revient (un seul propriétaire) ; la projection reste pour
//! l'écran de panique.

use basalte_screen::{FORMAT_BGR, Geometry, Pixels, Refusal};

use crate::bootraw;
use crate::window::{self, WindowError};

/// Pourquoi le noyau n'a pas d'écran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoScreen {
    /// Le tampon décrit par le chargeur est refusé.
    Refused(Refusal),
    /// La fenêtre de l'écran n'a pas pu être projetée.
    Window(WindowError),
}

/// Construction d'essai `trial-quiet-screen` (0.41.0) : le noyau ne projette
/// jamais le tampon d'écran et n'y écrit aucun point, panique comprise.
pub const QUIET: bool = cfg!(feature = "trial-quiet-screen");

/// Tampon d'écran projeté : où écrire, et combien de points.
#[derive(Clone, Copy)]
pub struct Surface {
    base: usize,
    len: usize,
}

impl Surface {
    /// Aucun écran : rien n'est écrit.
    pub const NONE: Self = Self { base: 0, len: 0 };

    pub const fn is_some(&self) -> bool {
        self.len != 0
    }
}

impl Pixels for Surface {
    fn put(&mut self, index: usize, value: u32) {
        if index < self.len {
            // SAFETY: `base` est le début de la fenêtre projetée par `map`
            // sur `len` points de 4 octets, inscriptible, jamais retirée ;
            // `index` est dans les bornes ; mémoire de périphérique :
            // écriture volatile, aucune lecture.
            unsafe { (self.base as *mut u32).add(index).write_volatile(value) };
        }
    }
}

/// Projette le tampon d'écran de géométrie `geometry` à l'adresse physique
/// `addr`. Ne panique jamais.
pub fn map(addr: u64, geometry: &Geometry) -> Result<Surface, NoScreen> {
    let base = window::map_large(addr, geometry.bytes() as u64).map_err(NoScreen::Window)?;
    Ok(Surface {
        base: base as usize,
        len: geometry.pixels(),
    })
}

/// Valide le tampon d'écran décrit par le chargeur (champs bruts) et le
/// projette. Ne panique jamais.
pub fn open(
    addr: u64,
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
) -> Result<(Geometry, Surface), NoScreen> {
    let geometry = Geometry::new(addr, width, height, stride, format).map_err(NoScreen::Refused)?;
    if QUIET {
        return Ok((geometry, Surface::NONE));
    }
    Ok((geometry, map(addr, &geometry)?))
}

/// Adresse et géométrie du tampon d'écran du `BootInfo` gardé, pour la
/// panique, sans rien projeter : un format inconnu n'empêche pas d'écrire
/// (blanc sur noir se lit dans tout format à 32 bits ; seule la teinte de
/// l'alerte peut changer).
pub fn describe_for_panic() -> Option<(u64, Geometry)> {
    if QUIET {
        return None;
    }
    let (addr, width, height, stride, format) = bootraw::framebuffer()?;
    match Geometry::new(addr, width, height, stride, format) {
        Ok(geometry) => Some((addr, geometry)),
        Err(Refusal::Format) => Geometry::new(addr, width, height, stride, FORMAT_BGR)
            .ok()
            .map(|geometry| (addr, geometry)),
        Err(_) => None,
    }
}
