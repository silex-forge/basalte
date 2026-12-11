//! Contrôle « aucun C » (décision de l'utilisateur du 2026-12-11) : rien,
//! dans l'espace de travail ni dans son graphe de dépendances, ne compile
//! ni ne lie de code C.
//!
//! - Paquets du graphe, lu par `cargo tree` pour l'hôte et pour la cible
//!   du noyau (dépendances normales, de construction et de développement) :
//!   refusés, les outils qui compilent ou trouvent du C (`cc`, `cmake`,
//!   `bindgen`, `pkg-config`) où qu'ils viennent, et toute crate `*-sys`
//!   venue d'ailleurs que du dépôt (registre ou git : liaison à une
//!   bibliothèque C, par convention de Cargo). Une crate du dépôt (chemin
//!   local) n'est pas refusée pour son seul nom : `basalte-sys` enveloppe
//!   les appels système, en Rust ; son code est relu ici.
//! - Fichiers suivis par git : aucune source C ou C++ (`.c`, `.h`, `.cc`,
//!   `.cpp`, `.cxx`, `.hpp`).
//!
//! Hors de ce contrôle : la chaîne d'outils de l'hôte, QEMU et OVMF ; le
//! chargeur, Galet, a le sien dans son dépôt.

use crate::check::root_command;

/// Outils de construction refusés, par nom de paquet.
pub const FORBIDDEN_TOOLS: [&str; 4] = ["cc", "cmake", "bindgen", "pkg-config"];

/// Extensions des sources C et C++ refusées dans le dépôt.
pub const C_EXTENSIONS: [&str; 6] = ["c", "h", "cc", "cpp", "cxx", "hpp"];

/// Cibles dont le graphe est lu : l'hôte (`None`), puis celle du noyau et
/// des programmes de l'image de démarrage.
pub const TARGETS: [Option<&str>; 2] = [None, Some("x86_64-unknown-none")];

/// Vrai si le paquet `name` lie ou compile du C ; `local` : paquet du
/// dépôt (chemin local), dont le nom `*-sys` ne dit rien.
pub fn is_c_crate(name: &str, local: bool) -> bool {
    FORBIDDEN_TOOLS.contains(&name) || (!local && name.ends_with("-sys"))
}

/// Paquets refusés (triés, sans doublon) d'une sortie de `cargo tree
/// --prefix none --format {p}` : une ligne par paquet, `nom vX.Y.Z`, suivi
/// de `(/chemin)` pour un paquet local, de `(https://…)` pour un paquet
/// git, de rien pour le registre.
pub fn c_crates(tree: &str) -> Vec<String> {
    let mut found: Vec<String> = tree
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let name = words.next()?;
            let local = words.nth(1).is_some_and(|w| w.starts_with("(/"));
            is_c_crate(name, local).then(|| name.to_string())
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Sources C ou C++ d'une liste de fichiers (une par ligne, `git ls-files`).
pub fn c_sources(files: &str) -> Vec<&str> {
    files
        .lines()
        .filter(|f| {
            f.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty() && !stem.ends_with('/') && C_EXTENSIONS.contains(&ext)
            })
        })
        .collect()
}

/// Arguments de `cargo tree` pour `target`.
pub fn tree_args(target: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = [
        "tree",
        "--locked",
        "--workspace",
        "--edges",
        "normal,build,dev",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]
    .iter()
    .map(|a| (*a).to_string())
    .collect();
    if let Some(t) = target {
        args.extend(["--target".to_string(), t.to_string()]);
    }
    args
}

/// Sortie standard de `program args`, lancé depuis la racine.
fn output(program: &str, args: &[String], what: &str) -> Result<String, String> {
    let out = root_command(program)
        .args(args)
        .output()
        .map_err(|e| format!("{what} : {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{what} a échoué :\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `cargo xtask no-c` : lit le graphe pour chaque cible de [`TARGETS`] et
/// les fichiers suivis ; erreur nommant chaque paquet refusé et sa cible,
/// chaque source C.
pub fn run() -> Result<(), String> {
    let mut refused = Vec::new();
    for target in TARGETS {
        let name = target.unwrap_or("hôte");
        let tree = output("cargo", &tree_args(target), &format!("cargo tree ({name})"))?;
        let found = c_crates(&tree);
        println!(
            "no-c: {name}: {} tree entries, {} refused",
            tree.lines().count(),
            found.len()
        );
        refused.extend(found.into_iter().map(|c| format!("{c} ({name})")));
    }
    let files = output("git", &["ls-files".to_string()], "git ls-files")?;
    let sources = c_sources(&files);
    println!(
        "no-c: {} tracked files, {} C sources",
        files.lines().count(),
        sources.len()
    );
    refused.extend(sources.into_iter().map(str::to_string));
    if refused.is_empty() {
        println!("no-c: no C dependency");
        Ok(())
    } else {
        Err(format!("C refusé : {}", refused.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_sys_crates_and_c_build_tools_are_refused_by_name() {
        for name in [
            "libc-sys",
            "openssl-sys",
            "cc",
            "cmake",
            "bindgen",
            "pkg-config",
        ] {
            assert!(is_c_crate(name, false), "{name}");
        }
        for name in ["cc", "cmake", "bindgen", "pkg-config"] {
            assert!(is_c_crate(name, true), "{name} local");
        }
        assert!(!is_c_crate("basalte-sys", true));
        for name in [
            "basalte-cap",
            "xtask",
            "ccc",
            "sys",
            "sysinfo",
            "pkg-configure",
            "cc-x",
        ] {
            assert!(!is_c_crate(name, false), "{name}");
        }
    }

    #[test]
    fn the_tree_output_names_each_refused_package_once() {
        let tree = "xtask v0.6.6 (/w/xtask)\n\
                    cc v1.2.0\n\
                    basalte-sys v0.6.6 (/w/user/sys)\n\
                    zlib-sys v1.1.0\n\
                    git-sys v0.1.0 (https://example.org/x#0123)\n\
                    cc v1.2.0 (*)\n\
                    \n";
        assert_eq!(c_crates(tree), ["cc", "git-sys", "zlib-sys"]);
        assert!(c_crates("basalte-abi v0.6.6 (/w/lib/abi)\n").is_empty());
    }

    #[test]
    fn c_and_cpp_sources_are_found_among_the_tracked_files() {
        let files =
            "kernel/src/main.rs\nlib/x/a.c\ndocs/x.html\nz/b.h\nq.cpp\n.c\nd/.h\nnotes.cc.md\n";
        assert_eq!(c_sources(files), ["lib/x/a.c", "z/b.h", "q.cpp"]);
    }

    #[test]
    fn the_tree_is_read_locked_for_the_host_then_the_kernel_target() {
        assert_eq!(TARGETS, [None, Some("x86_64-unknown-none")]);
        let host = tree_args(None);
        assert!(host.iter().any(|a| a == "--locked"));
        assert!(host.iter().any(|a| a == "--workspace"));
        assert!(
            host.windows(2)
                .any(|w| w == ["--edges", "normal,build,dev"])
        );
        assert!(!host.iter().any(|a| a == "--target"));
        let kernel = tree_args(Some("x86_64-unknown-none"));
        assert!(kernel.ends_with(&["--target".to_string(), "x86_64-unknown-none".to_string()]));
    }
}
