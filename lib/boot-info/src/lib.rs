//! Contrat de démarrage entre le chargeur UEFI et le noyau.
#![no_std]
#![forbid(unsafe_code)]

use basalte_arch::PAGE_SIZE;

pub mod display;
pub mod dmesg;
pub mod handoff;

pub use handoff::BOOT_INFO_SCREEN_MAPPED;

/// Signature de `BootInfo` : « SILEX_BI ».
pub const BOOT_INFO_MAGIC: u64 = 0x5349_4C45_585F_4249;
/// Version du format de `BootInfo`. 8 (0.4.1) : `EfiReservedMemoryType` et les
/// types inconnus deviennent `Firmware` (disposition inchangée, sens changé :
/// un noyau et un chargeur de versions différentes se refusent). 9 (0.4.12) :
/// `EfiReservedMemoryType` devient `FirmwareReserved`. 10 (0.4.18) : image
/// de démarrage, heure UTC et TSC du même instant. 11 (0.6.15) : journal du
/// noyau préservé — région `MemoryKind::PreservedLog` (format : module
/// [`dmesg`]) et drapeau [`BOOT_INFO_DIAGNOSTIC`] ; disposition de
/// `BootInfo` inchangée. Ajout sans changement de version (0.7.11) :
/// drapeau [`BOOT_INFO_SCREEN_MAPPED`], qu'un noyau plus ancien ignore et
/// qu'un chargeur plus ancien ne pose pas.
pub const BOOT_INFO_VERSION: u32 = 11;
/// Bit 0 de `BootInfo::flags` : la carte du firmware avait plus d'entrées
/// que la place réservée, ou le rognage des régions `Usable` a perdu une
/// moitié faute de place (`clip_usable`) ; les régions transmises ne
/// décrivent qu'une partie de la mémoire.
pub const BOOT_INFO_TRUNCATED: u32 = 1 << 0;
/// Bit 1 de `BootInfo::flags` : des régions de mémoire vive de la carte
/// finale n'étaient pas couvertes par la projection physique ; le chargeur
/// les a transmises `Reserved` (voir `reserve_unmapped`).
pub const BOOT_INFO_UNMAPPED_RESERVED: u32 = 1 << 1;
/// Bit 3 de `BootInfo::flags` (version 11) : démarrage de diagnostic,
/// choisi dans le menu du chargeur. Le noyau redémarre alors la machine à
/// chaud dix secondes après le repos, et aussitôt après une panique, pour
/// que le chargeur retrouve le journal préservé (module [`dmesg`]) sur un
/// matériel sans clavier ni port série. Sans ce bit, jamais de redémarrage
/// automatique.
pub const BOOT_INFO_DIAGNOSTIC: u32 = 1 << 3;
/// Bits définis de `BootInfo::flags` ; les autres sont à zéro.
pub const BOOT_INFO_FLAGS: u32 = BOOT_INFO_TRUNCATED
    | BOOT_INFO_UNMAPPED_RESERVED
    | BOOT_INFO_UTC
    | BOOT_INFO_DIAGNOSTIC
    | BOOT_INFO_SCREEN_MAPPED
    | BOOT_INFO_SMBIOS;
/// Bit 5 de `BootInfo::flags` (version 11, depuis Basalte 0.8.2) : le
/// chargeur a trouvé un point d'entrée SMBIOS dans la table de
/// configuration de l'UEFI et l'a écrit dans [`BootInfoSmbios`], placé
/// juste après le `BootInfo` (décalage [`BOOT_INFO_SMBIOS_OFFSET`]). Sans
/// ce bit, le noyau ne lit aucun octet au-delà du `BootInfo` : un chargeur
/// plus ancien, qui n'écrit pas cette suite, démarre comme avant ; un
/// noyau plus ancien ignore le bit.
pub const BOOT_INFO_SMBIOS: u32 = 1 << 5;
/// Décalage de [`BootInfoSmbios`] depuis le début du `BootInfo`.
pub const BOOT_INFO_SMBIOS_OFFSET: usize = core::mem::size_of::<BootInfo>();

/// Suite du `BootInfo`, lue seulement si [`BOOT_INFO_SMBIOS`] est posé.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootInfoSmbios {
    /// Adresse physique du point d'entrée SMBIOS : celle que donne la
    /// table de configuration de l'UEFI pour le GUID SMBIOS 3
    /// (`F2FD1544-9794-4A2C-992E-E5BBCF20E394`, ancre `_SM3_`), à défaut
    /// pour le GUID SMBIOS (`EB9D2D31-2D88-11D3-9A16-0090273FC14D`, ancre
    /// `_SM_`). Jamais 0 quand le bit est posé. Le chargeur ne vérifie
    /// rien et ne copie rien : le noyau valide l'adresse contre la carte
    /// mémoire, puis le point d'entrée et sa table.
    pub entry: u64,
}

/// Ce que le chargeur alloue et remplit quand il transmet le point
/// d'entrée SMBIOS : le `BootInfo`, dont il passe l'adresse au noyau comme
/// avant, suivi de sa suite.
#[repr(C)]
pub struct BootInfoWithSmbios {
    pub info: BootInfo,
    pub smbios: BootInfoSmbios,
}

/// Vrai si la plage physique `[start, start + len)`, non vide, tient
/// entière dans UNE région de `regions` que le micrologiciel garde pour ses
/// données (`Firmware`, `FirmwareReserved`, `AcpiReclaimable`, `AcpiNvs`) :
/// de la mémoire que le noyau n'a pas distribuée et qui n'est pas un
/// périphérique. Une plage dans la mémoire distribuable, dans une zone
/// `Reserved` (registres possibles), hors de la carte ou à cheval sur deux
/// régions n'est pas lue.
pub fn in_firmware_data(regions: &[MemoryRegion], start: u64, len: u64) -> bool {
    let Some(end) = start.checked_add(len) else {
        return false;
    };
    len != 0
        && regions.iter().any(|r| {
            matches!(
                r.kind,
                MemoryKind::Firmware
                    | MemoryKind::FirmwareReserved
                    | MemoryKind::AcpiReclaimable
                    | MemoryKind::AcpiNvs
            ) && r.start <= start
                && end <= r.end()
        })
}
/// Adresse virtuelle de base du noyau.
pub const KERNEL_BASE: u64 = 0xFFFF_FFFF_8000_0000;
/// Début de la projection de la mémoire vive : l'adresse physique `p` d'une
/// région de mémoire vive (`MemoryKind::is_ram_like`) est visible à
/// `PHYS_OFFSET + p` ; les trous (périphériques, zones réservées) n'y sont
/// pas projetés.
pub const PHYS_OFFSET: u64 = 0xFFFF_8000_0000_0000;
/// Fin (exclue) des adresses physiques que la projection physique peut
/// recevoir : `PHYS_OFFSET + p` reste sous `KERNEL_BASE`. La mémoire vive
/// au-delà (adresses physiques de plus de 47 bits) n'est pas projetée, et
/// le noyau la reçoit `Reserved` (voir `reserve_unmapped`).
pub const PHYSMAP_LIMIT: u64 = KERNEL_BASE - PHYS_OFFSET;
/// Plus haute adresse physique que le chargeur accepte pour ses pages
/// (allocation UEFI `MaxAddress`) : le dernier octet que la projection
/// physique peut recevoir. Tables de pages, segments, pile et zone du
/// `BootInfo` restent ainsi lisibles par le noyau, même sur une machine
/// dont la mémoire vive dépasse `PHYSMAP_LIMIT`.
pub const LOADER_ALLOCATION_MAX: u64 = PHYSMAP_LIMIT - 1;
// La pile du noyau et sa page de garde sont au-dessus de `KERNEL_BASE`.
const _: () = assert!(KERNEL_BASE < KERNEL_STACK_GUARD);
/// Sommet (exclu) de la pile du noyau.
pub const KERNEL_STACK_TOP: u64 = 0xFFFF_FFFF_C000_0000;
/// Taille de la pile du noyau en pages : 64 Kio, page de garde en dessous.
pub const KERNEL_STACK_PAGES: u64 = 16;
/// Début de la page de garde, jamais projetée, juste sous la pile du
/// noyau : `[KERNEL_STACK_GUARD, KERNEL_STACK_TOP)` est réservé à la pile et
/// à sa garde, aucun segment du noyau ne peut y tomber.
pub const KERNEL_STACK_GUARD: u64 = KERNEL_STACK_TOP - (KERNEL_STACK_PAGES + 1) * PAGE_SIZE;
/// Chemin du noyau sur l'ESP, à la manière UEFI (depuis la racine du
/// volume, séparateur `\`) : lu par le chargeur, écrit par `xtask`.
pub const KERNEL_PATH: &str = "\\silex\\kernel.elf";
/// Chemin de l'image de démarrage (`basalte-bootimg`) sur le volume du
/// chargeur.
pub const BOOT_IMAGE_PATH: &str = "\\silex\\boot.img";
/// Bit 2 de `BootInfo::flags` : `utc_seconds`, `utc_nanos` et `utc_tsc`
/// sont valides (`GetTime` a réussi et rendu une date valide).
pub const BOOT_INFO_UTC: u32 = 1 << 2;

/// Nature d'une région de mémoire physique.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryKind {
    /// Mémoire libre.
    Usable = 0,
    /// Entrées et sorties projetées en mémoire (MMIO) déclarées par le
    /// micrologiciel ; aussi de la mémoire vive que le chargeur n'a pas pu
    /// projeter (`reserve_unmapped` : le noyau ne pose alors aucune racine
    /// des périphériques).
    Reserved = 1,
    /// Tables ACPI, récupérables après lecture.
    AcpiReclaimable = 2,
    /// Mémoire non volatile ACPI.
    AcpiNvs = 3,
    /// Tout ce que le chargeur a alloué et dont le noyau a encore besoin
    /// (tables de pages, `BootInfo`, régions).
    Loader = 4,
    /// Segments et pile du noyau.
    Kernel = 5,
    /// Mémoire du micrologiciel, jamais à Silex ni à un pilote : services
    /// d'exécution UEFI (code et données), mémoire défectueuse, code PAL,
    /// mémoire persistante, mémoire non acceptée, `EfiReservedMemoryType`
    /// et tout type inconnu (version 8). Hors de la projection physique
    /// comme `Reserved`, mais exclue de la racine des périphériques, où
    /// `Reserved` (MMIO) reste dérivable.
    Firmware = 6,
    /// `EfiReservedMemoryType` (version 9) : mémoire que le micrologiciel
    /// réserve sans dire ce qu'elle est. Sous OVMF, de la mémoire vive
    /// (512 Kio sous 256 Mio) et l'espace de configuration PCI Express
    /// (ECAM, 256 Mio à `0xE0000000`). Exclue de la racine des
    /// périphériques comme `Firmware`, sauf la partie qu'une table ACPI
    /// désigne positivement comme ECAM (MCFG).
    FirmwareReserved = 7,
    /// Région du journal du noyau préservé d'un démarrage à l'autre
    /// (version 11 ; module [`dmesg`]) : exactement
    /// [`dmesg::PRESERVED_LOG_PAGES`] pages de mémoire vive que le chargeur
    /// a réservées à une adresse stable, une seule région de ce genre au
    /// plus. Jamais donnée à l'allocateur, hors de la projection physique
    /// et de la racine des périphériques : seul le noyau y écrit, par sa
    /// propre projection, et il n'en lit rien. Un chargeur qui n'en
    /// réserve pas n'en transmet pas : le noyau s'en passe.
    PreservedLog = 8,
}

/// Plage de pages physiques contiguës de même nature.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRegion {
    /// Adresse physique de début.
    pub start: u64,
    /// Nombre de pages de `PAGE_SIZE` octets.
    pub page_count: u64,
    pub kind: MemoryKind,
}

impl MemoryRegion {
    /// Taille en octets, saturée à `u64::MAX`.
    fn len_bytes(&self) -> u64 {
        self.page_count.saturating_mul(PAGE_SIZE)
    }

    /// Adresse physique de fin (exclue), saturée à `u64::MAX`.
    fn end(&self) -> u64 {
        self.start.saturating_add(self.len_bytes())
    }
}

/// Ordre des composantes d'un pixel du framebuffer.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb = 0,
    Bgr = 1,
}

/// Vrai si `raw` est le code d'un [`PixelFormat`]. À vérifier sur le champ
/// lu comme un entier, avant de former une référence à la structure qui
/// le porte : le chargeur n'est pas cru sur parole.
pub const fn is_valid_pixel_format(raw: u32) -> bool {
    raw == PixelFormat::Rgb as u32 || raw == PixelFormat::Bgr as u32
}

/// Description du framebuffer graphique.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramebufferInfo {
    /// Adresse physique.
    pub addr: u64,
    pub width: u32,
    pub height: u32,
    /// Pixels par ligne.
    pub stride: u32,
    pub format: PixelFormat,
}

/// Structure transmise par le chargeur au noyau.
#[repr(C)]
pub struct BootInfo {
    pub magic: u64,
    pub version: u32,
    /// Drapeaux (`BOOT_INFO_TRUNCATED`, `BOOT_INFO_UNMAPPED_RESERVED`) ;
    /// les autres bits sont réservés et
    /// mis à zéro. Un entier plutôt qu'un `bool` : quels que soient les
    /// octets qu'y laisse un chargeur d'une autre version, la valeur reste
    /// valide pour Rust.
    pub flags: u32,
    /// Début de la projection physique (`PHYS_OFFSET`).
    pub phys_offset: u64,
    /// Tableau de régions, à une adresse de la projection physique : triées
    /// par début ; aucune région `Usable` n'en chevauche une autre (le
    /// chargeur les rogne, `clip_usable` ; le noyau le vérifie). Jamais
    /// déréférencé ici : le noyau construit lui-même la tranche.
    pub regions_ptr: *const MemoryRegion,
    pub regions_len: u64,
    pub framebuffer: FramebufferInfo,
    /// Adresse physique de la RSDP ; 0 = absente.
    pub rsdp: u64,
    /// Fréquence du TSC en Hz mesurée par le chargeur autour du service
    /// `Stall`, toujours, que `CPUID` la donne ou non ; 0 = la mesure a
    /// échoué. Base de temps du noyau (`basalte_tsc::choose_tsc_hz`).
    pub tsc_hz: u64,
    /// Fréquence du TSC en Hz donnée par `CPUID` (feuille 0x15) ; 0 = non
    /// donnée. Le noyau ne la retient que d'accord avec `tsc_hz`.
    pub cpuid_tsc_hz: u64,
    /// Adresse de l'image de démarrage dans la projection physique, au
    /// début d'une page `Loader` ; 0 = absente (avec `boot_image_len` nul).
    /// Le noyau la vérifie (`boot_image_check`) avant toute lecture.
    pub boot_image: u64,
    /// Longueur du fichier lu, en octets.
    pub boot_image_len: u64,
    /// Secondes Unix (UTC) lues par `GetTime` juste avant la sortie des
    /// services de démarrage ; valides si `BOOT_INFO_UTC`.
    pub utc_seconds: u64,
    /// Nanosecondes de la même lecture.
    pub utc_nanos: u64,
    /// TSC lu aussitôt après `GetTime`.
    pub utc_tsc: u64,
}

impl BootInfo {
    /// Vrai si la carte mémoire transmise est tronquée.
    pub fn is_truncated(&self) -> bool {
        self.flags & BOOT_INFO_TRUNCATED != 0
    }

    /// Vrai si l'heure UTC transmise est valide.
    pub fn has_utc(&self) -> bool {
        self.flags & BOOT_INFO_UTC != 0
    }

    /// Vrai pour un démarrage de diagnostic ([`BOOT_INFO_DIAGNOSTIC`]).
    pub fn is_diagnostic(&self) -> bool {
        self.flags & BOOT_INFO_DIAGNOSTIC != 0
    }

    /// Vrai si le chargeur a dû rendre `Reserved` des régions de mémoire
    /// vive que la projection physique ne couvrait pas.
    pub fn unmapped_regions_reserved(&self) -> bool {
        self.flags & BOOT_INFO_UNMAPPED_RESERVED != 0
    }
}

/// Vrai si la signature `magic` et la version `version`, lues par le noyau
/// avant de considérer la structure comme un `BootInfo`, sont celles
/// attendues : seule une structure de ce format a des champs valides.
pub fn is_valid_header(magic: u64, version: u32) -> bool {
    magic == BOOT_INFO_MAGIC && version == BOOT_INFO_VERSION
}

/// Vrai si `phys_offset`, champ du `BootInfo` reçu, est le début de la
/// projection physique que le noyau attend (`PHYS_OFFSET`) : le chargeur
/// y a projeté la mémoire vive, toute autre valeur est un contrat rompu.
pub fn is_valid_phys_offset(phys_offset: u64) -> bool {
    phys_offset == PHYS_OFFSET
}

/// Vrai si `[start, start + len)` est dans la moitié de la projection
/// physique, `[PHYS_OFFSET, KERNEL_BASE)` (bornes calculées sans
/// débordement).
fn in_physmap_half(start: u64, len: u64) -> bool {
    start >= PHYS_OFFSET && start.checked_add(len).is_some_and(|end| end <= KERNEL_BASE)
}

/// Vrai si `addr`, adresse du `BootInfo` reçue par le noyau, est alignée
/// pour un `BootInfo` et si la structure entière est dans la moitié de la
/// projection physique (`PHYS_OFFSET` inclus, `KERNEL_BASE` exclu) : ni
/// nulle, ni dans la moitié basse, ni dans le noyau.
pub fn is_boot_info_address(addr: u64) -> bool {
    addr.is_multiple_of(align_of::<BootInfo>() as u64)
        && in_physmap_half(addr, size_of::<BootInfo>() as u64)
}

/// Adresse de la suite [`BootInfoSmbios`] du `BootInfo` d'adresse `info`
/// (déjà acceptée par [`is_boot_info_address`]), si ses 8 octets tiennent
/// eux aussi dans la moitié de la projection physique. Le noyau ne
/// l'appelle que si [`BOOT_INFO_SMBIOS`] est posé, et vérifie encore que la
/// page est projetée avant de lire.
pub fn boot_info_smbios_address(info: u64) -> Option<u64> {
    let at = info.checked_add(BOOT_INFO_SMBIOS_OFFSET as u64)?;
    in_physmap_half(at, size_of::<BootInfoSmbios>() as u64).then_some(at)
}

/// Vrai si `len` régions à partir de `ptr` (champs `regions_ptr` et
/// `regions_len` du `BootInfo`) forment une tranche que le noyau peut
/// construire : aucune région (adresse alors indifférente), ou `ptr`
/// aligné pour une `MemoryRegion`, `len` d'au plus `isize::MAX` octets et
/// tout le tableau dans la moitié de la projection physique.
pub fn are_valid_regions(ptr: u64, len: u64) -> bool {
    let size = size_of::<MemoryRegion>() as u64;
    len == 0
        || (ptr.is_multiple_of(align_of::<MemoryRegion>() as u64)
            && len <= isize::MAX as u64 / size
            && in_physmap_half(ptr, len * size))
}

/// Date rendue par `GetTime` (champs de `EFI_TIME`) ; `time_zone` absent
/// pour `EFI_UNSPECIFIED_TIMEZONE`, pris alors pour UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EfiTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub nanosecond: u32,
    /// Minutes, `-1440..=1440` ; `Localtime = UTC - TimeZone` (UEFI 2.10,
    /// 8.3, `EFI_TIME`).
    pub time_zone: Option<i16>,
}

fn is_leap(year: u64) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

/// Secondes Unix et nanosecondes de `t`, ou `None` si un champ sort de ses
/// bornes (année 1970 à 9999, jour du mois, heure, fuseau) ou si l'instant
/// précède 1970. Seconde intercalaire (60) refusée.
pub fn efi_time_to_unix(t: &EfiTime) -> Option<(u64, u32)> {
    const DAYS: [u64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let year = u64::from(t.year);
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&t.month)
        || t.hour > 23
        || t.minute > 59
        || t.second > 59
        || t.nanosecond >= 1_000_000_000
        || t.time_zone.is_some_and(|z| !(-1440..=1440).contains(&z))
    {
        return None;
    }
    let month = usize::from(t.month - 1);
    let month_days = DAYS[month] + u64::from(month == 1 && is_leap(year));
    if t.day == 0 || u64::from(t.day) > month_days {
        return None;
    }
    let mut days: u64 = (1970..year).map(|y| 365 + u64::from(is_leap(y))).sum();
    days += (0..month)
        .map(|m| DAYS[m] + u64::from(m == 1 && is_leap(year)))
        .sum::<u64>();
    days += u64::from(t.day) - 1;
    let local =
        days * 86_400 + u64::from(t.hour) * 3600 + u64::from(t.minute) * 60 + u64::from(t.second);
    // UTC = Localtime + TimeZone.
    let zone = i64::from(t.time_zone.unwrap_or(0)) * 60;
    let utc = i64::try_from(local).ok()?.checked_add(zone)?;
    Some((u64::try_from(utc).ok()?, t.nanosecond))
}

/// Verdict sur l'image de démarrage annoncée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootImageCheck {
    /// Adresse et longueur nulles.
    Absent,
    /// Dans la projection physique, au début d'une page, entièrement dans
    /// des régions `Loader` contiguës.
    Valid,
    /// Toute autre chose.
    Invalid,
}

/// Vérifie l'image de démarrage `(addr, len)` du `BootInfo` contre les
/// régions transmises : la mémoire `Loader` reste réservée au noyau, une
/// image ailleurs pourrait être réutilisée sous lui. Carte tronquée
/// (`truncated`) : la région de l'image peut manquer ; chaque région
/// transmise qu'elle touche doit alors être `Loader` (ni `Usable`, que le
/// noyau donne, ni `Kernel` ou réservée). Dans les deux cas, le noyau
/// vérifie en plus que l'image ne touche aucune de ses propres pages
/// `Loader` (image du noyau, pile, tables, `BootInfo`, régions) : ce
/// contrôle-ci ne les connaît pas.
pub fn boot_image_check(
    regions: &[MemoryRegion],
    addr: u64,
    len: u64,
    truncated: bool,
) -> BootImageCheck {
    if addr == 0 && len == 0 {
        return BootImageCheck::Absent;
    }
    if len == 0 || !addr.is_multiple_of(PAGE_SIZE) || !in_physmap_half(addr, len) {
        return BootImageCheck::Invalid;
    }
    let (mut at, end) = (addr - PHYS_OFFSET, addr - PHYS_OFFSET + len);
    if truncated {
        let foreign = regions.iter().any(|r| {
            r.kind != MemoryKind::Loader
                && at < r.start.saturating_add(r.len_bytes())
                && r.start < end
        });
        return if foreign {
            BootImageCheck::Invalid
        } else {
            BootImageCheck::Valid
        };
    }
    // Régions triées par début : on avance de région `Loader` en région
    // `Loader` tant qu'elles se suivent sans trou.
    for r in regions {
        let r_end = r
            .start
            .saturating_add(r.page_count.saturating_mul(PAGE_SIZE));
        if r.kind == MemoryKind::Loader && r.start <= at && at < r_end {
            at = r_end;
            if at >= end {
                return BootImageCheck::Valid;
            }
        }
    }
    BootImageCheck::Invalid
}

/// Trames de l'image de démarrage : `boot_image` (adresse dans la
/// projection physique, comme le chargeur la transmet) et sa longueur
/// donnent l'adresse **physique** de sa première page et son nombre de
/// pages (la fin de la dernière page est mise à zéro par le chargeur).
/// `None` pour une adresse hors de la projection physique, non alignée, ou
/// une longueur nulle.
pub fn boot_image_frames(addr: u64, len: u64) -> Option<(u64, u64)> {
    if len == 0 || !addr.is_multiple_of(PAGE_SIZE) || !in_physmap_half(addr, len) {
        return None;
    }
    Some((addr - PHYS_OFFSET, len.div_ceil(PAGE_SIZE)))
}

/// Refus de la région du journal préservé par [`preserved_log_region`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreservedLogRefusal {
    /// Plus d'une région `PreservedLog`.
    Several,
    /// Autre taille que [`dmesg::PRESERVED_LOG_PAGES`] pages.
    Size,
    /// Début non aligné sur une page, nul, ou fin au-delà de
    /// [`LOADER_ALLOCATION_MAX`].
    Address,
    /// Chevauche une autre région de la carte.
    Overlap,
}

/// Adresse physique de la région du journal préservé dans `regions`
/// (`Ok(None)` : le chargeur n'en a pas réservé). Le noyau ne l'emploie
/// que si elle est seule de son genre, de la taille du format, alignée,
/// sous la limite des allocations du chargeur, et qu'aucune autre région
/// ne la chevauche : sinon il s'en passe et le dit.
pub fn preserved_log_region(regions: &[MemoryRegion]) -> Result<Option<u64>, PreservedLogRefusal> {
    let mut found = None;
    for (i, r) in regions.iter().enumerate() {
        if r.kind != MemoryKind::PreservedLog {
            continue;
        }
        if found.is_some() {
            return Err(PreservedLogRefusal::Several);
        }
        if r.page_count != dmesg::PRESERVED_LOG_PAGES {
            return Err(PreservedLogRefusal::Size);
        }
        let bytes = dmesg::PRESERVED_LOG_BYTES as u64;
        if r.start == 0
            || !r.start.is_multiple_of(PAGE_SIZE)
            || r.start > LOADER_ALLOCATION_MAX - bytes
        {
            return Err(PreservedLogRefusal::Address);
        }
        let end = r.start + bytes;
        let overlaps = regions.iter().enumerate().any(|(j, o)| {
            j != i
                && o.start < end
                && o.page_count
                    .checked_mul(PAGE_SIZE)
                    .and_then(|len| o.start.checked_add(len))
                    .is_none_or(|o_end| o_end > r.start)
        });
        if overlaps {
            return Err(PreservedLogRefusal::Overlap);
        }
        found = Some(r.start);
    }
    Ok(found)
}

/// Drapeaux de `BootInfo` : carte tronquée ou non, régions non projetées
/// rendues `Reserved` ou non.
pub const fn boot_flags(truncated: bool, unmapped_reserved: bool) -> u32 {
    let mut flags = 0;
    if truncated {
        flags |= BOOT_INFO_TRUNCATED;
    }
    if unmapped_reserved {
        flags |= BOOT_INFO_UNMAPPED_RESERVED;
    }
    flags
}

/// Total des octets de mémoire `Usable` (saturé à `u64::MAX`). Suppose
/// qu'aucune région `Usable` n'en chevauche une autre (invariant posé par
/// le chargeur, `clip_usable`, et vérifié par le noyau,
/// `has_overlapping_usable`) : sinon un octet serait compté deux fois, ou
/// compté libre alors qu'il est réservé.
pub fn usable_bytes(regions: &[MemoryRegion]) -> u64 {
    regions
        .iter()
        .filter(|r| r.kind == MemoryKind::Usable)
        .fold(0u64, |acc, r| acc.saturating_add(r.len_bytes()))
}

/// Octets de mémoire vive que décrit `regions` : ce que le noyau distribue
/// (`Usable`), ce qu'il occupe ou garde (`Loader`, `Kernel`, journal
/// préservé) et les deux réserves de l'ACPI. Ni les zones du micrologiciel
/// ni les périphériques : c'est moins que la mémoire installée, et la
/// mémoire vive hors de la projection physique (rendue `Reserved` par le
/// chargeur) n'y est pas. Sature au lieu de déborder.
pub fn ram_bytes(regions: &[MemoryRegion]) -> u64 {
    regions
        .iter()
        .filter(|r| r.kind.is_ram_like() || r.kind == MemoryKind::PreservedLog)
        .fold(0u64, |acc, r| acc.saturating_add(r.len_bytes()))
}

/// Normalise une carte mémoire (typiquement fournie par le firmware) :
/// supprime les entrées vides (`page_count == 0`), trie par
/// `(start, kind)`, puis fusionne les régions exactement adjacentes et de
/// même nature. Renvoie la nouvelle longueur ; le reste de la tranche est
/// sans signification.
///
/// Les régions qui se chevauchent sont laissées telles quelles, sans
/// fusion ni troncature : les régions `Usable` sont ensuite rognées par
/// `clip_usable`.
pub fn normalize(regions: &mut [MemoryRegion]) -> usize {
    // Compactage des entrées non vides.
    let mut len = 0;
    for i in 0..regions.len() {
        if regions[i].page_count != 0 {
            regions[len] = regions[i];
            len += 1;
        }
    }
    if len == 0 {
        return 0;
    }
    regions[..len].sort_unstable_by_key(|r| (r.start, r.kind as u32));
    let mut last = 0;
    for i in 1..len {
        let next = regions[i];
        let current = &mut regions[last];
        if current.kind == next.kind && current.end() == next.start {
            current.page_count = current.page_count.saturating_add(next.page_count);
        } else {
            last += 1;
            regions[last] = next;
        }
    }
    last + 1
}

/// Vrai si les régions non vides `a` et `b` partagent au moins un octet
/// (fins saturées à `u64::MAX`).
fn overlaps(a: &MemoryRegion, b: &MemoryRegion) -> bool {
    a.page_count != 0 && b.page_count != 0 && a.start < b.end() && b.start < a.end()
}

/// Région `Usable` des pages entières de `[start, end)` (`None` si aucune).
fn usable_between(start: u64, end: u64) -> Option<MemoryRegion> {
    let pages = end.saturating_sub(start) / PAGE_SIZE;
    (pages != 0).then_some(MemoryRegion {
        start,
        page_count: pages,
        kind: MemoryKind::Usable,
    })
}

/// Rogne, en place, chaque région `Usable` des `len` premières de
/// `regions` (carte déjà normalisée, `regions.len()` places en tout)
/// contre chaque autre région qu'elle chevauche : la région non
/// utilisable gagne (une mémoire réservée n'est jamais annoncée libre),
/// deux régions `Usable` qui se chevauchent n'en font qu'une. Une région
/// `Usable` qui en contient une autre est coupée en deux : la moitié droite
/// prend une place libre après les `len` premières ; s'il n'y en a plus,
/// elle est perdue et la carte est dite tronquée (`truncated`), jamais
/// écrite au-delà du tableau. Renormalise si quelque chose a changé ;
/// renvoie la nouvelle longueur. Ni allocation ni service : le chargeur
/// l'appelle après la sortie des services de démarrage. Ensuite, aucune
/// région `Usable` ne chevauche une autre région (`has_overlapping_usable`).
pub fn clip_usable(regions: &mut [MemoryRegion], len: usize) -> FilledRegions {
    let mut len = len.min(regions.len());
    let mut truncated = false;
    let mut changed = false;
    let mut i = 0;
    while i < len {
        let mut j = 0;
        while regions[i].kind == MemoryKind::Usable && regions[i].page_count != 0 && j < len {
            let (usable, other) = (regions[i], regions[j]);
            if j == i || !overlaps(&usable, &other) {
                j += 1;
                continue;
            }
            changed = true;
            if other.kind == MemoryKind::Usable {
                // Union dans `i` ; elle peut chevaucher une région déjà
                // comparée : on recommence.
                let start = usable.start.min(other.start);
                let end = usable.end().max(other.end());
                regions[i].start = start;
                regions[i].page_count = (end - start) / PAGE_SIZE;
                regions[j].page_count = 0;
                j = 0;
                continue;
            }
            let left = usable_between(usable.start, other.start);
            let right = usable_between(other.end(), usable.end());
            match (left, right) {
                (Some(left), Some(right)) => {
                    regions[i] = left;
                    if let Some(slot) = regions.get_mut(len) {
                        *slot = right;
                        len += 1;
                    } else {
                        truncated = true;
                    }
                }
                (Some(piece), None) | (None, Some(piece)) => regions[i] = piece,
                (None, None) => regions[i].page_count = 0,
            }
            j += 1;
        }
        i += 1;
    }
    if changed {
        len = normalize(&mut regions[..len]);
    }
    FilledRegions { len, truncated }
}

/// Vrai si une région `Usable` non vide de `regions` chevauche une autre
/// région non vide, quelle que soit sa nature : le noyau le vérifie à son
/// entrée (`memory: overlapping regions`), le chargeur l'ayant exclu par
/// `clip_usable`.
pub fn has_overlapping_usable(regions: &[MemoryRegion]) -> bool {
    regions.iter().enumerate().any(|(i, a)| {
        a.kind == MemoryKind::Usable
            && regions
                .iter()
                .enumerate()
                .any(|(j, b)| i != j && overlaps(a, b))
    })
}

/// Types de mémoire de la spécification UEFI (`EFI_MEMORY_TYPE`) dont la
/// nature n'est pas `Reserved`.
const EFI_RESERVED_MEMORY_TYPE: u32 = 0;
const EFI_LOADER_CODE: u32 = 1;
const EFI_LOADER_DATA: u32 = 2;
const EFI_BOOT_SERVICES_CODE: u32 = 3;
const EFI_BOOT_SERVICES_DATA: u32 = 4;
const EFI_CONVENTIONAL_MEMORY: u32 = 7;
const EFI_ACPI_RECLAIM_MEMORY: u32 = 9;
const EFI_ACPI_MEMORY_NVS: u32 = 10;
const EFI_RUNTIME_SERVICES_CODE: u32 = 5;
const EFI_RUNTIME_SERVICES_DATA: u32 = 6;
const EFI_UNUSABLE_MEMORY: u32 = 8;
const EFI_MEMORY_MAPPED_IO: u32 = 11;
const EFI_MEMORY_MAPPED_IO_PORT_SPACE: u32 = 12;
const EFI_PAL_CODE: u32 = 13;
const EFI_PERSISTENT_MEMORY: u32 = 14;
const EFI_UNACCEPTED_MEMORY: u32 = 15;

/// Nature, pour le noyau, d'un type de mémoire UEFI brut `uefi_type` ;
/// `kernel_type` est le type propre au noyau que le chargeur a donné à ses
/// segments et à sa pile. Les services de démarrage et le code du chargeur
/// sont libres après le passage de relais ; ses données (tables de pages,
/// `BootInfo`, régions) restent réservées. Seule la MMIO
/// (`EfiMemoryMappedIO`, `EfiMemoryMappedIOPortSpace`) est `Reserved`,
/// dérivable par un pilote. `EfiReservedMemoryType` est `FirmwareReserved`
/// (de la mémoire vive que le micrologiciel garde : reprise de veille,
/// mémoire volée par un processeur graphique intégré ; ou un espace de
/// périphérique, comme l'ECAM sous OVMF). Tout le reste est `Firmware`,
/// jamais donné : services d'exécution, mémoire défectueuse, code PAL,
/// mémoire persistante, mémoire non acceptée et tout type inconnu (OEM,
/// système, à venir), qui peut être de la mémoire vive. Numéros : énumération `EFI_MEMORY_TYPE` (UEFI 2.10,
/// 7.2, reprise par `MdePkg/Include/Uefi/UefiMultiPhase.h` d'EDK2).
pub fn memory_kind_from_uefi(uefi_type: u32, kernel_type: u32) -> MemoryKind {
    if uefi_type == kernel_type {
        return MemoryKind::Kernel;
    }
    match uefi_type {
        EFI_CONVENTIONAL_MEMORY
        | EFI_BOOT_SERVICES_CODE
        | EFI_BOOT_SERVICES_DATA
        | EFI_LOADER_CODE => MemoryKind::Usable,
        EFI_LOADER_DATA => MemoryKind::Loader,
        EFI_ACPI_RECLAIM_MEMORY => MemoryKind::AcpiReclaimable,
        EFI_ACPI_MEMORY_NVS => MemoryKind::AcpiNvs,
        EFI_RUNTIME_SERVICES_CODE
        | EFI_RUNTIME_SERVICES_DATA
        | EFI_UNUSABLE_MEMORY
        | EFI_PAL_CODE
        | EFI_PERSISTENT_MEMORY
        | EFI_UNACCEPTED_MEMORY => MemoryKind::Firmware,
        EFI_RESERVED_MEMORY_TYPE => MemoryKind::FirmwareReserved,
        EFI_MEMORY_MAPPED_IO | EFI_MEMORY_MAPPED_IO_PORT_SPACE => MemoryKind::Reserved,
        _ => MemoryKind::Firmware,
    }
}

/// Pages qu'une carte UEFI (paires type brut, nombre de pages) montre
/// tenues : tout sauf la mémoire libre (`EfiConventionalMemory`) et celle
/// des services de démarrage (`EfiBootServicesCode`/`Data`, que le firmware
/// alloue et rend pour lui-même). Une allocation du chargeur (données,
/// type propre au noyau) y apparaît ; une page rendue en disparaît. Saturé
/// à `u64::MAX`.
pub fn held_pages(entries: impl IntoIterator<Item = (u32, u64)>) -> u64 {
    entries
        .into_iter()
        .filter(|(ty, _)| {
            !matches!(
                *ty,
                EFI_CONVENTIONAL_MEMORY | EFI_BOOT_SERVICES_CODE | EFI_BOOT_SERVICES_DATA
            )
        })
        .fold(0u64, |acc, (_, pages)| acc.saturating_add(pages))
}

/// Bilan des pages après un échec du chargement (fonctionnalité `selftest`
/// du chargeur), d'après les pages tenues avant et après (`held_pages`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreedVerdict {
    /// Autant de pages qu'avant : tout a été rendu.
    Freed,
    /// Pages encore tenues en plus.
    Leaked(u64),
    /// Pages rendues en trop (tenues en moins qu'avant).
    Overfreed(u64),
    /// Une des deux cartes était illisible.
    Unknown,
}

/// Compare les pages tenues avant (`before`) et après (`after`) l'échec.
pub fn freed_verdict(before: Option<u64>, after: Option<u64>) -> FreedVerdict {
    match (before, after) {
        (Some(before), Some(after)) if after > before => FreedVerdict::Leaked(after - before),
        (Some(before), Some(after)) if after < before => FreedVerdict::Overfreed(before - after),
        (Some(_), Some(_)) => FreedVerdict::Freed,
        _ => FreedVerdict::Unknown,
    }
}

impl core::fmt::Display for FreedVerdict {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Freed => f.write_str("boot: freed"),
            Self::Leaked(pages) => write!(f, "boot: LEAKED {pages} pages"),
            Self::Overfreed(pages) => write!(f, "boot: OVERFREED {pages} pages"),
            Self::Unknown => f.write_str("boot: LEAKED ? pages (memory map unavailable)"),
        }
    }
}

/// Entrées réservées en plus de la carte relevée avant la sortie des
/// services de démarrage : la carte finale peut s'être fragmentée.
const SPARE_REGIONS: usize = 32;

/// Nombre de régions à réserver avant la sortie des services de
/// démarrage, pour une carte de `entries` entrées.
pub const fn region_capacity(entries: usize) -> usize {
    entries.saturating_add(SPARE_REGIONS)
}

/// Résultat de `fill_regions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilledRegions {
    /// Régions valides au début de la destination, après normalisation.
    pub len: usize,
    /// Des régions de la source n'ont pas trouvé de place.
    pub truncated: bool,
}

/// Copie `source` dans `dest` tant qu'il y a de la place, puis normalise
/// (voir `normalize`). `truncated` signale une source plus longue que
/// `dest` : les régions en trop sont perdues, jamais écrites ailleurs.
pub fn fill_regions(
    dest: &mut [MemoryRegion],
    source: impl IntoIterator<Item = MemoryRegion>,
) -> FilledRegions {
    let mut source = source.into_iter();
    let mut count = 0;
    for (slot, region) in dest.iter_mut().zip(source.by_ref()) {
        *slot = region;
        count += 1;
    }
    let truncated = source.next().is_some();
    FilledRegions {
        len: normalize(&mut dest[..count]),
        truncated,
    }
}

impl MemoryKind {
    /// Vrai pour la mémoire vive (`Usable`, `Loader`, `Kernel`,
    /// `AcpiReclaimable`, `AcpiNvs`) : ce que la projection physique couvre,
    /// et elle seule.
    pub const fn is_ram_like(self) -> bool {
        matches!(
            self,
            Self::Usable | Self::Loader | Self::Kernel | Self::AcpiReclaimable | Self::AcpiNvs
        )
    }
}

/// Vrai si la plage physique `[start, start + len)` (bornée à la fin de
/// l'espace d'adressage) a au moins un octet dans une région `Usable` de
/// `regions` : l'allocateur de trames pourrait la distribuer.
pub fn overlaps_usable(regions: &[MemoryRegion], start: u64, len: u64) -> bool {
    let end = start.saturating_add(len);
    start < end
        && regions.iter().any(|r| {
            r.kind == MemoryKind::Usable
                && start < r.start.saturating_add(r.len_bytes())
                && r.start < end
        })
}

/// Vrai si une région de mémoire vive de `regions` contient l'adresse
/// physique `addr`.
pub fn is_ram_like_at(regions: &[MemoryRegion], addr: u64) -> bool {
    regions.iter().any(|r| {
        r.kind.is_ram_like()
            && addr
                .checked_sub(r.start)
                .is_some_and(|off| off < r.len_bytes())
    })
}

/// Rend `Reserved`, en place, chaque région de mémoire vive
/// (`MemoryKind::is_ram_like`) de `regions` que la projection physique ne
/// couvre pas entièrement : `is_mapped(start, len)` dit si les octets
/// `[start, start + len)` ont été projetés. Une région dont la taille en
/// octets déborde est rendue `Reserved` sans demander. Renvoie vrai si au
/// moins une région a changé. Ni allocation ni tri : le chargeur l'appelle
/// sur la carte finale, après la sortie des services de démarrage, pour que
/// le noyau ne reçoive jamais comme utilisable une mémoire qu'il ne voit
/// pas.
pub fn reserve_unmapped(
    regions: &mut [MemoryRegion],
    mut is_mapped: impl FnMut(u64, u64) -> bool,
) -> bool {
    let mut changed = false;
    for region in regions.iter_mut().filter(|r| r.kind.is_ram_like()) {
        let mapped = region
            .page_count
            .checked_mul(PAGE_SIZE)
            .is_some_and(|len| is_mapped(region.start, len));
        if !mapped {
            region.kind = MemoryKind::Reserved;
            changed = true;
        }
    }
    changed
}

/// Première région `Usable` non vide dont la première ou la dernière page
/// n'est pas projetée : `is_mapped(p)` dit si la page physique qui commence
/// à `p` l'est. Une région dont la dernière page déborde est désignée sans
/// demander. `None` si toutes le sont.
pub fn first_unmapped_usable(
    regions: &[MemoryRegion],
    mut is_mapped: impl FnMut(u64) -> bool,
) -> Option<MemoryRegion> {
    regions
        .iter()
        .filter(|r| r.kind == MemoryKind::Usable && r.page_count != 0)
        .find(|r| {
            let last = (r.page_count - 1)
                .checked_mul(PAGE_SIZE)
                .and_then(|offset| r.start.checked_add(offset));
            !last.is_some_and(|last| is_mapped(r.start) && is_mapped(last))
        })
        .copied()
}

/// Décision du contrôle « `addr` n'est pas dans la projection physique ».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NonRamCheck {
    /// La carte entière ne range pas `addr` dans la mémoire vive : son alias
    /// ne doit pas être projeté.
    Check,
    /// La carte range `addr` dans la mémoire vive : il est légitimement
    /// projeté, rien n'est contrôlé.
    ListedAsRam,
    /// La carte est tronquée : une région de mémoire vive qui contenait
    /// `addr` a pu être perdue, rien n'est contrôlé.
    MapTruncated,
}

/// Faut-il contrôler que l'alias de `addr` n'est pas projeté, d'après la
/// carte transmise `regions` et son drapeau `truncated` ? Une carte
/// tronquée ne prouve pas que `addr` n'est pas de la mémoire vive : le
/// contrôle est alors sauté, avant même de la consulter.
pub fn non_ram_check(regions: &[MemoryRegion], truncated: bool, addr: u64) -> NonRamCheck {
    if truncated {
        NonRamCheck::MapTruncated
    } else if is_ram_like_at(regions, addr) {
        NonRamCheck::ListedAsRam
    } else {
        NonRamCheck::Check
    }
}

/// Ce que la carte dit de la plage du tampon d'écran annoncé par le
/// chargeur (voir [`screen_span`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenSpan {
    /// Plage `[start, end)` du tampon, arrondie à la page, entièrement hors
    /// de toute mémoire utilisable, du noyau, du chargeur, de l'ACPI et des
    /// services d'exécution : chaque page est hors carte, MMIO déclarée
    /// (`Reserved`) ou mémoire réservée par le micrologiciel
    /// (`FirmwareReserved`).
    Device { start: u64, end: u64 },
    /// La plage touche une région de ce genre (la première de la carte) :
    /// le tampon n'est pas dérivable, pas même en partie.
    Touches(MemoryKind),
    /// Pas de tampon, adresse hors d'une frontière de page, taille nulle ou
    /// plage qui dépasse l'espace d'adressage.
    Invalid,
}

/// Plage du tampon d'écran `fb` (pas × hauteur × 4 octets, arrondie à la
/// page) jugée contre la carte `regions`. Le micrologiciel désigne cette
/// plage comme l'affichage (GOP) et le noyau y écrit déjà ses lignes : là
/// où il la range dans de la mémoire qu'il réserve sans dire ce qu'elle
/// est (`EfiReservedMemoryType`, la mémoire qu'un processeur graphique
/// intégré prend à la mémoire vive), elle reste dérivable de la racine des
/// périphériques, elle et rien autour. Tout ou rien : une seule page dans
/// une région d'un autre genre, et la plage entière est refusée.
pub fn screen_span(fb: &FramebufferInfo, regions: &[MemoryRegion]) -> ScreenSpan {
    // Quatre octets par point ; u32 × u32 tient sur 64 bits, pas toujours
    // son quadruple.
    let bytes = (u64::from(fb.stride) * u64::from(fb.height)).checked_mul(4);
    let start = fb.addr;
    let end = bytes
        .and_then(|bytes| start.checked_add(bytes))
        .and_then(|end| end.checked_next_multiple_of(4096));
    let Some(end) = end.filter(|&end| end > start) else {
        return ScreenSpan::Invalid;
    };
    if start == 0 || fb.width == 0 || !start.is_multiple_of(4096) {
        return ScreenSpan::Invalid;
    }
    span_within(
        start,
        end,
        regions,
        &[MemoryKind::Reserved, MemoryKind::FirmwareReserved],
    )
}

/// `[start, end)` jugée contre la carte : `Device` si aucune page n'est
/// dans une région d'un genre hors de `allowed` (hors carte : permis),
/// sinon le genre de la première région touchée.
pub(crate) fn span_within(
    start: u64,
    end: u64,
    regions: &[MemoryRegion],
    allowed: &[MemoryKind],
) -> ScreenSpan {
    let touched = regions.iter().find(|r| {
        let region_end = r.start.saturating_add(r.page_count.saturating_mul(4096));
        !allowed.contains(&r.kind) && r.start < end && start < region_end
    });
    match touched {
        Some(r) => ScreenSpan::Touches(r.kind),
        None => ScreenSpan::Device { start, end },
    }
}

/// Marque d'un binaire de test (`BASALTE-TEST-BUILD: `) gardée à l'envers :
/// le chargeur qui la cherche ne la porte pas lui-même (`cargo xtask dist`
/// la refuse dans le chargeur comme dans le noyau).
const TEST_BUILD_MARK_REVERSED: &[u8] = b" :DLIUB-TSET-ETLASAB";

/// Le binaire `image` porte-t-il la marque d'une construction de test
/// (noyau ou chargeur compilé avec une fonctionnalité de test) ? Le
/// chargeur l'annonce (`boot: test kernel`) avant de lancer le noyau.
pub fn is_test_build(image: &[u8]) -> bool {
    let n = TEST_BUILD_MARK_REVERSED.len();
    image.windows(n).any(|w| {
        w.iter()
            .zip(TEST_BUILD_MARK_REVERSED.iter().rev())
            .all(|(a, b)| a == b)
    })
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use super::MemoryKind::*;
    use super::*;

    #[test]
    fn a_test_build_is_recognised_by_its_mark_anywhere() {
        assert!(is_test_build(
            b"\x7fELF..BASALTE-TEST-BUILD: debug syscalls.."
        ));
        assert!(is_test_build(b"BASALTE-TEST-BUILD: "));
        assert!(!is_test_build(b"\x7fELF..BASALTE-TEST-BUILD .."));
        assert!(!is_test_build(b"BASALTE-TEST-BUILD:"));
        assert!(!is_test_build(b""));
        // La marque n'est pas écrite à l'endroit dans le code qui la cherche.
        assert!(!TEST_BUILD_MARK_REVERSED.starts_with(b"BASALTE"));
    }

    fn region(start: u64, page_count: u64, kind: MemoryKind) -> MemoryRegion {
        MemoryRegion {
            start,
            page_count,
            kind,
        }
    }

    fn info(magic: u64, version: u32) -> BootInfo {
        BootInfo {
            magic,
            version,
            flags: 0,
            phys_offset: PHYS_OFFSET,
            regions_ptr: core::ptr::null(),
            regions_len: 0,
            framebuffer: FramebufferInfo {
                addr: 0,
                width: 0,
                height: 0,
                stride: 0,
                format: PixelFormat::Rgb,
            },
            rsdp: 0,
            tsc_hz: 0,
            cpuid_tsc_hz: 0,
            boot_image: 0,
            boot_image_len: 0,
            utc_seconds: 0,
            utc_nanos: 0,
            utc_tsc: 0,
        }
    }

    #[test]
    fn usable_bytes_counts_only_usable() {
        let r = [
            region(0, 16, Usable),
            region(0x10000, 4, Reserved),
            region(0x14000, 240, Usable),
        ];
        assert_eq!(usable_bytes(&r), 256 * 4096);
    }

    #[test]
    fn ram_bytes_counts_every_kind_of_ram_and_nothing_else() {
        let r = [
            region(0, 16, Usable),
            region(0x10000, 4, Reserved),
            region(0x14000, 2, Loader),
            region(0x16000, 3, Kernel),
            region(0x19000, 5, AcpiReclaimable),
            region(0x1E000, 7, AcpiNvs),
            region(0x25000, 11, MemoryKind::PreservedLog),
            region(0x30000, 13, MemoryKind::Firmware),
            region(0x40000, 17, MemoryKind::FirmwareReserved),
        ];
        assert_eq!(ram_bytes(&r), (16 + 2 + 3 + 5 + 7 + 11) * 4096);
        assert!(usable_bytes(&r) <= ram_bytes(&r));
        assert_eq!(ram_bytes(&[]), 0);
    }

    #[test]
    fn ram_bytes_saturates_instead_of_overflowing() {
        let r = [region(0, u64::MAX, Kernel), region(0x1000, 1, Usable)];
        assert_eq!(ram_bytes(&r), u64::MAX);
    }

    #[test]
    fn usable_bytes_saturates_instead_of_overflowing() {
        let r = [region(0, u64::MAX, Usable), region(0x1000, 1, Usable)];
        assert_eq!(usable_bytes(&r), u64::MAX);
    }

    #[test]
    fn normalize_sorts_and_merges_adjacent_same_kind() {
        let mut r = [
            region(0x3000, 1, Usable),
            region(0x0, 1, Usable),
            region(0x1000, 2, Usable),
            region(0x4000, 1, Reserved),
        ];
        let n = normalize(&mut r);
        assert_eq!(
            &r[..n],
            &[region(0x0, 4, Usable), region(0x4000, 1, Reserved)]
        );
    }

    #[test]
    fn normalize_keeps_a_gap_unmerged() {
        let mut r = [region(0x2000, 1, Usable), region(0x0, 1, Usable)];
        let n = normalize(&mut r);
        assert_eq!(
            &r[..n],
            &[region(0x0, 1, Usable), region(0x2000, 1, Usable)]
        );
    }

    #[test]
    fn normalize_keeps_adjacent_regions_of_different_kinds() {
        let mut r = [region(0x0, 1, Usable), region(0x1000, 1, Loader)];
        let n = normalize(&mut r);
        assert_eq!(
            &r[..n],
            &[region(0x0, 1, Usable), region(0x1000, 1, Loader)]
        );
    }

    #[test]
    fn normalize_of_empty_is_zero() {
        assert_eq!(normalize(&mut []), 0);
    }

    #[test]
    fn header_validity_rejects_wrong_magic_and_version() {
        assert!(is_valid_header(BOOT_INFO_MAGIC, BOOT_INFO_VERSION));
        assert!(!is_valid_header(BOOT_INFO_MAGIC ^ 1, BOOT_INFO_VERSION));
        assert!(!is_valid_header(BOOT_INFO_MAGIC, BOOT_INFO_VERSION + 1));
        assert!(!is_valid_header(BOOT_INFO_MAGIC, BOOT_INFO_VERSION - 1));
    }

    #[test]
    fn truncation_is_bit_0_of_the_flags() {
        assert_eq!(BOOT_INFO_TRUNCATED, 1);
        assert_eq!(boot_flags(false, false), 0);
        assert_eq!(boot_flags(true, false), BOOT_INFO_TRUNCATED);
        let mut bi = info(BOOT_INFO_MAGIC, BOOT_INFO_VERSION);
        assert!(!bi.is_truncated());
        bi.flags = boot_flags(true, false);
        assert!(bi.is_truncated());
        assert!(!bi.unmapped_regions_reserved());
        // Les bits réservés n'en tiennent pas lieu.
        bi.flags = !BOOT_INFO_TRUNCATED;
        assert!(!bi.is_truncated());
    }

    #[test]
    fn normalize_drops_zero_length_entries_and_merges_across_them() {
        let mut r = [
            region(0x0, 1, Usable),
            region(0x1000, 0, Reserved),
            region(0x1000, 1, Usable),
            region(0x9000, 0, Usable),
        ];
        let n = normalize(&mut r);
        assert_eq!(&r[..n], &[region(0x0, 2, Usable)]);
    }

    #[test]
    fn normalize_leaves_overlapping_regions_unmerged() {
        let mut r = [region(0x0, 4, Usable), region(0x2000, 4, Usable)];
        let n = normalize(&mut r);
        assert_eq!(
            &r[..n],
            &[region(0x0, 4, Usable), region(0x2000, 4, Usable)]
        );
    }

    #[test]
    fn normalize_orders_same_start_by_kind() {
        let mut r = [region(0x0, 1, Kernel), region(0x0, 1, Usable)];
        let n = normalize(&mut r);
        assert_eq!(&r[..n], &[region(0x0, 1, Usable), region(0x0, 1, Kernel)]);
    }

    #[test]
    fn unmapped_regions_reserved_is_bit_1_of_the_flags() {
        assert_eq!(BOOT_INFO_UNMAPPED_RESERVED, 1 << 1);
        assert_eq!(boot_flags(false, true), BOOT_INFO_UNMAPPED_RESERVED);
        assert_eq!(
            boot_flags(true, true),
            BOOT_INFO_TRUNCATED | BOOT_INFO_UNMAPPED_RESERVED
        );
        let mut bi = info(BOOT_INFO_MAGIC, BOOT_INFO_VERSION);
        assert!(!bi.unmapped_regions_reserved());
        bi.flags = boot_flags(false, true);
        assert!(bi.unmapped_regions_reserved());
        assert!(!bi.is_truncated());
        // Les autres bits n'en tiennent pas lieu.
        bi.flags = !BOOT_INFO_UNMAPPED_RESERVED;
        assert!(!bi.unmapped_regions_reserved());
    }

    /// Plages projetées d'un test : `[start, start + len)` couvert si
    /// contenu dans l'une d'elles.
    fn mapped_in(ranges: &[(u64, u64)]) -> impl FnMut(u64, u64) -> bool + '_ {
        |start, len| {
            ranges
                .iter()
                .any(|&(s, l)| start >= s && start - s <= l && len <= l - (start - s))
        }
    }

    #[test]
    fn ram_like_regions_outside_the_mapped_ranges_become_reserved() {
        let mut r = [
            region(0, 0xA0, Usable),
            region(0xA_0000, 0x60, Reserved),
            region(0x10_0000, 0x100, Usable),
            region(0x20_0000, 0x10, Loader),
            region(0x30_0000, 0x10, AcpiNvs),
        ];
        // La deuxième région de mémoire vive n'a été projetée qu'en partie,
        // la dernière pas du tout.
        let mapped = [(0, 0xA_0000), (0x10_0000, 0x8_0000), (0x20_0000, 0x1_0000)];
        assert!(reserve_unmapped(&mut r, mapped_in(&mapped)));
        assert_eq!(
            r,
            [
                region(0, 0xA0, Usable),
                region(0xA_0000, 0x60, Reserved),
                region(0x10_0000, 0x100, Reserved),
                region(0x20_0000, 0x10, Loader),
                region(0x30_0000, 0x10, Reserved),
            ]
        );
    }

    #[test]
    fn a_fully_mapped_map_is_left_alone() {
        let mut r = [region(0, 0xA0, Usable), region(0xA_0000, 0x60, Reserved)];
        let before = r;
        // Une région réservée n'est jamais demandée : rien n'est projeté là.
        assert!(!reserve_unmapped(&mut r, mapped_in(&[(0, 0xA_0000)])));
        assert_eq!(r, before);
        assert!(!reserve_unmapped(&mut [], mapped_in(&[])));
    }

    #[test]
    fn every_ram_like_kind_is_checked_and_its_exact_bytes_are_asked() {
        for kind in [Usable, Loader, Kernel, AcpiReclaimable, AcpiNvs] {
            let mut r = [region(0x1000, 3, kind)];
            let mut asked = std::vec::Vec::new();
            assert!(reserve_unmapped(&mut r, |s, l| {
                asked.push((s, l));
                false
            }));
            assert_eq!(asked, [(0x1000, 0x3000)], "{kind:?}");
            assert_eq!(r[0].kind, Reserved, "{kind:?}");
        }
    }

    /// Version 11 : le genre `PreservedLog` vaut 8, n'est pas de la
    /// mémoire vive pour la projection physique (le noyau la projette
    /// lui-même), et aucun type UEFI ne le donne : seul le chargeur le
    /// pose, sur la région qu'il a réservée.
    #[test]
    fn the_preserved_log_kind_is_outside_the_physmap_and_never_derived_from_uefi() {
        assert_eq!(MemoryKind::PreservedLog as u32, 8);
        assert!(!MemoryKind::PreservedLog.is_ram_like());
        for ty in 0..64 {
            for kernel in [0x8000_0000u32, 0x8000_0001] {
                assert_ne!(memory_kind_from_uefi(ty, kernel), PreservedLog, "{ty}");
            }
        }
        assert!(!overlaps_usable(
            &[region(0x10_0000, dmesg::PRESERVED_LOG_PAGES, PreservedLog)],
            0x10_0000,
            4096
        ));
    }

    #[test]
    fn the_smbios_entry_follows_the_boot_info_and_only_its_flag_announces_it() {
        assert_eq!(BOOT_INFO_SMBIOS, 0x20);
        assert_eq!(BOOT_INFO_SMBIOS_OFFSET, core::mem::size_of::<BootInfo>());
        assert_eq!(BOOT_INFO_SMBIOS_OFFSET % 8, 0);
        assert_eq!(
            core::mem::offset_of!(BootInfoWithSmbios, smbios),
            BOOT_INFO_SMBIOS_OFFSET
        );
        assert_eq!(core::mem::offset_of!(BootInfoWithSmbios, info), 0);
        assert_eq!(core::mem::size_of::<BootInfoSmbios>(), 8);
        // La suite est à son décalage, dans la projection physique ou pas
        // du tout.
        let size = BOOT_INFO_SMBIOS_OFFSET as u64;
        assert_eq!(
            boot_info_smbios_address(PHYS_OFFSET + 0x1000),
            Some(PHYS_OFFSET + 0x1000 + size)
        );
        assert_eq!(
            boot_info_smbios_address(KERNEL_BASE - size - 8),
            Some(KERNEL_BASE - 8)
        );
        assert_eq!(boot_info_smbios_address(KERNEL_BASE - size - 7), None);
        assert_eq!(boot_info_smbios_address(KERNEL_BASE - size), None);
        assert_eq!(boot_info_smbios_address(u64::MAX - 8), None);
        assert_eq!(boot_info_smbios_address(0x1000), None);
        // Aucun autre drapeau ne le pose.
        assert_eq!(boot_flags(true, true) & BOOT_INFO_SMBIOS, 0);
        assert_eq!(
            (BOOT_INFO_UTC | BOOT_INFO_DIAGNOSTIC | BOOT_INFO_SCREEN_MAPPED) & BOOT_INFO_SMBIOS,
            0
        );
    }

    #[test]
    fn firmware_data_is_one_whole_region_the_firmware_keeps() {
        let r = [
            region(0x1000, 4, Usable),
            region(0x5000, 2, MemoryKind::Firmware),
            region(0x7000, 2, MemoryKind::FirmwareReserved),
            region(0x9000, 1, AcpiReclaimable),
            region(0xA000, 1, AcpiNvs),
            region(0xB000, 1, Reserved),
            region(0xC000, 1, Loader),
            region(0xD000, 1, Kernel),
            region(0xE000, 1, MemoryKind::PreservedLog),
        ];
        for (start, len) in [
            (0x5000, 0x2000),
            (0x5000, 1),
            (0x6FFF, 1),
            (0x7000, 0x2000),
            (0x9000, 0x1000),
            (0xA000, 0x1000),
        ] {
            assert!(in_firmware_data(&r, start, len), "{start:#x}+{len:#x}");
        }
        for (start, len) in [
            // Vide, distribuable, périphérique, chargeur, noyau, journal.
            (0x5000, 0),
            (0x1000, 0x1000),
            (0xB000, 0x10),
            (0xC000, 0x10),
            (0xD000, 0x10),
            (0xE000, 0x10),
            // Un octet avant, un octet après, à cheval sur deux régions.
            (0x4FFF, 2),
            (0x5000, 0x2001),
            (0x6FFF, 2),
            (0x8FFF, 2),
            // Hors de la carte, débordement.
            (0x10_0000, 0x10),
            (u64::MAX, 2),
            (0x5000, u64::MAX),
        ] {
            assert!(!in_firmware_data(&r, start, len), "{start:#x}+{len:#x}");
        }
        assert!(!in_firmware_data(&[], 0x5000, 1));
    }

    #[test]
    fn the_diagnostic_flag_is_bit_three_and_set_by_the_loader_alone() {
        assert_eq!(BOOT_INFO_DIAGNOSTIC, 8);
        assert_eq!(BOOT_INFO_FLAGS, 0b11_1111);
        let mut bi = info(BOOT_INFO_MAGIC, BOOT_INFO_VERSION);
        assert!(!bi.is_diagnostic());
        bi.flags = boot_flags(true, true) | BOOT_INFO_UTC;
        assert!(!bi.is_diagnostic());
        bi.flags |= BOOT_INFO_DIAGNOSTIC;
        assert!(bi.is_diagnostic() && bi.is_truncated() && bi.has_utc());
    }

    #[test]
    fn the_preserved_log_region_is_used_only_alone_sized_aligned_and_apart() {
        use PreservedLogRefusal::*;
        let pages = dmesg::PRESERVED_LOG_PAGES;
        let log = |start| region(start, pages, PreservedLog);
        // Aucune : le noyau s'en passe.
        assert_eq!(preserved_log_region(&[]), Ok(None));
        assert_eq!(
            preserved_log_region(&[region(0, 0xA0, Usable), region(0x10_0000, 64, Loader)]),
            Ok(None)
        );
        // Une, bien formée, où qu'elle soit dans la carte.
        let good = [
            region(0, 0xA0, Usable),
            log(0x7F00_0000),
            region(0x7F01_0000, 16, Usable),
        ];
        assert_eq!(preserved_log_region(&good), Ok(Some(0x7F00_0000)));
        // Deux.
        assert_eq!(
            preserved_log_region(&[log(0x10_0000), log(0x20_0000)]),
            Err(Several)
        );
        // Autre taille.
        for bad in [0, 1, pages - 1, pages + 1, u64::MAX] {
            assert_eq!(
                preserved_log_region(&[region(0x10_0000, bad, PreservedLog)]),
                Err(Size),
                "{bad}"
            );
        }
        // Adresse nulle, non alignée, ou région au-delà de la limite.
        for bad in [
            0,
            0x10_0800,
            LOADER_ALLOCATION_MAX - 0xFFF,
            LOADER_ALLOCATION_MAX + 1,
            !0xFFF,
        ] {
            assert_eq!(preserved_log_region(&[log(bad)]), Err(Address), "{bad:#x}");
        }
        // Chevauchée par une autre région, d'un côté ou de l'autre, ou par
        // une région dont la taille déborde.
        for other in [
            region(0x7F00_F000, 1, Usable),
            region(0x7EFF_F000, 2, Loader),
            region(0x7F00_0000, pages, Reserved),
            region(0x1000, u64::MAX, Usable),
        ] {
            assert_eq!(
                preserved_log_region(&[other, log(0x7F00_0000)]),
                Err(Overlap),
                "{other:?}"
            );
            assert_eq!(
                preserved_log_region(&[log(0x7F00_0000), other]),
                Err(Overlap)
            );
        }
        // Voisines exactes : pas un chevauchement.
        assert_eq!(
            preserved_log_region(&[
                region(0x7EFF_F000, 1, Usable),
                log(0x7F00_0000),
                region(0x7F01_0000, 1, Usable)
            ]),
            Ok(Some(0x7F00_0000))
        );
    }

    #[test]
    fn a_region_whose_size_overflows_is_reserved_without_asking() {
        let mut r = [region(0x1000, u64::MAX, Usable)];
        assert!(reserve_unmapped(&mut r, |_, _| panic!("taille impossible")));
        assert_eq!(r[0].kind, Reserved);
    }

    #[test]
    fn usable_regions_must_have_their_first_and_last_page_mapped() {
        let r = [
            region(0, 0xA0, Usable),
            region(0xA_0000, 0x60, Reserved),
            region(0x10_0000, 0x100, Usable),
            region(0x20_0000, 1, Usable),
        ];
        let mut asked = std::vec::Vec::new();
        assert_eq!(
            first_unmapped_usable(&r, |p| {
                asked.push(p);
                true
            }),
            None
        );
        // Première et dernière page de chaque région `Usable`, rien d'autre.
        assert_eq!(
            asked,
            [0, 0x9_F000, 0x10_0000, 0x1F_F000, 0x20_0000, 0x20_0000]
        );
        // Dernière page d'une région absente : c'est cette région.
        assert_eq!(
            first_unmapped_usable(&r, |p| p != 0x1F_F000),
            Some(region(0x10_0000, 0x100, Usable))
        );
        // Les autres natures ne sont pas contrôlées.
        let other = [region(0, 4, Loader), region(0x4000, 4, Reserved)];
        assert_eq!(first_unmapped_usable(&other, |_| false), None);
        // Une région vide n'a aucune page à contrôler.
        assert_eq!(
            first_unmapped_usable(&[region(0, 0, Usable)], |_| false),
            None
        );
    }

    #[test]
    fn a_usable_region_whose_last_page_overflows_is_unmapped() {
        let r = [region(u64::MAX - 0xFFF, 2, Usable)];
        assert_eq!(first_unmapped_usable(&r, |_| true), Some(r[0]));
    }

    #[test]
    fn shared_layout_is_pinned() {
        assert_eq!(core::mem::size_of::<FramebufferInfo>(), 24);
        assert_eq!(core::mem::size_of::<BootInfo>(), 128);
        assert_eq!(core::mem::align_of::<BootInfo>(), 8);
        assert_eq!(BOOT_INFO_VERSION, 11);
        assert_eq!(core::mem::offset_of!(BootInfo, boot_image), 88);
        assert_eq!(core::mem::offset_of!(BootInfo, utc_tsc), 120);
        // `flags` occupe le bourrage qui suivait `version`.
        assert_eq!(core::mem::offset_of!(BootInfo, magic), 0);
        assert_eq!(core::mem::offset_of!(BootInfo, version), 8);
        assert_eq!(core::mem::offset_of!(BootInfo, flags), 12);
        assert_eq!(core::mem::size_of_val(&info(0, 0).flags), 4);
        assert_eq!(core::mem::offset_of!(BootInfo, phys_offset), 16);
        assert_eq!(core::mem::offset_of!(BootInfo, regions_ptr), 24);
        assert_eq!(core::mem::offset_of!(BootInfo, regions_len), 32);
        assert_eq!(core::mem::offset_of!(BootInfo, framebuffer), 40);
        assert_eq!(core::mem::offset_of!(BootInfo, rsdp), 64);
        assert_eq!(core::mem::offset_of!(BootInfo, tsc_hz), 72);
        assert_eq!(core::mem::offset_of!(BootInfo, cpuid_tsc_hz), 80);
        assert_eq!(MemoryKind::Kernel as u32, 5);
        assert_eq!(MemoryKind::Firmware as u32, 6);
        assert_eq!(MemoryKind::FirmwareReserved as u32, 7);
        assert_eq!(PixelFormat::Bgr as u32, 1);
        assert_eq!(BOOT_INFO_MAGIC.to_be_bytes(), *b"SILEX_BI");
    }

    #[test]
    fn layout_is_stable() {
        assert_eq!(core::mem::size_of::<MemoryRegion>(), 24);
    }
    /// Type propre au noyau donné par le chargeur (`0x80000000`).
    const KERNEL_TYPE: u32 = 0x8000_0000;

    #[test]
    fn every_uefi_memory_type_has_its_kind() {
        let expected = [
            (0, FirmwareReserved), // EfiReservedMemoryType
            (1, Usable),           // EfiLoaderCode
            (2, Loader),           // EfiLoaderData
            (3, Usable),           // EfiBootServicesCode
            (4, Usable),           // EfiBootServicesData
            (5, Firmware),         // EfiRuntimeServicesCode
            (6, Firmware),         // EfiRuntimeServicesData
            (7, Usable),           // EfiConventionalMemory
            (8, Firmware),         // EfiUnusableMemory
            (9, AcpiReclaimable),  // EfiACPIReclaimMemory
            (10, AcpiNvs),         // EfiACPIMemoryNVS
            (11, Reserved),        // EfiMemoryMappedIO
            (12, Reserved),        // EfiMemoryMappedIOPortSpace
            (13, Firmware),        // EfiPalCode
            (14, Firmware),        // EfiPersistentMemory
            (15, Firmware),        // EfiUnacceptedMemoryType
            (KERNEL_TYPE, Kernel), // type propre au noyau
        ];
        for (ty, kind) in expected {
            assert_eq!(memory_kind_from_uefi(ty, KERNEL_TYPE), kind, "type {ty:#x}");
        }
    }

    #[test]
    fn unknown_uefi_memory_types_are_firmware() {
        // Un type inconnu (réservé, OEM, système) peut être de la mémoire
        // vive : jamais dérivable comme un périphérique.
        for ty in [16, 0x7000_0000, 0x7FFF_FFFF, 0x8000_0001, u32::MAX] {
            assert_eq!(
                memory_kind_from_uefi(ty, KERNEL_TYPE),
                Firmware,
                "type {ty:#x}"
            );
        }
    }

    #[test]
    fn firmware_memory_is_neither_ram_nor_reserved() {
        // Hors de la projection physique, comme `Reserved`, mais distinct :
        // la racine des périphériques l'exclut, alors que `Reserved`
        // (`EfiMemoryMappedIO`) y reste dérivable. `FirmwareReserved`
        // (`EfiReservedMemoryType`, mémoire vive réservée ou ECAM sous
        // OVMF) est exclu aussi, sauf l'ECAM que la MCFG désigne.
        for kind in [Firmware, FirmwareReserved] {
            assert!(!kind.is_ram_like());
            assert_ne!(kind, Reserved);
        }
        assert_ne!(Firmware, FirmwareReserved);
    }

    #[test]
    fn the_kernel_type_is_a_parameter() {
        assert_eq!(memory_kind_from_uefi(0x8000_0001, 0x8000_0001), Kernel);
        assert_eq!(memory_kind_from_uefi(KERNEL_TYPE, 0x8000_0001), Firmware);
    }

    #[test]
    fn held_pages_ignore_free_and_boot_services_memory() {
        let map = [
            (0, 1),            // EfiReservedMemoryType
            (1, 2),            // EfiLoaderCode
            (2, 4),            // EfiLoaderData
            (3, 1000),         // EfiBootServicesCode
            (4, 2000),         // EfiBootServicesData
            (6, 8),            // EfiRuntimeServicesData
            (7, 50_000),       // EfiConventionalMemory
            (10, 16),          // EfiACPIMemoryNVS
            (KERNEL_TYPE, 32), // type propre au noyau
        ];
        assert_eq!(held_pages(map), 1 + 2 + 4 + 8 + 16 + 32);
        assert_eq!(held_pages([]), 0);
        assert_eq!(held_pages([(7, 10), (3, 1), (4, 1)]), 0);
    }

    #[test]
    fn held_pages_saturate() {
        assert_eq!(held_pages([(2, u64::MAX), (2, 1)]), u64::MAX);
    }

    #[test]
    fn region_capacity_keeps_a_margin_of_32() {
        assert_eq!(region_capacity(0), 32);
        assert_eq!(region_capacity(100), 132);
    }

    fn empty() -> MemoryRegion {
        region(0, 0, Reserved)
    }

    #[test]
    fn fill_regions_copies_and_normalizes_what_fits() {
        let mut dest = [empty(); 4];
        let source = [
            region(0x2000, 1, Usable),
            region(0x0, 2, Usable),
            region(0x3000, 1, Reserved),
        ];
        let filled = fill_regions(&mut dest, source);
        assert_eq!(
            filled,
            FilledRegions {
                len: 2,
                truncated: false
            }
        );
        assert_eq!(
            &dest[..2],
            &[region(0x0, 3, Usable), region(0x3000, 1, Reserved)]
        );
    }

    #[test]
    fn fill_regions_exactly_full_is_not_truncated() {
        let mut dest = [empty(); 2];
        let source = [region(0x0, 1, Usable), region(0x4000, 1, Usable)];
        let filled = fill_regions(&mut dest, source);
        assert_eq!(
            filled,
            FilledRegions {
                len: 2,
                truncated: false
            }
        );
    }

    #[test]
    fn fill_regions_reports_truncation() {
        let mut dest = [empty(); 2];
        let source = [
            region(0x0, 1, Usable),
            region(0x4000, 1, Usable),
            region(0x8000, 1, Usable),
        ];
        let filled = fill_regions(&mut dest, source);
        assert_eq!(
            filled,
            FilledRegions {
                len: 2,
                truncated: true
            }
        );
        assert_eq!(
            &dest[..2],
            &[region(0x0, 1, Usable), region(0x4000, 1, Usable)]
        );
        assert!(fill_regions(&mut [], [region(0, 1, Usable)]).truncated);
    }

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn physmap_limit_keeps_the_physical_mapping_below_the_kernel() {
        // `PHYS_OFFSET + p` reste sous `KERNEL_BASE` pour toute adresse
        // physique `p` projetée, donc loin de la pile et de sa page de garde.
        assert_eq!(PHYS_OFFSET + PHYSMAP_LIMIT, KERNEL_BASE);
        assert_eq!(PHYSMAP_LIMIT, 0x7FFF_8000_0000);
        assert_eq!(PHYSMAP_LIMIT % (2 * MIB), 0);
    }

    #[test]
    fn ram_like_kinds_are_the_ones_the_physmap_covers() {
        for kind in [Usable, Loader, Kernel, AcpiReclaimable, AcpiNvs] {
            assert!(kind.is_ram_like(), "{kind:?}");
        }
        assert!(!Reserved.is_ram_like());
    }

    #[test]
    fn a_range_overlaps_usable_memory_when_one_byte_is_in_a_usable_region() {
        let r = [
            region(0x1000, 2, Usable),
            region(0x3000, 1, AcpiReclaimable),
            region(0x4000, 1, Usable),
        ];
        assert!(overlaps_usable(&r, 0x2FFF, 1));
        assert!(overlaps_usable(&r, 0x2F00, 0x200));
        assert!(!overlaps_usable(&r, 0x3000, 0x1000));
        assert!(overlaps_usable(&r, 0x3000, 0x1001));
        assert!(overlaps_usable(&r, 0x0, 0x1001));
        assert!(!overlaps_usable(&r, 0x0, 0x1000));
        assert!(!overlaps_usable(&r, 0x2000, 0));
        assert!(!overlaps_usable(&r, 0x5000, u64::MAX));
        assert!(overlaps_usable(&r, 0x4FFF, u64::MAX));
    }

    #[test]
    fn ram_like_at_looks_for_a_ram_like_region_containing_the_address() {
        let r = [
            region(0, 0xA0, Usable),
            region(0xA_0000, 0x60, Reserved),
            region(0x10_0000, 16, Loader),
        ];
        assert!(is_ram_like_at(&r, 0));
        assert!(is_ram_like_at(&r, 0x9_FFFF));
        assert!(!is_ram_like_at(&r, 0xA_0000));
        assert!(!is_ram_like_at(&r, 0xF_FFFF));
        assert!(is_ram_like_at(&r, 0x10_0000));
        assert!(is_ram_like_at(&r, 0x10_FFFF));
        assert!(!is_ram_like_at(&r, 0x11_0000));
        assert!(!is_ram_like_at(&[], 0));
        // Région au sommet de la mémoire : fin saturée, sans débordement.
        assert!(is_ram_like_at(
            &[region(u64::MAX - 0xFFF, 1, Usable)],
            u64::MAX
        ));
    }

    #[test]
    fn the_non_ram_check_runs_only_on_a_whole_map_that_says_non_ram() {
        let r = [region(0, 0xA0, Usable), region(0xA_0000, 0x60, Reserved)];
        assert_eq!(non_ram_check(&r, false, 0xA_0000), NonRamCheck::Check);
        // Rangée dans la mémoire vive : rien à contrôler.
        let ram = [region(0, 0x100, Usable)];
        assert_eq!(
            non_ram_check(&ram, false, 0xA_0000),
            NonRamCheck::ListedAsRam
        );
        // Carte tronquée : une région de mémoire vive qui contenait
        // l'adresse a pu être perdue, le contrôle est sauté, que l'adresse
        // paraisse ou non dans la mémoire vive.
        assert_eq!(non_ram_check(&r, true, 0xA_0000), NonRamCheck::MapTruncated);
        assert_eq!(
            non_ram_check(&ram, true, 0xA_0000),
            NonRamCheck::MapTruncated
        );
        assert_eq!(
            non_ram_check(&[], true, 0xA_0000),
            NonRamCheck::MapTruncated
        );
        // Carte entière et vide : l'adresse n'est pas de la mémoire vive.
        assert_eq!(non_ram_check(&[], false, 0xA_0000), NonRamCheck::Check);
    }

    #[test]
    fn boot_info_address_must_lie_in_the_physical_mapping_half() {
        let size = core::mem::size_of::<BootInfo>() as u64;
        assert!(is_boot_info_address(PHYS_OFFSET));
        assert!(is_boot_info_address(PHYS_OFFSET + 0x7_F000));
        assert!(is_boot_info_address(KERNEL_BASE - size));
        // Nul, moitié basse, juste sous la projection.
        for bad in [0, 0x1000, PHYS_OFFSET - 8] {
            assert!(!is_boot_info_address(bad), "{bad:#x}");
        }
        // Dans le noyau, ou à cheval sur `KERNEL_BASE`.
        for bad in [KERNEL_BASE, KERNEL_BASE - size + 8, u64::MAX - 7] {
            assert!(!is_boot_info_address(bad), "{bad:#x}");
        }
        // Mal aligné.
        assert!(!is_boot_info_address(PHYS_OFFSET + 4));
    }

    #[test]
    fn regions_must_be_aligned_bounded_and_in_the_physical_mapping_half() {
        let size = core::mem::size_of::<MemoryRegion>() as u64;
        assert!(are_valid_regions(PHYS_OFFSET + 72, 100));
        assert!(are_valid_regions(KERNEL_BASE - 2 * size, 2));
        // Aucune région : rien n'est lu, l'adresse est indifférente.
        assert!(are_valid_regions(0, 0));
        // Nulle, moitié basse, mal alignée.
        assert!(!are_valid_regions(0, 1));
        assert!(!are_valid_regions(0x1000, 1));
        assert!(!are_valid_regions(PHYS_OFFSET + 4, 1));
        // Fin dans le noyau.
        assert!(!are_valid_regions(KERNEL_BASE - size, 2));
        assert!(!are_valid_regions(KERNEL_BASE, 1));
        // Longueur au-delà de `isize::MAX` octets, ou dont la taille déborde.
        let too_many = (isize::MAX as u64) / size + 1;
        assert!(!are_valid_regions(PHYS_OFFSET, too_many));
        assert!(!are_valid_regions(PHYS_OFFSET, u64::MAX));
    }

    #[test]
    fn freed_verdict_compares_held_pages_before_and_after() {
        use std::string::ToString;
        assert_eq!(freed_verdict(Some(10), Some(10)), FreedVerdict::Freed);
        assert_eq!(freed_verdict(Some(10), Some(13)), FreedVerdict::Leaked(3));
        assert_eq!(freed_verdict(Some(10), Some(4)), FreedVerdict::Overfreed(6));
        assert_eq!(freed_verdict(None, Some(4)), FreedVerdict::Unknown);
        assert_eq!(freed_verdict(Some(4), None), FreedVerdict::Unknown);
        let cases = [
            (FreedVerdict::Freed, "boot: freed"),
            (FreedVerdict::Leaked(3), "boot: LEAKED 3 pages"),
            (FreedVerdict::Overfreed(6), "boot: OVERFREED 6 pages"),
            (
                FreedVerdict::Unknown,
                "boot: LEAKED ? pages (memory map unavailable)",
            ),
        ];
        for (verdict, text) in cases {
            assert_eq!(verdict.to_string(), text);
        }
        // Écarts extrêmes, sans débordement.
        assert_eq!(
            freed_verdict(Some(0), Some(u64::MAX)),
            FreedVerdict::Leaked(u64::MAX)
        );
        assert_eq!(
            freed_verdict(Some(u64::MAX), Some(0)),
            FreedVerdict::Overfreed(u64::MAX)
        );
    }

    #[test]
    fn loader_allocations_end_at_the_last_byte_the_physical_mapping_reaches() {
        // Dernier octet permis : son alias est encore dans la projection…
        assert!(in_physmap_half(PHYS_OFFSET + LOADER_ALLOCATION_MAX, 1));
        // … l'octet suivant n'y est plus.
        assert!(!in_physmap_half(PHYS_OFFSET + LOADER_ALLOCATION_MAX + 1, 1));
        // Une page qui finit au dernier octet permis commence sur une trame.
        assert_eq!((LOADER_ALLOCATION_MAX + 1) % PAGE_SIZE, 0);
    }

    #[test]
    fn only_the_expected_phys_offset_is_valid() {
        assert!(is_valid_phys_offset(PHYS_OFFSET));
        assert!(!is_valid_phys_offset(0));
        assert!(!is_valid_phys_offset(PHYS_OFFSET + PAGE_SIZE));
        assert!(!is_valid_phys_offset(PHYS_OFFSET - PAGE_SIZE));
        assert!(!is_valid_phys_offset(KERNEL_BASE));
        assert!(!is_valid_phys_offset(u64::MAX));
    }

    const P: u64 = PAGE_SIZE;

    /// Carte `map` (normalisée d'abord) rognée dans un tableau de
    /// `capacity` places ; rend les régions retenues et le drapeau.
    fn clipped(map: &[MemoryRegion], capacity: usize) -> (std::vec::Vec<MemoryRegion>, bool) {
        let mut regions = std::vec![region(0, 0, Reserved); capacity];
        regions[..map.len()].copy_from_slice(map);
        let len = normalize(&mut regions[..map.len()]);
        let out = clip_usable(&mut regions, len);
        assert!(
            !has_overlapping_usable(&regions[..out.len]),
            "{:?}",
            &regions[..out.len]
        );
        (regions[..out.len].to_vec(), out.truncated)
    }

    #[test]
    fn a_usable_region_overlapped_on_its_left_is_clipped() {
        let map = [region(P, 4, Usable), region(0, 2, Reserved)];
        assert_eq!(
            clipped(&map, 2),
            (
                std::vec![region(0, 2, Reserved), region(2 * P, 3, Usable)],
                false
            )
        );
    }

    #[test]
    fn a_usable_region_overlapped_on_its_right_is_clipped() {
        let map = [region(P, 4, Usable), region(4 * P, 4, AcpiNvs)];
        assert_eq!(
            clipped(&map, 2),
            (
                std::vec![region(P, 3, Usable), region(4 * P, 4, AcpiNvs)],
                false
            )
        );
    }

    #[test]
    fn a_usable_region_containing_another_region_is_split_in_two() {
        let map = [region(0, 16, Usable), region(4 * P, 2, Loader)];
        assert_eq!(
            clipped(&map, 3),
            (
                std::vec![
                    region(0, 4, Usable),
                    region(4 * P, 2, Loader),
                    region(6 * P, 10, Usable)
                ],
                false
            )
        );
    }

    #[test]
    fn a_usable_region_inside_another_region_disappears() {
        let map = [region(0, 16, Kernel), region(4 * P, 2, Usable)];
        assert_eq!(clipped(&map, 2), (std::vec![region(0, 16, Kernel)], false));
    }

    #[test]
    fn identical_ranges_keep_only_the_non_usable_region() {
        let map = [region(8 * P, 4, Usable), region(8 * P, 4, AcpiReclaimable)];
        assert_eq!(
            clipped(&map, 2),
            (std::vec![region(8 * P, 4, AcpiReclaimable)], false)
        );
    }

    #[test]
    fn a_chain_of_overlaps_leaves_only_the_gaps_usable() {
        let map = [
            region(0, 16, Usable),
            region(P, 1, Reserved),
            region(3 * P, 1, AcpiNvs),
            region(8 * P, 10, Loader),
        ];
        assert_eq!(
            clipped(&map, 8),
            (
                std::vec![
                    region(0, 1, Usable),
                    region(P, 1, Reserved),
                    region(2 * P, 1, Usable),
                    region(3 * P, 1, AcpiNvs),
                    region(4 * P, 4, Usable),
                    region(8 * P, 10, Loader),
                ],
                false
            )
        );
        // Deux régions `Usable` qui se chevauchent n'en font qu'une, rognée.
        let map = [
            region(0, 8, Usable),
            region(4 * P, 8, Usable),
            region(10 * P, 1, Reserved),
        ];
        assert_eq!(
            clipped(&map, 4),
            (
                std::vec![
                    region(0, 10, Usable),
                    region(10 * P, 1, Reserved),
                    region(11 * P, 1, Usable)
                ],
                false
            )
        );
    }

    #[test]
    fn a_split_without_room_marks_the_map_truncated_and_never_overflows() {
        // Deux places : la moitié droite n'a pas de place, elle est perdue
        // (jamais annoncée utilisable) et la carte est dite tronquée.
        let map = [region(0, 16, Usable), region(4 * P, 2, Loader)];
        assert_eq!(
            clipped(&map, 2),
            (
                std::vec![region(0, 4, Usable), region(4 * P, 2, Loader)],
                true
            )
        );
    }

    #[test]
    fn a_map_without_overlap_is_left_as_is() {
        let map = [
            region(0, 4, Usable),
            region(4 * P, 4, Reserved),
            region(8 * P, 4, Usable),
        ];
        let (out, truncated) = clipped(&map, 3);
        assert_eq!(out, map);
        assert!(!truncated);
        // Deux régions non utilisables qui se chevauchent ne sont pas
        // l'affaire de ce rognage (aucune mémoire n'est annoncée libre).
        let map = [region(0, 4, Reserved), region(2 * P, 4, AcpiNvs)];
        assert_eq!(clipped(&map, 2), (map.to_vec(), false));
    }

    #[test]
    fn overlapping_usable_regions_are_detected() {
        assert!(!has_overlapping_usable(&[]));
        assert!(!has_overlapping_usable(&[
            region(0, 4, Usable),
            region(4 * P, 4, Reserved)
        ]));
        assert!(has_overlapping_usable(&[
            region(0, 4, Usable),
            region(3 * P, 4, Reserved)
        ]));
        assert!(has_overlapping_usable(&[
            region(3 * P, 4, Reserved),
            region(0, 4, Usable)
        ]));
        assert!(has_overlapping_usable(&[
            region(0, 4, Usable),
            region(2 * P, 1, Usable)
        ]));
        // Seules les régions `Usable` comptent ; une région vide ne
        // chevauche rien.
        assert!(!has_overlapping_usable(&[
            region(0, 4, Reserved),
            region(P, 4, AcpiNvs)
        ]));
        assert!(!has_overlapping_usable(&[
            region(0, 4, Usable),
            region(P, 0, Reserved)
        ]));
        // Fin saturée : pas de débordement.
        assert!(has_overlapping_usable(&[
            region(u64::MAX - P, u64::MAX, Usable),
            region(u64::MAX - 1, 1, Reserved)
        ]));
    }

    fn utc(
        (y, mo, d): (u16, u8, u8),
        (h, mi, s): (u8, u8, u8),
        ns: u32,
        tz: Option<i16>,
    ) -> Option<(u64, u32)> {
        efi_time_to_unix(&EfiTime {
            year: y,
            month: mo,
            day: d,
            hour: h,
            minute: mi,
            second: s,
            nanosecond: ns,
            time_zone: tz,
        })
    }

    #[test]
    fn the_utc_flag_is_bit_2() {
        let mut bi = info(BOOT_INFO_MAGIC, BOOT_INFO_VERSION);
        assert!(!bi.has_utc());
        bi.flags = BOOT_INFO_UTC;
        assert!(bi.has_utc() && !bi.is_truncated() && !bi.unmapped_regions_reserved());
        assert_eq!(BOOT_INFO_UTC, 4);
    }

    #[test]
    fn efi_time_converts_to_unix_seconds() {
        assert_eq!(utc((1970, 1, 1), (0, 0, 0), 0, None), Some((0, 0)));
        assert_eq!(
            utc((2000, 3, 1), (0, 0, 0), 5, None),
            Some((951_868_800, 5))
        );
        assert_eq!(
            utc((2024, 2, 29), (23, 59, 59), 0, Some(0)),
            Some((1_709_251_199, 0))
        );
        assert_eq!(
            utc((2026, 12, 8), (12, 0, 0), 0, None),
            Some((1_796_731_200, 0))
        );
    }

    #[test]
    fn the_time_zone_is_subtracted_from_local_time() {
        // UEFI : Localtime = UTC - TimeZone ; 60 = une heure à l'ouest.
        assert_eq!(utc((1970, 1, 1), (0, 0, 0), 0, Some(60)), Some((3600, 0)));
        assert_eq!(utc((1970, 1, 1), (2, 0, 0), 0, Some(-120)), Some((0, 0)));
        // Avant 1970 une fois corrigée : refusée.
        assert_eq!(utc((1970, 1, 1), (0, 0, 0), 0, Some(-60)), None);
    }

    #[test]
    fn an_invalid_efi_time_is_refused() {
        assert_eq!(utc((1969, 12, 31), (0, 0, 0), 0, None), None);
        assert_eq!(utc((2023, 2, 29), (0, 0, 0), 0, None), None);
        assert_eq!(utc((2100, 2, 29), (0, 0, 0), 0, None), None);
        assert_eq!(utc((2024, 13, 1), (0, 0, 0), 0, None), None);
        assert_eq!(utc((2024, 4, 31), (0, 0, 0), 0, None), None);
        assert_eq!(utc((2024, 1, 0), (0, 0, 0), 0, None), None);
        assert_eq!(utc((2024, 1, 1), (24, 0, 0), 0, None), None);
        assert_eq!(utc((2024, 1, 1), (0, 60, 0), 0, None), None);
        assert_eq!(utc((2024, 1, 1), (0, 0, 60), 0, None), None);
        assert_eq!(utc((2024, 1, 1), (0, 0, 0), 1_000_000_000, None), None);
        assert_eq!(utc((2024, 1, 1), (0, 0, 0), 0, Some(1441)), None);
        assert_eq!(utc((10000, 1, 1), (0, 0, 0), 0, None), None);
    }

    #[test]
    fn the_boot_image_frames_are_its_physical_pages() {
        let p = PHYS_OFFSET;
        assert_eq!(boot_image_frames(p + 0x20_0000, 1), Some((0x20_0000, 1)));
        assert_eq!(
            boot_image_frames(p + 0x20_0000, 2 * PAGE_SIZE + 1),
            Some((0x20_0000, 3))
        );
        assert_eq!(
            boot_image_frames(p + 0x20_0000, 2 * PAGE_SIZE),
            Some((0x20_0000, 2))
        );
        // Une adresse physique (pas de la projection), non alignée, vide,
        // ou qui sort de la projection : refusée.
        assert_eq!(boot_image_frames(0x20_0000, PAGE_SIZE), None);
        assert_eq!(boot_image_frames(p + 0x20_0008, PAGE_SIZE), None);
        assert_eq!(boot_image_frames(p + 0x20_0000, 0), None);
        assert_eq!(
            boot_image_frames(KERNEL_BASE - PAGE_SIZE, 2 * PAGE_SIZE),
            None
        );
        assert_eq!(boot_image_frames(p, u64::MAX), None);
    }

    #[test]
    fn the_boot_image_must_lie_in_loader_memory_of_the_physmap() {
        let r = [
            region(0x10_0000, 16, Usable),
            region(0x20_0000, 4, Loader),
            region(0x20_4000, 4, Loader),
            region(0x30_0000, 4, Kernel),
        ];
        let at = |phys: u64| PHYS_OFFSET + phys;
        assert_eq!(boot_image_check(&r, 0, 0, false), BootImageCheck::Absent);
        assert_eq!(
            boot_image_check(&r, at(0x20_0000), 0x8000, false),
            BootImageCheck::Valid
        );
        assert_eq!(
            boot_image_check(&r, at(0x20_1000), 10, false),
            BootImageCheck::Valid
        );
        // Déborde des régions `Loader`, ou ailleurs.
        assert_eq!(
            boot_image_check(&r, at(0x20_1000), 0x8000, false),
            BootImageCheck::Invalid
        );
        assert_eq!(
            boot_image_check(&r, at(0x10_0000), 10, false),
            BootImageCheck::Invalid
        );
        assert_eq!(
            boot_image_check(&r, at(0x30_0000), 10, false),
            BootImageCheck::Invalid
        );
        // Mal alignée, hors de la projection, longueur sans adresse.
        assert_eq!(
            boot_image_check(&r, at(0x20_0008), 10, false),
            BootImageCheck::Invalid
        );
        assert_eq!(
            boot_image_check(&r, 0x20_0000, 10, false),
            BootImageCheck::Invalid
        );
        assert_eq!(boot_image_check(&r, 0, 10, false), BootImageCheck::Invalid);
        assert_eq!(
            boot_image_check(&r, at(0x20_0000), u64::MAX, false),
            BootImageCheck::Invalid
        );
        // Carte tronquée : l'image peut sortir des régions transmises, mais
        // chaque région transmise qu'elle touche doit être `Loader`
        // (défaut de 0.4.18 : seules les régions `Usable` étaient exclues,
        // l'image pouvait couvrir le noyau ou une région réservée).
        assert_eq!(
            boot_image_check(&r, at(0x40_0000), 10, true),
            BootImageCheck::Valid
        );
        assert_eq!(
            boot_image_check(&r, at(0x20_2000), 0x4000, true),
            BootImageCheck::Valid
        );
        assert_eq!(
            boot_image_check(&r, at(0x30_0000), 10, true),
            BootImageCheck::Invalid
        );
        assert_eq!(
            boot_image_check(&r, at(0x2F_F000), 0x2000, true),
            BootImageCheck::Invalid
        );
        assert_eq!(
            boot_image_check(&r, at(0x10_0000), 10, true),
            BootImageCheck::Invalid
        );
        assert_eq!(
            boot_image_check(&r, at(0x20_0008), 10, true),
            BootImageCheck::Invalid
        );
    }

    /// Dette du jalon 1.7 : le format des points n'est pas cru sur parole.
    #[test]
    fn only_the_two_pixel_format_codes_are_valid() {
        assert!(is_valid_pixel_format(PixelFormat::Rgb as u32));
        assert!(is_valid_pixel_format(PixelFormat::Bgr as u32));
        for raw in [2, 3, 7, 0x100, 0x1_0000, u32::MAX] {
            assert!(!is_valid_pixel_format(raw), "{raw:#x}");
        }
    }

    fn screen(addr: u64, stride: u32, height: u32) -> FramebufferInfo {
        FramebufferInfo {
            addr,
            width: stride,
            height,
            stride,
            format: PixelFormat::Bgr,
        }
    }

    /// 800 × 600 points de 4 octets : 1 920 000 octets, 469 pages.
    const SCREEN_PAGES: u64 = 469;
    const SCREEN_AT: u64 = 0x7080_0000;
    const SCREEN_END: u64 = SCREEN_AT + SCREEN_PAGES * 4096;

    fn device(start: u64, end: u64) -> ScreenSpan {
        ScreenSpan::Device { start, end }
    }

    #[test]
    fn a_screen_outside_the_map_is_a_device_range_rounded_to_the_page() {
        let regions = [region(0x10_0000, 0x1000, Usable)];
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 800, 600), &regions),
            device(SCREEN_AT, SCREEN_END)
        );
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 800, 600), &[]),
            device(SCREEN_AT, SCREEN_END)
        );
        // 469 pages tout juste, puis un point de plus : une page de plus.
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 1, 480_256), &[]),
            device(SCREEN_AT, SCREEN_END)
        );
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 1, 480_257), &[]),
            device(SCREEN_AT, SCREEN_END + 4096)
        );
        // Un seul point : une page.
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 1, 1), &[]),
            device(SCREEN_AT, SCREEN_AT + 4096)
        );
    }

    #[test]
    fn a_screen_inside_reserved_firmware_memory_is_exactly_its_own_pages() {
        // Mémoire prise par un processeur graphique intégré : 64 Mio
        // réservés, le tampon au début.
        let regions = [
            region(0x10_0000, 0x7000, Usable),
            region(SCREEN_AT, 0x4000, FirmwareReserved),
        ];
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 800, 600), &regions),
            device(SCREEN_AT, SCREEN_END)
        );
        // Au milieu et à la fin de la région.
        let fb = screen(SCREEN_AT + 0x10_0000, 800, 600);
        assert_eq!(
            screen_span(&fb, &regions),
            device(SCREEN_AT + 0x10_0000, SCREEN_END + 0x10_0000)
        );
        let last = SCREEN_AT + (0x4000 - SCREEN_PAGES) * 4096;
        assert_eq!(
            screen_span(&screen(last, 800, 600), &regions),
            device(last, SCREEN_AT + 0x4000 * 4096)
        );
        // MMIO déclarée : dérivable de toute façon.
        let regions = [region(SCREEN_AT, 0x4000, Reserved)];
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 800, 600), &regions),
            device(SCREEN_AT, SCREEN_END)
        );
    }

    #[test]
    fn a_screen_across_reserved_memory_and_a_hole_is_a_device_range() {
        // Réservé puis trou, trou puis réservé, deux régions réservées.
        for regions in [
            [region(SCREEN_AT, 100, FirmwareReserved), empty()],
            [
                region(SCREEN_AT + 100 * 4096, 0x1000, FirmwareReserved),
                empty(),
            ],
            [
                region(SCREEN_AT, 100, FirmwareReserved),
                region(SCREEN_AT + 100 * 4096, 0x1000, Reserved),
            ],
        ] {
            assert_eq!(
                screen_span(&screen(SCREEN_AT, 800, 600), &regions),
                device(SCREEN_AT, SCREEN_END),
                "{regions:?}"
            );
        }
    }

    #[test]
    fn a_screen_that_touches_anything_else_is_refused_with_its_kind() {
        for kind in [
            Usable,
            AcpiReclaimable,
            AcpiNvs,
            Loader,
            Kernel,
            Firmware,
            PreservedLog,
        ] {
            // Région qui contient le tampon, qui le recouvre d'une page au
            // début, d'une page à la fin, ou qui est tout entière dedans.
            for (start, pages) in [
                (SCREEN_AT - 0x10_0000, 0x1000),
                (SCREEN_AT - 4096, 2),
                (SCREEN_END - 4096, 2),
                (SCREEN_AT + 10 * 4096, 1),
            ] {
                let regions = [
                    region(SCREEN_AT, 5, FirmwareReserved),
                    region(start, pages, kind),
                ];
                assert_eq!(
                    screen_span(&screen(SCREEN_AT, 800, 600), &regions),
                    ScreenSpan::Touches(kind),
                    "{kind:?} at {start:#x}"
                );
            }
        }
    }

    #[test]
    fn the_rounded_last_page_counts_as_touched() {
        // Un seul point : toute sa page compte.
        let fb = screen(SCREEN_AT, 1, 1);
        let regions = [region(SCREEN_AT, 1, Usable)];
        assert_eq!(screen_span(&fb, &regions), ScreenSpan::Touches(Usable));
        // 469 pages et un point : la 470e page est prise ; sans ce point,
        // elle ne l'est pas.
        let regions = [region(SCREEN_END, 1, Usable)];
        let fb = screen(SCREEN_AT, 1, 480_257);
        assert_eq!(screen_span(&fb, &regions), ScreenSpan::Touches(Usable));
        let fb = screen(SCREEN_AT, 1, 480_256);
        assert_eq!(screen_span(&fb, &regions), device(SCREEN_AT, SCREEN_END));
    }

    #[test]
    fn a_neighbouring_region_is_not_touched() {
        let regions = [
            region(SCREEN_AT - 0x10_0000, 0x100, Usable),
            region(SCREEN_END, 0x100, Usable),
            region(SCREEN_AT, SCREEN_PAGES, FirmwareReserved),
            // Régions vides aux deux bords : rien n'est touché.
            region(SCREEN_AT, 0, Kernel),
            region(SCREEN_END, 0, Kernel),
        ];
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 800, 600), &regions),
            device(SCREEN_AT, SCREEN_END)
        );
        // Une région vide posée dans le tampon le fait refuser : une carte
        // normalisée n'en porte pas, le doute va au refus.
        let regions = [region(SCREEN_AT + 4096, 0, Kernel)];
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 800, 600), &regions),
            ScreenSpan::Touches(Kernel)
        );
    }

    #[test]
    fn an_empty_unaligned_or_overflowing_screen_is_invalid() {
        let regions = [region(SCREEN_AT, 0x4000, FirmwareReserved)];
        for fb in [
            screen(0, 800, 600),
            screen(SCREEN_AT, 0, 600),
            screen(SCREEN_AT, 800, 0),
            screen(SCREEN_AT + 1, 800, 600),
            screen(SCREEN_AT + 0x800, 800, 600),
            // La fin dépasse 2^64, ou s'y arrête après l'arrondi.
            screen(!0xFFF, 800, 600),
            screen(!0xFFF, 1, 1),
            screen(0u64.wrapping_sub(SCREEN_PAGES * 4096), 800, 600),
            screen(0xFFFF_FFFF_0000_0000, u32::MAX, u32::MAX),
            // Taille de 2^64 + 2^33 octets : ni nulle, ni repliée à 8 Gio.
            screen(SCREEN_AT, 1 << 31, 1 << 31),
            screen(SCREEN_AT, 1 << 31, (1 << 31) + 1),
        ] {
            assert_eq!(screen_span(&fb, &regions), ScreenSpan::Invalid, "{fb:?}");
        }
        // Largeur nulle mais pas ≥ 1 : seul le pas compte pour la taille.
        let mut fb = screen(SCREEN_AT, 800, 600);
        fb.width = 0;
        assert_eq!(screen_span(&fb, &regions), ScreenSpan::Invalid);
        // Une région qui déborde est saturée, pas repliée.
        let regions = [region(!0xFFF, 16, Usable)];
        assert_eq!(
            screen_span(&screen(SCREEN_AT, 800, 600), &regions),
            device(SCREEN_AT, SCREEN_END)
        );
    }
}
