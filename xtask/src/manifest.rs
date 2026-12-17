//! Compilation des manifestes d'`init` (jalon 1.7) : la forme texte
//! (`user/init/manifests/<nom>.silex`) est lue et validée par
//! `basalte-manifest` à la construction, contre les programmes de l'image
//! de démarrage, puis écrite au format binaire, entrée `manifest` de
//! l'image (`build::build_boot_image`). `init` ne contient aucun lecteur
//! de texte.

//!
//! La composition elle-même est dans `basalte-image`, que prend aussi qui
//! assemble un système hors de ce dépôt ; ce module n'y ajoute que le nom
//! du manifeste dans les erreurs.

use std::io;

use basalte_image::ImageError;

/// Nom de l'entrée du manifeste dans l'image de démarrage.
#[cfg(test)]
pub use basalte_image::MANIFEST_ENTRY as ENTRY;

/// Compile le manifeste `text` (nommé `name` dans les erreurs) contre les
/// sources que connaît `source_pages` (`basalte_image::compile_manifest`).
/// Erreur `manifeste <nom> : <erreur nommée>`.
#[cfg(test)]
pub fn compile(
    name: &str,
    text: &str,
    source_pages: &dyn Fn(&str) -> Option<u64>,
) -> Result<Vec<u8>, String> {
    basalte_image::compile_manifest(text, source_pages)
        .map_err(|e| format!("manifeste {name} : {e}"))
}

/// Image de démarrage des programmes `programs` (nom, octets ; `init`
/// d'abord) avec le manifeste `text` (nommé `name` dans les erreurs)
/// compilé contre eux (`basalte_image::boot_image`).
pub fn image_with(programs: &[(&str, Vec<u8>)], name: &str, text: &str) -> io::Result<Vec<u8>> {
    image_with_data(programs, &[], name, text)
}

/// Comme [`image_with`], avec des entrées de données (A25, 0.17.0) rangées
/// après les programmes.
pub fn image_with_data(
    programs: &[(&str, Vec<u8>)],
    data: &[(&str, Vec<u8>)],
    name: &str,
    text: &str,
) -> io::Result<Vec<u8>> {
    let entries: Vec<(&str, &[u8])> = programs.iter().map(|(n, b)| (*n, b.as_slice())).collect();
    let data: Vec<(&str, &[u8])> = data.iter().map(|(n, b)| (*n, b.as_slice())).collect();
    basalte_image::boot_image_with_data(&entries, &data, text).map_err(|e| match e {
        ImageError::Manifest(e) => io::Error::other(format!("manifeste {name} : {e}")),
        other => io::Error::other(other),
    })
}

#[cfg(test)]
mod tests {
    use basalte_manifest::Manifest;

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

    /// Le manifeste des scénarios : un seul service de vérification,
    /// `probes`, qui reçoit les capacités de départ d'`init` aux indices
    /// qu'avait l'`init` de test (`basalte_abi::INIT_*`, 2 à 7), dans la
    /// bande 0, avec tout le reste du compte.
    #[test]
    fn the_probes_manifest_keeps_the_start_capabilities_at_their_indices() {
        use basalte_manifest::{Band, Cap, Quota, Restart};
        let (name, text) = crate::build::BOOT_MANIFEST;
        let table = compile(name, text, &|s| (s == "probes").then_some(30)).unwrap();
        let m = Manifest::read(&table).unwrap();
        let [probes] = m.services() else {
            panic!("un seul service attendu");
        };
        assert_eq!((probes.name(), probes.source()), ("probes", "probes"));
        assert!(probes.check && !probes.receives());
        assert_eq!(probes.band, Band::Kernel);
        assert_eq!(probes.quota, Quota::Rest(100));
        assert_eq!(probes.restart, Restart::Never);
        assert_eq!(
            probes.indices().collect::<Vec<_>>(),
            [
                (Cap::DeviceRoot, 2),
                (Cap::Dma, 3),
                (Cap::Framebuffer, 4),
                (Cap::IrqRoot, 5),
                (Cap::BootImage, 6),
                (Cap::Acpi, 7),
                (Cap::KernelLog, 8),
            ]
        );
        // Un programme absent de l'image arrête la construction.
        let err = compile(name, text, &|_| None).unwrap_err();
        assert!(err.contains("source absent from the boot image"), "{err}");
    }

    #[test]
    fn a_program_that_is_not_a_pie_stops_the_build_by_its_name() {
        let programs = [("pong", vec![0xAA; 64]), ("ping", vec![0xAA; 64])];
        let err = image_with(&programs, "boot", BOOT).unwrap_err().to_string();
        assert!(err.starts_with("pong refusé : "), "{err}");
    }
}
