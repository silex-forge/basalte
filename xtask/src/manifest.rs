//! Compilation des manifestes d'`init` (jalon 1.7) : la forme texte
//! (`user/init/manifests/<nom>.silex`) est lue et validée par
//! `basalte-manifest` à la construction, contre les programmes de l'image
//! de démarrage, puis écrite au format binaire, entrée `manifest` de
//! l'image. `init` ne contient aucun lecteur de texte.

use std::io;

use basalte_manifest::{MAX_BYTES, Manifest, text};

/// Nom de l'entrée du manifeste dans l'image de démarrage.
pub const ENTRY: &str = "manifest";

/// Pages qu'occupe en mémoire le programme `bytes` (étendue de ses
/// segments, `basalte_elf::pie`) ; `None` s'il n'est pas un exécutable
/// indépendant de la position accepté.
pub fn program_pages(bytes: &[u8]) -> Option<u64> {
    basalte_elf::pie::Pie::parse(bytes)
        .ok()
        .map(|pie| pie.span().div_ceil(4096))
}

/// Compile le manifeste `text` (nommé `name` dans les erreurs) contre les
/// sources que connaît `source_pages` (pages de chaque programme, `None`
/// s'il est absent de l'image) : texte lu, validé, écrit, puis relu comme
/// `init` le fera. Erreur `manifeste <nom> : <erreur nommée>`.
pub fn compile(
    name: &str,
    text: &str,
    source_pages: &dyn Fn(&str) -> Option<u64>,
) -> Result<Vec<u8>, String> {
    let named = |e: basalte_manifest::BuildError| format!("manifeste {name} : {e}");
    let manifest = text::parse(text).map_err(named)?;
    manifest.validate(Some(source_pages)).map_err(named)?;
    let mut out = vec![0u8; MAX_BYTES];
    let len = manifest
        .write(&mut out)
        .ok_or_else(|| format!("manifeste {name} : trop long"))?;
    out.truncate(len);
    // Ce qu'`init` relira : la même table, ou la construction s'arrête.
    if Manifest::read(&out).as_ref() != Ok(&manifest) {
        return Err(format!("manifeste {name} : relecture différente"));
    }
    Ok(out)
}

/// Image de démarrage des programmes `programs` (nom, octets ; `init`
/// d'abord) avec le manifeste `text` compilé contre eux en entrée
/// [`ENTRY`].
pub fn image_with(programs: &[(&str, Vec<u8>)], name: &str, text: &str) -> io::Result<Vec<u8>> {
    let pages = |source: &str| {
        programs
            .iter()
            .find(|(n, _)| *n == source)
            .and_then(|(_, b)| program_pages(b))
    };
    let table = compile(name, text, &pages).map_err(io::Error::other)?;
    let mut entries: Vec<(&str, Vec<u8>)> = programs.iter().map(|(n, b)| (*n, b.clone())).collect();
    entries.push((ENTRY, table));
    crate::build::boot_image(&entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOT: &str = "\
[system]
reserve = 8M

[pong]
source = boot:pong
caps = [receive]
quota = 1M
restart = 5/30s

[ping]
source = boot:ping
after = [pong]
caps = [endpoint:pong]
quota = rest:100%
restart = never
role = check
";

    fn pages(source: &str) -> Option<u64> {
        matches!(source, "ping" | "pong").then_some(10)
    }

    #[test]
    fn a_manifest_compiles_to_the_table_init_reads() {
        let table = compile("boot", BOOT, &pages).unwrap();
        let m = Manifest::read(&table).unwrap();
        let names: Vec<&str> = m.services().iter().map(|s| s.name()).collect();
        assert_eq!(names, ["pong", "ping"]);
        assert_eq!(m.checks(), 0b10);
    }

    /// `manifest-errors` (plan du jalon 1.7, preuves) : chaque erreur de
    /// manifeste arrête la construction avec un message nommé.
    #[test]
    fn each_manifest_error_stops_the_build_with_its_name() {
        let cases: &[(&str, &str, &str)] = &[
            (
                "caps = [receive]",
                "caps = [receive, keyboard]",
                "line 6: unknown capability kind",
            ),
            ("quota = 1M", "colour = blue", "line 7: unknown key"),
            (
                "after = [pong]",
                "after = [pang]",
                "line 12: unknown service",
            ),
            ("after = [pong]", "after = [ping]", "cycle in after"),
            ("restart = 5/30s", "", "service 0: no restart policy"),
            (
                "source = boot:pong",
                "source = boot:pang",
                "service 0: source absent from the boot image",
            ),
            (
                "quota = 1M",
                "quota = 64K",
                "service 0: quota below the kernel minimum",
            ),
            (
                "reserve = 8M",
                "reserve = 512K",
                "fixed quotas exceed [system] reserve",
            ),
            (
                "quota = rest:100%",
                "quota = rest:101%",
                "line 14: bad value",
            ),
            (
                "caps = [endpoint:pong]",
                "caps = [endpoint:ping]",
                "endpoint of a service that does not receive",
            ),
            ("reserve = 8M\n", "", "no [system] reserve"),
        ];
        for (from, to, want) in cases {
            assert!(BOOT.contains(from), "{from}");
            let text = BOOT.replacen(from, to, 1);
            let err = compile("boot", &text, &pages).unwrap_err();
            assert!(err.starts_with("manifeste boot : "), "{err}");
            assert!(err.contains(want), "{from} -> {to} : {err}");
        }
    }

    #[test]
    fn more_than_63_services_stop_the_build() {
        let mut text = String::from("[system]\nreserve = 1G\n");
        for i in 0..64 {
            text.push_str(&format!(
                "[s{i}]\nsource = boot:ping\nquota = 1M\nrestart = never\n"
            ));
        }
        let err = compile("many", &text, &pages).unwrap_err();
        assert!(err.contains("more than 63 services"), "{err}");
    }

    #[test]
    fn a_program_that_is_not_a_pie_counts_as_absent() {
        assert_eq!(program_pages(&[0xAA; 64]), None);
        let programs = [("pong", vec![0xAA; 64]), ("ping", vec![0xAA; 64])];
        let err = image_with(&programs, "boot", BOOT).unwrap_err().to_string();
        assert!(err.contains("source absent from the boot image"), "{err}");
    }
}
