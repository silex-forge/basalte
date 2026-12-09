//! IOAPIC : registres et masquage de toutes les broches. Basalte ne reçoit
//! jamais d'interruption par un IOAPIC (MSI seulement, conception 4.2) :
//! chaque broche est masquée au démarrage, qu'elle serve ou non.
//!
//! Référence : fiche technique de l'Intel 82093AA (290566-001), 3.0
//! (accès indirect par `IOREGSEL` et `IOWIN`, tableau 3.1), 3.2.2
//! (`IOAPICVER`), 3.2.4 (`IOREDTBL`, masque au bit 16).

/// Accès aux registres d'un IOAPIC par `IOREGSEL` et `IOWIN` (le noyau
/// fait les accès ; les tests simulent un IOAPIC).
pub trait Registers {
    /// Lit le registre d'indice `index`.
    fn read(&mut self, index: u8) -> u32;
    /// Écrit `value` dans le registre d'indice `index`.
    fn write(&mut self, index: u8, value: u32);
}

/// Décalage d'`IOREGSEL` (index) dans la page de l'IOAPIC.
pub const IOREGSEL: u64 = 0x00;
/// Décalage d'`IOWIN` (données, accès par mot de 32 bits).
pub const IOWIN: u64 = 0x10;
/// Registre de version : entrée maximale de la table aux bits 23:16.
pub const VERSION: u8 = 0x01;
/// Bit de masque d'une entrée de la table de redirection (mot bas).
pub const MASKED: u32 = 1 << 16;
/// Broches atteignables : `IOREGSEL` choisit un registre sur 8 bits, la
/// table commence à 10h et chaque entrée en prend deux.
pub const MAX_PINS: u32 = (0x100 - 0x10) / 2;

/// Indice du mot bas de l'entrée de la broche `pin`.
pub const fn redirection_low(pin: u8) -> u8 {
    0x10 + 2 * pin
}

/// Nombre de broches d'après le registre de version.
pub const fn pins(version: u32) -> u32 {
    ((version >> 16) & 0xFF) + 1
}

/// Bilan du masquage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaskReport {
    /// Broches masquées (toutes).
    pub pins: u32,
    /// Broches trouvées non masquées avant.
    pub were_unmasked: u32,
}

/// Refus du masquage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskError {
    /// Plus de broches que [`MAX_PINS`] : rien n'est écrit.
    TooManyPins(u32),
    /// La broche a gardé son masque à zéro après écriture.
    StillUnmasked(u8),
}

/// Masque chaque broche (le reste de l'entrée gardé), puis relit chacune.
pub fn mask_all(io: &mut impl Registers) -> Result<MaskReport, MaskError> {
    let pins = pins(io.read(VERSION));
    if pins > MAX_PINS {
        return Err(MaskError::TooManyPins(pins));
    }
    let mut were_unmasked = 0;
    for pin in 0..pins as u8 {
        let low = io.read(redirection_low(pin));
        if low & MASKED == 0 {
            were_unmasked += 1;
        }
        io.write(redirection_low(pin), low | MASKED);
    }
    for pin in 0..pins as u8 {
        if io.read(redirection_low(pin)) & MASKED == 0 {
            return Err(MaskError::StillUnmasked(pin));
        }
    }
    Ok(MaskReport {
        pins,
        were_unmasked,
    })
}
