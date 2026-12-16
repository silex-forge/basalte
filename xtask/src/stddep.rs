//! `cargo xtask std-dep` (0.11.0, exigence A8 de Pyrite) : les crates de
//! l'exécution (`basalte-abi`, `basalte-arch`, `basalte-heap`,
//! `basalte-manifest`, `basalte-sys`) se construisent comme dépendances de
//! `std`, sous leur fonctionnalité `rustc-dep-of-std`.
//!
//! Un espace de travail jetable (`<cible>/std-dep-check`) reproduit ce que
//! fait la construction de `std` : `rustc-std-workspace-core` remplacé par
//! celui des sources de la chaîne nightly de Miri (`core` compilé depuis
//! ses sources, aucune bibliothèque précompilée pour
//! `x86_64-unknown-none`), et un programme `no_main` qui définit lui-même
//! `_start` et son gestionnaire de panique : si `basalte-sys` en gardait un
//! sous la fonctionnalité, la compilation (élément de langage en double) ou
//! l'édition des liens (symbole en double) échouerait.

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::check::MIRI_TOOLCHAIN;

/// `Cargo.toml` de l'espace jetable : `root` est la racine de ce dépôt,
/// `library` le dossier `library/` des sources de la chaîne.
pub fn manifest(root: &Path, library: &Path) -> String {
    let sys = root.join("user/sys");
    let core = library.join("rustc-std-workspace-core");
    format!(
        "[package]\n\
         name = \"std-dep-check\"\n\
         version = \"0.0.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\
         \n\
         [[bin]]\n\
         name = \"std-dep-check\"\n\
         path = \"main.rs\"\n\
         test = false\n\
         \n\
         [dependencies]\n\
         core = {{ version = \"1.0.0\", package = \"rustc-std-workspace-core\" }}\n\
         basalte-sys = {{ path = \"{}\", features = [\"rustc-dep-of-std\", \"alloc\", \"start\", \"spawn\"] }}\n\
         basalte-bootimg = {{ path = \"{}\", features = [\"rustc-dep-of-std\"] }}\n\
         \n\
         [patch.crates-io]\n\
         rustc-std-workspace-core = {{ path = \"{}\" }}\n\
         \n\
         [profile.dev]\n\
         panic = \"abort\"\n\
         \n\
         [workspace]\n",
        sys.display(),
        root.join("lib/bootimg").display(),
        core.display()
    )
}

/// Programme de l'espace jetable : son propre `_start` et son propre
/// gestionnaire de panique, et un appel à `basalte-sys` pour que l'éditeur
/// des liens le prenne.
pub const PROGRAM: &str = "#![no_std]\n\
#![no_main]\n\
\n\
core::arch::global_asm!(\".globl _start\", \"_start:\", \"xor edi, edi\", \"call {exit}\", exit = sym exit);\n\
\n\
extern \"C\" fn exit(code: u64) -> ! {\n\
    basalte_sys::process_exit(code)\n\
}\n\
\n\
#[panic_handler]\n\
fn panic(_: &core::panic::PanicInfo) -> ! {\n\
    basalte_sys::process_exit(1)\n\
}\n";

/// Écrit l'espace jetable sous `target_dir` et le construit.
pub fn run(root: &Path, target_dir: &Path) -> Result<(), String> {
    let toolchain = format!("+{MIRI_TOOLCHAIN}");
    let out = Command::new("rustc")
        .args([toolchain.as_str(), "--print", "sysroot"])
        .env_remove("RUSTUP_TOOLCHAIN")
        .output()
        .map_err(|e| format!("rustc {toolchain} : {e}"))?;
    if !out.status.success() {
        return Err(format!("rustc {toolchain} --print sysroot a échoué"));
    }
    let sysroot = String::from_utf8(out.stdout).map_err(|e| e.to_string())?;
    let library = Path::new(sysroot.trim()).join("lib/rustlib/src/rust/library");
    if !library.join("rustc-std-workspace-core").is_dir() {
        return Err(format!(
            "sources de la chaîne absentes ({}) : rustup component add rust-src --toolchain {MIRI_TOOLCHAIN}",
            library.display()
        ));
    }
    let dir = target_dir.join("std-dep-check");
    let write = |name: &str, text: &str| -> io::Result<()> {
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(name), text)
    };
    write("Cargo.toml", &manifest(root, &library)).map_err(|e| e.to_string())?;
    write("main.rs", PROGRAM).map_err(|e| e.to_string())?;
    let target = dir.join("target");
    let ok = Command::new("cargo")
        .current_dir(&dir)
        .arg(&toolchain)
        .args(["build", "--target", "x86_64-unknown-none", "--target-dir"])
        .arg(&target)
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("CARGO_TARGET_DIR")
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("cargo {toolchain} build : {e}"))?
        .success();
    if !ok {
        return Err("crates de l'exécution non construites comme dépendances de std".into());
    }
    println!(
        "std-dep: basalte-sys, basalte-abi, basalte-arch, basalte-heap, basalte-manifest, basalte-elf, basalte-uspace, basalte-bootimg built as dependencies of std"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_takes_core_from_the_toolchain_sources_and_every_runtime_feature() {
        let m = manifest(Path::new("/r"), Path::new("/s/library"));
        assert!(m.contains(
            "rustc-std-workspace-core = { path = \"/s/library/rustc-std-workspace-core\" }"
        ));
        assert!(m.contains(
            "basalte-sys = { path = \"/r/user/sys\", features = [\"rustc-dep-of-std\", \"alloc\", \"start\", \"spawn\"] }"
        ));
        // A21 (0.13.0) : `std` lit l'image de démarrage.
        assert!(m.contains(
            "basalte-bootimg = { path = \"/r/lib/bootimg\", features = [\"rustc-dep-of-std\"] }"
        ));
        assert!(
            m.contains("[workspace]"),
            "hors de l'espace de travail du dépôt"
        );
    }

    #[test]
    fn the_program_brings_its_own_entry_and_panic_handler() {
        assert!(PROGRAM.contains("_start:"));
        assert!(PROGRAM.contains("#[panic_handler]"));
    }
}
