//! Compilation du noyau et du chargeur, assemblage de l'ESP.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::check::{root_command, workspace_root};
use crate::env;

// Cible du noyau et des programmes, drapeaux, fichiers de l'ESP : ce que
// `basalte-image` offre à qui assemble un système hors de ce dépôt.
use basalte_image::{
    KERNEL_RUSTFLAGS, TARGET as KERNEL_TARGET, USER_RUSTFLAGS,
    encoded_rustflags as with_inherited_rustflags, esp_files,
};

const BOOT_TARGET: &str = "x86_64-unknown-uefi";

/// Échoue clairement si le dossier `<dir>/Cargo.toml` est absent de `root`.
fn require_crate(root: &Path, dir: &str) -> io::Result<()> {
    if root.join(dir).join("Cargo.toml").is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("la crate `{dir}` n'existe pas encore ({dir}/Cargo.toml introuvable)"),
        ))
    }
}

/// Séparateur des arguments de `CARGO_ENCODED_RUSTFLAGS`.
#[cfg(test)]
const ENCODED_SEPARATOR: char = '\x1f';

/// Drapeaux du compilateur pour le noyau, au format de
/// `CARGO_ENCODED_RUSTFLAGS` : ceux hérités de l'environnement, pris
/// exactement comme cargo les prend (`basalte_image::encoded_rustflags`),
/// suivis de `-C relocation-model=static`
/// (`basalte_image::KERNEL_RUSTFLAGS`).
///
/// Pourquoi : le réglage de `.cargo/config.toml`
/// (`[target.x86_64-unknown-none] rustflags`) est ignoré dès que
/// `RUSTFLAGS` ou `CARGO_ENCODED_RUSTFLAGS` est défini ; le noyau serait
/// alors lié en exécutable relogeable (`ET_DYN`, sections dynamiques), que
/// le chargeur refuse et que le script d'édition de liens rejette. Placé en
/// dernier, notre modèle l'emporte sur un modèle hérité contraire.
///
/// Limite : comme `xtask` définit toujours `CARGO_ENCODED_RUSTFLAGS` pour
/// le noyau, cargo ignore pour lui tout drapeau venu d'un fichier de
/// configuration (`[target.x86_64-unknown-none] rustflags`,
/// `[target.<cfg>] rustflags`, `[build] rustflags`), celui du dépôt comme
/// ceux de l'utilisateur (`~/.cargo/config.toml`, dossiers parents). Pour
/// passer des drapeaux au noyau construit par `xtask`, il faut passer par
/// `RUSTFLAGS` ou `CARGO_ENCODED_RUSTFLAGS`.
fn kernel_rustflags(encoded: Option<&str>, plain: Option<&str>) -> String {
    with_inherited_rustflags(encoded, plain, KERNEL_RUSTFLAGS)
}

/// Drapeaux du compilateur pour le chargeur : ceux hérités (comme pour le
/// noyau, voir `kernel_rustflags`), puis de quoi rendre le binaire
/// anonyme et reproductible. Les emplacements des paniques de la crate
/// `uefi` (chemins de sa source, sous `cargo_home`) et ceux de l'espace de
/// travail (`root`) sont récrits en `/cargo` et `/basalte`
/// (`--remap-path-prefix`) : aucun chemin de la machine qui construit ; et
/// l'éditeur de liens PE/COFF reçoit `/Brepro`, qui remplace la date de
/// l'en-tête par une empreinte du contenu, et `/DEBUG:NONE` : ni fichier
/// PDB ni répertoire de débogage, dont l'identifiant changeait à chaque
/// édition de liens (mesuré : deux constructions des mêmes sources ne
/// différaient que par ces octets).
fn loader_rustflags(
    encoded: Option<&str>,
    plain: Option<&str>,
    cargo_home: &Path,
    root: &Path,
    galet: &Path,
) -> String {
    let remap_cargo = format!("--remap-path-prefix={}=/cargo", cargo_home.display());
    let remap_root = format!("--remap-path-prefix={}=/basalte", root.display());
    // Après la racine : le clone de Galet est sous `target/`, et la
    // dernière règle qui correspond l'emporte.
    let remap_galet = format!("--remap-path-prefix={}=/galet", galet.display());
    with_inherited_rustflags(
        encoded,
        plain,
        &[
            &remap_cargo,
            &remap_root,
            &remap_galet,
            "-C",
            "link-arg=/Brepro",
            "-C",
            "link-arg=/DEBUG:NONE",
        ],
    )
}

/// Dossier de cargo (`CARGO_HOME`, ou `.cargo` dans `HOME`), d'après les
/// valeurs `cargo_home` et `home` de ces variables (vides : absentes).
pub fn cargo_home(cargo_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    match (cargo_home, home) {
        (Some(dir), _) if !dir.is_empty() => Some(PathBuf::from(dir)),
        (_, Some(home)) if !home.is_empty() => Some(Path::new(home).join(".cargo")),
        _ => None,
    }
}

/// [`cargo_home`] d'après l'environnement du processus ; une valeur qui
/// n'est pas de l'Unicode valide est une erreur.
fn process_cargo_home() -> io::Result<PathBuf> {
    let dir = env::var("CARGO_HOME").map_err(io::Error::other)?;
    let home = env::var("HOME").map_err(io::Error::other)?;
    cargo_home(dir.as_deref(), home.as_deref())
        .ok_or_else(|| io::Error::other("ni CARGO_HOME ni HOME : dossier de cargo inconnu"))
}

/// Premier de `paths` dont le texte figure dans `binary` : un binaire à
/// distribuer ne doit nommer aucun chemin de la machine qui l'a construit.
pub fn local_path_in(binary: &[u8], paths: &[&Path]) -> Option<PathBuf> {
    paths
        .iter()
        .find(|path| {
            let needle = path.as_os_str().as_encoded_bytes();
            !needle.is_empty() && binary.windows(needle.len()).any(|w| w == needle)
        })
        .map(|path| path.to_path_buf())
}

/// Refuse un binaire `name` qui nomme le dossier de cargo ou la racine du
/// dépôt de cette machine (voir [`local_path_in`]).
pub fn verify_anonymous(name: &str, binary: &[u8]) -> io::Result<()> {
    let (cargo, root) = (process_cargo_home()?, workspace_root());
    match local_path_in(binary, &[&cargo, &root]) {
        Some(path) => Err(io::Error::other(format!(
            "{name} contient le chemin local {}",
            path.display()
        ))),
        None => Ok(()),
    }
}

/// Début de la marque qu'un noyau compilé avec une fonctionnalité de test
/// porte dans ses données : toute fonctionnalité du noyau implique
/// `test-build` (`kernel/src/features.rs`, `TEST_BUILD`) ; les appels de
/// développement ont en plus la leur (`debug-syscalls` :
/// `kernel/src/dispatch.rs`, `DEBUG_BUILD`).
pub const TEST_BUILD_MARKER: &[u8] = b"BASALTE-TEST-BUILD: ";

/// Marque d'un chargeur de test de Galet (fonctionnalités `selftest*`) :
/// le chargeur de `dist` n'en a jamais.
pub const GALET_TEST_BUILD_MARKER: &[u8] = b"GALET-TEST-BUILD: ";

/// Fonctionnalité des appels de développement (`debug_write`), ajoutée à
/// chaque noyau sauf celui de `dist`.
pub const DEBUG_SYSCALLS: &str = "debug-syscalls";

/// Refus d'un binaire qui porte [`TEST_BUILD_MARKER`] ou
/// [`GALET_TEST_BUILD_MARKER`] : jamais dans l'archive de `dist`.
pub fn verify_not_test_build(name: &str, binary: &[u8]) -> io::Result<()> {
    let marked = |marker: &[u8]| binary.windows(marker.len()).any(|w| w == marker);
    if marked(TEST_BUILD_MARKER) || marked(GALET_TEST_BUILD_MARKER) {
        return Err(io::Error::other(format!(
            "{name} est compilé avec une fonctionnalité de test (selftest-*, bench, test-kpti-on, test-kpti-off, debug-syscalls) ou contient l'init de test"
        )));
    }
    Ok(())
}

/// Dossier cible de cargo pour toutes les compilations lancées par `xtask`,
/// et d'où il lit les artefacts : celui que nomme `CARGO_TARGET_DIR`, sinon
/// `<racine>/target`. Passé explicitement à cargo (`--target-dir`), il ne
/// dépend pas d'une configuration de cargo : `xtask` lit toujours ce que
/// cargo vient d'écrire, jamais un binaire périmé laissé ailleurs. Avec
/// `CARGO_TARGET_DIR`, rien n'est écrit dans le dépôt (clone de Galet,
/// partitions et captures des scénarios compris) : c'est ainsi qu'un autre
/// dépôt construit Basalte sans le salir.
pub fn target_dir() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| workspace_root());
    target_dir_from(
        std::env::var_os("CARGO_TARGET_DIR").as_deref(),
        &cwd,
        &workspace_root(),
    )
}

/// Dossier cible d'après la valeur `var` de `CARGO_TARGET_DIR` (absente ou
/// vide : `<root>/target`) ; un chemin relatif part de `cwd`, comme pour
/// cargo.
pub fn target_dir_from(var: Option<&std::ffi::OsStr>, cwd: &Path, root: &Path) -> PathBuf {
    match var {
        Some(dir) if !dir.is_empty() => cwd.join(dir),
        _ => root.join("target"),
    }
}

/// Paquet compilé pour les scénarios.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Package {
    Kernel,
    /// Galet, le chargeur, construit depuis son clone épinglé
    /// (`crate::galet`).
    Boot,
    /// Le noyau de `dist` : sans [`DEBUG_SYSCALLS`] (scénario `dist-boot`).
    DistKernel,
}

impl Package {
    /// Nom du paquet Cargo.
    pub fn name(self) -> &'static str {
        match self {
            Self::Kernel | Self::DistKernel => crate::changed::KERNEL,
            Self::Boot => crate::galet::PACKAGE,
        }
    }
}

/// Dossier cible d'une construction de `package` avec `features` :
/// `target` lui-même pour une construction simple (sans fonctionnalité),
/// sinon `target/variants/<paquet>`, commun à toutes les variantes du
/// paquet (auto-tests du noyau ou du chargeur, modes d'inscription de
/// testos). Les chemins que lisent `build`, `run` et `dist` ne sont donc
/// écrits que par des constructions simples, même quand un `test` tourne
/// en parallèle. Dans le dossier commun, les dépendances du paquet ne
/// sont compilées qu'une fois ; cargo y garde chaque variante dans son
/// propre fichier (`deps/<paquet>-<empreinte des fonctionnalités>`) et ne
/// recompile pas une variante inchangée, mais ne copie à l'emplacement lu
/// (`release/<artefact>`) que la dernière construite : une variante est
/// lue aussitôt après sa compilation, sous verrou (`cargo_build`).
fn variant_target_dir(target: &Path, package: Package, features: &[&str]) -> PathBuf {
    if features.is_empty() {
        target.to_path_buf()
    } else {
        target.join("variants").join(package.name())
    }
}

/// Variantes `variants` regroupées par dossier cible
/// (`variant_target_dir`), dans leur ordre : chaque groupe se compile
/// variante après variante (cargo n'en compilerait de toute façon qu'une à
/// la fois dans un même dossier), les groupes en même temps.
pub fn build_chains(target: &Path, variants: &[Variant]) -> Vec<Vec<Variant>> {
    let mut chains: Vec<(PathBuf, Vec<Variant>)> = Vec::new();
    for variant in variants {
        let dir = variant_target_dir(target, variant.package, &variant.features);
        match chains.iter_mut().find(|(d, _)| *d == dir) {
            Some((_, chain)) => chain.push(variant.clone()),
            None => chains.push((dir, vec![variant.clone()])),
        }
    }
    chains.into_iter().map(|(_, chain)| chain).collect()
}

/// Une construction d'un scénario : un paquet et ses fonctionnalités,
/// triées, sans doublon (même ensemble, même variante).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Variant {
    pub package: Package,
    pub features: Vec<&'static str>,
}

impl Variant {
    pub fn new(package: Package, features: &[&'static str]) -> Self {
        let mut features = features.to_vec();
        features.sort_unstable();
        features.dedup();
        Self { package, features }
    }

    /// Nom lisible : `basalte-kernel`, `basalte-kernel (dist)`, ou
    /// `basalte-boot (selftest, …)`.
    pub fn describe(&self) -> String {
        let package = self.package.name();
        if self.package == Package::DistKernel {
            format!("{package} (dist)")
        } else if self.features.is_empty() {
            package.to_string()
        } else {
            format!("{package} ({})", self.features.join(", "))
        }
    }
}

/// Arguments de `cargo` pour compiler `package` en `--release` pour
/// `target`, avec `features`, dans `target_dir` ; `--locked` : jamais de
/// mise à jour implicite de `Cargo.lock`.
fn cargo_build_args(
    package: &str,
    target: &str,
    features: &[&str],
    target_dir: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = ["build", "--release", "--locked", "--target-dir"]
        .map(String::from)
        .to_vec();
    args.push(target_dir.display().to_string());
    args.extend(["-p", package, "--target", target].map(String::from));
    if !features.is_empty() {
        args.push("--features".to_string());
        args.push(features.join(","));
    }
    args
}

/// Artefact `artifact` d'une compilation `--release` pour `target` dans
/// `target_dir`.
fn artifact_path(target_dir: &Path, target: &str, artifact: &str) -> PathBuf {
    target_dir.join(target).join("release").join(artifact)
}

/// Commande cargo qui compile `package` (voir `cargo_build_args`), lancée
/// depuis la racine de l'espace de travail, avec `envs` en plus dans son
/// environnement.
fn cargo_build_command(
    package: &str,
    target: &str,
    features: &[&str],
    target_dir: &Path,
    envs: &[(&str, &str)],
) -> Command {
    let mut cmd = root_command("cargo");
    cmd.args(cargo_build_args(package, target, features, target_dir))
        .envs(envs.iter().copied());
    cmd
}

/// Sortie de cargo pendant une compilation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CargoOutput {
    /// Affichée au fil de l'eau (`build`, `run`, `dist`).
    Shown,
    /// Recueillie, et rendue entière dans l'erreur si la compilation
    /// échoue : les variantes des scénarios se compilent en même temps,
    /// leurs sorties ne s'entremêlent pas.
    Captured,
}

/// Compile `package` en `--release` pour `target` (avec `envs` en plus dans
/// l'environnement de cargo), dans le dossier cible de sa variante
/// (`variant_target_dir`), et renvoie l'artefact. Pour une variante (avec
/// fonctionnalités), compilation et lecture se font sous le verrou
/// `target/variants/<paquet>.lock` : un autre `xtask` qui compilerait au
/// même moment une autre variante du paquet dans le même dossier ne peut
/// pas remplacer l'artefact entre la fin de cargo et sa lecture.
fn cargo_build(
    package: Package,
    target: &str,
    features: &[&str],
    envs: &[(&str, &str)],
    artifact: &str,
    output: CargoOutput,
) -> io::Result<Vec<u8>> {
    // Galet se compile dans son clone, avec les crates `basalte-*` de cet
    // arbre (`crate::galet::checkout`) ; le noyau, à la racine.
    let galet = match package {
        Package::Boot => Some(crate::galet::checkout(&self::target_dir())?),
        Package::Kernel | Package::DistKernel => {
            require_crate(&workspace_root(), "kernel")?;
            None
        }
    };
    let target_dir = variant_target_dir(&self::target_dir(), package, features);
    let _lock = if features.is_empty() {
        None
    } else {
        fs::create_dir_all(&target_dir)?;
        let lock = fs::File::create(target_dir.with_extension("lock"))?;
        lock.lock()?;
        Some(lock)
    };
    let name = package.name();
    let mut cmd = cargo_build_command(name, target, features, &target_dir, envs);
    if let Some(galet) = &galet {
        // La chaîne de Galet est celle de son `rust-toolchain.toml`.
        cmd.current_dir(&galet.dir).env_remove("RUSTUP_TOOLCHAIN");
    }
    let failure = match output {
        CargoOutput::Shown => (!cmd.status()?.success()).then(String::new),
        CargoOutput::Captured => {
            let out = cmd.stdin(Stdio::null()).output()?;
            (!out.status.success()).then(|| {
                format!(
                    "\n--- sortie de cargo ---\n{}{}--- fin ---",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                )
            })
        }
    };
    if let Some(details) = failure {
        return Err(io::Error::other(format!(
            "la compilation de {name} a échoué{details}"
        )));
    }
    fs::read(artifact_path(&target_dir, target, artifact))
}

/// Compile `basalte-kernel` (avec ses fonctionnalités) et renvoie l'ELF.
/// `-C relocation-model=static` est passé par `CARGO_ENCODED_RUSTFLAGS`,
/// qui garde les drapeaux hérités (voir `kernel_rustflags`).
pub fn build_kernel(features: &[&str]) -> io::Result<Vec<u8>> {
    kernel(features, CargoOutput::Shown)
}

/// Noyau de `dist` : sans aucune fonctionnalité, pas même
/// [`DEBUG_SYSCALLS`].
pub fn build_release_kernel() -> io::Result<Vec<u8>> {
    kernel_with(&[], CargoOutput::Shown)
}

/// Noyau de `run` et `test` : `features` plus [`DEBUG_SYSCALLS`].
fn kernel(features: &[&str], output: CargoOutput) -> io::Result<Vec<u8>> {
    let mut all = features.to_vec();
    all.push(DEBUG_SYSCALLS);
    kernel_with(&all, output)
}

fn kernel_with(features: &[&str], output: CargoOutput) -> io::Result<Vec<u8>> {
    let encoded = env::var("CARGO_ENCODED_RUSTFLAGS").map_err(io::Error::other)?;
    let plain = env::var("RUSTFLAGS").map_err(io::Error::other)?;
    let rustflags = kernel_rustflags(encoded.as_deref(), plain.as_deref());
    cargo_build(
        Package::Kernel,
        KERNEL_TARGET,
        features,
        &[("CARGO_ENCODED_RUSTFLAGS", &rustflags)],
        "basalte-kernel",
        output,
    )
}

/// Programmes de l'image de démarrage : (paquet, binaire), `init` d'abord.
pub const USER_PROGRAMS: [(&str, &str); 2] =
    [("basalte-init", "init"), ("basalte-probes", "probes")];

/// Manifeste de l'image de démarrage des scénarios (jalon 1.7) : nom et
/// texte, compilé contre [`USER_PROGRAMS`] en entrée `manifest`.
pub const BOOT_MANIFEST: (&str, &str) = (
    "probes",
    include_str!("../../user/init/manifests/probes.silex"),
);

/// Drapeaux des programmes : les drapeaux hérités, puis
/// `basalte_image::USER_RUSTFLAGS`.
fn user_rustflags(encoded: Option<&str>, plain: Option<&str>) -> String {
    with_inherited_rustflags(encoded, plain, USER_RUSTFLAGS)
}

/// Image de démarrage des scénarios, de `run` et de `build` : les
/// programmes de [`USER_PROGRAMS`], chacun sous le nom de son binaire, et
/// le manifeste [`BOOT_MANIFEST`] compilé contre eux.
pub fn build_boot_image(shown: bool) -> io::Result<Vec<u8>> {
    let programs = USER_PROGRAMS.map(|(package, binary)| (package, binary, binary));
    let built = build_programs(&programs, &[], shown)?;
    crate::manifest::image_with(&built, BOOT_MANIFEST.0, BOOT_MANIFEST.1)
}

/// Paquet des services `ping` et `pong`.
const PINGPONG: &str = "basalte-pingpong";

/// Manifestes des scénarios `services` et `restart-limit` (jalon 1.7).
pub const SERVICES_MANIFEST: (&str, &str) = (
    "services",
    include_str!("../../user/init/manifests/services.silex"),
);
pub const RESTART_LIMIT_MANIFEST: (&str, &str) = (
    "restart-limit",
    include_str!("../../user/init/manifests/restart-limit.silex"),
);
/// Fonctionnalité de `ping` et `pong` pour le scénario `restart-limit`.
pub const RESTART_LIMIT_FEATURE: &str = "restart-limit";

/// Compile `init` avec les options ordinaires, puis les services avec
/// leurs propres fonctionnalités et le manifeste qui les sélectionne.
fn service_image(
    services: &[(&str, &str, &'static str)],
    features: &[&str],
    manifest: (&str, &str),
    shown: bool,
) -> io::Result<Vec<u8>> {
    let mut built = vec![("init", build_init(shown)?)];
    built.extend(build_programs(services, features, shown)?);
    crate::manifest::image_with(&built, manifest.0, manifest.1)
}

/// Entrée de données `big` du scénario `shared-image` (0.17.0) : le mot
/// d'indice `j` vaut le mélange `splitmix64` de `j`, comme le recalculent
/// `sharer` et `shared` (`user/drivers/src/fixture.rs`).
pub fn shared_fixture() -> Vec<u8> {
    const BYTES: u64 = 64 << 20;
    (0..BYTES / 8)
        .flat_map(|j| {
            let mut z = j.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)).to_le_bytes()
        })
        .collect()
}

/// Entrées de données du scénario `boot-entry` (0.29.0) : `firmware`,
/// deux pages et 123 octets jamais nuls (`entry_probe.rs`), et
/// `wifi.conf`, un réseau enregistré avec une phrase de passe d'essai que
/// la sonde ne doit pas pouvoir lire.
pub fn boot_entry_fixture() -> [(&'static str, Vec<u8>); 2] {
    let firmware = (0..2 * 4096 + 123u64)
        .map(|i| (i % 251) as u8 + 1)
        .collect();
    let conf = b"[reseau]\nnom = essai\nphrase = phrase-de-passe-d-essai\n".to_vec();
    [("firmware", firmware), ("wifi.conf", conf)]
}

/// `init`, compilé avec les options ordinaires : celui de toutes les
/// images, et de la commande `image`.
pub fn build_init(shown: bool) -> io::Result<Vec<u8>> {
    let mut built = build_programs(&[(USER_PROGRAMS[0].0, "init", "init")], &[], shown)?;
    Ok(built.remove(0).1)
}

/// Sources du programme extérieur du scénario `image-outside`.
const OUTSIDE_MAIN: &str = include_str!("../fixtures/outside/main.rs");
const OUTSIDE_MANIFEST: &str = include_str!("../fixtures/outside/outside.silex");

/// `Cargo.toml` du programme extérieur : un paquet seul, racine de son
/// propre espace de travail, qui ne connaît de Basalte que `basalte-sys`
/// (à `sys`, chemin absolu).
fn outside_cargo_toml(sys: &Path) -> String {
    format!(
        "[package]\nname = \"outside\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n\
         [workspace]\n\n\
         [[bin]]\nname = \"outside\"\npath = \"main.rs\"\ntest = false\nbench = false\n\n\
         [dependencies]\nbasalte-sys = {{ path = \"{}\" }}\n\n\
         [profile.release]\npanic = \"abort\"\n",
        sys.display()
    )
}

/// Image du scénario `image-outside`, faite comme la ferait un autre
/// dépôt : le programme est copié hors de l'espace de travail
/// (`<cible>/outside/src`), compilé là par son propre cargo avec les
/// drapeaux de `basalte-image`, puis assemblé avec `init` par la commande
/// `image` (`compose::write_image`), dont on relit le fichier.
fn outside_image() -> io::Result<Vec<u8>> {
    let dir = target_dir().join("outside");
    let (src, out) = (dir.join("src"), dir.join("target"));
    fs::create_dir_all(&src)?;
    let files = [
        (
            "Cargo.toml",
            outside_cargo_toml(&workspace_root().join("user/sys")),
        ),
        ("main.rs", OUTSIDE_MAIN.to_string()),
        ("outside.silex", OUTSIDE_MANIFEST.to_string()),
    ];
    for (name, content) in &files {
        // Récrit seulement s'il change : cargo ne recompile pas pour rien.
        let path = src.join(name);
        if fs::read_to_string(&path).ok().as_ref() != Some(content) {
            fs::write(path, content)?;
        }
    }
    let encoded = env::var("CARGO_ENCODED_RUSTFLAGS").map_err(io::Error::other)?;
    let plain = env::var("RUSTFLAGS").map_err(io::Error::other)?;
    let rustflags = user_rustflags(encoded.as_deref(), plain.as_deref());
    let built = Command::new("cargo")
        .current_dir(&src)
        .args(["build", "--release", "--target", KERNEL_TARGET])
        .arg("--target-dir")
        .arg(&out)
        .env("CARGO_ENCODED_RUSTFLAGS", &rustflags)
        .stdin(Stdio::null())
        .output()?;
    if !built.status.success() {
        return Err(io::Error::other(format!(
            "la compilation du programme extérieur a échoué\n--- sortie de cargo ---\n{}--- fin ---",
            String::from_utf8_lossy(&built.stderr)
        )));
    }
    let request = crate::compose::ImageRequest {
        manifest: src.join("outside.silex"),
        programs: vec![(
            "outside".to_string(),
            artifact_path(&out, KERNEL_TARGET, "outside"),
        )],
        data: vec![],
        out: dir.join("boot.img"),
    };
    crate::compose::write_image(&request, false).map_err(io::Error::other)?;
    fs::read(&request.out)
}

const PAIR: &[(&str, &str, &str)] = &[(PINGPONG, "ping", "ping"), (PINGPONG, "pong", "pong")];
const I8042: &[(&str, &str, &str)] = &[("basalte-drivers", "i8042", "i8042")];
const VIRTIO_RNG: &[(&str, &str, &str)] = &[("basalte-drivers", "virtio-rng", "virtio-rng")];
const IOMMU_EDU: &[(&str, &str, &str)] = &[("basalte-drivers", "iommu-edu", "iommu-edu")];
const WALL_CLOCK: &[(&str, &str, &str)] = &[("basalte-drivers", "wall-clock", "wall-clock")];

/// Ne compile que les images dont un scénario a besoin. Les images
/// invalides sont fabriquées au moment d'assembler leur partition.
impl KernelImage {
    pub fn build_image(self) -> io::Result<Vec<u8>> {
        match self {
            Self::Built => build_boot_image(false),
            Self::CorruptBootImage | Self::InvalidInit => Ok(Vec::new()),
            Self::Outside => outside_image(),
            Self::HeapProbe => service_image(
                &[("basalte-drivers", "heap-probe", "heap-probe")],
                &[],
                (
                    "heap-probe",
                    include_str!("../../user/init/manifests/heap-probe.silex"),
                ),
                false,
            ),
            Self::HeapScale => service_image(
                &[("basalte-drivers", "heap-scale", "heap-scale")],
                &[],
                (
                    "heap-scale",
                    include_str!("../../user/init/manifests/heap-scale.silex"),
                ),
                false,
            ),
            Self::HeapTight => service_image(
                &[("basalte-drivers", "heap-tight", "heap-tight")],
                &[],
                (
                    "heap-tight",
                    include_str!("../../user/init/manifests/heap-tight.silex"),
                ),
                false,
            ),
            Self::LogRead => service_image(
                &[
                    ("basalte-drivers", "log-reader", "log-reader"),
                    ("basalte-drivers", "log-blind", "log-blind"),
                ],
                &[],
                (
                    "log-read",
                    include_str!("../../user/init/manifests/log-read.silex"),
                ),
                false,
            ),
            Self::Stats => service_image(
                &[
                    ("basalte-drivers", "stats-probe", "stats-probe"),
                    ("basalte-drivers", "stats-blind", "stats-blind"),
                ],
                &[],
                (
                    "stats",
                    include_str!("../../user/init/manifests/stats.silex"),
                ),
                false,
            ),
            Self::CallDeadline => service_image(
                &[
                    ("basalte-drivers", "deadline-server", "deadline-server"),
                    ("basalte-drivers", "deadline-client", "deadline-client"),
                ],
                &[],
                (
                    "call-deadline",
                    include_str!("../../user/init/manifests/call-deadline.silex"),
                ),
                false,
            ),
            Self::DeadlineLag => service_image(
                &[
                    ("basalte-drivers", "deadline-spin", "deadline-spin"),
                    ("basalte-drivers", "deadline-lag", "deadline-lag"),
                ],
                &[],
                (
                    "deadline-lag",
                    include_str!("../../user/init/manifests/deadline-lag.silex"),
                ),
                false,
            ),
            Self::CapsProbe => service_image(
                &[("basalte-drivers", "caps-probe", "caps-probe")],
                &[],
                (
                    "caps-probe",
                    include_str!("../../user/init/manifests/caps-probe.silex"),
                ),
                false,
            ),
            Self::AbiFuzz => service_image(
                &[
                    ("basalte-drivers", "abi-fuzz", "abi-fuzz"),
                    ("basalte-drivers", "abi-fuzz-child", "abi-fuzz-child"),
                ],
                &[],
                (
                    "abi-fuzz",
                    include_str!("../../user/init/manifests/abi-fuzz.silex"),
                ),
                false,
            ),
            Self::ManyCaps => service_image(
                &[("basalte-drivers", "many-caps", "many-caps")],
                &[],
                (
                    "many-caps",
                    include_str!("../../user/init/manifests/many-caps.silex"),
                ),
                false,
            ),
            Self::ClockProbe => service_image(
                &[("basalte-drivers", "clock-probe", "clock-probe")],
                &[],
                (
                    "clock-probe",
                    include_str!("../../user/init/manifests/clock-probe.silex"),
                ),
                false,
            ),
            Self::RateProbe => service_image(
                &[("basalte-drivers", "rate-probe", "rate-probe")],
                &[],
                (
                    "rate-probe",
                    include_str!("../../user/init/manifests/rate-probe.silex"),
                ),
                false,
            ),
            Self::TagProbe => service_image(
                &[("basalte-drivers", "tag-probe", "tag-probe")],
                &[],
                (
                    "tag-probe",
                    include_str!("../../user/init/manifests/tag-probe.silex"),
                ),
                false,
            ),
            Self::Spawn => service_image(
                &[
                    ("basalte-drivers", "spawner", "spawner"),
                    ("basalte-drivers", "spawned", "spawned"),
                ],
                &[],
                (
                    "spawn",
                    include_str!("../../user/init/manifests/spawn.silex"),
                ),
                false,
            ),
            Self::BootEntry => {
                let mut built = vec![("init", build_init(false)?)];
                built.extend(build_programs(
                    &[("basalte-drivers", "entry-probe", "entry-probe")],
                    &[],
                    false,
                )?);
                crate::manifest::image_with_data(
                    &built,
                    &boot_entry_fixture(),
                    "boot-entry",
                    include_str!("../../user/init/manifests/boot-entry.silex"),
                )
            }
            Self::BootEntryData => {
                let mut built = vec![("init", build_init(false)?)];
                built.extend(build_programs(
                    &[("basalte-drivers", "entry-probe", "entry-probe")],
                    &[],
                    false,
                )?);
                let pages = |source: &str| {
                    let program = built.iter().find(|(name, _)| *name == source)?;
                    basalte_image::program_pages(&program.1)
                };
                let table = basalte_image::compile_manifest(
                    include_str!("../../user/init/manifests/boot-entry-data.silex"),
                    &pages,
                )
                .map_err(io::Error::other)?;
                let data = boot_entry_fixture();
                let mut entries: Vec<(&str, &[u8])> = built
                    .iter()
                    .chain(&data)
                    .map(|(name, bytes)| (*name, bytes.as_slice()))
                    .collect();
                entries.push((basalte_image::MANIFEST_ENTRY, &table));
                basalte_image::pack(&entries).map_err(io::Error::other)
            }
            Self::DeviceWindow => service_image(
                &[("basalte-drivers", "device-window", "device-window")],
                &[],
                (
                    "device-window",
                    include_str!("../../user/init/manifests/device-window.silex"),
                ),
                false,
            ),
            Self::MemoryRevoke => service_image(
                &[("basalte-drivers", "revoke-probe", "revoke-probe")],
                &[],
                (
                    "memory-revoke",
                    include_str!("../../user/init/manifests/memory-revoke.silex"),
                ),
                false,
            ),
            Self::BootEntryGive => {
                let mut built = vec![("init", build_init(false)?)];
                built.extend(build_programs(
                    &[
                        ("basalte-drivers", "entry-giver", "entry-giver"),
                        ("basalte-drivers", "entry-tool", "entry-tool"),
                    ],
                    &[],
                    false,
                )?);
                crate::manifest::image_with_data(
                    &built,
                    &boot_entry_fixture(),
                    "boot-entry-give",
                    include_str!("../../user/init/manifests/boot-entry-give.silex"),
                )
            }
            Self::SharedImage => {
                let mut built = vec![("init", build_init(false)?)];
                built.extend(build_programs(
                    &[
                        ("basalte-drivers", "sharer", "sharer"),
                        ("basalte-drivers", "shared", "shared"),
                    ],
                    &[],
                    false,
                )?);
                crate::manifest::image_with_data(
                    &built,
                    &[("big", shared_fixture())],
                    "shared-image",
                    include_str!("../../user/init/manifests/shared-image.silex"),
                )
            }
            Self::ServiceLog => service_image(
                &[("basalte-drivers", "log-probe", "log-probe")],
                &[],
                (
                    "log-probe",
                    include_str!("../../user/init/manifests/log-probe.silex"),
                ),
                false,
            ),
            Self::PowerOff => power_image(&[]),
            Self::PowerReboot => power_image(&["power-reboot"]),
            Self::SmbiosProbe => service_image(
                &[("basalte-drivers", "smbios-probe", "smbios-probe")],
                &[],
                (
                    "smbios-probe",
                    include_str!("../../user/init/manifests/smbios-probe.silex"),
                ),
                false,
            ),
            Self::Dist => build_dist_boot_image(false),
            Self::DistChecks => build_dist_checks_image(false),
            Self::Services => service_image(PAIR, &[], SERVICES_MANIFEST, false),
            Self::RestartLimit => service_image(
                PAIR,
                &[RESTART_LIMIT_FEATURE],
                RESTART_LIMIT_MANIFEST,
                false,
            ),
            Self::IoPorts => service_image(
                I8042,
                &[],
                (
                    "ioports",
                    include_str!("../../user/init/manifests/ioports.silex"),
                ),
                false,
            ),
            Self::IrqLine => service_image(
                I8042,
                &[],
                (
                    "irq-line",
                    include_str!("../../user/init/manifests/irq-line.silex"),
                ),
                false,
            ),
            Self::VirtioProbe => service_image(
                VIRTIO_RNG,
                &[],
                (
                    "virtio-probe",
                    include_str!("../../user/init/manifests/virtio-probe.silex"),
                ),
                false,
            ),
            Self::IommuEdu => service_image(
                IOMMU_EDU,
                &[],
                (
                    "iommu-edu",
                    include_str!("../../user/init/manifests/iommu-edu.silex"),
                ),
                false,
            ),
            Self::WallClock => service_image(
                WALL_CLOCK,
                &[],
                (
                    "wall-clock",
                    include_str!("../../user/init/manifests/wall-clock.silex"),
                ),
                false,
            ),
            Self::KeyboardProbe => service_image(
                I8042,
                &[],
                (
                    "keyboard-probe",
                    include_str!("../../user/init/manifests/keyboard-probe.silex"),
                ),
                false,
            ),
            Self::SupervisorDeath => service_image(
                PAIR,
                &["supervisor-death"],
                (
                    "supervisor-death",
                    include_str!("../../user/init/manifests/supervisor-death.silex"),
                ),
                false,
            ),
            Self::StartFailed => service_image(
                PAIR,
                &[RESTART_LIMIT_FEATURE],
                (
                    "start-failed",
                    include_str!("../../user/init/manifests/start-failed.silex"),
                ),
                false,
            ),
        }
    }
}

/// `init` et la sonde de l'arrêt, lancée deux fois par son manifeste ;
/// `features` choisit ce qu'elle demande.
fn power_image(features: &[&str]) -> io::Result<Vec<u8>> {
    service_image(
        &[("basalte-drivers", "power-probe", "power-probe")],
        features,
        (
            "power-probe",
            include_str!("../../user/init/manifests/power-probe.silex"),
        ),
        false,
    )
}

/// Image livrée : le même `init` qu'en développement et le seul service
/// d'état, sans sonde ni appel de développement requis.
pub fn build_dist_boot_image(shown: bool) -> io::Result<Vec<u8>> {
    status_image(&[], shown)
}

/// Le service se termine au lieu d'attendre, pour vérifier la fin
/// d'`init` et le silence du noyau tant qu'une échéance court.
pub fn build_dist_checks_image(shown: bool) -> io::Result<Vec<u8>> {
    status_image(&["exit-after-checks"], shown)
}

fn status_image(features: &[&str], shown: bool) -> io::Result<Vec<u8>> {
    service_image(
        &[("basalte-status", "status", "status")],
        features,
        ("dist", include_str!("../../user/init/manifests/dist.silex")),
        shown,
    )
}

/// Les programmes `programs` compilés et vérifiés : (nom dans l'image,
/// octets).
fn build_programs(
    programs: &[(&str, &str, &'static str)],
    features: &[&str],
    shown: bool,
) -> io::Result<Vec<(&'static str, Vec<u8>)>> {
    let encoded = env::var("CARGO_ENCODED_RUSTFLAGS").map_err(io::Error::other)?;
    let plain = env::var("RUSTFLAGS").map_err(io::Error::other)?;
    let rustflags = user_rustflags(encoded.as_deref(), plain.as_deref());
    let target_dir = target_dir().join("user");
    let mut built = Vec::new();
    for &(package, binary, name) in programs {
        let mut cmd = cargo_build_command(
            package,
            KERNEL_TARGET,
            features,
            &target_dir,
            &[("CARGO_ENCODED_RUSTFLAGS", &rustflags)],
        );
        let ok = if shown {
            cmd.status()?.success()
        } else {
            let out = cmd.stdin(Stdio::null()).output()?;
            if !out.status.success() {
                return Err(io::Error::other(format!(
                    "la compilation de {package} a échoué\n--- sortie de cargo ---\n{}--- fin ---",
                    String::from_utf8_lossy(&out.stderr)
                )));
            }
            true
        };
        if !ok {
            return Err(io::Error::other(format!(
                "la compilation de {package} a échoué"
            )));
        }
        // Vérifié à la composition de l'image (`basalte_image::boot_image`).
        built.push((
            name,
            fs::read(artifact_path(&target_dir, KERNEL_TARGET, binary))?,
        ));
    }
    Ok(built)
}

/// Compile Galet (`galet`, avec ses fonctionnalités) à la révision de
/// `galet.rev` et renvoie l'application EFI.
pub fn build_boot(features: &[&str]) -> io::Result<Vec<u8>> {
    boot(features, CargoOutput::Shown)
}

fn boot(features: &[&str], output: CargoOutput) -> io::Result<Vec<u8>> {
    let encoded = env::var("CARGO_ENCODED_RUSTFLAGS").map_err(io::Error::other)?;
    let plain = env::var("RUSTFLAGS").map_err(io::Error::other)?;
    let galet = crate::galet::checkout(&target_dir())?;
    let rustflags = loader_rustflags(
        encoded.as_deref(),
        plain.as_deref(),
        &process_cargo_home()?,
        &workspace_root(),
        &galet.dir,
    );
    cargo_build(
        Package::Boot,
        BOOT_TARGET,
        features,
        &[("CARGO_ENCODED_RUSTFLAGS", &rustflags)],
        "galet.efi",
        output,
    )
}

/// Compile `variant` dans son propre dossier cible (`variant_target_dir`)
/// sans rien afficher, et renvoie son artefact ; en cas d'échec, l'erreur
/// contient toute la sortie de cargo.
pub fn build_variant(variant: &Variant) -> io::Result<Vec<u8>> {
    let output = CargoOutput::Captured;
    match variant.package {
        Package::Kernel => kernel(&variant.features, output),
        Package::DistKernel => kernel_with(&variant.features, output),
        Package::Boot => boot(&variant.features, output),
    }
}

/// Supprime le dossier `dir` et son contenu s'il existe ; son absence n'est
/// pas une erreur, tout autre échec l'est (avec le chemin) : une ESP dont
/// l'ancien contenu n'a pu être effacé ne doit pas servir à un scénario.
fn remove_dir_if_present(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(io::Error::new(
            err.kind(),
            format!("suppression de {} impossible : {err}", dir.display()),
        )),
        _ => Ok(()),
    }
}

/// Vide `esp_dir` puis y écrit `files` (chemin relatif, contenu).
fn write_esp(esp_dir: &Path, files: &[(String, &[u8])]) -> io::Result<PathBuf> {
    remove_dir_if_present(esp_dir)?;
    for (path, content) in files {
        let path = esp_dir.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, content)?;
    }
    Ok(esp_dir.to_path_buf())
}

/// `silex/kernel.elf` placé sur l'ESP d'un scénario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelImage {
    /// Le noyau compilé, tel quel.
    Built,
    /// Le noyau compilé, image de démarrage remplacée par 64 octets `0xAA`,
    /// pour éprouver le refus du noyau.
    CorruptBootImage,
    /// Le noyau compilé, image de démarrage valide dont `init` est 64
    /// octets `0xAA` (pas un ELF), pour éprouver la vérification d'`init`.
    InvalidInit,
    /// Le noyau compilé, avec l'image d'`init`, `ping` et `pong`
    /// (scénario `services`).
    Services,
    /// Trois relances, puis abandon.
    RestartLimit,
    /// Quota impossible au lancement du serveur.
    StartFailed,
    /// Faute puis sortie du superviseur dont un enfant détient une ligne.
    SupervisorDeath,
    /// Sondes des ports, du masquage d'une ligne et d'un clavier limité à l'IRQ 1.
    IoPorts,
    IrqLine,
    KeyboardProbe,
    /// `init` et la sonde virtio-rng (ECAM, BAR, arène DMA, MSI-X).
    VirtioProbe,
    /// `init` et la sonde de l'IOMMU (0.18.0) : DMA du périphérique `edu`
    /// dans sa mémoire attachée, puis hors d'elle.
    IommuEdu,
    /// `init` et la sonde de l'heure murale (0.20.0) : le service qui la
    /// règle et une application qui la lit sans capacité.
    WallClock,
    /// `init` et un programme compilé hors de l'espace de travail,
    /// assemblés par la commande `image` (scénario `image-outside`).
    Outside,
    /// `init` et la sonde du tas de processus (scénario `heap-probe`).
    HeapProbe,
    /// `init` et la sonde du passage à l'échelle du tas (0.33.1).
    HeapScale,
    /// Le tas d'un pilote à petite borne (relecture de f7c47dc).
    HeapTight,
    /// `init` et la sonde du bloc de départ (scénario `start-caps`).
    CapsProbe,
    /// Seize capacités pour un service (0.27.0).
    ManyCaps,
    /// Fuzz de l'ABI : `abi-fuzz` et ses enfants (0.28.0).
    AbiFuzz,
    /// `init`, `log-reader` et `log-blind` (scénario `log-read`, 0.31.0).
    LogRead,
    /// `init`, `stats-probe` et `stats-blind` (scénarios `stats` et
    /// `stats-smp4`, 0.32.0).
    Stats,
    /// `init`, `deadline-server` et `deadline-client` (scénario
    /// `call-deadline`, 0.30.0).
    CallDeadline,
    /// `init`, `deadline-lag` et sa charge `deadline-spin` (scénarios
    /// `deadline-lag` et `deadline-lag-smp4`, 0.39.0).
    DeadlineLag,
    /// `init`, `entry-probe` et deux entrées de données, `firmware` et
    /// `wifi.conf` (scénario `boot-entry`, 0.29.0).
    BootEntry,
    /// `init`, `entry-giver`, le programme `entry-tool` qu'il lance et
    /// confie, et les mêmes données (scénario `boot-entry-give`, 0.37.0).
    BootEntryGive,
    /// `init`, `entry-probe`, les mêmes données et un manifeste que la
    /// construction refuse, `boot-entry:wifi.conf+give`, rangé sans contrôle
    /// (scénario `boot-entry-data`, 0.37.0).
    BootEntryData,
    /// `init` et `device-window` (scénario du même nom, 0.37.0).
    DeviceWindow,
    /// `init` et `revoke-probe`, qui se relance pour ses enfants (scénarios
    /// `memory-revoke` et `memory-revoke-smp4`, 0.38.0).
    MemoryRevoke,
    /// `init`, le lanceur `spawner` et son enfant `spawned` (scénario
    /// `spawn`, 0.12.0).
    Spawn,
    /// `init` et la sonde du point de réception étiquetable (scénario
    /// `receive-tag`, 0.14.0).
    TagProbe,
    /// `init`, `sharer`, son enfant `shared` et l'entrée de données `big`
    /// de 64 Mio (scénario `shared-image`, 0.17.0).
    SharedImage,
    /// `init` et la sonde du débit accordé à un journal (scénario
    /// `log-rate`, 0.14.0).
    RateProbe,
    /// `init` et la sonde de l'horloge sans appel (scénario `clock-page`,
    /// 0.15.0).
    ClockProbe,
    /// Le noyau de `dist` (sans appel de développement), tel quel, avec
    /// l'image de démarrage de `dist` (`build_dist_boot_image`) : ce que
    /// démarre l'archive (scénario `dist-boot`).
    Dist,
    /// Le noyau de `dist`, avec l'image de `build_dist_checks_image`
    /// (service `status` fini après ses vérifications, scénario
    /// `dist-checks`).
    DistChecks,
    /// Le noyau de `dist`, avec `init` et la sonde du journal de service
    /// (scénario `service-log`).
    ServiceLog,
    /// Le noyau de `dist`, avec `init` et la sonde de l'arrêt (scénarios
    /// `power-off` et `power-off-stuck`), ou du redémarrage (scénarios
    /// `power-reboot` et `power-reboot-fallback`).
    PowerOff,
    PowerReboot,
    /// Le noyau de `dist`, avec `init` et la sonde de la copie des tables
    /// SMBIOS (scénarios `smbios`, `smbios-absent`, `smbios-refused`).
    SmbiosProbe,
}

impl KernelImage {
    /// Noyau qui démarre cette image : celui de `dist`, sans appel de
    /// développement, pour les images livrées ; sinon le noyau ordinaire.
    pub fn kernel_package(self) -> Package {
        match self {
            Self::Dist
            | Self::DistChecks
            | Self::ServiceLog
            | Self::PowerOff
            | Self::PowerReboot
            | Self::SmbiosProbe => Package::DistKernel,
            _ => Package::Kernel,
        }
    }
}

/// Assemble l'ESP `<esp_dir>` : `EFI/BOOT/BOOTX64.EFI`, `silex/kernel.elf`
/// (selon `image`) et `silex/boot.img` (`boot_image`). Renvoie `esp_dir`.
pub fn assemble_esp(
    esp_dir: &Path,
    boot: &[u8],
    kernel: &[u8],
    image: KernelImage,
    boot_image: &[u8],
) -> io::Result<PathBuf> {
    let invalid_init;
    let boot_image = match image {
        KernelImage::CorruptBootImage => &[0xAA; 64][..],
        KernelImage::InvalidInit => {
            invalid_init =
                basalte_image::pack(&[("init", &[0xAA; 64])]).map_err(io::Error::other)?;
            invalid_init.as_slice()
        }
        _ => boot_image,
    };
    write_esp(esp_dir, &esp_files(boot, kernel, boot_image))
}

/// Fichiers (chemins relatifs, séparateur `/`, triés) sous `dir`.
fn files_under(dir: &Path) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(&current)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let relative = path.strip_prefix(dir).map_err(io::Error::other)?;
                found.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Vérifie que l'ESP `esp_dir` contient exactement le chargeur `boot` et le
/// noyau `kernel` (ceux que l'appelant vient de construire), et rien
/// d'autre ; sinon une erreur qui nomme le premier fichier en cause.
pub fn verify_plain_esp(
    esp_dir: &Path,
    boot: &[u8],
    kernel: &[u8],
    boot_image: &[u8],
) -> io::Result<()> {
    let expected = esp_files(boot, kernel, boot_image);
    for file in files_under(esp_dir)? {
        match expected.iter().find(|(path, _)| *path == file) {
            Some((_, content)) if fs::read(esp_dir.join(&file))? == *content => {}
            Some(_) => {
                return Err(io::Error::other(format!(
                    "{file} n'est pas le binaire construit à l'instant"
                )));
            }
            None => return Err(io::Error::other(format!("{file} n'a rien à faire là"))),
        }
    }
    for (path, _) in &expected {
        if !esp_dir.join(path).is_file() {
            return Err(io::Error::other(format!("{path} manque")));
        }
    }
    Ok(())
}

/// Fichiers du dépôt joints à l'archive de `dist`, à côté de l'ESP : les
/// licences et le `NOTICE` qui les accompagne (ressources tierces), les
/// notes et la liste des dépendances.
pub const DIST_FILES: [&str; 6] = [
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "NOTICE",
    "README.md",
    "CHANGELOG.md",
    "docs/dependencies.md",
];
/// Dossiers du dépôt dont l'archive de `dist` reprend les fichiers suivis
/// par git : le manuel, la conception et les plans, que le README cite.
/// Un fichier ignoré ou non suivi (pages de maquettes générées, par
/// exemple) n'entre jamais dans l'archive.
pub const DIST_DIRS: [&str; 3] = ["docs/manual", "docs/design", "docs/plans"];

/// Chemins de la sortie de `git ls-files -z` : chacun terminé par un octet
/// nul, sans guillemets ni échappement (`-z`). Un chemin qui n'est pas de
/// l'UTF-8 est converti avec remplacement : `tar` ne le trouve alors pas,
/// et l'archive échoue au lieu d'omettre le fichier.
pub fn parse_ls_files(output: &[u8]) -> Vec<String> {
    output
        .split(|&b| b == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}

/// Fichiers suivis par git sous les dossiers [`DIST_DIRS`] du dépôt
/// `root`, triés ; erreur si `git` échoue (pas un dépôt) ou si un dossier
/// n'a aucun fichier suivi.
fn tracked_dist_files(root: &Path) -> io::Result<Vec<String>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--"])
        .args(DIST_DIRS)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git ls-files a échoué dans {}",
            root.display()
        )));
    }
    let mut files = parse_ls_files(&output.stdout);
    files.sort();
    for dir in DIST_DIRS {
        if !files.iter().any(|f| f.starts_with(&format!("{dir}/"))) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("aucun fichier suivi dans {dir}"),
            ));
        }
    }
    Ok(files)
}

/// Date (secondes depuis 1970) donnée à chaque entrée de l'archive
/// d'après `git_output`, sortie de `git log -1 --format=%ct` : la date du
/// commit `HEAD`, la même pour tous ceux qui construisent ce commit ; hors
/// de git (ou sortie illisible), l'époque fixe 0.
pub fn archive_mtime(git_output: Option<&str>) -> u64 {
    git_output
        .and_then(|out| out.trim().parse().ok())
        .unwrap_or(0)
}

/// Date de l'archive pour le dépôt courant (voir [`archive_mtime`]).
pub fn head_commit_time() -> u64 {
    let output = root_command("git")
        .args(["log", "-1", "--format=%ct"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok());
    archive_mtime(output.as_deref())
}

/// Cibles relatives des liens Markdown de `markdown` (`[texte](cible)`,
/// images comprises), sans ancre ; les adresses `http(s)://` sont omises.
/// Sert au test qui vérifie que l'archive contient tout ce que le README
/// cite.
#[cfg(test)]
fn relative_links(markdown: &str) -> Vec<&str> {
    markdown
        .split("](")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .map(|target| target.split('#').next().unwrap_or(target))
        .filter(|target| {
            !target.is_empty() && !target.starts_with("http://") && !target.starts_with("https://")
        })
        .collect()
}

/// Commande `tar` (GNU) qui crée l'archive de `dist` (voir
/// `create_archive`), lancée depuis la racine de l'espace de travail, avec
/// les fichiers suivis `tracked` des dossiers [`DIST_DIRS`] (chemins
/// relatifs à `root`, sans les dossiers eux-mêmes).
/// L'archive est reproductible et anonyme : entrées triées par nom,
/// propriétaire et groupe 0 sans nom, date `mtime` pour toutes, droits
/// fixés (`u=rwX,go=rX`, sans dépendre du `umask`), et `gzip -n`, qui
/// n'écrit ni nom ni date dans l'en-tête compressé.
fn tar_command(archive: &Path, esp: &Path, root: &Path, tracked: &[String], mtime: u64) -> Command {
    let mut cmd = root_command("tar");
    cmd.args([
        "--sort=name",
        "--owner=0",
        "--group=0",
        "--numeric-owner",
        "--mode=u=rwX,go=rX",
        "--format=gnu",
        "--use-compress-program=gzip -n",
    ])
    .arg(format!("--mtime=@{mtime}"))
    .arg("-cf")
    .arg(archive)
    .arg("-C")
    .arg(esp)
    .arg(".")
    .arg("-C")
    .arg(root)
    .args(DIST_FILES)
    .args(tracked);
    cmd
}

/// Crée l'archive `archive` (tar compressé par gzip, reproductible : voir
/// `tar_command`, chaque entrée datée `mtime`) : l'arborescence de l'ESP
/// `esp` à la racine, puis, depuis le dépôt git `root`, les fichiers
/// [`DIST_FILES`] et les fichiers suivis des dossiers [`DIST_DIRS`], sous
/// leurs chemins relatifs. Un fichier manquant, un dossier sans fichier
/// suivi ou un `root` qui n'est pas un dépôt git est une erreur avant
/// toute écriture.
pub fn create_archive(archive: &Path, esp: &Path, root: &Path, mtime: u64) -> io::Result<()> {
    for file in DIST_FILES {
        if !root.join(file).is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{file} manque dans {}", root.display()),
            ));
        }
    }
    for dir in DIST_DIRS {
        if !root.join(dir).is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{dir} manque dans {}", root.display()),
            ));
        }
    }
    let tracked = tracked_dist_files(root)?;
    let status = tar_command(archive, esp, root, &tracked, mtime).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("tar a échoué"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("basalte-xtask-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    const STATIC: &str = "-C\x1frelocation-model=static";

    #[test]
    fn loader_rustflags_hide_local_paths_and_fix_the_pe_timestamp() {
        let flags = loader_rustflags(
            Some("-D\x1fwarnings"),
            None,
            Path::new("/h/.cargo"),
            Path::new("/w/basalte"),
            Path::new("/w/basalte/target/galet/0123"),
        );
        assert_eq!(
            flags.split('\x1f').collect::<Vec<_>>(),
            [
                "-D",
                "warnings",
                "--remap-path-prefix=/h/.cargo=/cargo",
                "--remap-path-prefix=/w/basalte=/basalte",
                "--remap-path-prefix=/w/basalte/target/galet/0123=/galet",
                "-C",
                "link-arg=/Brepro",
                "-C",
                "link-arg=/DEBUG:NONE",
            ]
        );
        assert!(
            loader_rustflags(
                None,
                None,
                Path::new("/c"),
                Path::new("/r"),
                Path::new("/g")
            )
            .starts_with("--remap")
        );
    }

    #[test]
    fn cargo_home_is_the_variable_or_dot_cargo_in_home() {
        assert_eq!(
            cargo_home(Some("/opt/cargo"), Some("/h")),
            Some(PathBuf::from("/opt/cargo"))
        );
        assert_eq!(
            cargo_home(None, Some("/h")),
            Some(PathBuf::from("/h/.cargo"))
        );
        assert_eq!(
            cargo_home(Some(""), Some("/h")),
            Some(PathBuf::from("/h/.cargo"))
        );
        assert_eq!(cargo_home(None, None), None);
    }

    #[test]
    fn a_binary_holding_a_local_path_is_found() {
        let paths = [Path::new("/w/u/.cargo"), Path::new("/w/u/basalte")];
        assert_eq!(local_path_in(b"..../cargo/registry/x.rs..", &paths), None);
        assert_eq!(
            local_path_in(b"..panic /w/u/.cargo/registry/src/x.rs..", &paths),
            Some(PathBuf::from("/w/u/.cargo"))
        );
        assert_eq!(
            local_path_in(b"/w/u/basalte/boot", &paths),
            Some(PathBuf::from("/w/u/basalte"))
        );
    }

    #[test]
    fn user_programs_are_position_independent_with_page_aligned_segments() {
        let flags = user_rustflags(Some("-Cdebuginfo=0"), None);
        let parts: Vec<&str> = flags.split(ENCODED_SEPARATOR).collect();
        assert_eq!(
            parts,
            [
                "-Cdebuginfo=0",
                "-C",
                "relocation-model=pie",
                "-C",
                "link-arg=-zseparate-loadable-segments"
            ]
        );
        assert_eq!(USER_PROGRAMS[0].1, "init");
    }

    #[test]
    fn kernel_rustflags_add_the_static_relocation_model() {
        assert_eq!(kernel_rustflags(None, None), STATIC);
        assert_eq!(kernel_rustflags(None, Some("")), STATIC);
        assert_eq!(kernel_rustflags(Some(""), None), STATIC);
    }

    #[test]
    fn kernel_rustflags_keep_inherited_flags_first() {
        // `RUSTFLAGS` : séparés par des espaces.
        assert_eq!(
            kernel_rustflags(None, Some("  -D warnings  -C opt-level=3 ")),
            format!("-D\x1fwarnings\x1f-C\x1fopt-level=3\x1f{STATIC}")
        );
        // `CARGO_ENCODED_RUSTFLAGS` (séparés par 0x1F) prime sur
        // `RUSTFLAGS`, comme pour cargo ; un argument peut contenir un blanc.
        assert_eq!(
            kernel_rustflags(Some("--cfg\x1ffoo=\"a b\""), Some("-D warnings")),
            format!("--cfg\x1ffoo=\"a b\"\x1f{STATIC}")
        );
        // Un modèle hérité contraire est suivi du nôtre : le dernier gagne.
        assert!(kernel_rustflags(None, Some("-C relocation-model=pic")).ends_with(STATIC));
    }

    #[test]
    fn kernel_rustflags_follow_cargo_precedence_exactly() {
        // `CARGO_ENCODED_RUSTFLAGS` défini, même vide : cargo ignore alors
        // `RUSTFLAGS` (vide : aucun drapeau hérité).
        assert_eq!(kernel_rustflags(Some(""), Some("-D warnings")), STATIC);
        assert_eq!(kernel_rustflags(Some(""), None), STATIC);
        // `RUSTFLAGS` défini mais vide, ou fait de blancs : aucun drapeau.
        assert_eq!(kernel_rustflags(None, Some("")), STATIC);
        assert_eq!(kernel_rustflags(None, Some("   ")), STATIC);
        assert_eq!(kernel_rustflags(None, None), STATIC);
        // Cargo coupe `RUSTFLAGS` sur l'espace seul, puis retire les blancs
        // aux extrémités de chaque morceau : une tabulation au milieu d'un
        // morceau y reste.
        assert_eq!(
            kernel_rustflags(None, Some("-D\twarnings -C\topt-level=3\t ")),
            format!("-D\twarnings\x1f-C\topt-level=3\x1f{STATIC}")
        );
    }

    #[test]
    fn missing_crate_error_names_the_crate() {
        let err = require_crate(Path::new("/nonexistent-root"), "kernel").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(
            err.to_string().contains("kernel") && err.to_string().contains("n'existe pas encore")
        );
    }

    #[test]
    fn plain_builds_use_the_target_directory_itself() {
        let target = Path::new("/w/target");
        for package in [Package::Kernel, Package::Boot] {
            assert_eq!(variant_target_dir(target, package, &[]), target);
        }
    }

    #[test]
    fn the_variants_of_a_package_share_one_directory_under_variants() {
        // Les dépendances d'un paquet (`uefi`…) n'y sont compilées qu'une
        // fois pour toutes ses variantes : chaque variante n'ajoute que
        // le paquet lui-même, dans un fichier propre à ses fonctionnalités.
        let target = Path::new("/w/target");
        assert_eq!(
            variant_target_dir(target, Package::Boot, &["selftest"]),
            Path::new("/w/target/variants/galet")
        );
        assert_eq!(
            variant_target_dir(target, Package::Boot, &["selftest-la57"]),
            variant_target_dir(target, Package::Boot, &["selftest", "selftest-no-nx"])
        );
        assert_eq!(
            variant_target_dir(target, Package::Kernel, &["selftest-oom"]),
            Path::new("/w/target/variants/basalte-kernel")
        );
    }

    #[test]
    fn no_scenario_variant_writes_the_plain_artifacts() {
        // Ce que lisent `build`, `run` et `dist` (et le scénario `boot`) :
        // le dossier des constructions simples. Aucune construction avec
        // fonctionnalités, celles des scénarios comprises, n'y écrit.
        let target = target_dir();
        for v in crate::scenario::variants(&crate::scenario::scenarios("1.2.3")) {
            let dir = variant_target_dir(&target, v.package, &v.features);
            assert_eq!(dir == target, v.features.is_empty(), "{v:?}");
            assert!(dir.starts_with(&target), "{v:?}");
        }
    }

    #[test]
    fn variants_sharing_a_directory_are_built_one_after_the_other() {
        let target = Path::new("/w/target");
        let variants = [
            Variant::new(Package::Kernel, &[]),
            Variant::new(Package::Kernel, &["selftest-oom"]),
            Variant::new(Package::Kernel, &["selftest-panic"]),
            Variant::new(Package::Boot, &[]),
            Variant::new(Package::Boot, &["selftest"]),
        ];
        let chains = build_chains(target, &variants);
        // Un enchaînement par dossier cible, dans l'ordre des variantes :
        // `target` (constructions simples des deux paquets, compilées
        // l'une après l'autre comme cargo le ferait de toute façon),
        // `variants/basalte-kernel`, `variants/galet`.
        assert_eq!(
            chains,
            [
                vec![variants[0].clone(), variants[3].clone()],
                vec![variants[1].clone(), variants[2].clone()],
                vec![variants[4].clone()],
            ]
        );
        assert!(build_chains(target, &[]).is_empty());
    }

    #[test]
    fn nested_cargo_builds_are_locked_and_name_their_target_directory() {
        let args = cargo_build_args(
            "basalte-boot",
            BOOT_TARGET,
            &["selftest", "selftest-la57"],
            Path::new("/w/target/variants/x"),
        );
        assert_eq!(
            args.join(" "),
            "build --release --locked --target-dir /w/target/variants/x -p basalte-boot \
             --target x86_64-unknown-uefi --features selftest,selftest-la57"
        );
        let plain = cargo_build_args("basalte-kernel", KERNEL_TARGET, &[], Path::new("/w/target"));
        assert_eq!(
            plain.join(" "),
            "build --release --locked --target-dir /w/target -p basalte-kernel \
             --target x86_64-unknown-none"
        );
    }

    #[test]
    fn nested_builds_and_the_archive_run_in_the_workspace_root() {
        let cargo = cargo_build_command("basalte-boot", BOOT_TARGET, &[], Path::new("/w/t"), &[]);
        assert_eq!(cargo.get_current_dir(), Some(workspace_root().as_path()));
        let tar = tar_command(
            Path::new("/a.tar.gz"),
            Path::new("/esp"),
            Path::new("/repo"),
            &[],
            0,
        );
        assert_eq!(tar.get_current_dir(), Some(workspace_root().as_path()));
        assert_eq!(tar.get_program(), "tar");
    }

    #[test]
    fn artifacts_are_read_where_cargo_was_told_to_write_them() {
        assert_eq!(
            artifact_path(Path::new("/w/target"), BOOT_TARGET, "basalte-boot.efi"),
            Path::new("/w/target/x86_64-unknown-uefi/release/basalte-boot.efi")
        );
        let (cwd, root) = (Path::new("/elsewhere"), Path::new("/w"));
        assert_eq!(target_dir_from(None, cwd, root), Path::new("/w/target"));
        let empty = std::ffi::OsStr::new("");
        assert_eq!(
            target_dir_from(Some(empty), cwd, root),
            Path::new("/w/target")
        );
        // `CARGO_TARGET_DIR` : rien n'est écrit dans le dépôt.
        let out = std::ffi::OsStr::new("/out/basalte");
        assert_eq!(
            target_dir_from(Some(out), cwd, root),
            Path::new("/out/basalte")
        );
        let relative = std::ffi::OsStr::new("out");
        assert_eq!(
            target_dir_from(Some(relative), cwd, root),
            Path::new("/elsewhere/out")
        );
        assert_eq!(
            target_dir(),
            target_dir_from(
                std::env::var_os("CARGO_TARGET_DIR").as_deref(),
                &std::env::current_dir().unwrap(),
                &workspace_root()
            )
        );
    }

    #[test]
    fn a_plain_esp_is_exactly_the_built_loader_and_kernel() {
        let root = temp_dir("verify");
        let esp = assemble_esp(&root, b"boot", b"kernel", KernelImage::Built, b"img").unwrap();
        assert!(verify_plain_esp(&esp, b"boot", b"kernel", b"img").is_ok());
        // Un autre chargeur (une variante écrite entre-temps) : refus.
        let err = verify_plain_esp(&esp, b"other", b"kernel", b"img").unwrap_err();
        assert!(err.to_string().contains("EFI/BOOT/BOOTX64.EFI"), "{err}");
        let err = verify_plain_esp(&esp, b"boot", b"other", b"img").unwrap_err();
        assert!(err.to_string().contains("silex/kernel.elf"), "{err}");
        // Un fichier de plus (laissé par un autre outil) : refus aussi.
        fs::create_dir_all(root.join("EFI/other")).unwrap();
        fs::write(root.join("EFI/other/x.efi"), b"t").unwrap();
        let err = verify_plain_esp(&esp, b"boot", b"kernel", b"img").unwrap_err();
        assert!(err.to_string().contains("EFI/other/x.efi"), "{err}");
        fs::remove_dir_all(root).unwrap();
    }

    /// Fichiers listés par `tar -tzf archive`, sans le `./` initial ni les
    /// dossiers, triés.
    fn archived_files(archive: &Path) -> Vec<String> {
        let out = Command::new("tar")
            .arg("-tzf")
            .arg(archive)
            .output()
            .unwrap();
        assert!(out.status.success());
        let mut files: Vec<String> = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|l| l.trim_start_matches("./").to_string())
            .filter(|l| !l.is_empty() && !l.ends_with('/'))
            .collect();
        files.sort();
        files
    }

    /// Exécute `git` dans `dir` (identité fixée : aucune configuration
    /// globale requise) et exige sa réussite.
    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args([
                "-c",
                "user.name=basalte",
                "-c",
                "user.email=basalte@localhost",
            ])
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// Page générée, ignorée par git, laissée dans `docs/design` du dépôt
    /// factice : les outils de conception du bureau en produisent de telles.
    const STRAY: &str = "docs/design/mockups/stray.html";

    /// Dépôt git factice : chaque fichier de [`DIST_FILES`] et un fichier
    /// dans chaque dossier de [`DIST_DIRS`], tous suivis et validés ; une
    /// page ignorée par git ([`STRAY`]) ; et une ESP. Rend (racine, ESP).
    fn dist_fixture(name: &str) -> (PathBuf, PathBuf) {
        let root = temp_dir(name);
        for file in DIST_FILES {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, file.as_bytes()).unwrap();
        }
        for dir in DIST_DIRS {
            fs::create_dir_all(root.join(dir)).unwrap();
            fs::write(root.join(dir).join("page.html"), dir).unwrap();
        }
        fs::write(root.join("docs/manual/style.css"), "css").unwrap();
        fs::write(
            root.join(".gitignore"),
            "/esp/\n/*.tar.gz\n/docs/design/mockups/\n",
        )
        .unwrap();
        git(&root, &["init", "--quiet"]);
        git(&root, &["add", "."]);
        git(&root, &["commit", "--quiet", "-m", "initial"]);
        fs::create_dir_all(root.join(STRAY).parent().unwrap()).unwrap();
        fs::write(root.join(STRAY), "générée").unwrap();
        let esp = assemble_esp(
            &root.join("esp"),
            b"boot",
            b"kernel",
            KernelImage::Built,
            b"img",
        )
        .unwrap();
        (root, esp)
    }

    #[test]
    fn the_archive_holds_the_esp_the_licences_the_notes_and_the_documents() {
        let (root, esp) = dist_fixture("dist-root");
        let archive = root.join("basalte.tar.gz");
        create_archive(&archive, &esp, &root, 0).unwrap();
        assert_eq!(
            archived_files(&archive),
            [
                "CHANGELOG.md",
                "EFI/BOOT/BOOTX64.EFI",
                "LICENSE-APACHE",
                "LICENSE-MIT",
                "NOTICE",
                "README.md",
                "docs/dependencies.md",
                "docs/design/page.html",
                "docs/manual/page.html",
                "docs/manual/style.css",
                "docs/plans/page.html",
                "silex/boot.img",
                "silex/kernel.elf",
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_tar_command_is_sorted_anonymous_and_dated() {
        let tar = tar_command(
            Path::new("/a.tar.gz"),
            Path::new("/esp"),
            Path::new("/repo"),
            &["docs/manual/index.html".to_string()],
            1234,
        );
        let args: Vec<String> = tar
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        for expected in [
            "--sort=name",
            "--owner=0",
            "--group=0",
            "--numeric-owner",
            "--mtime=@1234",
            "--mode=u=rwX,go=rX",
            "--use-compress-program=gzip -n",
        ] {
            assert!(args.iter().any(|a| a == expected), "{expected} : {args:?}");
        }
        // Les options précèdent la création et les chemins.
        let create = args.iter().position(|a| a == "-cf").unwrap();
        assert!(
            args[..create].iter().all(|a| a.starts_with("--")),
            "{args:?}"
        );
    }

    #[test]
    fn the_archive_records_no_owner_and_the_given_time() {
        let (root, esp) = dist_fixture("dist-anon");
        let archive = root.join("basalte.tar.gz");
        create_archive(&archive, &esp, &root, 1_700_000_000).unwrap();
        let out = Command::new("tar")
            .args(["--numeric-owner", "--full-time", "-tvzf"])
            .arg(&archive)
            .env("TZ", "UTC")
            .output()
            .unwrap();
        let listing = String::from_utf8(out.stdout).unwrap();
        for line in listing.lines() {
            assert!(line.contains(" 0/0 "), "{line}");
            assert!(line.contains("2023-11-14 22:13:20"), "{line}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_same_sources_give_the_same_archive_bytes() {
        let (root, esp) = dist_fixture("dist-repro");
        let first = root.join("first.tar.gz");
        create_archive(&first, &esp, &root, 42).unwrap();
        // Dates de modification changées, fichiers récrits dans un autre
        // ordre : l'archive ne doit pas changer.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        for file in DIST_FILES.iter().rev() {
            fs::write(root.join(file), file.as_bytes()).unwrap();
        }
        let second = root.join("second.tar.gz");
        create_archive(&second, &esp, &root, 42).unwrap();
        assert_eq!(fs::read(&first).unwrap(), fs::read(&second).unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ignored_files_of_the_archived_directories_stay_out_and_change_nothing() {
        let (root, esp) = dist_fixture("dist-ignored");
        let with_stray = root.join("with.tar.gz");
        create_archive(&with_stray, &esp, &root, 42).unwrap();
        assert!(
            !archived_files(&with_stray).iter().any(|f| f == STRAY),
            "{STRAY} archivé"
        );
        // Sans la page ignorée : exactement les mêmes octets.
        fs::remove_file(root.join(STRAY)).unwrap();
        let without = root.join("without.tar.gz");
        create_archive(&without, &esp, &root, 42).unwrap();
        assert_eq!(fs::read(&with_stray).unwrap(), fs::read(&without).unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tracked_files_are_read_from_git_ls_files() {
        assert_eq!(
            parse_ls_files(b"docs/a.html\0docs/b c.css\0"),
            ["docs/a.html", "docs/b c.css"]
        );
        assert!(parse_ls_files(b"").is_empty());
    }

    #[test]
    fn the_archive_date_is_the_commit_time_or_a_fixed_epoch() {
        assert_eq!(archive_mtime(Some("1765000000\n")), 1_765_000_000);
        assert_eq!(archive_mtime(Some("abc")), 0);
        assert_eq!(archive_mtime(Some("")), 0);
        assert_eq!(archive_mtime(None), 0);
    }

    #[test]
    fn every_file_the_archive_needs_exists_in_the_repository() {
        let root = workspace_root();
        for file in DIST_FILES {
            assert!(root.join(file).is_file(), "{file}");
        }
        for dir in DIST_DIRS {
            assert!(root.join(dir).is_dir(), "{dir}");
        }
        assert!(root.join("docs/manual/index.html").is_file());
    }

    #[test]
    fn every_relative_link_of_the_readme_is_in_the_archive() {
        let readme = fs::read_to_string(workspace_root().join("README.md")).unwrap();
        let links = relative_links(&readme);
        assert!(links.contains(&"docs/manual/index.html"), "{links:?}");
        for link in links {
            assert!(
                DIST_FILES.contains(&link)
                    || DIST_DIRS.iter().any(|d| link.starts_with(&format!("{d}/"))),
                "{link} : lien du README absent de l'archive"
            );
        }
        assert_eq!(
            relative_links("[a](x.md) [b](https://e.org) [c](d/e.html#f) ![g](h.svg)"),
            ["x.md", "d/e.html", "h.svg"]
        );
    }

    #[test]
    fn an_archive_with_a_missing_file_is_an_error() {
        let root = temp_dir("dist-missing");
        let esp = assemble_esp(&root.join("esp"), b"b", b"k", KernelImage::Built, b"img").unwrap();
        let archive = root.join("basalte.tar.gz");
        let err = create_archive(&archive, &esp, &root, 0).unwrap_err();
        assert!(err.to_string().contains("LICENSE-MIT manque"), "{err}");
        assert!(!archive.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn removing_an_absent_directory_is_not_an_error() {
        let dir = temp_dir("absent");
        assert!(remove_dir_if_present(&dir).is_ok());
    }

    #[test]
    fn a_directory_that_cannot_be_removed_is_an_error() {
        // Un fichier ordinaire à la place du dossier : `remove_dir_all`
        // échoue autrement que par « introuvable », l'erreur remonte.
        let dir = temp_dir("not-a-dir");
        fs::write(&dir, b"file").unwrap();
        let err = remove_dir_if_present(&dir).unwrap_err();
        assert_ne!(err.kind(), io::ErrorKind::NotFound);
        assert!(
            err.to_string().contains(&dir.display().to_string()),
            "{err}"
        );
        let err = write_esp(&dir, &[("a".to_string(), b"x")]).unwrap_err();
        assert!(
            err.to_string().contains(&dir.display().to_string()),
            "{err}"
        );
        fs::remove_file(&dir).unwrap();
    }

    #[test]
    fn esp_contains_bootloader_and_kernel() {
        let root = temp_dir("esp");
        let esp = assemble_esp(&root, b"boot", b"kernel", KernelImage::Built, b"img").unwrap();
        assert_eq!(fs::read(esp.join("EFI/BOOT/BOOTX64.EFI")).unwrap(), b"boot");
        assert_eq!(fs::read(esp.join("silex/kernel.elf")).unwrap(), b"kernel");
        assert!(!esp.join("EFI/testos").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_corrupt_boot_image_replaces_only_the_image() {
        let root = temp_dir("corrupt-image");
        let esp = assemble_esp(
            &root,
            b"boot",
            b"kernel",
            KernelImage::CorruptBootImage,
            b"img",
        )
        .unwrap();
        assert_eq!(fs::read(esp.join("silex/kernel.elf")).unwrap(), b"kernel");
        assert_eq!(fs::read(esp.join("silex/boot.img")).unwrap(), [0xAA; 64]);
        let esp =
            assemble_esp(&root, b"boot", b"kernel", KernelImage::InvalidInit, b"img").unwrap();
        let image = fs::read(esp.join("silex/boot.img")).unwrap();
        let image = basalte_bootimg::Image::parse(&image).unwrap();
        let init = image.entry(0).unwrap();
        assert_eq!(image.bytes(&init), [0xAA; 64]);
        fs::remove_dir_all(root).unwrap();
    }

    /// Relecture du jalon 1.5 (noyau, M2) : chaque `stac` du noyau construit
    /// (copies utilisateur) est suivi de `lfence`, barrière spéculative
    /// après le contrôle de plage.
    #[test]
    fn every_stac_of_the_kernel_is_followed_by_lfence() {
        const STAC: [u8; 3] = [0x0F, 0x01, 0xCB];
        const LFENCE: [u8; 3] = [0x0F, 0xAE, 0xE8];
        let bytes = build_kernel(&[]).unwrap();
        let stacs: Vec<usize> = bytes
            .windows(3)
            .enumerate()
            .filter(|(_, w)| *w == STAC)
            .map(|(i, _)| i)
            .collect();
        assert!(!stacs.is_empty(), "aucun stac");
        for i in stacs {
            assert_eq!(bytes[i + 3..i + 6], LFENCE, "stac à {i:#x} sans lfence");
        }
    }

    /// Re-relecture du jalon 1.5 (noyau, N2) : la boucle de purge de
    /// l'historique des branches est sur les deux chemins d'entrée depuis
    /// l'anneau 3, commun et piles de secours (NMI venue de l'anneau 3).
    #[test]
    fn the_branch_history_loop_is_on_both_entry_paths() {
        // `mov eax, 5 ; jmp +1 ; nop ; sub eax, 1` : cœur de la boucle.
        const LOOP: [u8; 11] = [0xB8, 5, 0, 0, 0, 0xEB, 0x01, 0x90, 0x83, 0xE8, 0x01];
        let bytes = build_kernel(&[]).unwrap();
        let count = bytes.windows(LOOP.len()).filter(|w| *w == LOOP).count();
        assert_eq!(count, 2, "boucle de purge par chemin d'entrée");
    }

    /// Compile le noyau : lent la première fois.
    #[test]
    fn kernel_elf_is_well_formed() {
        let bytes = build_kernel(&[]).unwrap();
        // Noyau de `run` et `test` : appels de développement compris, donc
        // refusé par `dist`.
        assert!(verify_not_test_build("k", &bytes).is_err());
        // `parse` n'accepte qu'un ELF64 `ET_EXEC` pour x86_64.
        let elf = basalte_elf::ElfFile::parse(&bytes).unwrap();
        assert!(elf.entry() >= basalte_boot_info::KERNEL_BASE);
        let segs: Vec<_> = elf.segments().collect();
        assert!(
            segs.iter()
                .all(|s| s.virt_addr >= basalte_boot_info::KERNEL_BASE)
        );
        // Exactement les trois segments du script d'édition de liens, dans
        // l'ordre : texte RX, données constantes R (`.data.rel.ro`
        // comprise), données RW. Une section orpheline ou des données
        // relogeables à l'exécution n'en ajoutent aucun.
        let rights: Vec<_> = segs
            .iter()
            .map(|s| (s.flags.read, s.flags.write, s.flags.execute))
            .collect();
        assert_eq!(
            rights,
            [
                (true, false, true),
                (true, false, false),
                (true, true, false)
            ]
        );
    }
}
