//! Manifeste d'`init` (jalon 1.7) : quels services lancer, depuis quelle
//! entrée de l'image de démarrage, avec quelles capacités, quel quota,
//! quelle bande, quel budget, quelle politique de relance.
//!
//! - [`text::parse`] lit la forme texte (sous-ensemble du format de
//!   l'étape 3) ; elle ne tourne que dans `xtask`, à la construction.
//! - [`Manifest::validate`] refuse ce que le plan du jalon interdit, avec
//!   une erreur nommée ([`BuildError`]).
//! - [`Manifest::write`] et [`Manifest::read`] : format binaire validé,
//!   entrée `manifest` de l'image ; `init` ne contient aucun lecteur de
//!   texte et revalide la table en la lisant.
//! - [`RestartWindow`] : politique `restart = n/durée` (fenêtre glissante).
//! - [`Manifest::start_caps_needed`] : capacités de départ qu'`init` doit
//!   garder pour relancer (V2) ; il ferme les autres.
//!
//! Format binaire (version [`VERSION`], 2 depuis 0.27.0 : 32 emplacements
//! de capacités au lieu de 8 ; petit-boutiste) : en-tête de
//! [`HEADER_BYTES`] octets (`BSLTMNFT`, version `u32`, nombre de services
//! `u32`, réserve en pages `u64`, 8 octets nuls), puis un enregistrement de
//! [`RECORD_BYTES`] octets par service, dans l'ordre de lancement (chaque
//! service après ceux qu'il suit) : nom (16 octets complétés de zéros),
//! source (32), masque `after` (`u64`), quota (`u64` : pages, ou bit 63 et
//! pourcentage), bande, rôle (1 : vérification), nombre de capacités,
//! relance (0 : jamais, 1 : fenêtre), nombre de relances (`u32`), fenêtre
//! (`u64`, ns), budget (temps et période, `u64` ns, 0 : aucun), puis
//! [`MAX_CAPS`] capacités de 8 octets (genre, cible, drapeaux, 1 octet
//! nul, argument `u32`). Drapeaux : bit 0 [`CAP_GIVE`] (0.13.0), permis
//! pour `log`, `endpoint:` et (0.17.0) `boot-image` seulement ; bit 1 [`CAP_TAG`] (0.14.0), pour
//! `receive` seulement ; tout autre bit, ou un bit sur un autre genre, est
//! refusé. Pour `log`, l'argument `u32` est le débit accordé (0.14.0,
//! `log:rate=…`), en octets par seconde : 0 (le défaut du noyau), ou de
//! `LOG_BYTES_PER_SECOND` à `LOG_RATE_MAX` ; aucun autre genre ne le
//! porte.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

pub mod launch;
pub mod start;
pub mod text;

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;

/// Services au plus : un bit chacun dans la notification de fin d'`init`,
/// le bit 63 servant à ses échéances.
pub const MAX_SERVICES: usize = 63;
/// Capacités déclarées au plus par service : 32 depuis 0.27.0 (8 avant ;
/// le bureau en demandait davantage). Le coût est celui d'`init` seul
/// (256 octets de plus par service dans le manifeste binaire, un bloc de
/// départ de 552 octets au lieu de 168 pour qui en reçoit plus de 8, dans
/// la même page) ; un processus n'en paie rien.
pub const MAX_CAPS: usize = 32;
/// Drapeau d'une capacité du manifeste (0.13.0, demande A22 de Pyrite) :
/// `init` la donne avec `DUPLICATE`, et le service peut la redonner à ses
/// enfants (`process_grant`). Écrit `log+give` ou `endpoint:<service>+give`
/// ; jamais par défaut. `boot-image+give` (0.17.0, A1) : l'image avec
/// `DUPLICATE` et `TRANSFER`, pour en dériver la fenêtre d'un fichier
/// (`memory_derive`) et la donner à un enfant ou par message.
pub const CAP_GIVE: u8 = 1;
/// Drapeau d'une capacité du manifeste (0.14.0, proposition d'Ardoise) :
/// `receive+tag`. `init` donne au service, sur son **propre** point de
/// réception, `SEND`, `DUPLICATE` et `TRANSFER` en plus de `RECEIVE` :
/// il peut y étiqueter des poignées (`handle_duplicate` avec
/// `DUPLICATE_SET_TAG`), les donner, et les révoquer dans l'espace
/// `SERVER_TAG` (`endpoint_revoke`). Jamais `MANAGE`, jamais par défaut.
pub const CAP_TAG: u8 = 2;
/// Longueur maximale d'un nom de service.
pub const NAME_BYTES: usize = 15;
/// Longueur maximale d'une source (un nom d'entrée de l'image).
pub const SOURCE_BYTES: usize = 32;
/// Relances au plus dans une fenêtre.
pub const MAX_RESTARTS: u32 = 16;
/// Pages d'un processus neuf (répertoire, poignées, racine, vue isolée)
/// que le noyau exige au moins (`Kernel::min_process_quota`, 4 au plus).
pub const KERNEL_MIN_PAGES: u64 = 4;
/// Pages qu'`init` débite à tout service en plus de son binaire : pile de
/// 256 Kio (64 pages, le placement d'`init` lui-même,
/// `basalte_uspace::init_layout`), tampon de messages, bloc de départ
/// ([`start`]), et 8 pages de
/// tables de pages pour ces projections (une L3, deux L2, des L1 ; au
/// compte de l'enfant).
pub const SERVICE_FIXED_PAGES: u64 = 64 + 2 + 8;
/// Pages qu'`init` garde pour lui avant de partager le reste entre les
/// quotas `rest:` (ses tables de pages pour écrire les segments, les
/// `Endpoint`) ; un seizième de ce qui reste après les quotas fixes quand
/// c'est moins (petite machine : la marge entière prendrait aux services
/// ce dont `init` n'a pas besoin).
pub const INIT_MARGIN_PAGES: u64 = 256;
/// Code de sortie « définitif » (E7) : le service n'est pas relancé.
pub const EXIT_DEFINITIVE: u64 = 3;

/// Mot de départ d'un service (`rdi` de son fil initial ; `rsi` vaut 0
/// pour un fil créé par `thread_create`) : bits 0 à 15, relances déjà
/// faites (saturées à 65 535) ; bits 16 à 31, les 16 bits bas du mot de
/// départ d'`init` (fonctionnalités de test, protections actives) ;
/// bits 32 à 63, page du tampon de messages (adresse / 4096, 0 : aucun).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartWord {
    pub restarts: u64,
    pub init_word: u16,
    pub messages: u64,
}

impl StartWord {
    /// Le mot ; `None` si le tampon n'est pas aligné sur une page ou au-delà
    /// de 2⁴⁴.
    pub fn encode(&self) -> Option<u64> {
        if !self.messages.is_multiple_of(4096) || self.messages >> 44 != 0 {
            return None;
        }
        Some(
            self.restarts.min(0xFFFF)
                | u64::from(self.init_word) << 16
                | (self.messages >> 12) << 32,
        )
    }

    /// Lu dans `rdi`.
    pub fn decode(word: u64) -> Self {
        Self {
            restarts: word & 0xFFFF,
            init_word: (word >> 16) as u16,
            messages: (word >> 32) << 12,
        }
    }
}

/// Signature du format binaire.
pub const MAGIC: [u8; 8] = *b"BSLTMNFT";
/// Version du format binaire.
pub const VERSION: u32 = 2;
/// Taille de l'en-tête binaire.
pub const HEADER_BYTES: usize = 32;
/// Taille d'un enregistrement de service.
pub const RECORD_BYTES: usize = 96 + 8 * MAX_CAPS;
/// Taille maximale d'un manifeste binaire.
pub const MAX_BYTES: usize = HEADER_BYTES + MAX_SERVICES * RECORD_BYTES;

/// Bande d'ordonnancement d'un service (`priority`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Band {
    Kernel = 0,
    #[default]
    Service = 1,
    Session = 2,
    App = 3,
}

impl Band {
    fn from_u8(b: u8) -> Option<Self> {
        Some(match b {
            0 => Self::Kernel,
            1 => Self::Service,
            2 => Self::Session,
            3 => Self::App,
            _ => return None,
        })
    }
}

/// Quota d'un service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quota {
    /// Pages fixes.
    Pages(u64),
    /// Pourcentage (1 à 100) de ce qui reste au compte d'`init` après les
    /// quotas fixes et sa marge (K7, étape 3).
    Rest(u8),
}

/// Capacité déclarée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    /// `RECEIVE` (sans `MANAGE`) sur l'`Endpoint` du service, créée et
    /// gardée par `init`.
    Receive,
    /// `SEND` vers l'`Endpoint` du service d'indice donné, étiquette = le
    /// numéro du client (son indice).
    Endpoint(u8),
    /// `SEND` vers l'`Endpoint` de `devmgr` (indice donné), étiquette = le
    /// masque de classes (E6).
    Registry(u8, u32),
    /// Copie en lecture seule des tables ACPI (capacité 7, N10).
    Acpi,
    /// Racine des périphériques (2).
    DeviceRoot,
    /// Arène DMA (3).
    Dma,
    /// Racine des interruptions (5).
    IrqRoot,
    /// Tampon GOP (4).
    Framebuffer,
    /// Image de démarrage (6, E6).
    BootImage,
    /// Journal du noyau en lecture seule (8, 0.6.21).
    KernelLog,
    /// Plage contiguë de ports (premier, nombre), dérivée de la racine (9).
    Ports(u16, u16),
    /// Ligne ISA, réservée par `init` à partir de la racine (5).
    Irq(u8),
    /// Journal du service (0.7.13) : `WRITE` sur un journal au nom du
    /// service, créé par `init` à partir de la racine (10). Ses lignes
    /// entrent dans le journal du noyau, dans tout noyau.
    Log,
    /// Arrêt et redémarrage de la machine (0.7.14) : la capacité de
    /// départ d'indice 11, donnée avec `MANAGE` seul.
    Power,
    /// Copie en lecture seule des tables SMBIOS (0.9.0), pour un seul
    /// service du manifeste : elle porte des numéros de série.
    Smbios,
    /// Réglage de l'heure murale (0.20.0, demande K4) : la capacité de
    /// départ d'indice 13, donnée avec `MANAGE` seul. La lire ne demande
    /// aucune capacité.
    Clock,
    /// Une seule entrée de l'image de démarrage (0.29.0, demande de
    /// l'audit de l'assemblage) : `boot-entry:<nom>`. L'argument est
    /// l'empreinte du nom ([`entry_tag`]) ; `init` dérive de l'image la
    /// fenêtre des pages de cette entrée, en lecture seule, sans
    /// `DUPLICATE` ni `TRANSFER`, et en dit la longueur exacte au bloc de
    /// départ ([`start::Grant::bytes`]). Le service ne voit rien d'autre
    /// de l'image : ni sa table, ni les autres entrées. `+give` (0.37.0) :
    /// il peut aussi la lancer (`EXECUTE`) et la redonner. Pour un programme
    /// seulement : la construction de l'image et `init` refusent `+give` sur
    /// une entrée de données, qui peut porter un secret.
    BootEntry(u32),
    /// Relecture du journal du noyau (0.31.0) : `log-read`, la racine des
    /// journaux avec `READ` seul (`log_read`, curseur tenu par le lecteur,
    /// jamais `MANAGE` : aucun journal créé). Le journal porte tout ce
    /// qu'écrivent le noyau et les services : refusée à la bande `app`,
    /// jamais `+give`.
    LogRead,
    /// Statistiques du système (0.32.0) : `stats`, l'objet des statistiques
    /// avec `READ` seul (`stats_read` : temps des cœurs, mémoire, liste des
    /// processus avec leurs noms). Il révèle l'activité de toute la
    /// machine : refusée à la bande `app`, jamais `+give`.
    Stats,
    /// Indice d'un autre service, par son nom (0.37.0) : `peer:<nom>`. Aucune
    /// poignée ; un serveur sait ainsi quelle étiquette porte les appels de
    /// ce service ([`Cap::Endpoint`] : l'indice du client). Elle prouve d'où
    /// vient la poignée, pas qui appelle : avec `endpoint:<serveur>+give`,
    /// les programmes lancés par ce service la portent aussi, et une relance
    /// la garde. Refusé à un service visé par un `registry:`, dont
    /// l'étiquette est un masque de classes. L'argument est
    /// l'empreinte du nom ([`entry_tag`]), par laquelle
    /// [`start::StartBlock::peer`] le retrouve.
    Peer(u8, u32),
}

/// Empreinte d'un nom d'entrée de l'image ou de service (FNV-1a sur 32
/// bits), argument de [`Cap::BootEntry`] et de [`Cap::Peer`]. La construction de l'image refuse une entrée
/// déclarée qui n'y est pas, ou dont l'empreinte en désigne plusieurs ;
/// `init` refuse de même.
pub const fn entry_tag(name: &str) -> u32 {
    let b = name.as_bytes();
    let mut hash = 0x811C_9DC5u32;
    let mut i = 0;
    while i < b.len() {
        hash = (hash ^ b[i] as u32).wrapping_mul(0x0100_0193);
        i += 1;
    }
    hash
}

impl Cap {
    /// Indice de la capacité de départ nécessaire à ce don ou à cette dérivation.
    pub fn start_index(&self) -> Option<u32> {
        Some(match self {
            Self::DeviceRoot => 2,
            Self::Dma => 3,
            Self::Framebuffer => 4,
            Self::IrqRoot | Self::Irq(_) => 5,
            Self::BootImage | Self::BootEntry(_) => 6,
            Self::Acpi => 7,
            Self::KernelLog => 8,
            Self::Ports(..) => 9,
            Self::Log | Self::LogRead => 10,
            Self::Power => 11,
            Self::Smbios => 12,
            Self::Clock => 13,
            Self::Stats => 14,
            _ => return None,
        })
    }

    /// Genre qu'un manifeste peut rendre transmissible (`+give`) : un
    /// journal, un `SEND` vers un service, l'image de démarrage (0.17.0) ou
    /// une seule de ses entrées (0.37.0), en lecture seule par leur genre.
    /// Les capacités matérielles, les
    /// racines et les copies de tables ne le sont jamais.
    pub fn transmissible(&self) -> bool {
        matches!(
            self,
            Self::Log | Self::Endpoint(_) | Self::BootImage | Self::BootEntry(_)
        )
    }

    /// Genre refusé à un service de la bande `app`.
    pub fn privileged(&self) -> bool {
        // Le journal vient d'une racine, mais n'ouvre rien d'autre qu'une
        // ligne bornée sous le nom du service.
        self.start_index().is_some() && *self != Self::Log
    }

    pub(crate) fn encode(&self) -> [u8; 8] {
        let (kind, target, arg) = match *self {
            Self::Receive => (1, 0, 0),
            Self::Endpoint(t) => (2, t, 0),
            Self::Registry(t, c) => (3, t, c),
            Self::Acpi => (4, 0, 0),
            Self::DeviceRoot => (5, 0, 0),
            Self::Dma => (6, 0, 0),
            Self::IrqRoot => (7, 0, 0),
            Self::Framebuffer => (8, 0, 0),
            Self::BootImage => (9, 0, 0),
            Self::KernelLog => (10, 0, 0),
            Self::Ports(first, count) => (11, 0, u32::from(first) | u32::from(count) << 16),
            Self::Irq(irq) => (12, irq, 0),
            Self::Log => (LOG_KIND, 0, 0),
            Self::Power => (14, 0, 0),
            Self::Smbios => (15, 0, 0),
            Self::Clock => (16, 0, 0),
            Self::BootEntry(tag) => (BOOT_ENTRY_KIND, 0, tag),
            Self::LogRead => (18, 0, 0),
            Self::Stats => (19, 0, 0),
            Self::Peer(t, tag) => (20, t, tag),
        };
        let mut b = [0; 8];
        b[0] = kind;
        b[1] = target;
        b[4..8].copy_from_slice(&arg.to_le_bytes());
        b
    }

    pub(crate) fn decode(b: &[u8]) -> Option<Self> {
        let (target, arg) = (b[1], u32_at(b, 4));
        let plain = target == 0 && arg == 0 && b[2] == 0 && b[3] == 0;
        Some(match b[0] {
            1 if plain => Self::Receive,
            2 if arg == 0 && b[2] == 0 && b[3] == 0 => Self::Endpoint(target),
            3 if b[2] == 0 && b[3] == 0 => Self::Registry(target, arg),
            4 if plain => Self::Acpi,
            5 if plain => Self::DeviceRoot,
            6 if plain => Self::Dma,
            7 if plain => Self::IrqRoot,
            8 if plain => Self::Framebuffer,
            9 if plain => Self::BootImage,
            10 if plain => Self::KernelLog,
            11 if b[1..4] == [0; 3] => Self::Ports(arg as u16, (arg >> 16) as u16),
            12 if b[2..4] == [0; 2] && arg == 0 => Self::Irq(target),
            13 if plain => Self::Log,
            14 if plain => Self::Power,
            15 if plain => Self::Smbios,
            16 if plain => Self::Clock,
            BOOT_ENTRY_KIND if target == 0 && b[2] == 0 && b[3] == 0 => Self::BootEntry(arg),
            18 if plain => Self::LogRead,
            19 if plain => Self::Stats,
            20 if b[2] == 0 && b[3] == 0 => Self::Peer(target, arg),
            _ => return None,
        })
    }
}

/// Genre `log` dans la forme binaire.
const LOG_KIND: u8 = 13;
/// Genre `boot-entry:` dans la forme binaire (0.29.0).
const BOOT_ENTRY_KIND: u8 = 17;

/// Politique de relance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    /// Jamais relancé.
    Never,
    /// Au plus `count` relances dans toute fenêtre de `window_ns`.
    Window { count: u32, window_ns: u64 },
}

/// Un service du manifeste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Service {
    name: [u8; NAME_BYTES],
    name_len: u8,
    source: [u8; SOURCE_BYTES],
    source_len: u8,
    /// Indices des services qu'il suit.
    pub after: u64,
    caps: [Cap; MAX_CAPS],
    cap_count: u8,
    /// Drapeaux de `caps[j]` ([`CAP_GIVE`], [`CAP_TAG`]).
    flags: [u8; MAX_CAPS],
    /// Débit accordé à son journal, octets par seconde (0 : le défaut).
    log_rate: u32,
    pub quota: Quota,
    pub band: Band,
    /// (temps, période) en ns.
    pub budget: Option<(u64, u64)>,
    pub restart: Restart,
    /// `role = check` : un test.
    pub check: bool,
}

impl Service {
    const EMPTY: Self = Self {
        name: [0; NAME_BYTES],
        name_len: 0,
        source: [0; SOURCE_BYTES],
        source_len: 0,
        after: 0,
        caps: [Cap::Receive; MAX_CAPS],
        cap_count: 0,
        flags: [0; MAX_CAPS],
        log_rate: 0,
        quota: Quota::Pages(0),
        band: Band::Service,
        budget: None,
        restart: Restart::Never,
        check: false,
    };

    /// Nom du service.
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("?")
    }

    /// Nom de l'entrée de l'image de démarrage.
    pub fn source(&self) -> &str {
        core::str::from_utf8(&self.source[..self.source_len as usize]).unwrap_or("?")
    }

    /// Capacités déclarées, dans l'ordre écrit.
    pub fn caps(&self) -> &[Cap] {
        &self.caps[..self.cap_count as usize]
    }

    /// Vrai si le manifeste rend `cap` transmissible (`+give`) : `init` la
    /// donne alors avec `DUPLICATE`.
    pub fn gives(&self, cap: Cap) -> bool {
        self.flags_of(cap) & CAP_GIVE != 0
    }

    /// Vrai si le manifeste déclare `receive+tag` : `init` donne alors
    /// au service de quoi étiqueter des poignées sur son point de
    /// réception ([`CAP_TAG`]).
    pub fn tags(&self) -> bool {
        self.flags_of(Cap::Receive) & CAP_TAG != 0
    }

    /// Débit accordé au journal du service (`log:rate=…`, 0.14.0, A23), en
    /// octets par seconde ; 0 : le défaut du noyau (`LOG_BYTES_PER_SECOND`).
    pub fn log_rate(&self) -> u64 {
        u64::from(self.log_rate)
    }

    fn flags_of(&self, cap: Cap) -> u8 {
        self.caps()
            .iter()
            .position(|c| *c == cap)
            .map_or(0, |j| self.flags[j])
    }

    /// Vrai si le service reçoit sur sa propre `Endpoint`.
    pub fn receives(&self) -> bool {
        self.caps().contains(&Cap::Receive)
    }

    /// Indices des capacités reçues : `receive` d'abord (2), puis `caps`
    /// dans l'ordre écrit ; rend (genre, indice).
    pub fn indices(&self) -> impl Iterator<Item = (Cap, u32)> + '_ {
        let receive = self.receives();
        let first = receive.then_some((Cap::Receive, 2));
        let rest = self
            .caps()
            .iter()
            .filter(|c| **c != Cap::Receive)
            .enumerate()
            .map(move |(i, c)| (*c, 2 + u32::from(receive) + i as u32));
        first.into_iter().chain(rest)
    }

    fn set_name(&mut self, name: &str) -> bool {
        if !valid_name(name) {
            return false;
        }
        self.name[..name.len()].copy_from_slice(name.as_bytes());
        self.name_len = name.len() as u8;
        true
    }

    fn set_source(&mut self, source: &str) -> bool {
        if !valid_source(source) {
            return false;
        }
        self.source = [0; SOURCE_BYTES];
        self.source[..source.len()].copy_from_slice(source.as_bytes());
        self.source_len = source.len() as u8;
        true
    }

    fn push_cap(&mut self, cap: Cap) -> bool {
        if self.cap_count as usize >= MAX_CAPS {
            return false;
        }
        self.caps[self.cap_count as usize] = cap;
        self.cap_count += 1;
        true
    }

    /// Débit du journal : 0, ou de `LOG_BYTES_PER_SECOND` à
    /// `LOG_RATE_MAX` ; `false` hors de là.
    fn set_log_rate(&mut self, rate: u64) -> bool {
        let ok = rate == 0
            || (basalte_abi::LOG_BYTES_PER_SECOND..=basalte_abi::LOG_RATE_MAX).contains(&rate);
        if ok {
            self.log_rate = rate as u32;
        }
        ok
    }

    /// Ajoute `cap` avec ses drapeaux ; `false` pour un drapeau inconnu ou
    /// refusé à ce genre (`+give` : `log`, `endpoint:`, `boot-image`,
    /// `boot-entry:` ; `+tag` : `receive`), ou si la liste est pleine.
    fn push_cap_flags(&mut self, cap: Cap, flags: u8) -> bool {
        let allowed = match cap {
            c if c.transmissible() => CAP_GIVE,
            Cap::Receive => CAP_TAG,
            _ => 0,
        };
        if flags & !allowed != 0 {
            return false;
        }
        let j = usize::from(self.cap_count);
        if !self.push_cap(cap) {
            return false;
        }
        self.flags[j] = flags;
        true
    }
}

/// Nom de service : 1 à 15 caractères parmi `a-z`, `0-9`, `-`, une lettre
/// d'abord ; `system` est réservé.
pub fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= NAME_BYTES
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && name != "system"
}

/// Source : 1 à 32 octets ASCII imprimables sans espace (nom d'entrée de
/// `basalte-bootimg`).
pub fn valid_source(source: &str) -> bool {
    let b = source.as_bytes();
    !b.is_empty() && b.len() <= SOURCE_BYTES && b.iter().all(|c| c.is_ascii_graphic())
}

/// Pages du binaire d'une source de l'image (`None` : absente), donné à
/// [`Manifest::validate`] par la construction.
pub type SourcePages<'a> = &'a dyn Fn(&str) -> Option<u64>;

/// Erreur de construction (ou de lecture) d'un manifeste, nommée : `xtask`
/// arrête la construction avec son texte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildError {
    /// Ligne illisible (ni section, ni `clé = valeur`, ni commentaire).
    Syntax { line: usize },
    /// Clé inconnue.
    UnknownKey { line: usize },
    /// Clé donnée deux fois dans une section.
    DuplicateKey { line: usize },
    /// Valeur illisible pour sa clé.
    BadValue { line: usize },
    /// Nom de section invalide ou donné deux fois.
    BadSection { line: usize },
    /// Clé hors de toute section.
    OutsideSection { line: usize },
    /// Genre de capacité inconnu.
    UnknownCap { line: usize },
    /// Service inconnu dans `after`, `endpoint:` ou `registry:`.
    UnknownService { line: usize },
    /// `[system] reserve` absente.
    NoReserve,
    /// Service `index` sans `source`.
    NoSource { index: usize },
    /// Source absente de l'image.
    SourceAbsent { index: usize },
    /// Service sans `restart`.
    NoRestart { index: usize },
    /// Service sans `quota`.
    NoQuota { index: usize },
    /// Cycle dans `after`.
    Cycle,
    /// Plus de [`MAX_SERVICES`] services.
    TooManyServices,
    /// Plus de [`MAX_CAPS`] capacités, ou une capacité deux fois.
    TooManyCaps { index: usize },
    /// Quota sous le minimum du noyau (4 pages + binaire + pile et tampon).
    QuotaTooSmall { index: usize },
    /// Somme des quotas fixes au-delà de `[system] reserve`.
    ReserveExceeded,
    /// Somme des pourcentages `rest:` au-delà de 100.
    RestOver100,
    /// Capacité matérielle, image ou tables pour la bande `app`.
    PrivilegedForApp { index: usize },
    /// `smbios` déclarée par un second service : un seul la reçoit.
    SmbiosShared { index: usize },
    /// `endpoint:` vers un service qui ne reçoit pas (`receive`), ou vers
    /// soi-même.
    NotAServer { index: usize },
    /// `peer:` (0.37.0) chez un service que vise un `registry:` : le masque
    /// de classes, étiquette de ce client, peut valoir un indice.
    PeerOfRegistry { index: usize },
    /// Plus de [`MAX_RESTARTS`] relances, ou fenêtre nulle.
    BadRestart { index: usize },
    /// Budget hors des bornes du noyau (période de 100 ms à 10 s, temps de
    /// 10 ms à 64 périodes).
    BadBudget { index: usize },
    /// Manifeste binaire malformé (`read`).
    Malformed,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Syntax { line } => write!(f, "line {line}: syntax error"),
            Self::UnknownKey { line } => write!(f, "line {line}: unknown key"),
            Self::DuplicateKey { line } => write!(f, "line {line}: key given twice"),
            Self::BadValue { line } => write!(f, "line {line}: bad value"),
            Self::BadSection { line } => write!(f, "line {line}: bad or repeated section"),
            Self::OutsideSection { line } => write!(f, "line {line}: key outside a section"),
            Self::UnknownCap { line } => write!(f, "line {line}: unknown capability kind"),
            Self::UnknownService { line } => write!(f, "line {line}: unknown service"),
            Self::NoReserve => f.write_str("no [system] reserve"),
            Self::NoSource { index } => write!(f, "service {index}: no source"),
            Self::SourceAbsent { index } => {
                write!(f, "service {index}: source absent from the boot image")
            }
            Self::NoRestart { index } => write!(f, "service {index}: no restart policy"),
            Self::NoQuota { index } => write!(f, "service {index}: no quota"),
            Self::Cycle => f.write_str("cycle in after"),
            Self::TooManyServices => write!(f, "more than {MAX_SERVICES} services"),
            Self::TooManyCaps { index } => {
                write!(f, "service {index}: too many or repeated capabilities")
            }
            Self::QuotaTooSmall { index } => {
                write!(f, "service {index}: quota below the kernel minimum")
            }
            Self::ReserveExceeded => f.write_str("fixed quotas exceed [system] reserve"),
            Self::RestOver100 => f.write_str("rest quotas exceed 100%"),
            Self::PrivilegedForApp { index } => {
                write!(f, "service {index}: privileged capability for the app band")
            }
            Self::SmbiosShared { index } => {
                write!(
                    f,
                    "service {index}: smbios already given to another service"
                )
            }
            Self::NotAServer { index } => write!(
                f,
                "service {index}: endpoint of a service that does not receive"
            ),
            Self::PeerOfRegistry { index } => write!(
                f,
                "service {index}: peer index ambiguous with the class mask of a registry client"
            ),
            Self::BadRestart { index } => write!(f, "service {index}: bad restart policy"),
            Self::BadBudget { index } => {
                write!(f, "service {index}: budget out of the kernel bounds")
            }
            Self::Malformed => f.write_str("malformed manifest"),
        }
    }
}

/// Bornes du budget de processeur (`process_set_budget`, jalon 1.5).
const PERIOD_NS: core::ops::RangeInclusive<u64> = 100_000_000..=10_000_000_000;
const MIN_BUDGET_NS: u64 = 10_000_000;

/// Un manifeste : réserve et services dans l'ordre de lancement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Manifest {
    /// `[system] reserve`, en pages : borne de la somme des quotas fixes.
    pub reserve: u64,
    services: [Service; MAX_SERVICES],
    count: usize,
}

impl Manifest {
    /// Manifeste vide.
    pub const EMPTY: Self = Self {
        reserve: 0,
        services: [Service::EMPTY; MAX_SERVICES],
        count: 0,
    };

    /// Services, dans l'ordre de lancement.
    pub fn services(&self) -> &[Service] {
        &self.services[..self.count]
    }

    /// Indice du service `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.services().iter().position(|s| s.name() == name)
    }

    /// Masque des services de rôle `check`.
    pub fn checks(&self) -> u64 {
        mask(self.services().iter().map(|s| s.check))
    }

    /// Masque des services qu'une politique permet de relancer.
    pub fn restartable(&self) -> u64 {
        mask(
            self.services()
                .iter()
                .map(|s| !s.check && s.restart != Restart::Never),
        )
    }

    /// Capacités de départ (masque des indices 2 à 9) qu'`init` doit
    /// garder pour relancer les services de `alive` (V2) : celles qu'ils
    /// déclarent, et l'image de démarrage (6), d'où il recharge leur
    /// binaire, tant qu'il y en a un.
    pub fn start_caps_needed(&self, alive: u64) -> u16 {
        let mut keep = 0u16;
        for (i, s) in self.services().iter().enumerate() {
            if alive & (1 << i) == 0 {
                continue;
            }
            keep |= 1 << 6;
            for c in s.caps() {
                if let Some(at) = c.start_index() {
                    keep |= 1 << at;
                }
            }
        }
        keep
    }

    /// Pages de chaque quota `rest:` (dans l'ordre des services, 0 pour un
    /// quota fixe), d'après le compte d'`init` `account` au lancement :
    /// `account` moins les quotas fixes et la marge d'`init`
    /// ([`INIT_MARGIN_PAGES`], ou un seizième du reste s'il est plus
    /// petit), partagé selon les pourcentages.
    pub fn rest_pages(&self, account: u64) -> [u64; MAX_SERVICES] {
        // Somme saturée, comme dans `validate` (relecture de 0.6.2 à
        // 0.6.9, m2) : `read` accepte des quotas dont la somme dépasse
        // 2^64 ; elle paniquait ici en développement et bouclait en
        // profil optimisé, les parts calculées sur un total faux.
        let fixed = self.services().iter().fold(0u64, |sum, s| match s.quota {
            Quota::Pages(p) => sum.saturating_add(p),
            Quota::Rest(_) => sum,
        });
        let left = account.saturating_sub(fixed);
        let left = left - INIT_MARGIN_PAGES.min(left / 16);
        let mut out = [0; MAX_SERVICES];
        for (i, s) in self.services().iter().enumerate() {
            if let Quota::Rest(pct) = s.quota {
                out[i] = (u128::from(left) * u128::from(pct) / 100) as u64;
            }
        }
        out
    }

    /// Valide le manifeste : ce que le binaire doit tenir (ordre de
    /// lancement, cibles, bornes) et, si `source_pages` est donné (à la
    /// construction), les sources dans l'image et les quotas minimaux
    /// (`source_pages(source)` : pages du binaire, `None` s'il est absent).
    pub fn validate(&self, source_pages: Option<SourcePages<'_>>) -> Result<(), BuildError> {
        if self.count > MAX_SERVICES {
            return Err(BuildError::TooManyServices);
        }
        let mut fixed = 0u64;
        let mut rest = 0u32;
        let mut smbios_given = false;
        for (index, s) in self.services().iter().enumerate() {
            if !valid_name(s.name()) || self.find(s.name()) != Some(index) {
                return Err(BuildError::Malformed);
            }
            if s.source_len == 0 {
                return Err(BuildError::NoSource { index });
            }
            if s.after >> index != 0 {
                // Un service ne suit que des services lancés avant lui.
                return Err(BuildError::Cycle);
            }
            let caps = s.caps();
            for (i, c) in caps.iter().enumerate() {
                if caps[..i].contains(c) {
                    return Err(BuildError::TooManyCaps { index });
                }
                match *c {
                    // Un autre service, celui du nom ; une empreinte
                    // partagée par deux pairs serait ambiguë.
                    Cap::Peer(t, tag)
                        if usize::from(t) == index
                            || self
                                .services()
                                .get(usize::from(t))
                                .is_none_or(|p| entry_tag(p.name()) != tag)
                            || caps[..i]
                                .iter()
                                .any(|c| matches!(c, Cap::Peer(_, other) if *other == tag)) =>
                    {
                        return Err(BuildError::Malformed);
                    }
                    Cap::Ports(first, count)
                        if count == 0 || first.checked_add(count - 1).is_none() =>
                    {
                        return Err(BuildError::Malformed);
                    }
                    Cap::Irq(0 | 2 | 16..) => return Err(BuildError::Malformed),
                    _ => {}
                }
                if s.band == Band::App && c.privileged() {
                    return Err(BuildError::PrivilegedForApp { index });
                }
                if *c == Cap::Smbios && core::mem::replace(&mut smbios_given, true) {
                    return Err(BuildError::SmbiosShared { index });
                }
                if let Cap::Endpoint(t) | Cap::Registry(t, _) = *c {
                    let t = usize::from(t);
                    if t == index || t >= self.count || !self.services[t].receives() {
                        return Err(BuildError::NotAServer { index });
                    }
                }
            }
            let by_class = |c: &Cap| matches!(c, Cap::Registry(t, _) if usize::from(*t) == index);
            if caps.iter().any(|c| matches!(c, Cap::Peer(..)))
                && self
                    .services()
                    .iter()
                    .any(|s| s.caps().iter().any(by_class))
            {
                return Err(BuildError::PeerOfRegistry { index });
            }
            match s.restart {
                Restart::Never => {}
                Restart::Window { count, window_ns } => {
                    if count == 0 || count > MAX_RESTARTS || window_ns == 0 {
                        return Err(BuildError::BadRestart { index });
                    }
                }
            }
            if let Some((time, period)) = s.budget
                && (!PERIOD_NS.contains(&period)
                    || time < MIN_BUDGET_NS
                    || time > period.saturating_mul(64))
            {
                return Err(BuildError::BadBudget { index });
            }
            match s.quota {
                Quota::Pages(p) => {
                    fixed = fixed.saturating_add(p);
                    if let Some(pages) = source_pages {
                        let binary = pages(s.source()).ok_or(BuildError::SourceAbsent { index })?;
                        if p < KERNEL_MIN_PAGES + SERVICE_FIXED_PAGES + binary {
                            return Err(BuildError::QuotaTooSmall { index });
                        }
                    }
                }
                Quota::Rest(pct) => {
                    if pct == 0 || pct > 100 {
                        return Err(BuildError::Malformed);
                    }
                    rest += u32::from(pct);
                    if let Some(pages) = source_pages {
                        pages(s.source()).ok_or(BuildError::SourceAbsent { index })?;
                    }
                }
            }
        }
        if fixed > self.reserve {
            return Err(BuildError::ReserveExceeded);
        }
        if rest > 100 {
            return Err(BuildError::RestOver100);
        }
        Ok(())
    }

    /// Écrit le manifeste dans `out` ; rend la longueur écrite. `None` si
    /// `out` est trop court.
    pub fn write(&self, out: &mut [u8]) -> Option<usize> {
        let len = HEADER_BYTES + self.count * RECORD_BYTES;
        let out = out.get_mut(..len)?;
        out.fill(0);
        out[..8].copy_from_slice(&MAGIC);
        out[8..12].copy_from_slice(&VERSION.to_le_bytes());
        out[12..16].copy_from_slice(&(self.count as u32).to_le_bytes());
        out[16..24].copy_from_slice(&self.reserve.to_le_bytes());
        for (i, s) in self.services().iter().enumerate() {
            let r = &mut out[HEADER_BYTES + i * RECORD_BYTES..][..RECORD_BYTES];
            r[..s.name_len as usize].copy_from_slice(&s.name[..s.name_len as usize]);
            r[16..16 + s.source_len as usize].copy_from_slice(&s.source[..s.source_len as usize]);
            r[48..56].copy_from_slice(&s.after.to_le_bytes());
            let quota = match s.quota {
                Quota::Pages(p) => p,
                Quota::Rest(pct) => 1 << 63 | u64::from(pct),
            };
            r[56..64].copy_from_slice(&quota.to_le_bytes());
            r[64] = s.band as u8;
            r[65] = u8::from(s.check);
            r[66] = s.cap_count;
            if let Restart::Window { count, window_ns } = s.restart {
                r[67] = 1;
                r[68..72].copy_from_slice(&count.to_le_bytes());
                r[72..80].copy_from_slice(&window_ns.to_le_bytes());
            }
            let (time, period) = s.budget.unwrap_or((0, 0));
            r[80..88].copy_from_slice(&time.to_le_bytes());
            r[88..96].copy_from_slice(&period.to_le_bytes());
            for (j, c) in s.caps().iter().enumerate() {
                let mut b = c.encode();
                b[2] = s.flags[j];
                if *c == Cap::Log {
                    b[4..8].copy_from_slice(&s.log_rate.to_le_bytes());
                }
                r[96 + 8 * j..104 + 8 * j].copy_from_slice(&b);
            }
        }
        Some(len)
    }

    /// Lit et valide un manifeste binaire (`init`) : en-tête, version,
    /// longueur exacte, chaque champ, puis [`Manifest::validate`] sans
    /// l'image. Jamais de panique : [`BuildError::Malformed`] ou l'erreur
    /// de validation.
    pub fn read(bytes: &[u8]) -> Result<Self, BuildError> {
        let bad = BuildError::Malformed;
        let header = bytes.get(..HEADER_BYTES).ok_or(bad)?;
        if header[..8] != MAGIC || u32_at(header, 8) != VERSION || header[24..32] != [0; 8] {
            return Err(bad);
        }
        let count = u32_at(header, 12) as usize;
        if count > MAX_SERVICES || bytes.len() != HEADER_BYTES + count * RECORD_BYTES {
            return Err(bad);
        }
        let mut m = Self::EMPTY;
        m.reserve = u64_at(header, 16);
        m.count = count;
        for i in 0..count {
            let r = &bytes[HEADER_BYTES + i * RECORD_BYTES..][..RECORD_BYTES];
            let s = &mut m.services[i];
            let name = field_str(&r[..16]).ok_or(bad)?;
            let source = field_str(&r[16..48]).ok_or(bad)?;
            if !s.set_name(name) || !s.set_source(source) {
                return Err(bad);
            }
            s.after = u64_at(r, 48);
            let quota = u64_at(r, 56);
            s.quota = if quota >> 63 == 1 {
                let pct = quota & !(1 << 63);
                if pct > 100 {
                    return Err(bad);
                }
                Quota::Rest(pct as u8)
            } else {
                Quota::Pages(quota)
            };
            s.band = Band::from_u8(r[64]).ok_or(bad)?;
            s.check = match r[65] {
                0 => false,
                1 => true,
                _ => return Err(bad),
            };
            let caps = usize::from(r[66]);
            if caps > MAX_CAPS {
                return Err(bad);
            }
            s.restart = match r[67] {
                0 if r[68..80] == [0; 12] => Restart::Never,
                1 => Restart::Window {
                    count: u32_at(r, 68),
                    window_ns: u64_at(r, 72),
                },
                _ => return Err(bad),
            };
            s.budget = match (u64_at(r, 80), u64_at(r, 88)) {
                (0, 0) => None,
                pair => Some(pair),
            };
            for j in 0..MAX_CAPS {
                let c = &r[96 + 8 * j..104 + 8 * j];
                if j < caps {
                    let flags = c[2];
                    let mut plain = [0; 8];
                    plain.copy_from_slice(c);
                    plain[2] = 0;
                    let rate = if plain[0] == LOG_KIND {
                        plain[4..8].fill(0);
                        u32_at(c, 4)
                    } else {
                        0
                    };
                    let cap = Cap::decode(&plain).ok_or(bad)?;
                    if !s.push_cap_flags(cap, flags)
                        || (cap == Cap::Log && !s.set_log_rate(u64::from(rate)))
                    {
                        return Err(bad);
                    }
                } else if c != [0; 8] {
                    return Err(bad);
                }
            }
        }
        m.validate(None)?;
        Ok(m)
    }
}

/// Masque des indices où `bits` est vrai.
fn mask(bits: impl Iterator<Item = bool>) -> u64 {
    bits.enumerate()
        .filter(|(_, b)| *b)
        .fold(0, |m, (i, _)| m | 1 << i)
}

/// Texte d'un champ complété de zéros : octets avant le premier zéro,
/// zéros seulement après.
fn field_str(field: &[u8]) -> Option<&str> {
    let len = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    if field[len..].iter().any(|b| *b != 0) {
        return None;
    }
    core::str::from_utf8(&field[..len]).ok()
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut a = [0; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

/// Fenêtre glissante de la politique `restart = n/durée` : au plus `n`
/// relances dans toute fenêtre de `durée` ; la suivante est refusée, puis
/// permise de nouveau quand la plus ancienne en est sortie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RestartWindow {
    times: [u64; MAX_RESTARTS as usize],
    len: usize,
}

impl RestartWindow {
    /// Aucune relance encore.
    pub const EMPTY: Self = Self {
        times: [0; MAX_RESTARTS as usize],
        len: 0,
    };

    /// Relance permise à l'instant `now` (ns monotones, croissant) selon
    /// `policy` ? Si oui, elle est comptée.
    pub fn allow(&mut self, policy: Restart, now: u64) -> bool {
        let Restart::Window { count, window_ns } = policy else {
            return false;
        };
        // Relances encore dans la fenêtre `(now - window_ns, now]`.
        let mut kept = 0;
        for i in 0..self.len {
            if now.saturating_sub(self.times[i]) < window_ns {
                self.times[kept] = self.times[i];
                kept += 1;
            }
        }
        self.len = kept;
        let count = (count.min(MAX_RESTARTS)) as usize;
        if self.len >= count {
            return false;
        }
        self.times[self.len] = now;
        self.len += 1;
        true
    }

    /// Relances comptées dans la fenêtre au dernier appel.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Aucune relance comptée.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}
