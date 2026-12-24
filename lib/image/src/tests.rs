//! Tests de la composition : un exécutable indépendant de la position
//! minimal, fabriqué à la main, tient lieu de programme.

use basalte_bootimg::Image;
use basalte_manifest::{BuildError, Cap, Manifest};

use super::*;

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// ELF `ET_DYN` de deux pages : texte, données avec une table dynamique
/// vide, pile non exécutable. Trois pages en mémoire.
fn pie() -> Vec<u8> {
    let mut b = vec![0u8; 0x2000];
    put(&mut b, 0, b"\x7fELF\x02\x01\x01");
    put(&mut b, 16, &3u16.to_le_bytes());
    put(&mut b, 18, &0x3Eu16.to_le_bytes());
    put(&mut b, 24, &0x100u64.to_le_bytes());
    put(&mut b, 32, &64u64.to_le_bytes());
    put(&mut b, 54, &56u16.to_le_bytes());
    // (type, droits, décalage = adresse, taille en fichier, en mémoire)
    let headers: [(u32, u32, u64, u64, u64); 4] = [
        (1, 5, 0, 0x1000, 0x1000),
        (1, 6, 0x1000, 0x1000, 0x2000),
        (2, 6, 0x1000, 0x100, 0x100),
        (0x6474_E551, 6, 0, 0, 0),
    ];
    put(&mut b, 56, &(headers.len() as u16).to_le_bytes());
    for (i, (kind, flags, at, filesz, memsz)) in headers.into_iter().enumerate() {
        let h = 64 + i * 56;
        put(&mut b, h, &kind.to_le_bytes());
        put(&mut b, h + 4, &flags.to_le_bytes());
        put(&mut b, h + 8, &at.to_le_bytes());
        put(&mut b, h + 16, &at.to_le_bytes());
        put(&mut b, h + 32, &filesz.to_le_bytes());
        put(&mut b, h + 40, &memsz.to_le_bytes());
    }
    b
}

const DESK: &str = "\
[system]
reserve = 8M

[desk]
source = boot:desk
caps = [framebuffer, ports:0x60+1]
quota = 1M
restart = never
role = check
";

#[test]
fn the_fixture_is_a_program_of_three_pages() {
    assert_eq!(program_pages(&pie()), Some(3));
    assert_eq!(program_pages(&[0xAA; 64]), None);
}

#[test]
fn an_image_holds_the_programs_in_order_then_the_compiled_manifest() {
    let (init, desk) = (pie(), pie());
    let image = boot_image(&[("init", &init), ("desk", &desk)], DESK).unwrap();
    let parsed = Image::parse(&image).unwrap();
    assert_eq!(parsed.len(), 3);
    let names: Vec<&str> = (0..3).map(|i| parsed.entry(i).unwrap().name).collect();
    assert_eq!(names, ["init", "desk", MANIFEST_ENTRY]);
    let desk_entry = parsed.find("desk").unwrap();
    assert_eq!(parsed.bytes(&desk_entry), desk.as_slice());
    // Le manifeste de l'image est celui qu'`init` relira.
    let table = parsed.bytes(&parsed.find(MANIFEST_ENTRY).unwrap());
    let manifest = Manifest::read(table).unwrap();
    let [service] = manifest.services() else {
        panic!("un seul service attendu");
    };
    assert_eq!((service.name(), service.source()), ("desk", "desk"));
    assert_eq!(service.caps(), [Cap::Framebuffer, Cap::Ports(0x60, 1)]);
}

#[test]
fn a_program_that_is_not_a_position_independent_executable_is_refused_by_name() {
    let init = pie();
    let err = boot_image(&[("init", &init), ("desk", &[0xAA; 64])], DESK).unwrap_err();
    assert!(
        matches!(&err, ImageError::Program { name, .. } if name == "desk"),
        "{err:?}"
    );
    assert!(err.to_string().starts_with("desk refusé : "), "{err}");
}

#[test]
fn a_manifest_naming_a_program_absent_from_the_image_is_refused() {
    let init = pie();
    let err = boot_image(&[("init", &init)], DESK).unwrap_err();
    assert_eq!(
        err,
        ImageError::Manifest(ManifestError::Build(BuildError::SourceAbsent { index: 0 }))
    );
    assert_eq!(
        err.to_string(),
        "manifeste : service 0: source absent from the boot image"
    );
}

#[test]
fn a_manifest_error_keeps_its_line() {
    let init = pie();
    let text = DESK.replace("framebuffer", "keyboard");
    let err = boot_image(&[("init", &init), ("desk", &init)], &text).unwrap_err();
    assert_eq!(
        err.to_string(),
        "manifeste : line 6: unknown capability kind"
    );
}

#[test]
fn an_image_whose_first_program_is_not_init_is_refused() {
    let desk = pie();
    let err = boot_image(&[("desk", &desk)], DESK).unwrap_err();
    assert_eq!(err, ImageError::Image(basalte_bootimg::ImageError::NoInit));
    assert!(
        err.to_string().starts_with("image de démarrage : "),
        "{err}"
    );
}

#[test]
fn a_program_named_like_the_manifest_entry_is_refused() {
    let init = pie();
    let err = boot_image(&[("init", &init), (MANIFEST_ENTRY, &init)], DESK).unwrap_err();
    assert_eq!(err, ImageError::ReservedName);
}

#[test]
fn packing_does_not_look_inside_the_entries() {
    // Ce dont les scénarios de refus ont besoin : un `init` qui n'est pas
    // un ELF, rangé tel quel.
    let image = pack(&[("init", &[0xAA; 64])]).unwrap();
    let parsed = Image::parse(&image).unwrap();
    assert_eq!(parsed.bytes(&parsed.entry(0).unwrap()), [0xAA; 64]);
}

#[test]
fn programs_are_position_independent_with_page_aligned_segments() {
    assert_eq!(
        USER_RUSTFLAGS,
        [
            "-C",
            "relocation-model=pie",
            "-C",
            "link-arg=-zseparate-loadable-segments"
        ]
    );
    assert_eq!(KERNEL_RUSTFLAGS, ["-C", "relocation-model=static"]);
    assert_eq!(TARGET, "x86_64-unknown-none");
}

#[test]
fn encoded_flags_follow_cargo_precedence_then_add_ours_last() {
    let sep = "\x1f";
    // Rien d'hérité.
    assert_eq!(
        encoded_rustflags(None, None, KERNEL_RUSTFLAGS),
        format!("-C{sep}relocation-model=static")
    );
    // `RUSTFLAGS` : coupée sur l'espace, morceaux vides écartés.
    assert_eq!(
        encoded_rustflags(None, Some(" -D  warnings "), &["-g"]),
        format!("-D{sep}warnings{sep}-g")
    );
    // `CARGO_ENCODED_RUSTFLAGS` l'emporte, même vide.
    assert_eq!(
        encoded_rustflags(Some("-A\x1fx y"), Some("-D warnings"), &["-g"]),
        format!("-A{sep}x y{sep}-g")
    );
    assert_eq!(
        encoded_rustflags(Some(""), Some("-D warnings"), &["-g"]),
        "-g"
    );
}

#[test]
fn the_esp_holds_the_loader_the_kernel_and_the_image_at_their_paths() {
    let files = esp_files(b"L", b"K", b"I");
    assert_eq!(
        files.map(|(path, bytes)| (path, bytes.to_vec())),
        [
            ("EFI/BOOT/BOOTX64.EFI".to_string(), b"L".to_vec()),
            ("silex/kernel.elf".to_string(), b"K".to_vec()),
            ("silex/boot.img".to_string(), b"I".to_vec()),
        ]
    );
}

/// A25 (0.17.0) : des entrées de données, rangées telles quelles après les
/// programmes, chacune au début d'une page ; jamais vérifiées comme un
/// exécutable, jamais source d'un service.
#[test]
fn data_entries_are_packed_unchecked_after_the_programs() {
    let (init, desk) = (pie(), pie());
    let volume = vec![0xAAu8; 5000];
    let image = boot_image_with_data(
        &[("init", &init), ("desk", &desk)],
        &[("volume", &volume)],
        DESK,
    )
    .unwrap();
    let parsed = Image::parse(&image).unwrap();
    let names: Vec<&str> = (0..4).map(|i| parsed.entry(i).unwrap().name).collect();
    assert_eq!(names, ["init", "desk", "volume", MANIFEST_ENTRY]);
    let entry = parsed.find("volume").unwrap();
    assert_eq!(entry.offset % 4096, 0);
    assert_eq!(parsed.bytes(&entry), volume.as_slice());
    // Sans données : la même image que `boot_image`.
    assert_eq!(
        boot_image_with_data(&[("init", &init), ("desk", &desk)], &[], DESK).unwrap(),
        boot_image(&[("init", &init), ("desk", &desk)], DESK).unwrap()
    );
}

#[test]
fn a_service_cannot_start_from_a_data_entry() {
    let init = pie();
    let err = boot_image_with_data(&[("init", &init)], &[("desk", &init)], DESK).unwrap_err();
    assert_eq!(
        err,
        ImageError::Manifest(ManifestError::Build(BuildError::SourceAbsent { index: 0 }))
    );
}

#[test]
fn a_data_entry_named_like_a_program_or_the_manifest_is_refused() {
    let init = pie();
    for name in ["init", MANIFEST_ENTRY] {
        let err = boot_image_with_data(&[("init", &init)], &[(name, b"x")], "").unwrap_err();
        assert_eq!(err, ImageError::DuplicateName(name.to_string()), "{name}");
    }
}

/// `boot-entry:<nom>` (0.29.0) : la construction vérifie que l'entrée
/// est dans l'image, et qu'elle seule porte son empreinte.
#[test]
fn a_boot_entry_must_name_exactly_one_entry_of_the_image() {
    let init = pie();
    let desk = pie();
    let with = |cap: &str| {
        DESK.replace(
            "caps = [framebuffer, ports:0x60+1]",
            &format!("caps = [framebuffer, ports:0x60+1, {cap}]"),
        )
    };
    let ok = boot_image_with_data(
        &[("init", &init), ("desk", &desk)],
        &[("firmware", b"fw"), ("wifi.conf", b"secret")],
        &with("boot-entry:firmware"),
    );
    assert!(ok.is_ok(), "{ok:?}");
    let err = boot_image_with_data(
        &[("init", &init), ("desk", &desk)],
        &[("wifi.conf", b"secret")],
        &with("boot-entry:firmware"),
    )
    .unwrap_err();
    assert_eq!(
        err,
        ImageError::BootEntry {
            service: "desk".to_string(),
            entry: Cap::BootEntry(basalte_manifest::entry_tag("firmware")),
        }
    );
    // « liquid » et « costarring » ont la même empreinte FNV-1a : une
    // entrée ambiguë est refusée aussi.
    let err = boot_image_with_data(
        &[("init", &init), ("desk", &desk)],
        &[("liquid", b"a"), ("costarring", b"b")],
        &with("boot-entry:liquid"),
    )
    .unwrap_err();
    assert!(matches!(err, ImageError::BootEntry { .. }), "{err:?}");
}

/// `boot-entry:<nom>+give` (0.37.0) : seul un programme se confie. Une
/// entrée de données, qui peut porter un secret, est refusée.
#[test]
fn a_data_entry_is_never_given_on() {
    let (init, desk, tool) = (pie(), pie(), pie());
    let build = |cap: &str| {
        boot_image_with_data(
            &[("init", &init), ("desk", &desk), ("tool", &tool)],
            &[("wifi.conf", b"secret"), ("late-tool", &tool)],
            &DESK.replace(
                "caps = [framebuffer, ports:0x60+1]",
                &format!("caps = [framebuffer, ports:0x60+1, {cap}]"),
            ),
        )
        .map(|image| image.len())
    };
    for cap in [
        "boot-entry:tool+give",
        "boot-entry:late-tool+give",
        "boot-entry:wifi.conf",
    ] {
        assert!(build(cap).is_ok(), "{cap}");
    }
    let err = build("boot-entry:wifi.conf+give").expect_err("données confiées");
    assert_eq!(
        err.to_string(),
        "desk : +give de wifi.conf, une entrée qui n'est pas un programme"
    );
}
