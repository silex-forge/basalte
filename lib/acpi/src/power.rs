//! Arrêt de la machine par l'ACPI (0.7.14) : ce qu'il faut pour entrer
//! dans l'état S5, lu dans la FADT et la DSDT, sans interpréteur AML.
//!
//! Entrer en S5, c'est écrire dans le registre de contrôle PM1 (blocs
//! `PM1a_CNT` et, s'il existe, `PM1b_CNT`, des ports d'E/S) le type de
//! sommeil de S5 et le bit `SLP_EN` (ACPI 6.5, 4.8.3.2.1 et 7.4.2.6). Les
//! deux types viennent de l'objet `\_S5` de la DSDT, un paquet d'entiers
//! que tout micrologiciel écrit en clair : `Name (_S5, Package () { a, b,
//! … })`. [`s5_types`] le cherche octet par octet et ne lit que cette
//! forme ; il n'exécute rien.
//!
//! Limites, dites telles quelles ([`NoPowerOff`]) : pas d'ACPI réduit au
//! matériel (registre de contrôle du sommeil), pas de bloc de contrôle
//! hors des ports d'E/S, pas de `_S5` calculé par une méthode ni rangé
//! dans une SSDT ; la méthode `\_PTS` n'est pas appelée avant l'arrêt.
//! Disposition de la FADT : ACPI 6.5, tableau 5.9 (non lu : en-tête EDK2
//! `Acpi20.h`).

use crate::enumerate::{Table, dsdt_address};
use crate::{HEADER_LENGTH, PhysicalMemory, checked_table, read_array, u32_at};

/// Port et valeur qui font passer la machine en mode ACPI (`SMI_CMD`,
/// `ACPI_ENABLE`) quand le micrologiciel ne l'a pas fait (`SCI_EN` nul).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcpiEnable {
    pub port: u16,
    pub value: u8,
}

/// Ce qu'il faut écrire, et où, pour éteindre la machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerOff {
    /// Port du bloc de contrôle `PM1a_CNT` (16 bits).
    pub pm1a: u16,
    /// Port du bloc `PM1b_CNT`, s'il existe.
    pub pm1b: Option<u16>,
    /// Type de sommeil de S5 pour chacun des deux blocs (3 bits).
    pub type_a: u8,
    pub type_b: u8,
    /// Passage en mode ACPI, s'il est décrit.
    pub enable: Option<AcpiEnable>,
}

/// Bit `SCI_EN` du registre de contrôle PM1 : la machine est en mode ACPI.
pub const PM1_SCI_EN: u16 = 1;
/// Champ `SLP_TYP` (bits 10 à 12) et bit `SLP_EN` (13) du même registre.
pub const PM1_SLP_TYP_SHIFT: u16 = 10;
pub const PM1_SLP_TYP_MASK: u16 = 7 << PM1_SLP_TYP_SHIFT;
pub const PM1_SLP_EN: u16 = 1 << 13;

impl PowerOff {
    /// Valeur à écrire dans un bloc de contrôle qui contient `current`
    /// pour entrer en S5 avec le type `sleep_type` : le type et `SLP_EN`,
    /// les autres bits gardés (`SCI_EN` en particulier).
    pub fn control_word(current: u16, sleep_type: u8) -> u16 {
        (current & !PM1_SLP_TYP_MASK)
            | (u16::from(sleep_type & 7) << PM1_SLP_TYP_SHIFT)
            | PM1_SLP_EN
    }
}

/// Pourquoi l'arrêt par l'ACPI n'est pas possible sur cette machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPowerOff {
    /// Pas de FADT, ou trop courte pour porter ses blocs de contrôle.
    NoFadt,
    /// ACPI réduit au matériel : pas de bloc PM1.
    HardwareReduced,
    /// Bloc de contrôle PM1a absent, ou un port (PM1a, PM1b, SMI) hors de
    /// l'espace des ports d'E/S.
    NoControlBlock,
    /// DSDT absente, illisible ou malformée.
    NoDsdt,
    /// Pas de paquet `_S5` lisible dans la DSDT.
    NoS5,
}

const FADT_SMI_CMD: u64 = 48;
const FADT_ACPI_ENABLE: u64 = 52;
const FADT_PM1A_CNT: u64 = 64;
const FADT_PM1B_CNT: u64 = 68;
/// Longueur d'une FADT qui porte les blocs de contrôle (ACPI 1.0 compris).
const FADT_POWER_LENGTH: u64 = 116;
const FADT_FLAGS: u64 = 112;
/// Bit `HW_REDUCED_ACPI` des drapeaux.
const FADT_HARDWARE_REDUCED: u32 = 1 << 20;

/// Port d'E/S écrit dans un champ de 32 bits de la FADT : `Ok(None)` s'il
/// est nul, `Err` s'il ne tient pas dans 16 bits.
fn port(raw: u32) -> Result<Option<u16>, NoPowerOff> {
    match u16::try_from(raw) {
        Ok(0) => Ok(None),
        Ok(port) => Ok(Some(port)),
        Err(_) => Err(NoPowerOff::NoControlBlock),
    }
}

/// Ports de la FADT qui commandent l'alimentation, chacun s'il existe et
/// tient dans l'espace des ports : `PM1a_CNT`, `PM1b_CNT` (16 bits), port
/// SMI. Lus même quand la machine ne peut pas être éteinte par eux (ni
/// `_S5` ni DSDT lisible, ACPI réduit au matériel) : aucun pilote ne doit
/// les recevoir (0.36.0, constat B6 de l'audit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ControlPorts {
    pub pm1a: Option<u16>,
    pub pm1b: Option<u16>,
    pub smi: Option<u16>,
}

/// Les ports de commande de la FADT à `fadt` ; aucun si elle est illisible
/// ou trop courte.
pub(crate) fn control_ports(mem: &mut impl PhysicalMemory, fadt: u64) -> ControlPorts {
    if checked_table(mem, fadt, b"FACP", FADT_POWER_LENGTH, 1).is_err() {
        return ControlPorts::default();
    }
    let mut at = |field: u64| {
        let raw = read_array::<4>(mem, fadt + field).ok()?;
        port(u32_at(&raw, 0)).ok().flatten()
    };
    ControlPorts {
        pm1a: at(FADT_PM1A_CNT),
        pm1b: at(FADT_PM1B_CNT),
        smi: at(FADT_SMI_CMD),
    }
}

/// Ce qu'il faut pour éteindre la machine, d'après la FADT à `fadt`.
pub(crate) fn read(mem: &mut impl PhysicalMemory, fadt: u64) -> Result<PowerOff, NoPowerOff> {
    let len =
        checked_table(mem, fadt, b"FACP", FADT_POWER_LENGTH, 1).map_err(|_| NoPowerOff::NoFadt)?;
    let field = |mem: &mut _, at: u64| -> Result<u32, NoPowerOff> {
        read_array::<4>(mem, fadt + at)
            .map(|b| u32_at(&b, 0))
            .map_err(|_| NoPowerOff::NoFadt)
    };
    if field(mem, FADT_FLAGS)? & FADT_HARDWARE_REDUCED != 0 {
        return Err(NoPowerOff::HardwareReduced);
    }
    let pm1a = port(field(mem, FADT_PM1A_CNT)?)?.ok_or(NoPowerOff::NoControlBlock)?;
    let pm1b = port(field(mem, FADT_PM1B_CNT)?)?;
    let enable = match port(field(mem, FADT_SMI_CMD)?)? {
        Some(port) => Some(AcpiEnable {
            port,
            value: field(mem, FADT_ACPI_ENABLE)? as u8,
        }),
        None => None,
    };
    let table = Table {
        signature: *b"FACP",
        addr: fadt,
        len,
    };
    let dsdt = dsdt_address(mem, &table).ok_or(NoPowerOff::NoDsdt)?;
    let dsdt_len =
        checked_table(mem, dsdt, b"DSDT", HEADER_LENGTH, 1).map_err(|_| NoPowerOff::NoDsdt)?;
    let (type_a, type_b) = find_s5(mem, dsdt + HEADER_LENGTH, dsdt_len - HEADER_LENGTH)
        .ok_or(NoPowerOff::NoDsdt)?
        .ok_or(NoPowerOff::NoS5)?;
    Ok(PowerOff {
        pm1a,
        pm1b,
        type_a,
        type_b,
        enable,
    })
}

/// Octets relus d'un morceau au suivant : la plus longue forme lue par
/// [`s5_types`] (deux octets devant le nom, le nom, l'opérateur du paquet,
/// sa longueur sur quatre octets, le nombre d'éléments, deux entiers de
/// cinq octets) moins un.
pub(crate) const OVERLAP: usize = 2 + 4 + 1 + 4 + 1 + 10 - 1;
const CHUNK: usize = 512;

/// Cherche `_S5` dans les `len` octets d'AML à `addr`, par morceaux qui se
/// recouvrent : `None` si la mémoire est illisible, `Some(None)` sans
/// paquet lisible.
fn find_s5(mem: &mut impl PhysicalMemory, addr: u64, len: u64) -> Option<Option<(u8, u8)>> {
    let mut buf = [0u8; CHUNK + OVERLAP];
    let mut kept = 0usize;
    let mut done = 0u64;
    while done < len {
        // Au plus `CHUNK` : la conversion est exacte.
        let n = (len - done).min(CHUNK as u64) as usize;
        if !mem.read(addr + done, &mut buf[kept..kept + n]) {
            return None;
        }
        done += n as u64;
        let filled = kept + n;
        // Hors du dernier morceau, une forme coupée par la fin du tampon
        // sera relue entière au tour suivant.
        if let Some(found) = s5_types(&buf[..filled]) {
            return Some(Some(found));
        }
        kept = filled.min(OVERLAP);
        buf.copy_within(filled - kept..filled, 0);
    }
    Some(None)
}

const NAME_OP: u8 = 0x08;
const ROOT_PREFIX: u8 = b'\\';
const PACKAGE_OP: u8 = 0x12;

/// Types de sommeil `(PM1a, PM1b)` du premier `Name (_S5, Package …)` lisible
/// dans `aml` : `NameOp`, le nom (précédé ou non de la racine), `PackageOp`,
/// la longueur du paquet, le nombre d'éléments (deux au moins), puis deux
/// entiers écrits (`ZeroOp`, `OneOp`, préfixes d'octet, de mot ou de double
/// mot) qui tiennent dans trois bits. Toute autre forme est ignorée.
pub fn s5_types(aml: &[u8]) -> Option<(u8, u8)> {
    let mut from = 0;
    while let Some(at) = find(&aml[from..], b"_S5_").map(|at| at + from) {
        from = at + 4;
        let named = at >= 1 && aml[at - 1] == NAME_OP
            || at >= 2 && aml[at - 1] == ROOT_PREFIX && aml[at - 2] == NAME_OP;
        if !named {
            continue;
        }
        if let Some(types) = package(&aml[at + 4..]) {
            return Some(types);
        }
    }
    None
}

fn find(haystack: &[u8], needle: &[u8; 4]) -> Option<usize> {
    haystack.windows(4).position(|w| w == needle)
}

/// Les deux premiers entiers d'un paquet AML au début de `aml`.
fn package(aml: &[u8]) -> Option<(u8, u8)> {
    let (&op, rest) = aml.split_first()?;
    if op != PACKAGE_OP {
        return None;
    }
    // Longueur du paquet : les deux bits hauts du premier octet comptent
    // les octets qui le suivent ; sa valeur ne sert pas ici.
    let (&lead, rest) = rest.split_first()?;
    let rest = rest.get(usize::from(lead >> 6)..)?;
    let (&count, rest) = rest.split_first()?;
    if count < 2 {
        return None;
    }
    let (a, rest) = integer(rest)?;
    let (b, _) = integer(rest)?;
    Some((a, b))
}

/// Entier écrit en tête de `aml`, s'il tient dans un type de sommeil, et
/// ce qui le suit.
fn integer(aml: &[u8]) -> Option<(u8, &[u8])> {
    let (&op, rest) = aml.split_first()?;
    let (value, rest) = match op {
        0x00 => (0, rest),
        0x01 => (1, rest),
        0x0A => (u32::from(*rest.first()?), rest.get(1..)?),
        0x0B => {
            let w = rest.get(..2)?;
            (u32::from(u16::from_le_bytes([w[0], w[1]])), &rest[2..])
        }
        0x0C => (u32_at(rest.get(..4)?, 0), &rest[4..]),
        _ => return None,
    };
    u8::try_from(value)
        .ok()
        .filter(|v| *v <= 7)
        .map(|v| (v, rest))
}
