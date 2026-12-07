//! Lie le noyau avec son script d'édition de liens.

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR absent");
    println!("cargo:rustc-link-arg=-T{dir}/linker.ld");
    // Une section que le script ne nomme pas fait échouer l'édition de
    // liens, au lieu de rejoindre en silence un segment (et ses droits).
    println!("cargo:rustc-link-arg=--orphan-handling=error");
    println!("cargo:rerun-if-changed=linker.ld");
}
