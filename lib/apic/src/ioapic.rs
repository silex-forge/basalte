//! IOAPIC : masquage au démarrage puis programmation des seules broches
//! confiées à un pilote par une Interrupt de ligne ISA.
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

/// Broche désignée par la MADT après résolution de l'entrée globale.
/// L'indice du contrôleur est celui de la table, pas son identifiant APIC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub controller: u8,
    pub pin: u8,
    pub active_low: bool,
    pub level: bool,
}

impl Line {
    /// Deux numéros ISA peuvent désigner une même entrée de redirection.
    pub fn same_pin(self, other: Self) -> bool {
        (self.controller, self.pin) == (other.controller, other.pin)
    }

    /// Livraison fixe, destination physique. L'entrée reste masquée
    /// jusqu'à la liaison à une notification. Refus de la diffusion.
    pub fn program(self, io: &mut impl Registers, vector: u8, destination: u32) -> bool {
        destination < 255 && self.write(io, vector, destination << 24, 0xFF00_0000)
    }

    /// Format remappable (VT-d, 5.1.5.1) : l'entrée désigne l'entrée
    /// `vector` de la table de remappage des interruptions (indice aux bits
    /// 63:49, format au bit 48) ; le vecteur reste au mot bas, pour la fin
    /// d'interruption d'une ligne de niveau. Masquée comme [`Line::program`].
    pub fn program_remapped(self, io: &mut impl Registers, vector: u8) -> bool {
        self.write(io, vector, u32::from(vector) << 17 | 1 << 16, 0xFFFF_0000)
    }

    /// Écrit l'entrée masquée, `high` au mot haut ; relit les deux mots
    /// (du mot haut, les bits de `meaningful` seuls : les autres sont
    /// réservés). Un indice d'entrée tient sur 8 bits : le bit 11 du mot
    /// bas (bit 15 de l'indice) reste nul.
    fn write(self, io: &mut impl Registers, vector: u8, high: u32, meaningful: u32) -> bool {
        if vector < 32
            || vector == 255
            || u32::from(self.pin) >= MAX_PINS.min(pins(io.read(VERSION)))
        {
            return false;
        }
        let low = redirection_low(self.pin);
        let word = MASKED
            | u32::from(vector)
            | (u32::from(self.active_low) << 13)
            | (u32::from(self.level) << 15);
        // Masquer l'ancienne destination avant de changer l'un ou l'autre
        // mot. Les bits 12 et 14 sont tenus par le matériel, en lecture seule.
        if !set_mask(io, self.pin, true) {
            return false;
        }
        io.write(low + 1, high);
        io.write(low, word);
        io.read(low) & 0x1_AFFF == word && io.read(low + 1) & meaningful == high
    }
}

/// Ne change que le masque de la broche. La relecture termine l'écriture
/// avant la fin d'interruption de l'APIC local.
pub fn set_mask(io: &mut impl Registers, pin: u8, masked: bool) -> bool {
    if u32::from(pin) >= MAX_PINS {
        return false;
    }
    let low = redirection_low(pin);
    let value = io.read(low);
    let new = if masked {
        value | MASKED
    } else {
        value & !MASKED
    };
    if new != value {
        io.write(low, new);
    }
    (io.read(low) & MASKED != 0) == masked
}
