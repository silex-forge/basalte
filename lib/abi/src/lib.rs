//! Interface binaire entre le noyau Basalte et l'espace utilisateur : les
//! nombres figés pour toute l'étape 1 — numéros d'appel système, codes
//! d'erreur, types d'objets, droits, encodage des poignées, mot `info` et
//! tampon des messages, indices des capacités de départ d'`init`, codes de
//! sortie réservés, bornes de l'espace utilisateur. Table de référence :
//! conception d'ensemble, 4.2 et 4.4.
//!
//! Partagée par le noyau et par l'espace utilisateur (`rt`) : un seul
//! endroit pour chaque nombre. Un appel retiré laisse son numéro vide.
#![no_std]
#![forbid(unsafe_code)]

use core::ops::{BitAnd, BitOr};

/// Révision de l'interface binaire (0.6.26). Elle n'augmente que par une
/// **rupture** : un numéro d'appel, un code d'erreur, un type, un bit de
/// droit, un indice de départ, une disposition de structure ou une
/// convention d'appel qui change de sens ou disparaît. Un **ajout**
/// (nouvel appel à un numéro libre, nouvelle constante, nouvel indice de
/// départ) la laisse : un programme construit contre une révision plus
/// ancienne du dépôt tourne sur un noyau plus récent de même
/// `ABI_REVISION`. Un dépôt qui consomme cette crate l'épingle par
/// révision git avec `basalte-sys` à la même révision, et lit cette
/// constante pour savoir si une mise à jour demande de relire son code
/// (manuel du développeur, « Consommer l'interface depuis un autre
/// dépôt »). Le noyau ne l'expose pas encore à l'exécution : rien ne refuse
/// un programme d'une autre révision.
///
/// - 2 (0.37.0) : `memory_derive` avec 0 depuis une plage de périphérique en
///   écriture combinée rend de l'écriture combinée, au lieu de sans cache ;
///   `WC` depuis une plage sans cache est refusé.
pub const ABI_REVISION: u32 = 2;

/// Code de retour d'un appel réussi (`rax` = 0).
pub const SUCCESS: u64 = 0;

/// Erreur d'un appel système, rendue dans `rax`. Le noyau ne panique
/// jamais sur une valeur venue d'un processus : toute erreur est l'une de
/// celles-ci. Le succès (code 0, [`SUCCESS`]) n'en est pas une : un appel
/// rend `Result<_, Error>`.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Indice nul ou hors table, génération périmée, case vide (fermée,
    /// détruite, révoquée).
    InvalidHandle = 1,
    /// La poignée ne désigne pas le type attendu.
    WrongType = 2,
    /// Droit manquant, droit demandé au-delà de ceux de la source, bande
    /// ou masque trop larges, plage exclue de la racine des périphériques.
    AccessDenied = 3,
    /// Valeur hors bornes, bit réservé non nul, adresse non alignée ou non
    /// canonique.
    InvalidArgument = 4,
    /// Pointeur utilisateur hors de l'espace utilisateur ou non projeté.
    BadAddress = 5,
    /// Le compte n'a plus de pages.
    QuotaExceeded = 6,
    /// Le noyau manque de trames malgré le quota (invariant global violé :
    /// ne devrait jamais arriver).
    OutOfMemory = 7,
    /// Échéance atteinte.
    TimedOut = 8,
    /// L'appel ne recevra jamais de réponse ; ou (depuis 0.10.2) la
    /// `Memory` vient d'un processus mourant ou mort : rien de neuf ne
    /// l'atteint (projection, dérivation, double, envoi).
    PeerClosed = 9,
    /// Échéance nulle et rien à rendre ; `futex_wait` dont le mot a changé.
    WouldBlock = 10,
    /// État qui ne permet pas l'opération (processus déjà démarré…).
    BadState = 11,
    /// 32 767 poignées atteintes.
    TableFull = 12,
    /// Possibilité absente de ce jalon ou de cette machine.
    NotSupported = 13,
    /// Déjà lié, chevauchement de projections.
    Busy = 14,
    /// Plus de vecteur d'interruption libre.
    Exhausted = 15,
    /// Numéro d'appel inconnu.
    UnknownSyscall = 16,
}

impl Error {
    /// Code rendu dans `rax`.
    pub const fn code(self) -> u64 {
        self as u64
    }

    /// Erreur de code `code` ; `None` pour 0 (succès) et tout code inconnu.
    pub const fn from_code(code: u64) -> Option<Self> {
        Some(match code {
            1 => Self::InvalidHandle,
            2 => Self::WrongType,
            3 => Self::AccessDenied,
            4 => Self::InvalidArgument,
            5 => Self::BadAddress,
            6 => Self::QuotaExceeded,
            7 => Self::OutOfMemory,
            8 => Self::TimedOut,
            9 => Self::PeerClosed,
            10 => Self::WouldBlock,
            11 => Self::BadState,
            12 => Self::TableFull,
            13 => Self::NotSupported,
            14 => Self::Busy,
            15 => Self::Exhausted,
            16 => Self::UnknownSyscall,
            _ => return None,
        })
    }
}

/// Déclare l'énumération des appels système, leurs numéros et leurs noms.
macro_rules! syscalls {
    ($($variant:ident = $number:literal, $name:literal, $dev:literal;)*) => {
        /// Appel système, par son numéro (`rax`). Table complète, avec les
        /// registres et les droits exigés : conception d'ensemble, 4.4.
        #[repr(u64)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Syscall {
            $(
                #[doc = $name]
                $variant = $number,
            )*
        }

        impl Syscall {
            /// Tous les appels, par numéro croissant.
            pub const ALL: &'static [Syscall] = &[$(Syscall::$variant),*];

            /// Appel de numéro `number` ; `None` pour un numéro vide.
            pub const fn from_number(number: u64) -> Option<Self> {
                match number {
                    $($number => Some(Self::$variant),)*
                    _ => None,
                }
            }

            /// Numéro de l'appel (`rax`).
            pub const fn number(self) -> u64 {
                self as u64
            }

            /// Nom de l'appel, tel que la documentation le donne.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }

            /// Vrai pour un appel de développement (fonctionnalité
            /// `debug-syscalls`), absent d'une version livrée.
            pub const fn development_only(self) -> bool {
                match self {
                    $(Self::$variant => $dev,)*
                }
            }
        }
    };
}

syscalls! {
    HandleClose = 1, "handle_close", false;
    HandleDuplicate = 2, "handle_duplicate", false;
    HandleInfo = 3, "handle_info", false;
    ObjectDestroy = 4, "object_destroy", false;
    MemoryRevoke = 5, "memory_revoke", false;
    DmaConfined = 6, "dma_confined", false;
    MemoryCreate = 10, "memory_create", false;
    MemoryDerive = 11, "memory_derive", false;
    MemoryMap = 12, "memory_map", false;
    MemoryUnmap = 13, "memory_unmap", false;
    MemoryProtect = 14, "memory_protect", false;
    MemoryPhysical = 15, "memory_physical", false;
    MemoryAttach = 16, "memory_attach", false;
    MemoryCreateDma = 17, "memory_create_dma", false;
    MemoryPin = 18, "memory_pin", false;
    MemoryPinPage = 19, "memory_pin_page", false;
    ProcessCreate = 20, "process_create", false;
    ProcessGrant = 21, "process_grant", false;
    ProcessStart = 22, "process_start", false;
    ProcessExit = 23, "process_exit", false;
    ProcessKill = 24, "process_kill", false;
    ProcessStatus = 25, "process_status", false;
    ProcessSetBudget = 26, "process_set_budget", false;
    ProcessSetCpus = 27, "process_set_cpus", false;
    ThreadCreate = 28, "thread_create", false;
    ThreadSetTls = 29, "thread_set_tls", false;
    ThreadExit = 30, "thread_exit", false;
    ThreadYield = 31, "thread_yield", false;
    ThreadSetFaultHandler = 32, "thread_set_fault_handler", false;
    EndpointCreate = 40, "endpoint_create", false;
    EndpointRevoke = 41, "endpoint_revoke", false;
    Call = 42, "call", false;
    Receive = 43, "receive", false;
    Reply = 44, "reply", false;
    ReplyReceive = 45, "reply_receive", false;
    NotificationCreate = 50, "notification_create", false;
    NotificationBind = 51, "notification_bind", false;
    Notify = 52, "notify", false;
    Wait = 53, "wait", false;
    FutexWait = 55, "futex_wait", false;
    FutexWake = 56, "futex_wake", false;
    InterruptCreate = 60, "interrupt_create", false;
    InterruptBind = 61, "interrupt_bind", false;
    InterruptAck = 62, "interrupt_ack", false;
    InterruptMsiMessage = 63, "interrupt_msi_message", false;
    InterruptCreateLine = 64, "interrupt_create_line", false;
    IoPortsDerive = 65, "ioports_derive", false;
    IoPortsRead = 66, "ioports_read", false;
    IoPortsWrite = 67, "ioports_write", false;
    ClockNow = 70, "clock_now", false;
    SystemStats = 71, "system_stats", false;
    DebugWrite = 72, "debug_write", true;
    InterruptTrigger = 73, "interrupt_trigger", true;
    LogCreate = 74, "log_create", false;
    LogWrite = 75, "log_write", false;
    SystemPower = 76, "system_power", false;
    SystemInfo = 77, "system_info", false;
    ClockSet = 78, "clock_set", false;
    LogRead = 79, "log_read", false;
    StatsRead = 80, "stats_read", false;
    ProcessName = 81, "process_name", false;
}

/// Type d'un objet du noyau (les six de la conception, 4.2).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectType {
    Process = 1,
    Thread = 2,
    Memory = 3,
    Endpoint = 4,
    Notification = 5,
    Interrupt = 6,
    IoPorts = 7,
    /// Journal d'un service (0.7.13) : des lignes écrites dans le journal
    /// du noyau sous un nom fixé à la création.
    Log = 8,
    /// Arrêt et redémarrage de la machine (0.7.14) : un seul objet, dont
    /// la poignée avec `MANAGE` ouvre `system_power`.
    Power = 9,
    /// Heure murale (0.20.0, demande K4) : un seul objet, dont la poignée
    /// avec `MANAGE` ouvre `clock_set`. La lire ne demande rien.
    Clock = 10,
    /// Statistiques du système (0.32.0) : un seul objet, dont la poignée
    /// avec `READ` ouvre `stats_read` (temps des cœurs, mémoire, liste
    /// des processus).
    Stats = 11,
}

impl ObjectType {
    /// Type de numéro `value` ; `None` hors de 1 à 11.
    pub const fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            1 => Self::Process,
            2 => Self::Thread,
            3 => Self::Memory,
            4 => Self::Endpoint,
            5 => Self::Notification,
            6 => Self::Interrupt,
            7 => Self::IoPorts,
            8 => Self::Log,
            9 => Self::Power,
            10 => Self::Clock,
            11 => Self::Stats,
            _ => return None,
        })
    }
}

/// Ensemble de droits portés par une poignée (`u16`, bits 0 à 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rights(u16);

impl Rights {
    pub const NONE: Self = Self(0);
    pub const READ: Self = Self(1 << 0);
    pub const WRITE: Self = Self(1 << 1);
    pub const EXECUTE: Self = Self(1 << 2);
    pub const MAP: Self = Self(1 << 3);
    pub const SEND: Self = Self(1 << 4);
    pub const RECEIVE: Self = Self(1 << 5);
    pub const DUPLICATE: Self = Self(1 << 6);
    pub const TRANSFER: Self = Self(1 << 7);
    pub const MANAGE: Self = Self(1 << 8);
    pub const DMA: Self = Self(1 << 9);
    /// Reprendre une mémoire dérivée (0.38.0, `memory_revoke`) : demandé
    /// à `memory_derive` par son auteur, quels que soient les droits de la
    /// source (il ne porte que sur ce qu'il vient de dériver) ; jamais
    /// copié, donné ni envoyé (`AccessDenied`).
    pub const REVOKE: Self = Self(1 << 10);
    /// Les onze droits.
    pub const ALL: Self = Self(0x7FF);
    /// Droits de la poignée d'indice 1 de chaque processus (lui-même) :
    /// son état et ses propres projections, rien qui se donne.
    pub const SELF_PROCESS: Self = Self(Self::READ.0 | Self::MAP.0);
    /// Droits que garde une poignée étiquetée (`DUPLICATE_SET_TAG`) : une
    /// poignée étiquetée n'est jamais une poignée de serveur.
    pub const TAGGED: Self = Self(Self::SEND.0 | Self::DUPLICATE.0 | Self::TRANSFER.0);

    /// Valeur brute.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Droits de valeur brute `bits` ; `None` si un bit au-delà du
    /// onzième est levé.
    pub const fn from_bits(bits: u64) -> Option<Self> {
        if bits & !(Self::ALL.0 as u64) != 0 {
            None
        } else {
            Some(Self(bits as u16))
        }
    }

    /// Vrai si chaque droit de `self` est dans `other`.
    pub const fn is_subset_of(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    /// Droits de `self` et de `other`.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// `self` privé des droits de `other`.
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Vrai si `self` porte tous les droits de `other`.
    pub const fn contains(self, other: Self) -> bool {
        other.is_subset_of(self)
    }

    /// Droits qui ont un sens pour le type `ty` (tableau de la conception,
    /// 4.2) ; tout autre droit demandé est `InvalidArgument`.
    pub const fn valid_for(ty: ObjectType) -> Self {
        let common = Self::DUPLICATE.0 | Self::TRANSFER.0 | Self::MANAGE.0;
        Self(
            common
                | match ty {
                    ObjectType::Process => Self::READ.0 | Self::MAP.0,
                    ObjectType::Thread => Self::READ.0,
                    ObjectType::Memory => {
                        Self::READ.0
                            | Self::WRITE.0
                            | Self::EXECUTE.0
                            | Self::MAP.0
                            | Self::DMA.0
                            | Self::REVOKE.0
                    }
                    ObjectType::Endpoint | ObjectType::Notification => {
                        Self::SEND.0 | Self::RECEIVE.0
                    }
                    ObjectType::Interrupt => Self::READ.0 | Self::RECEIVE.0,
                    ObjectType::IoPorts => Self::READ.0 | Self::WRITE.0,
                    // `READ` (0.31.0) : relire le journal du noyau, par la racine.
                    ObjectType::Log => Self::READ.0 | Self::WRITE.0,
                    ObjectType::Power | ObjectType::Clock => 0,
                    ObjectType::Stats => Self::READ.0,
                },
        )
    }

    /// Droits que reçoit le créateur d'un objet de type `ty` : tous ceux
    /// du type, sauf `DMA`, qui n'existe que sur l'arène et ses dérivées,
    /// et `REVOKE`, qui ne vient que de `memory_derive`.
    pub const fn for_creator(ty: ObjectType) -> Self {
        Self(Self::valid_for(ty).0 & !(Self::DMA.0 | Self::REVOKE.0))
    }
}

impl BitOr for Rights {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitAnd for Rights {
    type Output = Self;
    fn bitand(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

/// Plus grand indice de case d'une table de poignées (15 bits).
pub const MAX_HANDLE_INDEX: u32 = (1 << 15) - 1;
/// Plus grande génération d'une case (17 bits) : une case qui l'atteint
/// n'est réutilisée, à la génération 0, que si la table n'en a plus
/// d'autre (0.36.0).
pub const MAX_GENERATION: u32 = (1 << 17) - 1;

/// Poignée : indice de case (bits 0 à 14, jamais 0) et génération de la
/// case (bits 15 à 31). La génération change à chaque vidage de la case :
/// une valeur périmée ne désigne un autre objet qu'une fois la table usée
/// (tous les indices donnés et [`MAX_GENERATION`] + 1 vidages de sa case,
/// près de 2³² fermetures en tout, 0.36.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle(u32);

impl Handle {
    /// Poignée d'indice `index` (1 à [`MAX_HANDLE_INDEX`]) et de
    /// génération `generation` (au plus [`MAX_GENERATION`]).
    pub const fn new(index: u32, generation: u32) -> Option<Self> {
        if index == 0 || index > MAX_HANDLE_INDEX || generation > MAX_GENERATION {
            None
        } else {
            Some(Self(index | (generation << 15)))
        }
    }

    /// Poignée de valeur `raw` ; `None` si son indice est nul.
    pub const fn from_raw(raw: u32) -> Option<Self> {
        Self::new(raw & MAX_HANDLE_INDEX, raw >> 15)
    }

    /// Poignée passée dans un registre de 64 bits : les 32 bits du haut
    /// doivent être nuls.
    pub const fn from_register(value: u64) -> Option<Self> {
        if value > u32::MAX as u64 {
            None
        } else {
            Self::from_raw(value as u32)
        }
    }

    /// Valeur brute.
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Indice de la case.
    pub const fn index(self) -> u32 {
        self.0 & MAX_HANDLE_INDEX
    }

    /// Génération de la case.
    pub const fn generation(self) -> u32 {
        self.0 >> 15
    }
}

/// Drapeau de `handle_duplicate` : poser l'étiquette donnée (permis au
/// seul détenteur de `RECEIVE` ou de `MANAGE` d'une `Endpoint`).
pub const DUPLICATE_SET_TAG: u64 = 1;

/// Bit du mot rendu par `handle_info` : l'étiquette existe mais n'a pas
/// été prouvée, la valeur rendue est 0.
pub const INFO_TAG_HIDDEN: u64 = 1 << 24;

/// Bit du mot rendu par `handle_info` d'une `Notification` (0.35.0) :
/// elle est orpheline ([`NOTIFY_ORPHANED`]) ; la taille rendue est alors
/// 0, sinon le nombre de ceux qui peuvent la signaler.
pub const INFO_ORPHANED: u64 = 1 << 25;

/// Bits 26 et 27 du mot rendu par `handle_info` d'une `Memory` (0.37.0) :
/// son mode de cache, `word >> INFO_CACHE_SHIFT & INFO_CACHE_MASK`, l'une
/// des constantes `INFO_CACHE_*`. Nuls pour tout autre objet.
pub const INFO_CACHE_SHIFT: u32 = 26;
pub const INFO_CACHE_MASK: u64 = 3;
/// Mémoire vive.
pub const INFO_CACHE_WRITE_BACK: u64 = 0;
/// Mémoire de périphérique, sans cache.
pub const INFO_CACHE_UNCACHED: u64 = 1;
/// Mémoire de périphérique, écriture combinée.
pub const INFO_CACHE_WRITE_COMBINING: u64 = 2;

/// Bit réservé d'une `Notification` (0.35.0, demande P1 de Pyrite) :
/// rendu par `wait` (et une fois par `receive` si elle est liée) quand plus
/// personne ne peut la signaler — aucune poignée avec `SEND`, et le noyau
/// ne la tient plus pour une fin de processus, de fil ou un vecteur lié.
/// Une orpheline le reste : le compte ne remonte jamais (`SEND` ne naît
/// que d'une poignée qui l'a). Refusé à `notify` et partout où des bits à
/// signaler sont donnés (`InvalidArgument`).
pub const NOTIFY_ORPHANED: u64 = 1 << 63;

/// Mot rendu par `handle_info` dans `rdi` : type (bits 0 à 7), droits (8
/// à 23), drapeaux (24 à 31).
pub const fn info_word(ty: ObjectType, rights: Rights, tag_hidden: bool) -> u64 {
    let hidden = if tag_hidden { INFO_TAG_HIDDEN } else { 0 };
    ty as u64 | (rights.bits() as u64) << 8 | hidden
}

/// État d'un processus rendu par `process_status` (bits 0 à 7) : créé,
/// pas encore démarré.
pub const PROCESS_CREATED: u64 = 0;
/// Démarré (`process_start`).
pub const PROCESS_RUNNING: u64 = 1;
/// Fini (sortie, mort tuée ou faute), démontage en cours : plus aucun fil
/// élu.
pub const PROCESS_DYING: u64 = 2;
/// Démontage fini, quota revenu au parent, notification de fin signalée.
pub const PROCESS_DEAD: u64 = 3;

/// Cause de la fin d'un processus (`process_status`, bits 8 à 15 de
/// `rdi` ; le vecteur d'une faute en bits 16 à 23) : aucune (vivant).
pub const CAUSE_NONE: u64 = 0;
/// `process_exit(code)` ou fin du dernier fil (code 0).
pub const CAUSE_EXITED: u64 = 1;
/// `process_kill` d'un ancêtre ou de lui-même, ou plus aucune poignée
/// (code [`EXIT_KILLED`]).
pub const CAUSE_KILLED: u64 = 2;
/// Exception venue de l'anneau 3 (code : l'adresse de la faute).
pub const CAUSE_FAULT: u64 = 3;

/// Second argument de `process_status` : la page ordinaire (état, code,
/// compte, temps de processeur, attentes de budget).
pub const PROCESS_STATUS_ACCOUNT: u64 = 0;
/// Second argument de `process_status` (depuis 0.6.33, K4) : la page de la
/// faute — `rdi` l'état, `rsi` l'adresse de la faute, `rdx` l'adresse de
/// l'instruction fautive (0 si le processus n'est pas mort d'une faute).
/// Toute autre valeur : `InvalidArgument`.
pub const PROCESS_STATUS_FAULT: u64 = 1;
/// Second argument de `process_status` (depuis 0.12.0) : l'identifiant du
/// processus — `rdi` l'état, `rsi` l'identifiant, donné par le noyau à la
/// création, croissant, jamais nul ni réutilisé. Un processus lit le
/// sien par sa poignée sur lui-même ([`INIT_SELF`]) : un lanceur ne peut
/// pas le lui forger.
pub const PROCESS_STATUS_ID: u64 = 2;
/// Second argument de `process_status` (depuis 0.37.0) : le quota, lu en un
/// seul appel — `rdi` l'état, `rsi` les pages débitées au compte, `rdx` les
/// pages réservées aux processus créés par lui, `r10` la limite. Libres :
/// limite - débitées - réservées.
pub const PROCESS_STATUS_QUOTA: u64 = 3;

/// Accès d'une projection (`memory_map`, `memory_protect`).
/// Pages au plus d'un `memory_map`, `memory_unmap` ou `memory_protect`
/// (2 Mio) : borne du travail fait sous le verrou du noyau par un appel.
pub const MAX_MAP_PAGES: u64 = 512;
/// Pages au plus d'un `memory_map` paresseux (mémoire anonyme ou fenêtre,
/// 1 Gio, 0.35.0) : ses tables de pages sont prises et débitées à la
/// projection, au plus 513 tables de niveau 1 et 4 au-dessus par appel ;
/// une faute dans la projection ne prend plus jamais de table.
pub const MAX_LAZY_MAP_PAGES: u64 = 512 * 512;
pub const ACCESS_READ: u64 = 1;
pub const ACCESS_WRITE: u64 = 2;
pub const ACCESS_EXECUTE: u64 = 4;
/// Drapeau de `memory_map` (0.38.0) : celui qui projette accepte que la
/// mémoire lui soit reprise (`memory_revoke`, ou la mort de son auteur) ;
/// tout accès ensuite est une faute de page. Exigé pour projeter une
/// mémoire révocable (dérivée avec [`Rights::REVOKE`], ou dérivée d'une
/// telle), `AccessDenied` sinon : un serveur qui projette ce que ses
/// clients lui envoient n'en meurt jamais sans l'avoir voulu. Sans effet
/// sur une autre mémoire ; refusé à `memory_protect`.
pub const ACCESS_REVOCABLE: u64 = 8;

/// Mode de cache de `memory_derive`. Il se choisit en dérivant de la racine
/// des périphériques : `UC` ([`CACHE_UNCACHED`]) ou `WC`
/// ([`CACHE_WRITE_COMBINING`]). Une dérivée d'une plage de périphérique en
/// hérite (0.37.0) : [`CACHE_DEFAULT`] garde le mode de la source, `WC` n'est
/// accepté que si la source est `WC` (`AccessDenied` sinon). Mémoire vive :
/// [`CACHE_DEFAULT`] seulement.
pub const CACHE_DEFAULT: u64 = 0;
/// Même valeur que [`CACHE_DEFAULT`], nom gardé : sans cache depuis la
/// racine, le mode de la source ailleurs.
pub const CACHE_UNCACHED: u64 = 0;
pub const CACHE_WRITE_COMBINING: u64 = 1;

/// Pages d'un bloc de `memory_create_dma` (0.19.0) au plus : 4 Mio, le
/// plus grand bloc contigu de l'allocateur de trames. Une demande est
/// arrondie à la puissance de deux supérieure, débitée telle quelle.
pub const DMA_BLOCK_PAGES_MAX: u64 = 1024;

/// Pages d'une épingle de `memory_pin` (0.22.0) au plus : 32 Mio, une
/// surface de 3840 × 2160 sur 4 octets. L'épingle prend toutes les pages
/// de sa source à l'appel : ce plafond borne ce travail.
pub const PIN_PAGES_MAX: u64 = 8192;

/// Bandes de priorité (N16) : 0 réservée à `init` et à ce qu'il y place.
pub const BAND_KERNEL: u64 = 0;
pub const BAND_SERVICES: u64 = 1;
pub const BAND_SESSION: u64 = 2;
pub const BAND_APPLICATIONS: u64 = 3;
/// Option du mot de bande de `process_create` : à toute fin de l'enfant
/// (sortie, faute, dernier fil ou mise à mort), ses descendants sont tués
/// par le démontage. Sans cette option, seul `process_kill` l'impose.
pub const PROCESS_SUPERVISOR: u64 = 1 << 8;

/// Valeur rendue par `futex_wait` dont le parcours des clés n'est pas fini
/// (au plus [`FUTEX_STEP`] par appel) : le fil n'attend pas, l'appel est à
/// refaire (0 : réveillé par `futex_wake`).
pub const FUTEX_AGAIN: u64 = 1;
/// Clés examinées dans un seau, et fils réveillés par `futex_wake`, au plus
/// par appel.
pub const FUTEX_STEP: u64 = 64;

/// Première adresse projetable dans un espace utilisateur : les 64
/// premiers Kio ne le sont jamais (un pointeur nul ou presque faute).
pub const USER_START: u64 = 0x1_0000;
/// Fin (exclue) de ce qui est projetable : la dernière page sous le trou
/// canonique n'est jamais projetée (un `sysret` vers l'adresse suivante
/// prendrait `#GP` au niveau 0).
pub const USER_END: u64 = 0x0000_7FFF_FFFF_F000;

/// Mot `info` d'un message : longueur (bits 0 à 8), nombre de poignées (9
/// à 11), `DEADLINE` (12), `NOTIFICATION` (13, en sortie), étiquette du
/// protocole (16 à 47) ; le reste à 0.
pub const fn message_info(len: u64, handles: u64, label: u32, deadline: bool) -> u64 {
    let deadline = if deadline { INFO_DEADLINE } else { 0 };
    (len & 0x1FF) | (handles & 7) << 9 | deadline | (label as u64) << 16
}

/// Octets de données d'un message, au plus.
pub const MESSAGE_MAX_BYTES: u64 = 256;
/// Poignées transférées par un message, au plus.
pub const MESSAGE_MAX_HANDLES: u64 = 4;
/// Bit `DEADLINE` du mot `info` : échéance de `reply_receive` et, depuis
/// 0.30.0, de `call`, dans le tampon ([`BUFFER_DEADLINE`]).
pub const INFO_DEADLINE: u64 = 1 << 12;
/// Bit `NOTIFICATION` du mot `info` rendu : réveil par la notification
/// liée, pas par un message.
pub const INFO_NOTIFICATION: u64 = 1 << 13;

/// Page de `system_stats` (troisième argument, `rdx`) : comptes de
/// l'ordonnanceur du cœur ; `rax` = passages directs faits (chemin rapide
/// de `call` et `reply_receive`, depuis 0.6.3) ; `rsi` interruptions de
/// périphérique, `rdx` battements (0.6.6) ; `r10` interruptions parasites,
/// `r8` interruptions sur un vecteur étranger, `r9` mises en étranglement
/// d'un vecteur (0.6.13). La page 0 (mémoire, repos, démontage) est celle
/// d'avant.
pub const SYSTEM_STATS_SCHED: u64 = 1;

/// Tampon de messages d'un fil (une page) : décalages des zones.
pub const BUFFER_DATA: u64 = 0;
pub const BUFFER_HANDLES: u64 = 256;
pub const BUFFER_RIGHTS: u64 = 272;
pub const BUFFER_DEADLINE: u64 = 280;
/// Poignées que le fil accepte dans le prochain message qu'il reçoit (un
/// appel en `receive` ou `reply_receive`, la réponse à son `call`) : 0 à
/// [`MESSAGE_MAX_HANDLES`] (au-delà, 4), 0 dans un tampon neuf. Un
/// message qui en porte plus échoue chez son émetteur (`AccessDenied`),
/// rien n'est déplacé (relecture finale du jalon 1.6, M3 : un client ne
/// remplit plus la table d'un serveur qui n'attend aucune poignée).
/// Le noyau remet le mot à 0 à chaque message livré au fil, avec ou sans
/// poignée (depuis 0.6.14 ; de 0.6.4 à 0.6.13 il restait posé, contre ce
/// texte) : qui attend des poignées l'écrit avant chaque réception. Un
/// message refusé et un réveil par la notification liée le laissent.
pub const BUFFER_ACCEPT: u64 = 288;
pub const BUFFER_RUNTIME: u64 = 296;

/// Version de [`ThreadSpec`] comprise par ce noyau.
pub const THREAD_SPEC_VERSION: u64 = 1;

/// Description d'un fil pour `thread_create` (28) : 64 octets copiés puis
/// validés par le noyau (plan du jalon 1.5, « Processus et fils »).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadSpec {
    /// [`THREAD_SPEC_VERSION`].
    pub version: u64,
    /// Adresse de la première instruction (espace utilisateur).
    pub entry: u64,
    /// Sommet de la pile, aligné sur 16 octets.
    pub stack: u64,
    /// Base de `FS` (moitié basse canonique, 0 permis).
    pub fs_base: u64,
    /// Valeur de `rdi` à l'entrée.
    pub arg: u64,
    /// Bits 0–31 : poignée de la `Memory` du tampon de messages (0 :
    /// aucun ; `READ`, `WRITE`, `MAP`) ; bits 32–63 : poignée de la
    /// notification de fin (0 : aucune).
    pub handles: u64,
    /// Page du tampon de messages dans sa `Memory`.
    pub message_page: u64,
    /// Bits signalés à la notification de fin.
    pub end_bits: u64,
}

impl ThreadSpec {
    /// Taille en octets.
    pub const BYTES: usize = 64;

    /// Lue depuis ses 64 octets (petit-boutiste).
    pub fn from_bytes(bytes: &[u8; Self::BYTES]) -> Self {
        let word = |i: usize| {
            let mut w = [0u8; 8];
            w.copy_from_slice(&bytes[8 * i..8 * i + 8]);
            u64::from_le_bytes(w)
        };
        Self {
            version: word(0),
            entry: word(1),
            stack: word(2),
            fs_base: word(3),
            arg: word(4),
            handles: word(5),
            message_page: word(6),
            end_bits: word(7),
        }
    }
}

const _: () = assert!(size_of::<ThreadSpec>() == ThreadSpec::BYTES);

/// Indices figés des capacités de départ d'`init`.
pub const INIT_SELF: u32 = 1;
pub const INIT_DEVICE_ROOT: u32 = 2;
pub const INIT_DMA_ARENA: u32 = 3;
pub const INIT_FRAMEBUFFER: u32 = 4;
pub const INIT_INTERRUPT_ROOT: u32 = 5;
pub const INIT_BOOT_IMAGE: u32 = 6;
pub const INIT_ACPI_TABLES: u32 = 7;
/// Journal du noyau (0.6.21) : seize pages au format de
/// `basalte_boot_info::dmesg`, tenues à jour par le noyau, `READ`, `MAP`
/// et `DUPLICATE` ; absent si le noyau n'a pas trouvé seize trames
/// contiguës.
pub const INIT_KERNEL_LOG: u32 = 8;
/// Racine des ports d'E/S, réservée à la dérivation de plages bornées.
pub const INIT_IOPORTS_ROOT: u32 = 9;
/// Racine des journaux de service (0.7.13), `MANAGE` seul : `log_create`
/// en tire un journal au nom d'un service ; elle-même ne s'écrit pas.
pub const INIT_LOG_ROOT: u32 = 10;
/// Arrêt et redémarrage de la machine (0.7.14) : `MANAGE` et `DUPLICATE`
/// chez `init`, qui la donne avec `MANAGE` seul au service dont le
/// manifeste déclare `power`. Sans elle, aucun appel n'éteint ni ne
/// redémarre la machine.
pub const INIT_POWER: u32 = 11;
/// Copie des tables SMBIOS (0.9.0) : `READ`, `MAP` et `DUPLICATE` chez
/// `init`, qui la donne en lecture seule au seul service dont le manifeste
/// déclare `smbios`. Format : `basalte_acpi::smbios` (en-tête de 32
/// octets, point d'entrée, table de structures ; 64 Kio au plus). Absente
/// si le chargeur n'a pas transmis de point d'entrée ou si une
/// vérification du noyau a échoué. Elle porte des numéros de série.
pub const INIT_SMBIOS_TABLES: u32 = 12;
/// Heure murale (0.20.0, demande K4) : `MANAGE` et `DUPLICATE` chez
/// `init`, qui la donne avec `MANAGE` seul au service dont le manifeste
/// déclare `clock` (le service de l'heure : NTP plus tard). Elle ne sert
/// qu'à `clock_set` ; tout processus lit l'heure sans elle
/// (`clock_now(1)`, page de l'horloge).
pub const INIT_CLOCK: u32 = 13;
/// Statistiques du système (0.32.0) : `READ` et `DUPLICATE` chez `init`,
/// qui la donne avec `READ` seul au service dont le manifeste déclare
/// `stats` (le moniteur système). Elle révèle l'activité de toute la
/// machine (noms des processus, temps, mémoire) : jamais à une
/// application.
pub const INIT_STATS: u32 = 14;

/// Version des pages de `stats_read` (0.32.0) : un champ ajouté en fin de
/// page la garde, un champ changé la fait croître.
pub const STATS_VERSION: u64 = 1;
/// Page de `stats_read` : un cœur (argument : son numéro). Mots : version,
/// cœur, cœurs en service, battements au repos, dans un processus, dans le
/// noyau, nanosecondes d'un battement, interruptions de périphérique
/// reçues, appels `call` servis, passages directs ; depuis 0.39.0,
/// interruptions d'échéance prises (hors battements), échéances que ce cœur
/// a trouvées passées de plus de 1 ms sans qu'aucun retard d'interruption
/// l'explique (nul sans défaut du noyau), et 1 si le cœur sert les
/// échéances fines, 0 s'il s'en tient au battement.
pub const STATS_CPU: u64 = 0;
/// Mots de la page [`STATS_CPU`].
pub const STATS_CPU_WORDS: u64 = 13;
/// Page de `stats_read` : la mémoire, en pages (argument 0). Mots :
/// version, total, libres, débitées aux processus, réservées par eux pour
/// leurs enfants, processus. Une page est débitée dès que l'objet qui la
/// porte est créé, sa trame prise au premier accès : les pages débitées
/// peuvent dépasser les trames prises (total moins libres).
pub const STATS_MEMORY: u64 = 1;
/// Mots de la page [`STATS_MEMORY`].
pub const STATS_MEMORY_WORDS: u64 = 6;
/// Page de `stats_read` : les processus, par fiches de
/// [`STATS_PROCESS_BYTES`] octets, [`STATS_PROCESSES_PER_READ`] au plus par
/// lecture. Argument : [`STATS_NEXT`] (la suite, curseur tenu par le fil
/// appelant) ou [`STATS_REWIND`] (depuis le premier). Fiche : identifiant,
/// identifiant du parent (0 : aucun), état (bits 0 à 7) et cause (8 à
/// 15), temps de processeur en nanosecondes, pages débitées, limite,
/// poignées, nom (16 octets : longueur puis texte).
pub const STATS_PROCESSES: u64 = 2;
/// Page de `stats_read` (0.37.0) : à qui sont les trames, en pages
/// (argument 0). Mots : version ; mémoire vive de la machine ; trames que
/// le noyau distribue ; libres ; prises par les processus ; prises par le
/// noyau ; arène DMA. Distribuées = libres + processus + noyau, à chaque
/// lecture. Mémoire vive moins distribuées : l'image du noyau, ce que le
/// démarrage a réservé, et l'arène. Contrairement à [`STATS_MEMORY`], une
/// page débitée et jamais touchée n'y est pas comptée.
pub const STATS_KERNEL: u64 = 3;
/// Mots de la page [`STATS_KERNEL`].
pub const STATS_KERNEL_WORDS: u64 = 7;
/// Octets d'une fiche de processus.
pub const STATS_PROCESS_BYTES: u64 = 72;
/// Fiches au plus par lecture.
pub const STATS_PROCESSES_PER_READ: u64 = 3;
/// Argument de [`STATS_PROCESSES`] : la suite.
pub const STATS_NEXT: u64 = 0;
/// Argument de [`STATS_PROCESSES`] : depuis le premier processus.
pub const STATS_REWIND: u64 = 1;
/// Octets au plus d'un nom de processus (`process_name`, 0.32.0) :
/// minuscules, chiffres et tirets, comme un nom de journal.
pub const PROCESS_NAME_MAX: u64 = 15;

/// Page de `system_info(page)` (77, depuis 0.8.0) : la mémoire de la
/// machine. `rdi` = octets utilisables (ce que le noyau distribue), `rsi` =
/// octets de mémoire vive de la carte du micrologiciel (utilisable, noyau,
/// chargeur, réserves de l'ACPI ; ni les zones du micrologiciel ni les
/// périphériques : moins que la mémoire installée). Aucune capacité n'est
/// demandée : l'appel ne prend aucune poignée et ne rend que des faits
/// figés au démarrage — rien qui varie dans le temps (pas de mémoire
/// libre), aucune adresse. Toute autre page : `InvalidArgument`.
pub const SYSTEM_INFO_MEMORY: u64 = 0;
/// Espace des étiquettes d'un serveur (0.14.0) : une étiquette dont le
/// bit 63 est posé n'est jamais donnée par `init` (indices de clients,
/// masques de classes sur 32 bits). Un détenteur de `RECEIVE` sans
/// `MANAGE` peut révoquer par `endpoint_revoke` les poignées de son
/// `Endpoint` dont l'étiquette est dans cet espace : masque et valeur
/// doivent porter ce bit.
pub const SERVER_TAG: u64 = 1 << 63;

/// Page de `system_info` (depuis 0.12.0, exigence A18 de Pyrite) : `rax`
/// le nombre de cœurs qui servent des fils (celui de `system_stats`,
/// sans capacité) : ce que vaut `available_parallelism`. Depuis 0.16.0,
/// tous les cœurs démarrés servent des fils (avant : le cœur 0 seul, 1).
pub const SYSTEM_INFO_CPUS: u64 = 1;

/// Demandes de `system_power(capacité, demande)` (76) : éteindre la
/// machine (état S5 de l'ACPI), la redémarrer.
pub const POWER_OFF: u64 = 0;
pub const POWER_REBOOT: u64 = 1;

/// Plus long nom d'un journal de service (minuscules, chiffres, tirets ;
/// premier octet hors tiret) : celui d'un service du manifeste.
pub const LOG_NAME_MAX: u64 = 15;
/// Plus longue ligne d'un `log_write`, en octets.
pub const LOG_LINE_MAX: u64 = 120;
/// Débit d'un journal de service : chaque ligne coûte sa longueur plus
/// [`LOG_LINE_COST`] ; le journal dispose d'une rafale de
/// [`LOG_BURST_BYTES`], regarnie de [`LOG_BYTES_PER_SECOND`] par seconde.
pub const LOG_LINE_COST: u64 = 32;
pub const LOG_BURST_BYTES: u64 = 4096;
pub const LOG_BYTES_PER_SECOND: u64 = 2048;
/// Plus haut débit qu'un journal peut recevoir à sa création (0.14.0,
/// demande A23 de Pyrite) : `log_create` prend un débit, de
/// [`LOG_BYTES_PER_SECOND`] (0 : ce défaut) à ce plafond, et sa rafale
/// vaut deux secondes de débit. 8 Kio/s restent sous ce que la ligne
/// série du noyau écrit (115 200 bauds, environ 11 Kio/s) : le noyau ne
/// prend jamais de retard sur un journal, quel que soit le manifeste.
pub const LOG_RATE_MAX: u64 = 8192;

/// Codes de sortie réservés d'un processus.
pub const EXIT_SUCCESS: u64 = 0;
pub const EXIT_FAILURE: u64 = 1;
pub const EXIT_PANIC: u64 = 0xFFFF_FF01;
pub const EXIT_OUT_OF_MEMORY: u64 = 0xFFFF_FF02;
pub const EXIT_KILLED: u64 = 0xFFFF_FF03;
pub const EXIT_FAULT: u64 = 0xFFFF_FF04;

/// Masquage d'un indice venu de l'espace utilisateur après son contrôle de
/// borne (Spectre v1, « contournement de borne ») : `clamp(i, len)` rend
/// `Some(i)` si `i < len`, `None` sinon, et l'indice rendu vaut 0 même
/// pendant une exécution spéculative qui aurait pris la mauvaise branche
/// du contrôle. Le noyau le met en œuvre par `cmp ; sbb ; and` en
/// assembleur, que le compilateur ne peut pas supprimer en déduisant
/// `i < len` ; l'hôte par [`Arithmetic`].
pub trait IndexClamp {
    fn clamp(&self, i: usize, len: usize) -> Option<usize>;
}

/// Masque de `i` contre `len` : tous les bits à 1 si `i < len`, 0 sinon
/// (ce que calcule `cmp i, len ; sbb m, m`).
pub const fn mask(i: usize, len: usize) -> usize {
    if i < len { usize::MAX } else { 0 }
}

/// Mise en œuvre arithmétique de [`IndexClamp`] (hôte et tests).
#[derive(Clone, Copy, Debug, Default)]
pub struct Arithmetic;

impl IndexClamp for Arithmetic {
    fn clamp(&self, i: usize, len: usize) -> Option<usize> {
        let m = mask(i, len);
        (m != 0).then_some(i & m)
    }
}

mod clock;
pub use clock::{
    CLOCK_FLAGS, CLOCK_INVARIANT, CLOCK_PAGE, CLOCK_SCALE, CLOCK_SEQUENCE, CLOCK_START_TSC,
    CLOCK_TRIES, CLOCK_TSC, CLOCK_UTC, CLOCK_UTC_BASE, CLOCK_WORDS, TscScale, clock_read,
    clock_read_utc, clock_words,
};

pub mod reference;

#[cfg(test)]
mod tests;
