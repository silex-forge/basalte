//! Commandes `image` et `esp` : composer une image de démarrage et une
//! partition de démarrage à partir de programmes construits ailleurs
//! (un autre dépôt, qui assemble un système autour de Basalte).
//!
//! `cargo xtask image --manifest <fichier.silex> --program <nom>=<elf>…
//! [--data <nom>=<fichier>…] --out <boot.img>` : `init` est compilé ici et
//! rangé en tête, sauf si un `--program init=…` le fournit ; chaque
//! programme est vérifié, le manifeste compilé contre eux ; les entrées de
//! données (0.17.0, A25) sont rangées telles quelles après les programmes
//! (`basalte_image::boot_image_with_data`).
//!
//! `cargo xtask esp --loader <efi> --image <boot.img> --out <dossier>
//! [--debug-syscalls]` : le noyau est compilé ici (celui de l'archive,
//! ou avec les appels de développement), l'image relue, et les trois
//! fichiers posés à leurs chemins sous `<dossier>`.
//!
//! Avec `CARGO_TARGET_DIR`, rien n'est écrit dans ce dépôt
//! (`build::target_dir`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::build;

pub const IMAGE_USAGE: &str = "usage : cargo xtask image --manifest <fichier.silex> --program <nom>=<elf>… [--data <nom>=<fichier>…] --out <boot.img>";
pub const ESP_USAGE: &str =
    "usage : cargo xtask esp --loader <efi> --image <boot.img> --out <dossier> [--debug-syscalls]";

/// Nom d'`init` dans l'image de démarrage.
const INIT: &str = "init";

/// Ce que demande `image`.
#[derive(Debug, PartialEq, Eq)]
pub struct ImageRequest {
    pub manifest: PathBuf,
    /// (nom dans l'image, fichier ELF), dans l'ordre donné.
    pub programs: Vec<(String, PathBuf)>,
    /// (nom dans l'image, fichier de données), dans l'ordre donné.
    pub data: Vec<(String, PathBuf)>,
    pub out: PathBuf,
}

/// Ce que demande `esp`.
#[derive(Debug, PartialEq, Eq)]
pub struct EspRequest {
    pub loader: PathBuf,
    pub image: PathBuf,
    pub out: PathBuf,
    pub debug_syscalls: bool,
}

/// Valeur de l'option `flag` : l'argument qui la suit.
fn value<'a>(flag: &str, rest: &mut impl Iterator<Item = &'a String>) -> Result<&'a str, String> {
    rest.next()
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} : valeur absente"))
}

/// Range `new` dans `slot`, vide jusque-là.
fn set_once(slot: &mut Option<PathBuf>, flag: &str, new: &str) -> Result<(), String> {
    match slot.replace(PathBuf::from(new)) {
        None => Ok(()),
        Some(_) => Err(format!("{flag} donnée deux fois")),
    }
}

/// Lit les arguments de `image`.
pub fn image_request(args: &[String]) -> Result<ImageRequest, String> {
    let (mut manifest, mut out) = (None, None);
    let (mut programs, mut data) = (Vec::<(String, PathBuf)>::new(), Vec::new());
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--manifest" => set_once(&mut manifest, arg, value(arg, &mut rest)?)?,
            "--out" => set_once(&mut out, arg, value(arg, &mut rest)?)?,
            "--program" => {
                let pair = value(arg, &mut rest)?;
                let (name, path) = pair
                    .split_once('=')
                    .filter(|(name, path)| !name.is_empty() && !path.is_empty())
                    .ok_or_else(|| format!("--program {pair} : <nom>=<elf> attendu"))?;
                if programs.iter().chain(&data).any(|(n, _)| n == name) {
                    return Err(format!("programme {name} donné deux fois"));
                }
                programs.push((name.to_string(), PathBuf::from(path)));
            }
            "--data" => {
                let pair = value(arg, &mut rest)?;
                let (name, path) = pair
                    .split_once('=')
                    .filter(|(name, path)| !name.is_empty() && !path.is_empty())
                    .ok_or_else(|| format!("--data {pair} : <nom>=<fichier> attendu"))?;
                if programs.iter().chain(&data).any(|(n, _)| n == name) {
                    return Err(format!("entrée {name} donnée deux fois"));
                }
                data.push((name.to_string(), PathBuf::from(path)));
            }
            other => return Err(format!("argument inconnu : {other}")),
        }
    }
    Ok(ImageRequest {
        manifest: manifest.ok_or("--manifest absente")?,
        programs,
        data,
        out: out.ok_or("--out absente")?,
    })
}

/// Lit les arguments de `esp`.
pub fn esp_request(args: &[String]) -> Result<EspRequest, String> {
    let (mut loader, mut image, mut out, mut debug_syscalls) = (None, None, None, false);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--loader" => set_once(&mut loader, arg, value(arg, &mut rest)?)?,
            "--image" => set_once(&mut image, arg, value(arg, &mut rest)?)?,
            "--out" => set_once(&mut out, arg, value(arg, &mut rest)?)?,
            "--debug-syscalls" => debug_syscalls = true,
            other => return Err(format!("argument inconnu : {other}")),
        }
    }
    Ok(EspRequest {
        loader: loader.ok_or("--loader absente")?,
        image: image.ok_or("--image absente")?,
        out: out.ok_or("--out absente")?,
        debug_syscalls,
    })
}

/// Lit `path`, l'erreur nommant le fichier.
fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|e| format!("{} : {e}", path.display()))
}

/// Écrit `bytes` dans `path`, dossiers créés au besoin.
fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let named = |e: io::Error| format!("{} : {e}", path.display());
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(named)?;
    }
    fs::write(path, bytes).map_err(named)
}

/// Image de `request` : `programs` et `data` (nom, octets) sont ceux
/// qu'elle nomme, déjà lus ; `init()` n'est appelé que si aucun programme
/// ne s'appelle `init`, et son résultat passe en tête.
pub fn compose(
    manifest_text: &str,
    programs: Vec<(String, Vec<u8>)>,
    data: Vec<(String, Vec<u8>)>,
    init: impl FnOnce() -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, String> {
    let mut all = programs;
    if !all.iter().any(|(name, _)| name == INIT) {
        all.insert(0, (INIT.to_string(), init()?));
    }
    let entries: Vec<(&str, &[u8])> = all
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    let data: Vec<(&str, &[u8])> = data
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    basalte_image::boot_image_with_data(&entries, &data, manifest_text).map_err(|e| e.to_string())
}

/// `image` : compose et écrit l'image demandée ; `shown` : la sortie de
/// cargo s'affiche pendant la compilation d'`init`.
pub fn write_image(request: &ImageRequest, shown: bool) -> Result<(), String> {
    let manifest = fs::read_to_string(&request.manifest)
        .map_err(|e| format!("{} : {e}", request.manifest.display()))?;
    let mut programs = Vec::new();
    for (name, path) in &request.programs {
        programs.push((name.clone(), read(path)?));
    }
    let mut data = Vec::new();
    for (name, path) in &request.data {
        data.push((name.clone(), read(path)?));
    }
    let image = compose(&manifest, programs, data, || {
        build::build_init(shown).map_err(|e| e.to_string())
    })?;
    write(&request.out, &image)
}

/// `esp` : compile le noyau et pose la partition demandée. Le dossier
/// n'est pas vidé : seuls les trois fichiers sont écrits.
pub fn write_esp(request: &EspRequest) -> Result<(), String> {
    let loader = read(&request.loader)?;
    let image = read(&request.image)?;
    basalte_bootimg::Image::parse(&image)
        .map_err(|e| format!("{} : {e}", request.image.display()))?;
    let kernel = if request.debug_syscalls {
        build::build_kernel(&[])
    } else {
        build::build_release_kernel()
    }
    .map_err(|e| e.to_string())?;
    for (path, bytes) in basalte_image::esp_files(&loader, &kernel, &image) {
        write(&request.out.join(path), bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn image_takes_a_manifest_named_programs_and_an_output() {
        let request = image_request(&args(&[
            "--program",
            "bureau=/out/bureau",
            "--manifest",
            "bureau.silex",
            "--program",
            "i8042=/out/i8042",
            "--out",
            "/out/boot.img",
        ]))
        .unwrap();
        assert_eq!(
            request,
            ImageRequest {
                manifest: "bureau.silex".into(),
                programs: vec![
                    ("bureau".to_string(), "/out/bureau".into()),
                    ("i8042".to_string(), "/out/i8042".into()),
                ],
                data: vec![],
                out: "/out/boot.img".into(),
            }
        );
    }

    /// A25 (0.17.0) : `--data <nom>=<fichier>`, une entrée rangée telle
    /// quelle, jamais vérifiée comme exécutable ; un nom une seule fois,
    /// programmes compris.
    #[test]
    fn image_takes_data_entries_by_name() {
        let request = image_request(&args(&[
            "--manifest",
            "m.silex",
            "--program",
            "pyrite=/out/pyrite",
            "--data",
            "toolchain=/out/toolchain.vol",
            "--out",
            "boot.img",
        ]))
        .unwrap();
        assert_eq!(
            request.data,
            vec![("toolchain".to_string(), "/out/toolchain.vol".into())]
        );
        for (words, want) in [
            (&["--data", "x"][..], "<nom>=<fichier> attendu"),
            (
                &["--data", "a=x", "--data", "a=y"][..],
                "entrée a donnée deux fois",
            ),
            (
                &["--program", "a=x", "--data", "a=y"][..],
                "entrée a donnée deux fois",
            ),
            (
                &["--data", "a=y", "--program", "a=x"][..],
                "programme a donné deux fois",
            ),
        ] {
            let err = image_request(&args(words)).unwrap_err();
            assert!(err.contains(want), "{words:?} : {err}");
        }
    }

    #[test]
    fn image_arguments_are_refused_by_name() {
        let cases: &[(&[&str], &str)] = &[
            (&["--out", "o"], "--manifest absente"),
            (&["--manifest", "m"], "--out absente"),
            (&["--manifest"], "--manifest : valeur absente"),
            (
                &["--manifest", "m", "--manifest", "n"],
                "--manifest donnée deux fois",
            ),
            (&["--program", "bureau"], "<nom>=<elf> attendu"),
            (&["--program", "=x"], "<nom>=<elf> attendu"),
            (
                &["--program", "a=x", "--program", "a=y"],
                "programme a donné deux fois",
            ),
            (&["--verbose"], "argument inconnu : --verbose"),
        ];
        for (words, want) in cases {
            let err = image_request(&args(words)).unwrap_err();
            assert!(err.contains(want), "{words:?} : {err}");
        }
    }

    #[test]
    fn esp_takes_a_loader_an_image_an_output_and_the_kernel_kind() {
        let words = ["--loader", "g.efi", "--image", "b.img", "--out", "esp"];
        let plain = esp_request(&args(&words)).unwrap();
        assert_eq!(
            plain,
            EspRequest {
                loader: "g.efi".into(),
                image: "b.img".into(),
                out: "esp".into(),
                debug_syscalls: false,
            }
        );
        let mut debug = words.to_vec();
        debug.push("--debug-syscalls");
        assert!(esp_request(&args(&debug)).unwrap().debug_syscalls);
        for (words, want) in [
            (&["--image", "b", "--out", "o"][..], "--loader absente"),
            (&["--loader", "l", "--out", "o"][..], "--image absente"),
            (&["--loader", "l", "--image", "b"][..], "--out absente"),
            (&["--kernel", "k"][..], "argument inconnu : --kernel"),
        ] {
            let err = esp_request(&args(words)).unwrap_err();
            assert!(err.contains(want), "{words:?} : {err}");
        }
    }

    #[test]
    fn init_is_built_only_when_no_program_bears_its_name() {
        // Aucun programme `init` : celui d'ici passe en tête ; ses octets
        // ne sont pas un exécutable, la composition le refuse par son nom.
        let err = compose("", vec![], vec![], || Ok(vec![0xAA; 64])).unwrap_err();
        assert!(err.starts_with("init refusé : "), "{err}");
        // Un `init` fourni : rien n'est compilé.
        let given = vec![("init".to_string(), vec![0xAA; 64])];
        let err = compose("", given, vec![], || panic!("init compilé")).unwrap_err();
        assert!(err.starts_with("init refusé : "), "{err}");
        // La compilation d'`init` échoue : son erreur est rendue.
        let err = compose("", vec![], vec![], || Err("cargo".to_string())).unwrap_err();
        assert_eq!(err, "cargo");
    }

    #[test]
    fn a_missing_file_is_named() {
        let request = ImageRequest {
            manifest: "/nonexistent/m.silex".into(),
            programs: vec![],
            data: vec![],
            out: "/nonexistent/boot.img".into(),
        };
        let err = write_image(&request, false).unwrap_err();
        assert!(err.starts_with("/nonexistent/m.silex : "), "{err}");
    }
}
