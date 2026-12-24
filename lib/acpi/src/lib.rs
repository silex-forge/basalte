//! Lecture des tables ACPI nécessaires au noyau, sur un accès à la mémoire
//! physique fourni par l'appelant ([`PhysicalMemory`]) : RSDP (révision 2
//! ou plus), XSDT, puis la MADT, d'où viennent l'adresse de l'APIC local,
//! la présence des 8259 hérités et les IOAPIC, et la MCFG, d'où viennent
//! les espaces de configuration PCI Express. Chaque table est vérifiée avant usage :
//! signature, longueur (bornée, cohérente avec son contenu), somme de
//! contrôle ; une table illisible ou malformée est une erreur typée, jamais
//! une panique. Rien n'est alloué : les tables sont lues par petits
//! morceaux, sans tampon de leur taille.
//!
//! Réutilisable hors du noyau : [`enumerate`] (jalon 1.7) énumère toutes
//! les tables et décrit la copie qu'en reçoit `init` ; [`enumerate::CopyView`]
//! la relit en espace utilisateur comme la mémoire physique d'origine.
//!
//! Référence : ACPI 6.5, 5.2.5.3 (RSDP, tableau 5.3), 5.2.6 (en-tête,
//! tableau 5.4), 5.2.8 (XSDT, tableau 5.8), 5.2.12 (MADT, tableaux 5.19 à
//! 5.21 et 5.29).
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

use basalte_arch::PAGE_SIZE;

/// Accès en lecture à la mémoire physique (inversion de dépendance : le
/// noyau lit par sa projection physique, les tests par une mémoire simulée).
pub trait PhysicalMemory {
    /// Copie dans `buf` les `buf.len()` octets à partir de l'adresse
    /// physique `addr` ; faux, sans rien garantir de `buf`, si une partie
    /// de la plage n'est pas lisible.
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool;
}

/// Lecture d'une page physique à la fois : le noyau projette la page dans
/// une fenêtre temporaire (lecture seule, non exécutable) et la retire
/// aussitôt après, quand elle n'est pas dans sa projection de la mémoire
/// vive.
pub trait PageWindow {
    /// Copie dans `buf` les `buf.len()` octets de la page physique `page`
    /// (alignée sur `PAGE_SIZE`) à partir de `offset`, avec
    /// `offset + buf.len() <= PAGE_SIZE` ; faux si la page n'est pas
    /// lisible.
    fn read_in_page(&mut self, page: u64, offset: usize, buf: &mut [u8]) -> bool;
}

/// [`PhysicalMemory`] qui découpe chaque lecture aux limites des pages et
/// la confie, morceau par morceau, à une [`PageWindow`].
pub struct PageByPage<W>(pub W);

impl<W: PageWindow> PhysicalMemory for PageByPage<W> {
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool {
        if addr.checked_add(buf.len() as u64).is_none() {
            return false;
        }
        let mut addr = addr;
        let mut rest = buf;
        while !rest.is_empty() {
            let offset = (addr % PAGE_SIZE) as usize;
            let n = rest.len().min(PAGE_SIZE as usize - offset);
            let (chunk, tail) = rest.split_at_mut(n);
            if !self.0.read_in_page(addr - offset as u64, offset, chunk) {
                return false;
            }
            addr += n as u64;
            rest = tail;
        }
        true
    }
}

/// Refus de la lecture des tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpiError {
    /// Le chargeur n'a pas transmis de RSDP (adresse 0).
    NoRsdp,
    /// La plage qui commence à `addr` n'est pas lisible.
    Unreadable { addr: u64 },
    /// Signature de la RSDP autre que `RSD PTR `.
    BadRsdpSignature,
    /// Somme des 20 premiers octets, ou somme étendue, non nulle.
    BadRsdpChecksum,
    /// RSDP de révision 0 (ACPI 1.0) : pas de XSDT.
    RsdpRevision0,
    /// Longueur de la RSDP inférieure à sa disposition de révision 2, ou
    /// au-delà de la borne [`MAX_TABLE_LENGTH`].
    BadRsdpLength,
    /// Adresse de la XSDT nulle.
    NoXsdt,
    /// La table à `addr` n'a pas la signature attendue.
    BadSignature { addr: u64, expected: [u8; 4] },
    /// Longueur de la table à `addr` incohérente : plus courte que ses
    /// champs, au-delà de [`MAX_TABLE_LENGTH`], ou (XSDT) pas un nombre
    /// entier d'entrées ; ou table qui sort de l'espace d'adressage.
    BadLength { addr: u64 },
    /// Somme de contrôle non nulle de la table à `addr`.
    BadChecksum { addr: u64 },
    /// Aucune table `APIC` dans la XSDT.
    NoMadt,
    /// Structure de la MADT invalide à `offset` (depuis le début de la
    /// table) : longueur inférieure à son en-tête ou qui déborde de la
    /// table, ou adresse de l'APIC remplacée deux fois ou par une
    /// structure de mauvaise longueur.
    BadMadtEntry { offset: u64 },
    /// Structure d'allocation de la MCFG invalide à `offset` (depuis le
    /// début de la table) : dernier bus avant le premier, ou base non
    /// alignée sur 1 Mio.
    BadMcfgEntry { offset: u64 },
    /// Structure de la DMAR invalide à `offset` (depuis le début de la
    /// table) : longueur hors de la table ou sous ses champs, registres
    /// d'une unité non alignés, plage réservée vide ou non alignée,
    /// portée de longueur fausse.
    BadDmarEntry { offset: u64 },
}

impl fmt::Display for AcpiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRsdp => f.write_str("no RSDP"),
            Self::Unreadable { addr } => write!(f, "table at {addr:#x} not readable"),
            Self::BadRsdpSignature => f.write_str("bad RSDP signature"),
            Self::BadRsdpChecksum => f.write_str("bad RSDP checksum"),
            Self::RsdpRevision0 => f.write_str("RSDP revision 0 (ACPI 1.0, no XSDT) refused"),
            Self::BadRsdpLength => f.write_str("bad RSDP length"),
            Self::NoXsdt => f.write_str("no XSDT"),
            Self::BadSignature { addr, expected } => write!(
                f,
                "table at {addr:#x} is not {}",
                core::str::from_utf8(expected).unwrap_or("?")
            ),
            Self::BadLength { addr } => write!(f, "bad length of the table at {addr:#x}"),
            Self::BadChecksum { addr } => write!(f, "bad checksum in the table at {addr:#x}"),
            Self::NoMadt => f.write_str("no MADT"),
            Self::BadMadtEntry { offset } => write!(f, "bad MADT entry at offset {offset}"),
            Self::BadMcfgEntry { offset } => write!(f, "bad MCFG entry at offset {offset}"),
            Self::BadDmarEntry { offset } => write!(f, "bad DMAR entry at offset {offset}"),
        }
    }
}

/// Plus grande longueur acceptée pour une table (et la RSDP) : 1 Mio. Une
/// longueur aberrante est refusée avant toute lecture du corps de la table.
pub const MAX_TABLE_LENGTH: u64 = 1024 * 1024;

/// Plage physique d'une table parcourue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableRange {
    pub addr: u64,
    pub len: u64,
}

/// Lignes du bus ISA. La MADT ne redirige que ces sources (ACPI 6.5,
/// §5.2.12.5, tables 5.25 et 5.26).
pub const ISA_LINES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsaRoute {
    pub gsi: u32,
    pub active_low: bool,
    pub level: bool,
}

impl IsaRoute {
    /// Sans indication contraire, la ligne ISA n arrive sur GSI n,
    /// active au niveau haut et déclenchée sur front.
    fn identity(irq: usize) -> Self {
        Self {
            gsi: irq as u32,
            active_low: false,
            level: false,
        }
    }

    fn from_entry(entry: [u8; 10]) -> Option<(usize, Self)> {
        let source = usize::from(entry[3]);
        let flags = u16::from_le_bytes([entry[8], entry[9]]);
        let polarity = flags & 3;
        let trigger = flags >> 2 & 3;
        if entry[2] != 0 || source >= ISA_LINES || flags & !15 != 0 || polarity == 2 || trigger == 2
        {
            return None;
        }
        Some((
            source,
            Self {
                gsi: u32_at(&entry, 4),
                active_low: polarity == 3,
                level: trigger == 3,
            },
        ))
    }
}

/// Un bit par cœur dans un masque de placement.
pub const MAX_PROCESSORS: usize = 64;

/// Ce que le noyau tire de la MADT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Madt {
    /// Adresse physique des registres de l'APIC local : celle de l'en-tête
    /// de la MADT, ou celle d'une structure « Local APIC Address Override »
    /// qui la remplace.
    pub local_apic_address: u64,
    /// Drapeau `PCAT_COMPAT` : deux 8259 hérités présents, à masquer.
    pub pcat_compat: bool,
    /// Processeurs annoncés : structures « Processor Local APIC » (type 0)
    /// et « Processor Local x2APIC » (type 9) dont le drapeau `Enabled`
    /// (bit 0) ou `Online Capable` (bit 1) est levé. Un processeur décrit
    /// par les deux structures compte deux fois : la réserve du noyau
    /// qu'on en tire n'est que plus large.
    pub processors: u32,
    /// Identifiants physiques distincts des processeurs démarrables.
    /// Les entrées tronquées comptent pour la réserve, jamais pour un IPI.
    apic_ids: [u32; MAX_PROCESSORS],
    apic_count: usize,
    pub excess_processors: u32,
    /// IOAPIC déclarés (structures de type 1), dans l'ordre de la table ;
    /// seuls les `ioapic_count` premiers comptent.
    pub ioapic_list: [IoApic; MAX_IOAPICS],
    pub ioapic_count: usize,
    /// Vrai si la MADT déclarait plus de [`MAX_IOAPICS`] IOAPIC : les
    /// suivants ne sont ni connus ni masqués.
    pub ioapics_dropped: bool,
    /// Correspondance ISA → entrée globale, compte tenu des structures
    /// de type 2 (Interrupt Source Override).
    pub isa: [IsaRoute; ISA_LINES],
}

impl Madt {
    /// Identifiants APIC, dans l'ordre de la MADT. Les destinations de
    /// diffusion ne désignent jamais un processeur.
    pub fn apic_ids(&self) -> &[u32] {
        &self.apic_ids[..self.apic_count]
    }

    fn add_processor(&mut self, id: u32) {
        if id == u32::MAX || self.apic_ids().contains(&id) {
            return;
        }
        if self.apic_count < MAX_PROCESSORS {
            self.apic_ids[self.apic_count] = id;
            self.apic_count += 1;
        } else {
            self.excess_processors = self.excess_processors.saturating_add(1);
        }
    }

    /// Contrôleur et broche d'une entrée globale. Les nombres de broches
    /// se lisent sur le matériel, dans l'ordre des IOAPIC de la MADT.
    /// Une table incomplète ou ambiguë ne permet aucune attribution.
    pub fn ioapic_pin(&self, gsi: u32, pins: &[u32]) -> Option<(usize, u8)> {
        if self.ioapics_dropped || pins.len() != self.ioapic_count {
            return None;
        }
        let mut found = None;
        for (i, (io, &count)) in self.ioapics().iter().zip(pins).enumerate() {
            if self.ioapics()[..i]
                .iter()
                .any(|other| other.address == io.address)
            {
                return None;
            }
            if let Some(pin) = gsi.checked_sub(io.gsi_base)
                && pin < count
            {
                if found.is_some() {
                    return None;
                }
                found = Some((i, u8::try_from(pin).ok()?));
            }
        }
        found
    }

    /// IOAPIC déclarés.
    pub fn ioapics(&self) -> &[IoApic] {
        &self.ioapic_list[..self.ioapic_count]
    }
}

/// Nombre d'IOAPIC retenus de la MADT.
pub const MAX_IOAPICS: usize = 16;

/// Un IOAPIC de la MADT (ACPI 6.5, 5.2.12.3, table 5.24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoApic {
    pub id: u8,
    /// Adresse physique de ses registres (`IOREGSEL` à +0, `IOWIN` à
    /// +0x10) ; ils tiennent dans une seule page.
    pub address: u64,
    /// Première interruption globale de ses broches.
    pub gsi_base: u32,
}

/// Résultat du parcours : la MADT, la MCFG (vide si absente) et les
/// plages de la RSDP, de la XSDT, de la MADT et de la MCFG (dans cet
/// ordre ; la dernière vide sans MCFG), toutes vérifiées.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcpiTables {
    pub madt: Madt,
    pub mcfg: Mcfg,
    pub ranges: [TableRange; 4],
    /// Registre de réinitialisation de la FADT, s'il est annoncé et dans
    /// l'espace des ports.
    pub reset: Option<ResetRegister>,
    /// Ce qu'il faut pour éteindre la machine (état S5), ou pourquoi elle
    /// ne peut pas l'être par l'ACPI (0.7.14).
    pub power_off: Result<power::PowerOff, power::NoPowerOff>,
    /// Ports de commande de l'alimentation, à refuser à tout pilote, que la
    /// machine puisse ou non être éteinte (0.36.0).
    pub control_ports: power::ControlPorts,
    /// Unités de remappage DMA (Intel VT-d, 0.18.0) : `None` sans DMAR ;
    /// une DMAR illisible ou malformée est une erreur à part, qui
    /// n'empêche pas le démarrage (le noyau n'active alors rien).
    pub dmar: Option<Result<dmar::Dmar, AcpiError>>,
    /// Adresse de la FACS que désigne la FADT (0.23.0) : sa page ne se
    /// partage pas avec une zone que la racine des périphériques donne
    /// (son vecteur de réveil serait inscriptible).
    pub facs: Option<u64>,
}

/// Registre de réinitialisation de la FADT (ACPI 6.5, 4.8.4.6 et tableau
/// 5.9, non lue : disposition de l'en-tête EDK2 `Acpi20.h`) : écrire
/// `value` sur le port `port` réinitialise la machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetRegister {
    pub port: u16,
    pub value: u8,
}

/// Décalage des drapeaux de la FADT.
const FADT_FLAGS: u64 = 112;
/// Bit `RESET_REG_SUP` des drapeaux : le registre de réinitialisation
/// existe.
const FADT_RESET_SUPPORTED: u32 = 1 << 10;
/// Décalage du registre de réinitialisation (adresse générique de 12
/// octets : espace, largeur en bits, décalage en bits, taille d'accès,
/// adresse de 8 octets), suivi de la valeur à y écrire.
const FADT_RESET_REGISTER: u64 = 116;
/// Longueur d'une FADT qui porte le registre et sa valeur.
const FADT_RESET_LENGTH: u64 = FADT_RESET_REGISTER + 12 + 1;
/// Espace d'adressage « ports d'E/S » d'une adresse générique.
const SPACE_SYSTEM_IO: u8 = 1;

/// Registre de réinitialisation de la FADT à `addr`, s'il est annoncé,
/// dans l'espace des ports, large de 8 bits sans décalage et à un port de
/// 16 bits. Tout autre cas — FADT illisible, trop courte (ACPI 1.0), de
/// somme fausse, registre en mémoire ou dans l'espace de configuration
/// PCI — rend `None` : la table est facultative ici, jamais une erreur.
fn read_reset(mem: &mut impl PhysicalMemory, addr: u64) -> Option<ResetRegister> {
    checked_table(mem, addr, b"FACP", FADT_RESET_LENGTH, 1).ok()?;
    let flags: [u8; 4] = read_array(mem, addr + FADT_FLAGS).ok()?;
    if u32::from_le_bytes(flags) & FADT_RESET_SUPPORTED == 0 {
        return None;
    }
    let register: [u8; 13] = read_array(mem, addr + FADT_RESET_REGISTER).ok()?;
    let port = u64_at(&register, 4);
    if register[0] != SPACE_SYSTEM_IO || register[1] != 8 || register[2] != 0 || port > 0xFFFF {
        return None;
    }
    Some(ResetRegister {
        port: port as u16,
        value: register[12],
    })
}

/// Champs de la FACS dans la FADT : `FIRMWARE_CTRL` (32 bits) et
/// `X_FIRMWARE_CTRL` (64 bits, ACPI 2.0 et suivantes).
const FADT_FIRMWARE_CTRL: u64 = 36;
const FADT_X_FIRMWARE_CTRL: u64 = 132;

/// Adresse de la FACS d'après la FADT à `addr` : le champ de 64 bits s'il
/// est présent et non nul, sinon celui de 32 bits ; `None` si les deux
/// sont nuls ou la FADT illisible.
fn read_facs(mem: &mut impl PhysicalMemory, addr: u64) -> Option<u64> {
    let len = checked_table(mem, addr, b"FACP", FADT_FIRMWARE_CTRL + 4, 1).ok()?;
    if len >= FADT_X_FIRMWARE_CTRL + 8 {
        let wide: [u8; 8] = read_array(mem, addr + FADT_X_FIRMWARE_CTRL).ok()?;
        let wide = u64::from_le_bytes(wide);
        if wide != 0 {
            return Some(wide);
        }
    }
    let narrow: [u8; 4] = read_array(mem, addr + FADT_FIRMWARE_CTRL).ok()?;
    let narrow = u64::from(u32::from_le_bytes(narrow));
    (narrow != 0).then_some(narrow)
}

/// Nombre de structures d'allocation retenues de la MCFG ; les suivantes
/// sont ignorées (leur espace de configuration reste non dérivable).
pub const MAX_ECAMS: usize = 8;

/// Espace de configuration PCI Express projeté d'un segment, d'après une
/// structure d'allocation de la MCFG (16 octets : base, segment, premier
/// et dernier bus, réservé ; disposition de l'en-tête EDK2
/// `MemoryMappedConfigurationSpaceAccessTable.h`, d'après la spécification
/// PCI Firmware 3.0, non lue).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ecam {
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

/// Octets de l'espace de configuration d'un bus (32 périphériques de 8
/// fonctions de 4 Kio).
const ECAM_BUS_BYTES: u64 = 1 << 20;

impl Ecam {
    /// Plage physique `[début, fin)` de l'espace de configuration, si elle
    /// est sans ambiguïté : premier bus 0 (la base désigne alors le bus 0
    /// quelle que soit la lecture de la spécification, non vérifiée), fin
    /// dans l'espace d'adressage. `None` sinon : rien n'en est rendu
    /// dérivable.
    pub fn window(&self) -> Option<(u64, u64)> {
        if self.start_bus != 0 {
            return None;
        }
        let len = (u64::from(self.end_bus) + 1) * ECAM_BUS_BYTES;
        Some((self.base, self.base.checked_add(len)?))
    }
}

/// Structures d'allocation de la MCFG retenues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mcfg {
    pub list: [Ecam; MAX_ECAMS],
    pub count: usize,
}

impl Mcfg {
    const EMPTY: Self = Self {
        list: [Ecam {
            base: 0,
            segment: 0,
            start_bus: 0,
            end_bus: 0,
        }; MAX_ECAMS],
        count: 0,
    };

    /// Espaces de configuration déclarés.
    pub fn ecams(&self) -> &[Ecam] {
        &self.list[..self.count]
    }
}

/// Longueur de la RSDP de révision 2 (ACPI 2.0 et suivants).
const RSDP_V2_LENGTH: u64 = 36;
/// Octets couverts par la somme de contrôle d'ACPI 1.0.
const RSDP_V1_LENGTH: u64 = 20;
/// Taille de l'en-tête commun des tables (`DESCRIPTION_HEADER`).
const HEADER_LENGTH: u64 = 36;
/// En-tête de la MCFG : l'en-tête commun et 8 octets réservés.
const MCFG_FIXED_LENGTH: u64 = HEADER_LENGTH + 8;
/// Structure d'allocation de la MCFG.
const MCFG_ENTRY_LENGTH: u64 = 16;
/// Champs fixes de la MADT après l'en-tête : adresse de l'APIC, drapeaux.
const MADT_FIXED_LENGTH: u64 = HEADER_LENGTH + 8;
/// Type d'une structure « Local APIC Address Override ».
const LAPIC_ADDRESS_OVERRIDE: u8 = 5;
/// Sa longueur.
const LAPIC_ADDRESS_OVERRIDE_LENGTH: u8 = 12;
/// Structures de processeur : type, décalage des drapeaux (ACPI 6.5,
/// tables 5.22 et 5.34 : longueurs standard 8 et 16, drapeaux aux octets
/// 4 et 8).
const LOCAL_APIC: (u8, u64) = (0, 4);
const LOCAL_X2APIC: (u8, u64) = (9, 8);
/// Structure « I/O APIC » : type et longueur standard (ACPI 6.5, table
/// 5.24 : identifiant à l'octet 2, adresse à 4, première interruption
/// globale à 8).
const IO_APIC: u8 = 1;
const IO_APIC_LENGTH: u8 = 12;
/// Fin des registres d'un IOAPIC depuis son adresse : `IOWIN` (dword) à
/// +0x10 (fiche technique de l'82093AA, tableau 3.1).
const IO_APIC_REGISTERS_END: u64 = 0x14;
/// Drapeaux `Enabled` et `Online Capable`.
const PROCESSOR_PRESENT: u32 = 0b11;

/// Lit `N` octets à `addr`.
fn read_array<const N: usize>(
    mem: &mut impl PhysicalMemory,
    addr: u64,
) -> Result<[u8; N], AcpiError> {
    let mut buf = [0; N];
    if addr.checked_add(N as u64).is_none() {
        return Err(AcpiError::BadLength { addr });
    }
    if mem.read(addr, &mut buf) {
        Ok(buf)
    } else {
        Err(AcpiError::Unreadable { addr })
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut b = [0; 8];
    b.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(b)
}

/// Somme modulo 256 des `len` octets à `addr`, lus par morceaux.
fn checksum(mem: &mut impl PhysicalMemory, addr: u64, len: u64) -> Result<u8, AcpiError> {
    let mut chunk = [0u8; 64];
    let mut sum = 0u8;
    let mut done = 0;
    while done < len {
        let n = (len - done).min(chunk.len() as u64);
        let at = addr + done;
        // `n` est au plus 64 : la conversion est exacte.
        let part = &mut chunk[..n as usize];
        if !mem.read(at, part) {
            return Err(AcpiError::Unreadable { addr: at });
        }
        sum = part.iter().fold(sum, |s, b| s.wrapping_add(*b));
        done += n;
    }
    Ok(sum)
}

/// Longueur de la table à `addr`, après vérification de sa signature, de
/// sa longueur (au moins `min_len`, au plus [`MAX_TABLE_LENGTH`], l'en-tête
/// suivi d'un nombre entier de mots de `unit` octets, sans sortir de
/// l'espace d'adressage) puis de sa somme de contrôle.
fn checked_table(
    mem: &mut impl PhysicalMemory,
    addr: u64,
    signature: &[u8; 4],
    min_len: u64,
    unit: u64,
) -> Result<u64, AcpiError> {
    let header: [u8; HEADER_LENGTH as usize] = read_array(mem, addr)?;
    if &header[..4] != signature {
        return Err(AcpiError::BadSignature {
            addr,
            expected: *signature,
        });
    }
    let len = u64::from(u32_at(&header, 4));
    if len < min_len
        || len > MAX_TABLE_LENGTH
        || !(len - HEADER_LENGTH).is_multiple_of(unit)
        || addr.checked_add(len).is_none()
    {
        return Err(AcpiError::BadLength { addr });
    }
    if checksum(mem, addr, len)? != 0 {
        return Err(AcpiError::BadChecksum { addr });
    }
    Ok(len)
}

/// Adresse de la XSDT, d'après la RSDP à `addr` (vérifiée : signature,
/// révision 2 ou plus, longueur, deux sommes de contrôle) ; rend aussi la
/// longueur de la RSDP.
fn xsdt_address(mem: &mut impl PhysicalMemory, addr: u64) -> Result<(u64, u64), AcpiError> {
    let rsdp: [u8; RSDP_V1_LENGTH as usize] = read_array(mem, addr)?;
    if &rsdp[..8] != b"RSD PTR " {
        return Err(AcpiError::BadRsdpSignature);
    }
    if checksum(mem, addr, RSDP_V1_LENGTH)? != 0 {
        return Err(AcpiError::BadRsdpChecksum);
    }
    if rsdp[15] == 0 {
        return Err(AcpiError::RsdpRevision0);
    }
    let v2: [u8; RSDP_V2_LENGTH as usize] = read_array(mem, addr)?;
    let len = u64::from(u32_at(&v2, 20));
    if !(RSDP_V2_LENGTH..=MAX_TABLE_LENGTH).contains(&len) || addr.checked_add(len).is_none() {
        return Err(AcpiError::BadRsdpLength);
    }
    if checksum(mem, addr, len)? != 0 {
        return Err(AcpiError::BadRsdpChecksum);
    }
    match u64_at(&v2, 24) {
        0 => Err(AcpiError::NoXsdt),
        xsdt => Ok((xsdt, len)),
    }
}

/// Adresse de la première table de signature `wanted` que désigne la XSDT
/// à `xsdt` (de longueur `len`, déjà vérifiée), `None` s'il n'y en a pas.
/// Une entrée dont la signature est illisible (table d'un fabricant en
/// mémoire réservée, par exemple) est passée : seule une MADT illisible
/// est une erreur.
fn find_table(
    mem: &mut impl PhysicalMemory,
    xsdt: u64,
    len: u64,
    wanted: &[u8; 4],
) -> Result<Option<u64>, AcpiError> {
    let entries = (len - HEADER_LENGTH) / 8;
    for i in 0..entries {
        let entry: [u8; 8] = read_array(mem, xsdt + HEADER_LENGTH + 8 * i)?;
        let table = u64::from_le_bytes(entry);
        let Ok(signature) = read_array::<4>(mem, table) else {
            continue;
        };
        if &signature == wanted {
            return Ok(Some(table));
        }
    }
    Ok(None)
}

/// Lit la MCFG à `addr` : en-tête vérifié, corps fait de structures de 16
/// octets ; chacune doit avoir son dernier bus au moins égal au premier et
/// une base alignée sur 1 Mio.
fn read_mcfg(mem: &mut impl PhysicalMemory, addr: u64) -> Result<(Mcfg, u64), AcpiError> {
    let len = checked_table(mem, addr, b"MCFG", MCFG_FIXED_LENGTH, 1)?;
    if !(len - MCFG_FIXED_LENGTH).is_multiple_of(MCFG_ENTRY_LENGTH) {
        return Err(AcpiError::BadLength { addr });
    }
    let mut mcfg = Mcfg::EMPTY;
    let mut offset = MCFG_FIXED_LENGTH;
    while offset < len {
        let entry: [u8; MCFG_ENTRY_LENGTH as usize] = read_array(mem, addr + offset)?;
        let ecam = Ecam {
            base: u64_at(&entry, 0),
            segment: u16::from_le_bytes([entry[8], entry[9]]),
            start_bus: entry[10],
            end_bus: entry[11],
        };
        if ecam.end_bus < ecam.start_bus || !ecam.base.is_multiple_of(ECAM_BUS_BYTES) {
            return Err(AcpiError::BadMcfgEntry { offset });
        }
        if mcfg.count < MAX_ECAMS {
            mcfg.list[mcfg.count] = ecam;
            mcfg.count += 1;
        }
        offset += MCFG_ENTRY_LENGTH;
    }
    Ok((mcfg, len))
}

/// Lit la MADT à `addr`, de longueur `len` (déjà vérifiée) : adresse de
/// l'APIC local (remplacée par une structure de type 5 s'il y en a une, une
/// seule permise), drapeau `PCAT_COMPAT` ; chaque structure doit tenir dans
/// la table et mesurer au moins ses deux octets d'en-tête ; processeurs
/// annoncés comptés, chaque structure de processeur à sa longueur exacte.
fn read_madt(mem: &mut impl PhysicalMemory, addr: u64, len: u64) -> Result<Madt, AcpiError> {
    let fixed: [u8; 8] = read_array(mem, addr + HEADER_LENGTH)?;
    let mut madt = Madt {
        local_apic_address: u64::from(u32_at(&fixed, 0)),
        pcat_compat: u32_at(&fixed, 4) & 1 != 0,
        processors: 0,
        apic_ids: [0; MAX_PROCESSORS],
        apic_count: 0,
        excess_processors: 0,
        ioapic_list: [IoApic::default(); MAX_IOAPICS],
        ioapic_count: 0,
        ioapics_dropped: false,
        isa: core::array::from_fn(IsaRoute::identity),
    };
    let mut sources = 0u16;
    let mut overridden = false;
    let mut offset = MADT_FIXED_LENGTH;
    while offset < len {
        let bad = AcpiError::BadMadtEntry { offset };
        if len - offset < 2 {
            return Err(bad);
        }
        let [kind, entry_len]: [u8; 2] = read_array(mem, addr + offset)?;
        if entry_len < 2 || u64::from(entry_len) > len - offset {
            return Err(bad);
        }
        if kind == LAPIC_ADDRESS_OVERRIDE {
            if overridden || entry_len != LAPIC_ADDRESS_OVERRIDE_LENGTH {
                return Err(bad);
            }
            let entry: [u8; LAPIC_ADDRESS_OVERRIDE_LENGTH as usize] =
                read_array(mem, addr + offset)?;
            madt.local_apic_address = u64_at(&entry, 4);
            overridden = true;
        }
        if kind == 2 {
            if entry_len != 10 {
                return Err(bad);
            }
            let entry = read_array(mem, addr + offset)?;
            let (source, route) = IsaRoute::from_entry(entry).ok_or(bad)?;
            if sources & (1 << source) != 0 {
                return Err(bad);
            }
            sources |= 1 << source;
            madt.isa[source] = route;
        }
        if kind == IO_APIC {
            // Plus courte que ses champs : refusée (un IOAPIC qu'on ne sait
            // pas lire ne peut pas être masqué). Plus longue : ses champs
            // standard sont lus. Registres qui franchiraient une page :
            // refusés (le noyau projette une seule page).
            if entry_len < IO_APIC_LENGTH {
                return Err(bad);
            }
            let entry: [u8; IO_APIC_LENGTH as usize] = read_array(mem, addr + offset)?;
            let address = u64::from(u32_at(&entry, 4));
            if !address.is_multiple_of(4) || address % PAGE_SIZE + IO_APIC_REGISTERS_END > PAGE_SIZE
            {
                return Err(bad);
            }
            if madt.ioapic_count < MAX_IOAPICS {
                madt.ioapic_list[madt.ioapic_count] = IoApic {
                    id: entry[2],
                    address,
                    gsi_base: u32_at(&entry, 8),
                };
                madt.ioapic_count += 1;
            } else {
                madt.ioapics_dropped = true;
            }
        }
        for (ty, flags_at) in [LOCAL_APIC, LOCAL_X2APIC] {
            if kind == ty {
                // Longueur standard 8 ou 16 (ACPI 6.5, 5.2.12.2 et
                // 5.2.12.12) ; une autre est sautée par son champ de
                // longueur, comme le reste. Drapeaux lus s'ils tiennent
                // dans la structure ; sinon le processeur est compté : le
                // compte dimensionne la réserve, compter trop est sûr.
                let present = if u64::from(entry_len) >= flags_at + 4 {
                    let flags: [u8; 4] = read_array(mem, addr + offset + flags_at)?;
                    u32::from_le_bytes(flags) & PROCESSOR_PRESENT != 0
                } else {
                    true
                };
                if present {
                    madt.processors = madt.processors.saturating_add(1);
                    match (kind, entry_len) {
                        (0, 8..) => {
                            let [id] = read_array(mem, addr + offset + 3)?;
                            if id != u8::MAX {
                                madt.add_processor(u32::from(id));
                            }
                        }
                        (9, 16..) => {
                            madt.add_processor(u32::from_le_bytes(read_array(
                                mem,
                                addr + offset + 4,
                            )?));
                        }
                        _ => {}
                    }
                }
            }
        }
        offset += u64::from(entry_len);
    }
    Ok(madt)
}

/// Parcourt les tables à partir de la RSDP à l'adresse physique `rsdp` :
/// RSDP, XSDT, puis la MADT (première table `APIC` de la XSDT, exigée) et
/// la MCFG (première table `MCFG`, facultative ; malformée, elle est une
/// erreur).
pub fn walk(mem: &mut impl PhysicalMemory, rsdp: u64) -> Result<AcpiTables, AcpiError> {
    if rsdp == 0 {
        return Err(AcpiError::NoRsdp);
    }
    let (xsdt, rsdp_len) = xsdt_address(mem, rsdp)?;
    // La XSDT : l'en-tête puis des adresses de 8 octets.
    let xsdt_len = checked_table(mem, xsdt, b"XSDT", HEADER_LENGTH, 8)?;
    let madt_addr = find_table(mem, xsdt, xsdt_len, b"APIC")?.ok_or(AcpiError::NoMadt)?;
    let madt_len = checked_table(mem, madt_addr, b"APIC", MADT_FIXED_LENGTH, 1)?;
    let madt = read_madt(mem, madt_addr, madt_len)?;
    let (mcfg, mcfg_range) = match find_table(mem, xsdt, xsdt_len, b"MCFG")? {
        Some(addr) => {
            let (mcfg, len) = read_mcfg(mem, addr)?;
            (mcfg, TableRange { addr, len })
        }
        None => (Mcfg::EMPTY, TableRange { addr: 0, len: 0 }),
    };
    let (reset, power_off, control_ports, facs) = match find_table(mem, xsdt, xsdt_len, b"FACP")? {
        Some(addr) => (
            read_reset(mem, addr),
            power::read(mem, addr),
            power::control_ports(mem, addr),
            read_facs(mem, addr),
        ),
        None => (
            None,
            Err(power::NoPowerOff::NoFadt),
            power::ControlPorts::default(),
            None,
        ),
    };
    let dmar = find_table(mem, xsdt, xsdt_len, b"DMAR")?.map(|addr| {
        let len = checked_table(mem, addr, b"DMAR", HEADER_LENGTH, 1)?;
        dmar::read(mem, addr, len)
    });
    Ok(AcpiTables {
        madt,
        mcfg,
        reset,
        power_off,
        control_ports,
        dmar,
        facs,
        ranges: [
            TableRange {
                addr: rsdp,
                len: rsdp_len,
            },
            TableRange {
                addr: xsdt,
                len: xsdt_len,
            },
            TableRange {
                addr: madt_addr,
                len: madt_len,
            },
            mcfg_range,
        ],
    })
}

pub mod dmar;
pub mod enumerate;
pub mod power;
pub mod smbios;

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
