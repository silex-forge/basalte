//! Galet, le chargeur de démarrage de Silex, vu du banc de Basalte : clone
//! en cache à la révision épinglée (`galet.rev`), construit avec les crates
//! `basalte-*` de cet arbre-ci à la place de ses dépendances git (son
//! manifeste récrit en chemins vers cet arbre), si bien que les scénarios
//! éprouvent toujours le protocole de démarrage courant.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::check::workspace_root;

/// Fichier de la racine qui épingle la révision de Galet (40 chiffres
/// hexadécimaux, une ligne).
pub const REV_FILE: &str = "galet.rev";

/// Dépôt git de Galet, quand ni `BASALTE_GALET_SOURCE` ni le dépôt frère
/// `../galet` ne sont là.
pub const URL: &str = "https://github.com/silex-forge/galet.git";

/// Variable d'environnement : dépôt git d'où cloner Galet.
pub const ENV_SOURCE: &str = "BASALTE_GALET_SOURCE";

/// Paquet du chargeur dans le dépôt de Galet.
pub const PACKAGE: &str = "galet";

/// Révision de Galet d'après le contenu de `galet.rev` : 40 chiffres
/// hexadécimaux, blancs autour ignorés.
pub fn parse_rev(text: &str) -> Result<String, String> {
    let rev = text.trim();
    if rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(rev.to_ascii_lowercase())
    } else {
        Err(format!(
            "{REV_FILE} : « {rev} » n'est pas une révision git complète (40 chiffres hexadécimaux)"
        ))
    }
}

/// Source du clone : `BASALTE_GALET_SOURCE` si elle est posée, sinon le
/// dépôt frère `sibling` s'il existe, sinon [`URL`].
pub fn source(env: Option<&str>, sibling: &Path) -> String {
    match env {
        Some(source) if !source.is_empty() => source.to_string(),
        _ if sibling.join(".git").exists() => sibling.display().to_string(),
        _ => URL.to_string(),
    }
}

/// Crates `basalte-*` dont dépend Galet, d'après les lignes de son
/// `Cargo.toml` racine `manifest` qui commencent par `basalte-`.
pub fn basalte_crates(manifest: &str) -> Vec<String> {
    let mut names: Vec<String> = manifest
        .lines()
        .filter(|l| l.starts_with("basalte-"))
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Le `Cargo.toml` racine `manifest` de Galet, chaque dépendance
/// `basalte-<dir>` (ligne qui commence par `basalte-`) remplacée par le
/// chemin `<root>/lib/<dir>` : aucune source git de Basalte à charger, pas
/// même pour un `[patch]` (cargo charge la source remplacée : sans son
/// cache ni clé SSH, l'intégration continue de 0.5.23 échouait). Les autres
/// lignes restent telles quelles.
pub fn local_manifest(manifest: &str, root: &Path) -> String {
    let mut out = String::with_capacity(manifest.len());
    for line in manifest.split_inclusive('\n') {
        let name = line
            .starts_with("basalte-")
            .then(|| line.split_whitespace().next())
            .flatten();
        match name {
            Some(name) => {
                let dir = name.strip_prefix("basalte-").unwrap_or(name);
                let path = root.join("lib").join(dir);
                out.push_str(&format!("{name} = {{ path = \"{}\" }}", path.display()));
                if line.ends_with('\n') {
                    out.push('\n');
                }
            }
            None => out.push_str(line),
        }
    }
    out
}

/// Crates du `Cargo.lock` de Galet `lock` pas encore remplacées par
/// celles de cet arbre : encore prises d'un dépôt git (quelle que soit son
/// adresse : `ssh://…/yrbane/…` jusqu'à Galet 0.1.1, `https://…/silex-forge/…`
/// depuis), ou rangées
/// sous `[[patch.unused]]` (verrou d'avant 0.5.24), ou verrouillées à une
/// autre version que `version`, celle de cet arbre.
pub fn unpatched(lock: &str, version: &str) -> Vec<String> {
    let git = "source = \"git+";
    let current = format!("version = \"{version}\"");
    lock.split("\n[[")
        .filter_map(|block| {
            let name = block
                .lines()
                .find_map(|l| l.strip_prefix("name = \"basalte-"))?
                .trim_end_matches('"');
            let stale = block.starts_with("patch.unused]]")
                || block.lines().any(|l| l.starts_with(git))
                || !block.lines().any(|l| l == current);
            stale.then(|| format!("basalte-{name}"))
        })
        .collect()
}

/// Un clone prêt de Galet : son dossier, où cargo compile.
pub struct Checkout {
    pub dir: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> io::Result<bool> {
    Ok(Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .status()?
        .success())
}

/// Clone de Galet à la révision de `galet.rev`, dans
/// `<target>/galet/<révision>` (fait une fois), son `Cargo.lock` récrit pour
/// les `[patch]` (`cargo update -p`) tant qu'il nomme une crate `basalte-*`
/// git ou d'une autre version que cet arbre ([`unpatched`]) : ensuite,
/// chaque construction passe `--locked`. Sous verrou : des constructions en même
/// temps ne clonent ni ne récrivent l'une sur l'autre.
pub fn checkout(target: &Path) -> io::Result<Checkout> {
    let root = workspace_root();
    let rev = parse_rev(&fs::read_to_string(root.join(REV_FILE))?).map_err(io::Error::other)?;
    let cache = target.join("galet");
    fs::create_dir_all(&cache)?;
    let lock = fs::File::create(cache.join(".lock"))?;
    lock.lock()?;
    let dir = cache.join(&rev);
    if !dir.join(".git").exists() {
        let source = source(
            std::env::var(ENV_SOURCE).ok().as_deref(),
            &root.join("..").join("galet"),
        );
        let partial = cache.join(format!("{rev}.partial"));
        if partial.exists() {
            fs::remove_dir_all(&partial)?;
        }
        let cloned = Command::new("git")
            .args(["clone", "--quiet", "--no-checkout", &source])
            .arg(&partial)
            .stdin(Stdio::null())
            .status()?
            .success()
            && git(&partial, &["checkout", "--quiet", "--detach", &rev])?;
        if !cloned {
            return Err(io::Error::other(format!(
                "clone de Galet à la révision {rev} impossible depuis {source} \
                 ({REV_FILE} ; voir {ENV_SOURCE})"
            )));
        }
        fs::rename(&partial, &dir)?;
    }
    // Manifeste récrit en chemins vers cet arbre (écrit seulement s'il
    // change : sa date compte pour cargo).
    let manifest_path = dir.join("Cargo.toml");
    let manifest = fs::read_to_string(&manifest_path)?;
    let local = local_manifest(&manifest, &root);
    if local != manifest {
        fs::write(&manifest_path, &local)?;
    }
    let crates = basalte_crates(&local);
    // Le verrou de Galet nomme les crates git de sa révision épinglée, ou
    // celles de cet arbre à une version passée : `cargo update -p` les
    // remplace par celles de cet arbre. Puis vérification : jamais de
    // construction avec l'ancien protocole sur un avertissement.
    let lock_path = dir.join("Cargo.lock");
    let version = crate::version::workspace_version(&fs::read_to_string(root.join("Cargo.toml"))?)
        .map_err(io::Error::other)?
        .to_string();
    if !unpatched(&fs::read_to_string(&lock_path)?, &version).is_empty() {
        let ok = Command::new("cargo")
            .current_dir(&dir)
            // Sans `--offline` : le verrou se résout avec les crates de
            // crates.io de Galet (`uefi`…), que la construction téléchargera
            // de toute façon sur une machine neuve.
            .args(["update", "--quiet"])
            .args(crates.iter().flat_map(|c| ["-p", c.as_str()]))
            .env_remove("RUSTUP_TOOLCHAIN")
            .stdin(Stdio::null())
            .status()?
            .success();
        let left = unpatched(&fs::read_to_string(&lock_path)?, &version);
        if !ok || !left.is_empty() {
            return Err(io::Error::other(format!(
                "clone de Galet : crates basalte-* non remplacées par celles de cet arbre ({})",
                left.join(", ")
            )));
        }
    }
    Ok(Checkout { dir })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_revision_is_a_full_git_hash() {
        let rev = "0123456789abcdef0123456789ABCDEF01234567";
        assert_eq!(parse_rev(&format!("{rev}\n")), Ok(rev.to_ascii_lowercase()));
        for bad in [
            "",
            "main",
            "0123456",
            &format!("{rev}0"),
            &rev.replace('0', "g"),
        ] {
            let err = parse_rev(bad).unwrap_err();
            assert!(err.contains(REV_FILE), "{err}");
        }
    }

    #[test]
    fn the_repository_pins_a_revision_of_galet() {
        let text = fs::read_to_string(workspace_root().join(REV_FILE)).unwrap();
        assert!(parse_rev(&text).is_ok(), "{text}");
    }

    #[test]
    fn galet_is_cloned_from_the_variable_the_sibling_or_the_url() {
        let none = Path::new("/nonexistent/galet");
        assert_eq!(source(Some("/src/g"), none), "/src/g");
        assert_eq!(source(Some(""), none), URL);
        assert_eq!(source(None, none), URL);
        let sibling = std::env::temp_dir().join(format!("basalte-galet-{}", std::process::id()));
        fs::create_dir_all(sibling.join(".git")).unwrap();
        assert_eq!(source(None, &sibling), sibling.display().to_string());
        fs::remove_dir_all(sibling).unwrap();
    }

    #[test]
    fn a_lock_still_on_the_git_crates_or_with_unused_patches_is_unpatched() {
        // Vu au banc : `cargo metadata` laissait les crates git de la
        // révision épinglée par Galet (0.5.14) et rangeait les crates de cet
        // arbre (0.5.16) sous `[[patch.unused]]` : Galet était construit
        // avec l'ancien protocole, sur un simple avertissement.
        // Les deux adresses de Basalte : SSH (Galet 0.1.1) et HTTPS (0.1.2).
        let git = "git+ssh://git@github.com/yrbane/basalte.git?rev=2a26#2a26";
        let https = "git+https://github.com/silex-forge/basalte.git?rev=2a26#2a26";
        let lock = format!(
            "version = 4\n\n\
             [[package]]\nname = \"basalte-arch\"\nversion = \"0.5.14\"\nsource = \"{git}\"\n\n\
             [[package]]\nname = \"basalte-paging\"\nversion = \"0.5.16\"\nsource = \"{https}\"\n\n\
             [[package]]\nname = \"basalte-elf\"\nversion = \"0.5.16\"\n\n\
             [[package]]\nname = \"uefi\"\nversion = \"0.36.1\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
             [[patch.unused]]\nname = \"basalte-tsc\"\nversion = \"0.5.16\"\n"
        );
        assert_eq!(
            unpatched(&lock, "0.5.16"),
            ["basalte-arch", "basalte-paging", "basalte-tsc"]
        );
        let patched = "[[package]]\nname = \"basalte-arch\"\nversion = \"0.5.16\"\n\n\
                       [[package]]\nname = \"galet\"\nversion = \"0.1.0\"\n";
        assert!(unpatched(patched, "0.5.16").is_empty());
        // Après un changement de version ici, le verrou garde l'ancienne.
        assert_eq!(unpatched(patched, "0.5.17"), ["basalte-arch"]);
    }

    #[test]
    fn every_basalte_crate_of_galet_becomes_a_path_to_this_tree() {
        // Jamais le dépôt git de Basalte : une machine sans son cache (ni
        // clé SSH) ne le chargerait pas, même remplacé par `[patch]`
        // (intégration continue de 0.5.23).
        let manifest = "[workspace.dependencies]\n\
            basalte-elf = { git = \"x\", rev = \"y\" }\n\
            basalte-boot-info = { git = \"x\", rev = \"y\" }\n\
            uefi = \"0.42\"\n";
        assert_eq!(
            basalte_crates(manifest),
            ["basalte-boot-info", "basalte-elf"]
        );
        let local = local_manifest(manifest, Path::new("/w"));
        assert_eq!(
            local,
            "[workspace.dependencies]\n\
             basalte-elf = { path = \"/w/lib/elf\" }\n\
             basalte-boot-info = { path = \"/w/lib/boot-info\" }\n\
             uefi = \"0.42\"\n"
        );
        // Déjà local, ou local à un autre arbre : refait pour celui-ci.
        assert_eq!(local_manifest(&local, Path::new("/w")), local);
        assert!(local_manifest(&local, Path::new("/v")).contains("{ path = \"/v/lib/elf\" }"));
    }
}
