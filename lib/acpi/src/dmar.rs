//! Table DMAR (Intel VT-d, spécification 4.1, chapitre 8) : unités de
//! remappage DMA (DRHD) et plages réservées (RMRR), avec leurs portées
//! de périphériques. Lecture seule, sans allocation : au plus
//! [`MAX_UNITS`] unités, [`MAX_RESERVED`] plages et [`MAX_SCOPES`] portées
//! par structure ; au-delà, [`Dmar::dropped`] est levé et le noyau
//! n'active rien (une unité ou une plage oubliée laisserait un
//! périphérique hors de tout domaine, ou sans sa mémoire réservée).

use crate::{AcpiError, HEADER_LENGTH, PhysicalMemory, read_array, u64_at};

/// Unités de remappage retenues.
pub const MAX_UNITS: usize = 8;
/// Plages réservées retenues.
pub const MAX_RESERVED: usize = 8;
/// Portées retenues par unité ou par plage (8 avant 0.40.0 : une machine de
/// QEMU avec neuf périphériques perdait toute protection).
pub const MAX_SCOPES: usize = 16;

/// Champs fixes après l'en-tête : largeur d'adresse (1), drapeaux (1),
/// réservé (10).
const DMAR_FIXED_LENGTH: u64 = HEADER_LENGTH + 12;
/// Types des structures de remappage.
const DRHD: u16 = 0;
const RMRR: u16 = 1;
/// Longueurs fixes, avant les portées.
const DRHD_FIXED: u64 = 16;
const RMRR_FIXED: u64 = 24;
/// Drapeau `INCLUDE_PCI_ALL` d'une unité.
const INCLUDE_PCI_ALL: u8 = 1;
/// Une portée : type, longueur, réservé (2), énumération, premier bus,
/// puis des paires (périphérique, fonction).
const SCOPE_FIXED: u64 = 6;
const PAGE: u64 = 4096;

/// Portée d'un périphérique (spécification 8.3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scope {
    /// 1 : point d'extrémité PCI ; 2 : sous-hiérarchie PCI ; 3 : IOAPIC ;
    /// 4 : HPET ; 5 : périphérique ACPI nommé.
    pub kind: u8,
    /// Numéro d'énumération (IOAPIC, HPET).
    pub enumeration: u8,
    /// Premier bus du chemin.
    pub bus: u8,
    /// Premier pas du chemin : (périphérique, fonction).
    pub first: (u8, u8),
    /// Nombre de pas du chemin.
    pub steps: u8,
}

/// Type d'une portée « point d'extrémité PCI ».
pub const SCOPE_ENDPOINT: u8 = 1;
/// Type d'une portée « sous-hiérarchie PCI » (pont).
pub const SCOPE_BRIDGE: u8 = 2;

impl Scope {
    /// Fonction PCI (bus << 8 | périphérique << 3 | fonction) d'un point
    /// d'extrémité ou d'un pont au chemin d'un seul pas. Un chemin plus
    /// long traverse des ponts dont le noyau ne lit pas les bus : `None`.
    pub fn function(&self) -> Option<u16> {
        let pci = self.kind == SCOPE_ENDPOINT || self.kind == SCOPE_BRIDGE;
        let (device, function) = self.first;
        (pci && self.steps == 1 && device < 32 && function < 8)
            .then_some(u16::from(self.bus) << 8 | u16::from(device) << 3 | u16::from(function))
    }
}

/// Portées d'une structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scopes {
    list: [Scope; MAX_SCOPES],
    count: usize,
}

impl Scopes {
    pub fn list(&self) -> &[Scope] {
        &self.list[..self.count]
    }

    /// Vrai si une portée d'un seul pas désigne la fonction `function`.
    pub fn covers(&self, function: u16) -> bool {
        self.list().iter().any(|s| s.function() == Some(function))
    }

    /// Vrai si les portées ne désignent que la fonction `function`. Une
    /// portée à travers un pont, que le noyau ne suit pas, est une autre.
    pub fn only(&self, function: u16) -> bool {
        !self.list().is_empty() && self.list().iter().all(|s| s.function() == Some(function))
    }
}

/// Unité de remappage (DRHD, spécification 8.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Unit {
    pub segment: u16,
    /// Adresse physique de ses registres (une page alignée).
    pub registers: u64,
    /// `INCLUDE_PCI_ALL` : l'unité sert toute fonction du segment
    /// qu'aucune autre unité ne nomme.
    pub all: bool,
    pub scopes: Scopes,
}

/// Plage réservée (RMRR, spécification 8.4) : mémoire que des
/// périphériques de ses portées lisent ou écrivent d'eux-mêmes ; elle
/// leur reste ouverte à l'identique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reserved {
    pub segment: u16,
    /// Plage physique `[start, end)`, alignée sur 4 Kio.
    pub start: u64,
    pub end: u64,
    pub scopes: Scopes,
}

/// Ce que la DMAR dit des unités de remappage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dmar {
    /// Largeur des adresses DMA de la plateforme, en bits (`HAW` + 1).
    pub width: u8,
    /// Drapeaux de la table (bit 0 : remappage des interruptions ; bit 1 :
    /// retrait des droits du micrologiciel demandé).
    pub flags: u8,
    units: [Unit; MAX_UNITS],
    unit_count: usize,
    reserved: [Reserved; MAX_RESERVED],
    reserved_count: usize,
    /// Une unité, une plage ou une portée n'a pas trouvé de place.
    pub dropped: bool,
}

impl Dmar {
    pub fn units(&self) -> &[Unit] {
        &self.units[..self.unit_count]
    }

    pub fn reserved(&self) -> &[Reserved] {
        &self.reserved[..self.reserved_count]
    }

    /// Unité qui sert la fonction `function` du segment `segment` : celle
    /// dont une portée la nomme, sinon celle qui sert tout le segment.
    pub fn unit_for(&self, segment: u16, function: u16) -> Option<usize> {
        let units = self.units();
        units
            .iter()
            .position(|u| u.segment == segment && !u.all && u.scopes.covers(function))
            .or_else(|| units.iter().position(|u| u.segment == segment && u.all))
    }
}

/// Lit la DMAR à `addr` (en-tête déjà vérifié par l'appelant, longueur
/// `len`) : structures de remappage chacune dans la table et au moins
/// de sa longueur fixe ; registres d'une unité alignés sur une page ;
/// plage réservée alignée, non vide ; portées dans leur structure, de
/// longueur 6 + 2 n. Les autres structures (ATSR, RHSA, ANDD, SATC…)
/// sont sautées par leur longueur.
pub fn read(mem: &mut impl PhysicalMemory, addr: u64, len: u64) -> Result<Dmar, AcpiError> {
    if len < DMAR_FIXED_LENGTH {
        return Err(AcpiError::BadLength { addr });
    }
    let [haw, flags]: [u8; 2] = read_array(mem, addr + HEADER_LENGTH)?;
    let mut dmar = Dmar {
        width: haw.saturating_add(1),
        flags,
        units: [Unit::default(); MAX_UNITS],
        unit_count: 0,
        reserved: [Reserved::default(); MAX_RESERVED],
        reserved_count: 0,
        dropped: false,
    };
    let mut offset = DMAR_FIXED_LENGTH;
    while offset < len {
        let bad = AcpiError::BadDmarEntry { offset };
        if len - offset < 4 {
            return Err(bad);
        }
        let head: [u8; 4] = read_array(mem, addr + offset)?;
        let kind = u16::from_le_bytes([head[0], head[1]]);
        let size = u64::from(u16::from_le_bytes([head[2], head[3]]));
        if size < 4 || size > len - offset {
            return Err(bad);
        }
        let at = addr + offset;
        match kind {
            DRHD => {
                if size < DRHD_FIXED {
                    return Err(bad);
                }
                let fixed: [u8; DRHD_FIXED as usize] = read_array(mem, at)?;
                let registers = u64_at(&fixed, 8);
                if registers == 0 || !registers.is_multiple_of(PAGE) {
                    return Err(bad);
                }
                let unit = Unit {
                    segment: u16::from_le_bytes([fixed[6], fixed[7]]),
                    registers,
                    all: fixed[4] & INCLUDE_PCI_ALL != 0,
                    scopes: scopes(mem, at, DRHD_FIXED, size, offset, &mut dmar.dropped)?,
                };
                if dmar.unit_count < MAX_UNITS {
                    dmar.units[dmar.unit_count] = unit;
                    dmar.unit_count += 1;
                } else {
                    dmar.dropped = true;
                }
            }
            RMRR => {
                if size < RMRR_FIXED {
                    return Err(bad);
                }
                let fixed: [u8; RMRR_FIXED as usize] = read_array(mem, at)?;
                let (start, limit) = (u64_at(&fixed, 8), u64_at(&fixed, 16));
                let end = limit.checked_add(1).ok_or(bad)?;
                if end <= start || !start.is_multiple_of(PAGE) || !end.is_multiple_of(PAGE) {
                    return Err(bad);
                }
                let range = Reserved {
                    segment: u16::from_le_bytes([fixed[6], fixed[7]]),
                    start,
                    end,
                    scopes: scopes(mem, at, RMRR_FIXED, size, offset, &mut dmar.dropped)?,
                };
                if dmar.reserved_count < MAX_RESERVED {
                    dmar.reserved[dmar.reserved_count] = range;
                    dmar.reserved_count += 1;
                } else {
                    dmar.dropped = true;
                }
            }
            _ => {}
        }
        offset += size;
    }
    Ok(dmar)
}

/// Portées de la structure à `at` (longueur `size`), à partir de `from`.
fn scopes(
    mem: &mut impl PhysicalMemory,
    at: u64,
    from: u64,
    size: u64,
    offset: u64,
    dropped: &mut bool,
) -> Result<Scopes, AcpiError> {
    let mut found = Scopes::default();
    let mut pos = from;
    while pos < size {
        let bad = AcpiError::BadDmarEntry {
            offset: offset + pos,
        };
        if size - pos < SCOPE_FIXED {
            return Err(bad);
        }
        let fixed: [u8; SCOPE_FIXED as usize] = read_array(mem, at + pos)?;
        let length = u64::from(fixed[1]);
        if length < SCOPE_FIXED + 2
            || !(length - SCOPE_FIXED).is_multiple_of(2)
            || length > size - pos
        {
            return Err(bad);
        }
        let first: [u8; 2] = read_array(mem, at + pos + SCOPE_FIXED)?;
        let scope = Scope {
            kind: fixed[0],
            enumeration: fixed[4],
            bus: fixed[5],
            first: (first[0], first[1]),
            steps: ((length - SCOPE_FIXED) / 2) as u8,
        };
        if found.count < MAX_SCOPES {
            found.list[found.count] = scope;
            found.count += 1;
        } else {
            *dropped = true;
        }
        pos += length;
    }
    Ok(found)
}
