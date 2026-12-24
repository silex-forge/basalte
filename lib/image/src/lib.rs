//! Composition d'une image de démarrage de Basalte, sur l'hôte.
//!
//! Ce que fait `cargo xtask` pour ses scénarios, offert à qui assemble un
//! système hors de ce dépôt : une liste de programmes (nom, octets ;
//! `init` d'abord) et le texte d'un manifeste donnent l'image
//! `\silex\boot.img` que lit le noyau ([`boot_image`]). Chaque programme
//! est vérifié comme le noyau le vérifiera (`basalte_elf::pie`), le
//! manifeste est compilé contre eux (`basalte_manifest`) puis relu comme
//! `init` le relira.
//!
//! La crate dit aussi comment compiler ce qu'elle assemble : cible
//! ([`TARGET`]), drapeaux des programmes ([`USER_RUSTFLAGS`]) et du noyau
//! ([`KERNEL_RUSTFLAGS`]), mis au format de `CARGO_ENCODED_RUSTFLAGS` par
//! [`encoded_rustflags`] ; et où poser les fichiers sur la partition de
//! démarrage ([`esp_files`]).
//!
//! Aucun `unsafe`, aucune dépendance tierce, aucun accès au disque.
#![forbid(unsafe_code)]

use std::fmt;

use basalte_boot_info::{BOOT_IMAGE_PATH, KERNEL_PATH};
use basalte_elf::ElfError;
use basalte_manifest::{BuildError, Cap, MAX_BYTES, Manifest, text};

#[cfg(test)]
mod tests;

/// Nom de l'entrée du manifeste dans l'image de démarrage, celui que lit
/// `init`.
pub const MANIFEST_ENTRY: &str = "manifest";

/// Cible de compilation du noyau et des programmes.
pub const TARGET: &str = "x86_64-unknown-none";

/// Drapeaux des programmes : exécutables statiques indépendants de la
/// position ([`TARGET`] les lie ainsi dès que le modèle de relogement est
/// `pie`), chaque segment au début d'une page
/// (`-z separate-loadable-segments` de `ld.lld`) comme l'exige
/// `basalte_elf::pie`.
pub const USER_RUSTFLAGS: &[&str] = &[
    "-C",
    "relocation-model=pie",
    "-C",
    "link-arg=-zseparate-loadable-segments",
];

/// Drapeaux du noyau : code non relogeable, lié à une adresse fixe (ELF
/// `ET_EXEC`).
pub const KERNEL_RUSTFLAGS: &[&str] = &["-C", "relocation-model=static"];

/// Chemin UEFI où le microprogramme cherche le chargeur d'un support
/// amovible.
pub const FALLBACK_LOADER_PATH: &str = "\\EFI\\BOOT\\BOOTX64.EFI";

/// Séparateur des arguments de `CARGO_ENCODED_RUSTFLAGS`.
const ENCODED_SEPARATOR: char = '\x1f';

/// Drapeaux hérités de l'environnement, pris exactement comme cargo les
/// prend, suivis de `extra`, au format de `CARGO_ENCODED_RUSTFLAGS`.
/// `encoded` est la valeur de `CARGO_ENCODED_RUSTFLAGS`, `plain` celle de
/// `RUSTFLAGS` (`None` : variable absente). Ordre de cargo : si
/// `CARGO_ENCODED_RUSTFLAGS` est définie, elle seule compte, même vide
/// (vide : aucun drapeau ; sinon coupée sur `0x1F`) ; sinon, si `RUSTFLAGS`
/// est définie, elle est coupée sur l'espace, chaque morceau débarrassé
/// des blancs à ses extrémités, les morceaux vides écartés ; sinon, aucun.
/// Placés en dernier, les drapeaux de `extra` l'emportent sur un drapeau
/// hérité contraire.
///
/// À passer à cargo dans `CARGO_ENCODED_RUSTFLAGS` : cargo ignore alors
/// tout drapeau venu d'un fichier de configuration.
pub fn encoded_rustflags(encoded: Option<&str>, plain: Option<&str>, extra: &[&str]) -> String {
    let mut flags: Vec<&str> = match (encoded, plain) {
        (Some(""), _) => Vec::new(),
        (Some(encoded), _) => encoded.split(ENCODED_SEPARATOR).collect(),
        (None, Some(plain)) => plain
            .split(' ')
            .map(str::trim)
            .filter(|flag| !flag.is_empty())
            .collect(),
        (None, None) => Vec::new(),
    };
    flags.extend(extra);
    flags.join(&ENCODED_SEPARATOR.to_string())
}

/// Erreur de compilation d'un manifeste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    /// Texte refusé à la lecture ou à la validation.
    Build(BuildError),
    /// Table binaire au-delà de `basalte_manifest::MAX_BYTES`.
    TooLong,
    /// La table écrite ne se relit pas à l'identique.
    Reread,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build(e) => write!(f, "{e}"),
            Self::TooLong => f.write_str("trop long"),
            Self::Reread => f.write_str("relecture différente"),
        }
    }
}

impl std::error::Error for ManifestError {}

/// Erreur de composition d'une image de démarrage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageError {
    /// Le programme `name` n'est pas un exécutable indépendant de la
    /// position que le noyau accepte.
    Program { name: String, error: ElfError },
    /// Un programme porte le nom réservé [`MANIFEST_ENTRY`].
    ReservedName,
    /// Manifeste refusé.
    Manifest(ManifestError),
    /// Image refusée par son format (`init` absent du premier rang, nom
    /// invalide, trop d'entrées).
    Image(basalte_bootimg::ImageError),
    /// Une entrée de données porte le nom d'un programme, d'une autre
    /// entrée ou du manifeste.
    DuplicateName(String),
    /// Le service `service` déclare `boot-entry:` (0.29.0) d'une entrée
    /// absente de l'image, ou dont l'empreinte en désigne plusieurs.
    BootEntry { service: String, entry: Cap },
    /// Le service `service` déclare `+give` (0.37.0) l'entrée `name`, qui
    /// n'est pas un programme : une donnée ne se confie jamais.
    GivenData { service: String, name: String },
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Program { name, error } => write!(f, "{name} refusé : {error}"),
            Self::ReservedName => {
                write!(f, "programme nommé {MANIFEST_ENTRY} : nom réservé")
            }
            Self::Manifest(e) => write!(f, "manifeste : {e}"),
            Self::Image(e) => write!(f, "image de démarrage : {e}"),
            Self::DuplicateName(name) => write!(f, "entrée {name} donnée deux fois"),
            Self::BootEntry { service, .. } => write!(
                f,
                "{service} : boot-entry d'une entrée absente de l'image ou ambiguë"
            ),
            Self::GivenData { service, name } => write!(
                f,
                "{service} : +give de {name}, une entrée qui n'est pas un programme"
            ),
        }
    }
}

impl std::error::Error for ImageError {}

/// Pages qu'occupe en mémoire le programme `bytes` (étendue de ses
/// segments) ; `None` s'il n'est pas un exécutable indépendant de la
/// position accepté.
pub fn program_pages(bytes: &[u8]) -> Option<u64> {
    basalte_elf::pie::Pie::parse(bytes)
        .ok()
        .map(|pie| pie.span().div_ceil(4096))
}

/// Compile le manifeste `text` contre les sources que connaît
/// `source_pages` (pages de chaque programme, `None` s'il est absent de
/// l'image) : texte lu, validé, écrit au format binaire, puis relu comme
/// `init` le fera.
pub fn compile_manifest(
    text: &str,
    source_pages: &dyn Fn(&str) -> Option<u64>,
) -> Result<Vec<u8>, ManifestError> {
    let manifest = text::parse(text).map_err(ManifestError::Build)?;
    manifest
        .validate(Some(source_pages))
        .map_err(ManifestError::Build)?;
    let mut out = vec![0u8; MAX_BYTES];
    let len = manifest.write(&mut out).ok_or(ManifestError::TooLong)?;
    out.truncate(len);
    // Ce qu'`init` relira : la même table, ou la construction s'arrête.
    if Manifest::read(&out).as_ref() != Ok(&manifest) {
        return Err(ManifestError::Reread);
    }
    Ok(out)
}

/// Image de démarrage des entrées `entries` (nom, octets ; `init`
/// d'abord), rangées telles quelles : rien n'est vérifié de leur contenu.
/// L'image écrite est relue comme le noyau la lira (table, noms, `init`
/// au premier rang). Pour une image à démarrer, [`boot_image`].
pub fn pack(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, ImageError> {
    let lens: Vec<usize> = entries.iter().map(|e| e.1.len()).collect();
    let mut image = vec![0u8; basalte_bootimg::image_len(&lens)];
    basalte_bootimg::write(entries, &mut image).map_err(ImageError::Image)?;
    basalte_bootimg::Image::parse(&image).map_err(ImageError::Image)?;
    Ok(image)
}

/// Image de démarrage des programmes `programs` (nom dans l'image,
/// octets ; `init` d'abord) et du manifeste `manifest_text` : chaque
/// programme doit être un exécutable indépendant de la position que le
/// noyau accepte, le manifeste est compilé contre eux (une `source`
/// absente de `programs` est une erreur) et rangé en dernière entrée,
/// [`MANIFEST_ENTRY`].
pub fn boot_image(programs: &[(&str, &[u8])], manifest_text: &str) -> Result<Vec<u8>, ImageError> {
    boot_image_with_data(programs, &[], manifest_text)
}

/// Comme [`boot_image`], avec des entrées de données (0.17.0, demande A25
/// de Pyrite) : `data` (nom, octets) rangées telles quelles après les
/// programmes, chacune au début d'une page, sans rien vérifier de leur
/// contenu. `init` ne les lance jamais : un service dont la `source` en
/// nomme une est refusé (`source absent`). Un service les lit par sa
/// capacité `boot-image` ; une entrée alignée sur la page se projette
/// sans copie (fenêtre de l'image, `memory_derive`). Un nom déjà pris
/// (programme, autre entrée, manifeste) est refusé.
pub fn boot_image_with_data(
    programs: &[(&str, &[u8])],
    data: &[(&str, &[u8])],
    manifest_text: &str,
) -> Result<Vec<u8>, ImageError> {
    for (i, &(name, _)) in data.iter().enumerate() {
        let taken = name == MANIFEST_ENTRY
            || programs.iter().any(|p| p.0 == name)
            || data[..i].iter().any(|d| d.0 == name);
        if taken {
            return Err(ImageError::DuplicateName(name.to_string()));
        }
    }
    for &(name, bytes) in programs {
        if name == MANIFEST_ENTRY {
            return Err(ImageError::ReservedName);
        }
        basalte_elf::pie::Pie::parse(bytes).map_err(|error| ImageError::Program {
            name: name.to_string(),
            error,
        })?;
    }
    let pages = |source: &str| {
        programs
            .iter()
            .find(|(name, _)| *name == source)
            .and_then(|(_, bytes)| program_pages(bytes))
    };
    let table = compile_manifest(manifest_text, &pages).map_err(ImageError::Manifest)?;
    let mut entries = programs.to_vec();
    entries.extend_from_slice(data);
    entries.push((MANIFEST_ENTRY, &table));
    check_boot_entries(&table, &entries)?;
    pack(&entries)
}

/// Chaque `boot-entry:` du manifeste compilé `table` désigne une et une
/// seule des entrées `entries` (0.29.0) : `init` refuserait sinon de la
/// donner, au démarrage ; la construction le dit avant. De même pour
/// `+give` (0.37.0) d'une entrée qui n'est pas un programme.
fn check_boot_entries(table: &[u8], entries: &[(&str, &[u8])]) -> Result<(), ImageError> {
    let manifest =
        Manifest::read(table).map_err(|e| ImageError::Manifest(ManifestError::Build(e)))?;
    for s in manifest.services() {
        for &cap in s.caps() {
            if let Cap::BootEntry(tag) = cap {
                let mut matching = entries
                    .iter()
                    .filter(|(name, _)| basalte_manifest::entry_tag(name) == tag);
                let (Some((name, bytes)), None) = (matching.next(), matching.next()) else {
                    return Err(ImageError::BootEntry {
                        service: s.name().to_string(),
                        entry: cap,
                    });
                };
                if s.gives(cap) && program_pages(bytes).is_none() {
                    return Err(ImageError::GivenData {
                        service: s.name().to_string(),
                        name: name.to_string(),
                    });
                }
            }
        }
    }
    Ok(())
}

/// Chemin relatif (séparateur `/`) sur la partition du chemin UEFI
/// `uefi_path`.
fn esp_path(uefi_path: &str) -> String {
    uefi_path.trim_start_matches('\\').replace('\\', "/")
}

/// Fichiers d'une partition de démarrage (chemin relatif, contenu) : le
/// chargeur à l'emplacement par défaut du microprogramme, le noyau et
/// l'image de démarrage là où le chargeur les lit.
pub fn esp_files<'a>(
    loader: &'a [u8],
    kernel: &'a [u8],
    boot_image: &'a [u8],
) -> [(String, &'a [u8]); 3] {
    [
        (esp_path(FALLBACK_LOADER_PATH), loader),
        (esp_path(KERNEL_PATH), kernel),
        (esp_path(BOOT_IMAGE_PATH), boot_image),
    ]
}
