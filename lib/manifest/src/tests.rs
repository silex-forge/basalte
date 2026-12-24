use std::format;
use std::string::String;
use std::vec;

use super::*;
use crate::text::parse;

const BOOT: &str = "\
# Scénario boot (6.1)
[system]
reserve = 8M

[ping]
source = boot:ping
after = [pong]
caps = [endpoint:pong]
quota = rest:100%
restart = never
role = check

[pong]
source = boot:pong   # le serveur
caps = [receive]
quota = 1M
restart = 5/30s
";

fn pages(name: &str) -> Option<u64> {
    match name {
        "ping" | "pong" | "probes" | "devmgr" | "app" => Some(10),
        _ => None,
    }
}

fn build(text: &str) -> Result<Manifest, BuildError> {
    let m = parse(text)?;
    m.validate(Some(&pages))?;
    Ok(m)
}

#[test]
fn the_boot_manifest_is_read_in_launch_order() {
    let m = build(BOOT).unwrap();
    assert_eq!(m.reserve, 2048);
    let [pong, ping] = m.services() else {
        panic!("deux services")
    };
    assert_eq!((pong.name(), pong.source()), ("pong", "pong"));
    assert_eq!(pong.caps(), [Cap::Receive]);
    assert_eq!(pong.quota, Quota::Pages(256));
    assert_eq!(
        pong.restart,
        Restart::Window {
            count: 5,
            window_ns: 30_000_000_000
        }
    );
    assert!(!pong.check);
    assert_eq!(ping.name(), "ping");
    // `ping` suit `pong`, rangé avant lui : indice 0.
    assert_eq!(ping.after, 1);
    assert_eq!(ping.caps(), [Cap::Endpoint(0)]);
    assert_eq!(ping.quota, Quota::Rest(100));
    assert_eq!(ping.restart, Restart::Never);
    assert!(ping.check);
    assert_eq!(ping.band, Band::Service);
    assert_eq!(m.checks(), 0b10);
    assert_eq!(m.restartable(), 0b01);
    assert_eq!(m.find("ping"), Some(1));
}

#[test]
fn the_binary_form_reads_back_exactly() {
    let m = build(BOOT).unwrap();
    let mut out = [0u8; MAX_BYTES];
    let n = m.write(&mut out).unwrap();
    assert_eq!(n, HEADER_BYTES + 2 * RECORD_BYTES);
    assert_eq!(out[..8], MAGIC);
    assert_eq!(Manifest::read(&out[..n]).unwrap(), m);
    assert_eq!(m.write(&mut [0u8; 40]), None);
}

#[test]
fn every_key_and_capability_kind_round_trips() {
    let text = "\
[system]
reserve = 1G
[devmgr]
source = boot:devmgr
caps = [receive, acpi, device-root, dma, irq-root, framebuffer, boot-image]
quota = 4M
priority = kernel
budget = 20ms/100ms
restart = 3/1m
[app]
source = boot:app
after = [devmgr]
caps = [registry:0x30, endpoint:devmgr]
quota = 512K
priority = app
restart = 1/500ms
";
    let m = build(text).unwrap();
    let d = &m.services()[0];
    assert_eq!(d.band, Band::Kernel);
    assert_eq!(d.budget, Some((20_000_000, 100_000_000)));
    let idx: std::vec::Vec<(Cap, u32)> = d.indices().collect();
    assert_eq!(idx[0], (Cap::Receive, 2));
    assert_eq!(idx[6], (Cap::BootImage, 8));
    let a = &m.services()[1];
    assert_eq!(a.caps(), [Cap::Registry(0, 0x30), Cap::Endpoint(0)]);
    assert_eq!(
        a.indices().collect::<std::vec::Vec<_>>(),
        [(Cap::Registry(0, 0x30), 2), (Cap::Endpoint(0), 3)]
    );
    assert_eq!(a.band, Band::App);
    let mut out = [0u8; MAX_BYTES];
    let n = m.write(&mut out).unwrap();
    assert_eq!(Manifest::read(&out[..n]).unwrap(), m);
}

/// `BOOT` où `from` est remplacé par `to`.
fn boot_with(from: &str, to: &str) -> String {
    assert!(BOOT.contains(from), "{from}");
    BOOT.replacen(from, to, 1)
}

#[test]
fn each_build_error_is_named() {
    use BuildError::*;
    let cases: &[(&str, &str, BuildError)] = &[
        (
            "caps = [receive]",
            "caps = [receive, keyboard]",
            UnknownCap { line: 15 },
        ),
        ("quota = 1M", "colour = blue", UnknownKey { line: 16 }),
        (
            "quota = 1M",
            "quota = 1M\nquota = 2M",
            DuplicateKey { line: 17 },
        ),
        ("restart = 5/30s", "", NoRestart { index: 1 }),
        ("quota = 1M", "", NoQuota { index: 1 }),
        (
            "source = boot:pong   # le serveur",
            "",
            NoSource { index: 1 },
        ),
        (
            "after = [pong]",
            "after = [pang]",
            UnknownService { line: 7 },
        ),
        ("\n[pong]", "\n[ping]", BadSection { line: 13 }),
        ("\n[pong]", "\n[Pong]", BadSection { line: 13 }),
        ("reserve = 8M", "", NoReserve),
        ("reserve = 8M", "reserve = 8 M", BadValue { line: 3 }),
        ("quota = 1M", "quota = 1000", BadValue { line: 16 }),
        ("quota = 1M", "quota = 6K", BadValue { line: 16 }),
        (
            "quota = rest:100%",
            "quota = rest:101%",
            BadValue { line: 9 },
        ),
        (
            "restart = never",
            "restart = sometimes",
            BadValue { line: 10 },
        ),
        ("role = check", "role = boss", BadValue { line: 11 }),
        (
            "source = boot:ping",
            "source = disk:ping",
            BadValue { line: 6 },
        ),
        ("reserve = 8M", "reserve = 512K", ReserveExceeded),
        (
            "caps = [endpoint:pong]",
            "caps = [endpoint:ping]",
            NotAServer { index: 1 },
        ),
        ("caps = [receive]", "caps = []", NotAServer { index: 1 }),
        (
            "restart = 5/30s",
            "restart = 17/30s",
            BadRestart { index: 0 },
        ),
        ("restart = 5/30s", "restart = 5/0s", BadRestart { index: 0 }),
        (
            "caps = [receive]",
            "caps = [receive, receive]",
            TooManyCaps { index: 1 },
        ),
        (
            "# Scénario boot (6.1)",
            "reserve = 1M",
            OutsideSection { line: 1 },
        ),
        ("# Scénario boot (6.1)", "[system", Syntax { line: 1 }),
        (
            "restart = never",
            "restart = never\nbudget = 1ms/100ms",
            BadBudget { index: 1 },
        ),
        (
            "restart = never",
            "restart = never\nbudget = 20ms/50ms",
            BadBudget { index: 1 },
        ),
    ];
    for (from, to, want) in cases {
        assert_eq!(build(&boot_with(from, to)), Err(*want), "{from} -> {to}");
        assert!(!format!("{want}").is_empty());
    }
}

#[test]
fn build_only_errors_need_the_boot_image() {
    // Source absente et quota trop petit : vus seulement avec l'image.
    let absent = boot_with("source = boot:pong", "source = boot:pang");
    assert!(parse(&absent).is_ok());
    assert_eq!(build(&absent), Err(BuildError::SourceAbsent { index: 0 }));
    let small = boot_with("quota = 1M", "quota = 348K");
    assert!(parse(&small).is_ok());
    assert_eq!(build(&small), Err(BuildError::QuotaTooSmall { index: 0 }));
    // 4 + 74 + 10 = 88 pages : 352 Kio suffisent.
    assert!(build(&boot_with("quota = 1M", "quota = 352K")).is_ok());
}

#[test]
fn a_cycle_in_after_is_refused() {
    let text = boot_with("caps = [receive]", "caps = [receive]\nafter = [ping]");
    assert_eq!(build(&text), Err(BuildError::Cycle));
    let selfish = boot_with("after = [pong]", "after = [ping]");
    assert_eq!(build(&selfish), Err(BuildError::Cycle));
}

#[test]
fn privileged_kinds_are_refused_to_the_app_band() {
    for kind in [
        "acpi",
        "device-root",
        "dma",
        "irq-root",
        "framebuffer",
        "boot-image",
        "kernel-log",
        "ports:0x60+1",
        "irq:1",
    ] {
        let text = boot_with(
            "caps = [receive]",
            &format!("caps = [receive, {kind}]\npriority = app"),
        );
        assert_eq!(
            build(&text),
            Err(BuildError::PrivilegedForApp { index: 0 }),
            "{kind}"
        );
        let text = boot_with(
            "caps = [receive]",
            &format!("caps = [receive, {kind}]\npriority = session"),
        );
        assert!(build(&text).is_ok(), "{kind}");
    }
}

#[test]
fn registry_targets_devmgr_and_needs_a_class_mask() {
    let text = boot_with("caps = [endpoint:pong]", "caps = [registry:3]");
    assert_eq!(build(&text), Err(BuildError::UnknownService { line: 8 }));
    let text = boot_with("caps = [endpoint:pong]", "caps = [registry:0]")
        .replace("[pong]", "[devmgr]")
        .replace("after = [pong]", "after = [devmgr]");
    assert_eq!(build(&text), Err(BuildError::BadValue { line: 8 }));
}

#[test]
fn rest_quotas_share_what_init_keeps_beyond_fixed_quotas_and_its_margin() {
    let text = boot_with("quota = rest:100%", "quota = rest:60%");
    let m = build(&text).unwrap();
    let account = 10_000;
    let left = account - 256 - INIT_MARGIN_PAGES;
    assert_eq!(m.rest_pages(account)[..2], [0, left * 60 / 100]);
    assert_eq!(m.rest_pages(100)[1], 0);
    // Petite machine (scénario `truncate`, 7 Mio) : la marge n'est plus
    // qu'un seizième de ce qui reste après les quotas fixes, sinon elle
    // prendrait aux services ce dont `init` n'a pas besoin.
    let small = 256 + 1622;
    assert_eq!(m.rest_pages(small)[1], (1622 - 1622 / 16) * 60 / 100);
    // La marge entière dès que le seizième l'atteint.
    assert_eq!(m.rest_pages(256 + 4096)[1], (4096 - 256) * 60 / 100);
    assert_eq!(m.rest_pages(256 + 4095)[1], (4095 - 255) * 60 / 100);
    let over = text.replace("quota = 1M", "quota = rest:41%");
    assert_eq!(build(&over), Err(BuildError::RestOver100));
}

#[test]
fn init_keeps_only_the_start_capabilities_of_restartable_services() {
    let text = "\
[system]
reserve = 64M
[devmgr]
source = boot:devmgr
caps = [receive, acpi, dma]
quota = 4M
restart = 3/1m
[app]
source = boot:app
caps = [framebuffer, irq-root]
quota = 4M
priority = session
restart = never
";
    let m = build(text).unwrap();
    // Tous vivants : ce que déclare `devmgr` (relançable), et l'image.
    assert_eq!(
        m.start_caps_needed(m.restartable()),
        1 << 7 | 1 << 3 | 1 << 6
    );
    // `app` ne se relance pas : son tampon et ses interruptions ne sont
    // pas gardés.
    assert_eq!(m.restartable(), 0b01);
    // Plus aucun service relançable : rien, pas même l'image.
    assert_eq!(m.start_caps_needed(0), 0);
}

/// Le journal du noyau est à l'indice 8 : le masque doit le porter (un
/// masque de huit bits débordait).
#[test]
fn the_kernel_log_of_a_restartable_service_is_kept_too() {
    let text = "\
[system]
reserve = 64M
[devmgr]
source = boot:devmgr
caps = [kernel-log]
quota = 4M
restart = 3/1m
";
    let m = build(text).unwrap();
    assert_eq!(m.start_caps_needed(m.restartable()), 1 << 8 | 1 << 6);
    // Le rôle de vérification impose de finir dès le premier échec.
    let m = build(&format!("{text}role = check\n")).unwrap();
    assert_eq!(m.checks(), 1);
    assert_eq!(m.restartable(), 0);
    assert_eq!(m.start_caps_needed(m.restartable()), 0);
}

#[test]
fn the_restart_window_allows_n_then_refuses_until_it_slides() {
    let policy = Restart::Window {
        count: 3,
        window_ns: 30,
    };
    let mut w = RestartWindow::default();
    assert!(w.is_empty());
    for t in [0, 10, 20] {
        assert!(w.allow(policy, t), "{t}");
    }
    assert!(!w.allow(policy, 29));
    assert_eq!(w.len(), 3);
    // La relance de 0 sort de la fenêtre à 30.
    assert!(w.allow(policy, 30));
    assert!(!w.allow(policy, 31));
    assert!(w.allow(policy, 100));
    assert_eq!(w.len(), 1);
    assert!(!RestartWindow::default().allow(Restart::Never, 0));
}

#[test]
fn durations_and_sizes_have_their_units() {
    use crate::text::duration_for_tests as d;
    assert_eq!(d("7ns"), Some(7));
    assert_eq!(d("7us"), Some(7_000));
    assert_eq!(d("2m"), Some(120_000_000_000));
    assert_eq!(d("5"), None);
    assert_eq!(d("5h"), None);
    assert_eq!(d("99999999999999999999s"), None);
    assert_eq!(d("18446744073709551615s"), None);
}

#[test]
fn a_malformed_binary_manifest_is_refused_never_a_panic() {
    let m = build(BOOT).unwrap();
    let mut good = [0u8; MAX_BYTES];
    let n = m.write(&mut good).unwrap();
    let good = &good[..n];
    let bad = |f: &dyn Fn(&mut std::vec::Vec<u8>)| {
        let mut b = good.to_vec();
        f(&mut b);
        Manifest::read(&b)
    };
    assert_eq!(bad(&|b| b[0] = 0), Err(BuildError::Malformed));
    assert_eq!(bad(&|b| b[8] = 3), Err(BuildError::Malformed));
    assert_eq!(bad(&|b| b.truncate(n - 1)), Err(BuildError::Malformed));
    assert_eq!(bad(&|b| b.push(0)), Err(BuildError::Malformed));
    assert_eq!(bad(&|b| b[12] = 64), Err(BuildError::Malformed));
    let r1 = HEADER_BYTES + RECORD_BYTES;
    // Bande inconnue, rôle inconnu, capacité inconnue, octet après le nom.
    assert_eq!(bad(&|b| b[r1 + 64] = 4), Err(BuildError::Malformed));
    assert_eq!(bad(&|b| b[r1 + 65] = 2), Err(BuildError::Malformed));
    assert_eq!(bad(&|b| b[r1 + 96] = 11), Err(BuildError::Malformed));
    // 10 : le journal du noyau (0.6.25), accepté.
    assert!(bad(&|b| b[r1 + 96] = 10).is_ok());
    assert_eq!(bad(&|b| b[r1 + 15] = b'x'), Err(BuildError::Malformed));
    // `ping` qui se suivrait lui-même ; cible hors du manifeste.
    assert_eq!(bad(&|b| b[r1 + 48] = 0b11), Err(BuildError::Cycle));
    assert_eq!(
        bad(&|b| b[r1 + 97] = 5),
        Err(BuildError::NotAServer { index: 1 })
    );
    // Plus de capacités que d'emplacements ; octet non nul dans un
    // emplacement inutilisé ; nom d'un autre service.
    assert_eq!(bad(&|b| b[r1 + 66] = 9), Err(BuildError::Malformed));
    assert_eq!(bad(&|b| b[r1 + 96 + 8 + 2] = 1), Err(BuildError::Malformed));
    assert_eq!(
        bad(&|b| b[r1..r1 + 4].copy_from_slice(b"pong")),
        Err(BuildError::Malformed)
    );
    // Mutations aléatoires : jamais de panique.
    let mut x: u64 = 0x0017_5EED;
    let mut next = || {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        x >> 33
    };
    let rounds = if cfg!(miri) { 60 } else { 5000 };
    for _ in 0..rounds {
        let mut b = good.to_vec();
        for _ in 0..1 + next() % 6 {
            let at = (next() as usize) % b.len();
            b[at] = next() as u8;
        }
        let _ = Manifest::read(&b);
    }
}

#[test]
fn mutated_text_never_panics() {
    let bytes = BOOT.as_bytes();
    let alphabet = b"[]=,:#%/ \nabcdefgimnoprstuvwxyz0123456789KMG-";
    let mut x: u64 = 0xBA5A_17E0;
    let mut next = || {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        x >> 33
    };
    let rounds = if cfg!(miri) { 60 } else { 5000 };
    for _ in 0..rounds {
        let mut b = bytes.to_vec();
        for _ in 0..1 + next() % 6 {
            let at = (next() as usize) % b.len();
            b[at] = alphabet[(next() as usize) % alphabet.len()];
        }
        if let Ok(text) = core::str::from_utf8(&b)
            && let Ok(m) = parse(text)
        {
            let mut out = [0u8; MAX_BYTES];
            let n = m.write(&mut out).unwrap();
            assert_eq!(Manifest::read(&out[..n]), Ok(m));
        }
    }
    let _ = vec![0u8; 0];
}

#[test]
fn more_than_63_services_are_refused() {
    let mut text = String::from("[system]\nreserve = 1G\n");
    for i in 0..64 {
        text.push_str(&format!(
            "[s{i}]\nsource = boot:probes\nquota = 1M\nrestart = never\n"
        ));
    }
    assert_eq!(parse(&text), Err(BuildError::TooManyServices));
}

#[test]
fn the_start_word_carries_restarts_the_init_word_and_the_message_page() {
    let w = StartWord {
        restarts: 3,
        init_word: 0x0305,
        messages: 0x10_0012_3000,
    };
    let word = w.encode().unwrap();
    assert_eq!(word, 3 | 0x0305 << 16 | 0x100_0123 << 32);
    assert_eq!(StartWord::decode(word), w);
    // Relances saturées, jamais débordées dans le mot d'`init`.
    let many = StartWord {
        restarts: 70_000,
        ..w
    }
    .encode()
    .unwrap();
    assert_eq!(StartWord::decode(many).restarts, 0xFFFF);
    assert_eq!(StartWord::decode(many).init_word, 0x0305);
    // Tampon non aligné ou trop haut : refusé.
    assert_eq!(
        StartWord {
            messages: 0x1001,
            ..w
        }
        .encode(),
        None
    );
    assert_eq!(
        StartWord {
            messages: 1 << 44,
            ..w
        }
        .encode(),
        None
    );
    assert_eq!(
        StartWord { messages: 0, ..w }.encode().map(|x| x >> 32),
        Some(0)
    );
}

/// Ce que `validate` refuse même quand ni le texte ni le binaire ne
/// peuvent le produire : la table qu'`init` reçoit est revalidée en entier.
#[test]
fn validate_refuses_each_inconsistent_table() {
    let m = build(BOOT).unwrap();
    let with = |f: &dyn Fn(&mut Manifest)| {
        let mut t = m;
        f(&mut t);
        t.validate(None)
    };
    assert_eq!(
        with(&|t| t.count = MAX_SERVICES + 1),
        Err(BuildError::TooManyServices)
    );
    assert_eq!(
        with(&|t| t.services[1].source_len = 0),
        Err(BuildError::NoSource { index: 1 })
    );
    assert_eq!(
        with(&|t| {
            t.services[0].caps[1] = Cap::Receive;
            t.services[0].cap_count = 2;
        }),
        Err(BuildError::TooManyCaps { index: 0 })
    );
    assert_eq!(
        with(&|t| {
            t.services[0].caps[1] = Cap::Endpoint(0);
            t.services[0].cap_count = 2;
        }),
        Err(BuildError::NotAServer { index: 0 })
    );
    assert_eq!(
        with(&|t| t.services[1].quota = Quota::Rest(0)),
        Err(BuildError::Malformed)
    );
    assert_eq!(with(&|_| {}), Ok(()));
}

/// 0.27.0 : 32 capacités par service (8 jusqu'ici), la 33e refusée par
/// son nom ; le manifeste binaire les garde toutes.
#[test]
fn a_service_declares_up_to_32_capabilities() {
    assert_eq!(MAX_CAPS, 32);
    let caps = |n: usize| {
        (0..n)
            .map(|i| format!("ports:{:#x}+1", 0x100 + i))
            .collect::<std::vec::Vec<_>>()
            .join(", ")
    };
    let with = |n: usize| {
        BOOT.replace(
            "caps = [endpoint:pong]",
            &format!("caps = [endpoint:pong, {}]", caps(n - 1)),
        )
    };
    let m = build(&with(32)).unwrap();
    let ping = m.services().iter().find(|s| s.name() == "ping").unwrap();
    assert_eq!(ping.caps().len(), 32);
    assert_eq!(ping.caps()[31], Cap::Ports(0x11E, 1));
    // Indices chez le service : 2 à 33, dans l'ordre déclaré.
    assert_eq!(ping.indices().last(), Some((Cap::Ports(0x11E, 1), 33)));
    let mut out = [0u8; MAX_BYTES];
    let n = m.write(&mut out).unwrap();
    assert_eq!(n, HEADER_BYTES + 2 * RECORD_BYTES);
    assert_eq!(Manifest::read(&out[..n]), Ok(m));
    assert!(matches!(
        parse(&with(33)),
        Err(BuildError::TooManyCaps { .. })
    ));
}

/// Format binaire 2 (0.27.0) : en-tête version 2, 32 emplacements de
/// capacités par enregistrement ; la version 1 n'est plus lue (le
/// manifeste binaire est écrit par la même construction qu'`init`).
#[test]
fn the_binary_form_is_version_2_with_32_slots() {
    assert_eq!(VERSION, 2);
    assert_eq!(RECORD_BYTES, 96 + 8 * 32);
    let m = build(BOOT).unwrap();
    let mut out = [0u8; MAX_BYTES];
    let n = m.write(&mut out).unwrap();
    assert_eq!(u32::from_le_bytes(out[8..12].try_into().unwrap()), 2);
    out[8] = 1;
    assert_eq!(Manifest::read(&out[..n]), Err(BuildError::Malformed));
}

/// Un compte de capacités au-delà de [`MAX_CAPS`] est refusé même quand
/// tous les emplacements sont pleins et valides.
#[test]
fn a_binary_with_more_caps_than_slots_is_refused() {
    let mut m = build(BOOT).unwrap();
    let mut caps = [
        Cap::Receive,
        Cap::Endpoint(0),
        Cap::Acpi,
        Cap::DeviceRoot,
        Cap::Dma,
        Cap::IrqRoot,
        Cap::Framebuffer,
        Cap::BootImage,
    ]
    .to_vec();
    caps.extend((0..MAX_CAPS as u16 - 8).map(|i| Cap::Ports(0x100 + i, 1)));
    m.services[1].caps = caps.try_into().unwrap();
    m.services[1].cap_count = MAX_CAPS as u8;
    assert_eq!(m.validate(None), Ok(()));
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    b[HEADER_BYTES + RECORD_BYTES + 66] = MAX_CAPS as u8 + 1;
    assert_eq!(Manifest::read(&b[..n]), Err(BuildError::Malformed));
}

/// A22 (0.13.0) : `+give` rend `log` ou `endpoint:` transmissible (et
/// `boot-image` depuis 0.17.0, essai suivant), rien d'autre ; jamais par
/// défaut ; le drapeau survit à la forme binaire
/// et un drapeau inconnu ou mal placé y est refusé.
#[test]
fn give_is_declared_only_for_log_and_endpoints() {
    let text = BOOT.replace(
        "caps = [endpoint:pong]",
        "caps = [endpoint:pong+give, log+give, boot-image]",
    );
    let m = build(&text).unwrap();
    let ping = m.services().iter().find(|s| s.name() == "ping").unwrap();
    assert!(ping.gives(Cap::Endpoint(0)), "pong est lancé en premier");
    assert!(ping.gives(Cap::Log));
    assert!(!ping.gives(Cap::BootImage));
    let pong = m.services().iter().find(|s| s.name() == "pong").unwrap();
    assert!(!pong.gives(Cap::Receive), "jamais par défaut");
    let plain = build(BOOT).unwrap();
    assert!(
        plain
            .services()
            .iter()
            .all(|s| s.caps().iter().all(|c| !s.gives(*c)))
    );

    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    // `ping` est lancé en second ; sa troisième capacité est `boot-image`.
    let ping_at = HEADER_BYTES + RECORD_BYTES;
    let flag = |j: usize| ping_at + 96 + 8 * j + 2;
    assert_eq!(
        (b[flag(0)], b[flag(1)], b[flag(2)]),
        (CAP_GIVE, CAP_GIVE, 0)
    );
    for (j, v) in [(2, CAP_TAG), (0, 2), (0, 0x81)] {
        let mut bad = b;
        bad[flag(j)] = v;
        assert_eq!(
            Manifest::read(&bad[..n]),
            Err(BuildError::Malformed),
            "{j} {v}"
        );
    }

    for word in [
        "receive+give",
        "irq:1+give",
        "ports:0x60+give",
        "registry:1+give",
        "kernel-log+give",
        "power+give",
    ] {
        let text = BOOT.replace("caps = [receive]", &format!("caps = [receive, {word}]"));
        assert!(parse(&text).is_err(), "{word}");
    }
    let twice = BOOT.replace("caps = [endpoint:pong]", "caps = [log, log+give]");
    assert!(matches!(parse(&twice), Err(BuildError::TooManyCaps { .. })));
}

/// A1 (0.17.0) : `boot-image+give` rend l'image de démarrage
/// transmissible (`init` la donne avec `DUPLICATE` et `TRANSFER` : le
/// service en dérive la fenêtre d'un fichier et la donne) ; le drapeau
/// survit à la forme binaire ; jamais par défaut.
#[test]
fn give_is_declared_for_the_boot_image() {
    let text = BOOT.replace(
        "caps = [endpoint:pong]",
        "caps = [boot-image+give, endpoint:pong]",
    );
    let m = build(&text).unwrap();
    let ping = m.services().iter().find(|s| s.name() == "ping").unwrap();
    assert!(ping.gives(Cap::BootImage));
    assert!(!ping.gives(Cap::Endpoint(0)));
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    let plain = BOOT.replace("caps = [endpoint:pong]", "caps = [boot-image]");
    let plain = build(&plain).unwrap();
    assert!(
        !plain.services()[1].gives(Cap::BootImage),
        "jamais par défaut"
    );
}

/// 0.14.0 : `receive+tag`, pour `receive` seulement, jamais par défaut ;
/// le drapeau survit à la forme binaire, et `+tag` ailleurs (ou `+give`
/// sur `receive`) est refusé.
#[test]
fn tag_is_declared_only_for_receive() {
    let text = BOOT.replace("caps = [receive]", "caps = [receive+tag]");
    let m = build(&text).unwrap();
    let pong = m.services().iter().find(|s| s.name() == "pong").unwrap();
    assert!(pong.tags());
    assert!(!pong.gives(Cap::Receive));
    assert!(build(BOOT).unwrap().services().iter().all(|s| !s.tags()));
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(b[HEADER_BYTES + 96 + 2], CAP_TAG);
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    for v in [CAP_GIVE, CAP_GIVE | CAP_TAG, 4] {
        let mut bad = b;
        bad[HEADER_BYTES + 96 + 2] = v;
        assert_eq!(Manifest::read(&bad[..n]), Err(BuildError::Malformed), "{v}");
    }
    for (from, to) in [
        ("caps = [endpoint:pong]", "caps = [endpoint:pong+tag]"),
        ("caps = [endpoint:pong]", "caps = [log+tag]"),
        ("caps = [endpoint:pong]", "caps = [boot-image+tag]"),
        ("caps = [receive]", "caps = [receive+give]"),
        ("caps = [receive]", "caps = [receive+tag+give]"),
    ] {
        assert!(parse(&BOOT.replace(from, to)).is_err(), "{to}");
    }
}

/// A23 (0.14.0) : `log:rate=…` accorde un débit au journal, du défaut au
/// plafond du noyau ; ailleurs, le défaut ; gardé par la forme binaire, où
/// un débit hors bornes, ou sur un autre genre, est refusé.
#[test]
fn a_log_rate_is_granted_by_the_manifest_within_the_ceiling() {
    use basalte_abi::{LOG_BYTES_PER_SECOND, LOG_RATE_MAX};
    let text = BOOT.replace(
        "caps = [endpoint:pong]",
        "caps = [log:rate=8K+give, endpoint:pong]",
    );
    let m = build(&text).unwrap();
    let ping = m.services().iter().find(|s| s.name() == "ping").unwrap();
    assert_eq!(ping.log_rate(), 8192);
    assert!(ping.gives(Cap::Log) && ping.caps().contains(&Cap::Log));
    let pong = m.services().iter().find(|s| s.name() == "pong").unwrap();
    assert_eq!(pong.log_rate(), 0, "défaut ailleurs");
    let plain = BOOT.replace("caps = [endpoint:pong]", "caps = [log]");
    assert_eq!(build(&plain).unwrap().services()[1].log_rate(), 0);
    assert_eq!(
        parse(&BOOT.replace("caps = [endpoint:pong]", "caps = [log:rate=2048]"))
            .unwrap()
            .services()[1]
            .log_rate(),
        LOG_BYTES_PER_SECOND
    );
    for word in [
        "log:rate=0",
        "log:rate=0K",
        "log:rate=9K",
        "log:rate=1",
        "log:rate=2047",
        "log:rate=K",
        "log:rate=8M",
        "log:rate=-1",
        "log:rate=99999999999999999999K",
    ] {
        let t = BOOT.replace("caps = [endpoint:pong]", &format!("caps = [{word}]"));
        assert!(parse(&t).is_err(), "{word}");
    }
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    let log_at = HEADER_BYTES + RECORD_BYTES + 96;
    assert_eq!(b[log_at], 13);
    assert_eq!(u32_at(&b, log_at + 4), 8192);
    for rate in [LOG_RATE_MAX as u32 + 1, 1, u32::MAX] {
        let mut bad = b;
        bad[log_at + 4..log_at + 8].copy_from_slice(&rate.to_le_bytes());
        assert_eq!(
            Manifest::read(&bad[..n]),
            Err(BuildError::Malformed),
            "{rate}"
        );
    }
    // Un débit sur une autre capacité (`endpoint:pong`, la suivante).
    let mut bad = b;
    bad[log_at + 8 + 4] = 1;
    assert_eq!(Manifest::read(&bad[..n]), Err(BuildError::Malformed));
    // L'ordre ne fait rien perdre : le débit reste après une autre capacité.
    let after = BOOT.replace(
        "caps = [endpoint:pong]",
        "caps = [log:rate=4K, endpoint:pong]",
    );
    assert_eq!(build(&after).unwrap().services()[1].log_rate(), 4096);
}

mod start {
    use crate::start::{
        Geometry, Grant, START_BYTES, START_BYTES_V2, START_MAGIC, StartBlock, StartError,
        start_block_address,
    };
    use crate::{Cap, MAX_CAPS};

    const Q35: Geometry = Geometry {
        width: 1280,
        height: 800,
        stride: 1280,
        format: 1,
    };

    /// La géométrie fait l'aller-retour par les deux registres d'E4.
    #[test]
    fn a_geometry_round_trips_through_the_start_registers() {
        let (size, layout) = Q35.registers();
        assert_eq!(size, 1280 | 800 << 32);
        assert_eq!(layout, 1280 | 1 << 32);
        assert_eq!(Geometry::from_registers(size, layout), Q35);
        // Quatre champs distincts : aucun ne se lit à la place d'un autre.
        let odd = Geometry {
            width: 1366,
            height: 768,
            stride: 1376,
            format: 0,
        };
        let (size, layout) = odd.registers();
        assert_eq!((size, layout), (1366 | 768 << 32, 1376));
        assert_eq!(Geometry::from_registers(size, layout), odd);
        assert_eq!(Geometry::from_registers(size, layout | 1 << 32).format, 1);
    }

    /// Cohérente : dimensions non nulles, pas au moins la largeur, format
    /// RGB ou BGR, et `pas × hauteur × 4` octets dans le tampon.
    #[test]
    fn a_geometry_is_valid_only_inside_its_buffer() {
        let bytes = 1280 * 800 * 4;
        assert_eq!(Q35.bytes(), Some(bytes));
        assert!(Q35.valid(bytes));
        assert!(Q35.valid(bytes + 4096));
        assert!(!Q35.valid(bytes - 1));
        for bad in [
            Geometry { width: 0, ..Q35 },
            Geometry { height: 0, ..Q35 },
            Geometry {
                stride: 1279,
                ..Q35
            },
            Geometry { format: 2, ..Q35 },
        ] {
            assert!(!bad.valid(u64::MAX), "{bad:?}");
        }
        // Le format 0 (RGB) est connu ; un pas plus large que la largeur
        // aussi.
        assert!(Geometry { format: 0, ..Q35 }.valid(bytes));
        assert!(
            Geometry {
                stride: 1344,
                ..Q35
            }
            .valid(1344 * 800 * 4)
        );
        // Aucun débordement : la plus grande géométrie se calcule.
        let huge = Geometry {
            width: u32::MAX,
            height: u32::MAX,
            stride: u32::MAX,
            format: 1,
        };
        assert_eq!(huge.bytes(), None);
        assert!(!huge.valid(u64::MAX));
    }

    /// Le bloc fait l'aller-retour, avec ou sans tampon.
    #[test]
    fn a_start_block_round_trips() {
        for block in [StartBlock::new(None), StartBlock::new(Some(Q35))] {
            let mut page = [0xAAu8; START_BYTES_V2 + 32];
            assert_eq!(block.write(&mut page), Some(START_BYTES_V2));
            assert_eq!(&page[..8], &START_MAGIC);
            // Rien d'écrit au-delà du bloc.
            assert!(page[START_BYTES_V2..].iter().all(|b| *b == 0xAA));
            assert_eq!(StartBlock::read(&page), Ok(block));
        }
        // Trop court pour l'écrire ; une géométrie incohérente ne s'écrit
        // pas.
        assert_eq!(
            StartBlock::new(None).write(&mut [0; START_BYTES_V2 - 1]),
            None
        );
        let bad = StartBlock::new(Some(Geometry { width: 0, ..Q35 }));
        assert_eq!(bad.write(&mut [0; START_BYTES_V2]), None);
    }

    /// Chaque champ faux est refusé avec son erreur, jamais une panique.
    #[test]
    fn a_wrong_start_block_is_refused_by_name() {
        let mut page = [0u8; START_BYTES_V2];
        StartBlock::new(Some(Q35)).write(&mut page).unwrap();
        let with = |at: usize, v: u8| {
            let mut p = page;
            p[at] = v;
            StartBlock::read(&p)
        };
        assert_eq!(
            StartBlock::read(&page[..START_BYTES_V2 - 1]),
            Err(StartError::Truncated)
        );
        assert_eq!(with(0, b'X'), Err(StartError::BadMagic));
        assert_eq!(with(8, 1), Err(StartError::BadVersion));
        assert_eq!(with(12, 32), Err(StartError::BadLength));
        // Format inconnu, pas sous la largeur.
        assert_eq!(with(28, 2), Err(StartError::BadGeometry));
        assert_eq!(with(25, 0), Err(StartError::BadGeometry));
        // Une géométrie à moitié nulle n'est pas « aucun tampon ».
        let mut half = page;
        half[16..20].fill(0);
        assert_eq!(StartBlock::read(&half), Err(StartError::BadGeometry));
        // Tout octet changé : lu ou refusé, sans panique.
        for at in 0..START_BYTES_V2 {
            for v in [0u8, 1, 0x7F, 0xFF] {
                let _ = with(at, v);
            }
        }
    }

    /// Capacités d'un pilote d'entrées, telles qu'`init` les donne :
    /// `receive` en tête quoi que dise l'ordre du texte, le tampon d'écran
    /// absent (indice mort).
    fn driver_grants() -> [Grant; 5] {
        [
            Grant::at(Cap::Receive, 2),
            Grant::at(Cap::Ports(0x60, 1), 3),
            Grant::at(Cap::Ports(0x64, 1), 4),
            Grant::at(Cap::Irq(1), 5),
            Grant::absent(Cap::Framebuffer),
        ]
    }

    /// Le bloc liste les capacités reçues : genre, argument, poignée. Le
    /// service retrouve sa poignée par le genre, sans supposer l'ordre.
    #[test]
    fn a_start_block_lists_each_capability_with_its_handle() {
        let block = StartBlock::with_grants(None, driver_grants()).unwrap();
        let mut page = [0xAAu8; START_BYTES_V2 + 32];
        assert_eq!(block.write(&mut page), Some(START_BYTES_V2));
        assert!(page[START_BYTES_V2..].iter().all(|b| *b == 0xAA));
        let read = StartBlock::read(&page).unwrap();
        assert_eq!(read, block);
        assert_eq!(read.grants(), &driver_grants());
        assert_eq!(read.handle(Cap::Receive), Some(2));
        assert_eq!(read.handle(Cap::Ports(0x64, 1)), Some(4));
        assert_eq!(read.handle(Cap::Irq(1)), Some(5));
        // Déclarée mais absente de la machine : listée, sans poignée.
        assert_eq!(read.grants()[4].handle, None);
        assert_eq!(read.handle(Cap::Framebuffer), None);
        // Jamais déclarée, ou un autre argument : pas de poignée.
        assert_eq!(read.handle(Cap::Dma), None);
        assert_eq!(read.handle(Cap::Irq(12)), None);
        assert_eq!(read.handle(Cap::Ports(0x60, 2)), None);
        // Par genre, quand le service ne connaît pas l'argument (l'indice
        // du serveur d'une `endpoint:nom`).
        let client = StartBlock::with_grants(None, [Grant::at(Cap::Endpoint(7), 2)]).unwrap();
        assert_eq!(
            client.find(|c| matches!(c, Cap::Endpoint(_))),
            Some(Grant::at(Cap::Endpoint(7), 2))
        );
        assert_eq!(client.find(|c| matches!(c, Cap::Irq(_))), None);
        // Sans capacité : liste vide.
        assert_eq!(StartBlock::new(Some(Q35)).grants(), &[]);
    }

    /// 0.27.0 : huit capacités au plus, le bloc reste celui de la version 2
    /// (168 octets, à l'octet près), que lisent les services construits
    /// avant ; au-delà, version 3 de [`START_BYTES_V2`] octets, jusqu'à 32.
    #[test]
    fn a_start_block_keeps_version_2_up_to_8_capabilities() {
        assert_eq!((START_BYTES_V2, START_BYTES), (168, 40 + 32 * 16));
        let grants = |n: usize| (0..n).map(|i| Grant::at(Cap::Irq(1 + i as u8), 2 + i as u32));
        for n in [0, 1, 8] {
            let block = StartBlock::with_grants(Some(Q35), grants(n)).unwrap();
            let mut page = [0xAAu8; START_BYTES + 8];
            assert_eq!(block.write(&mut page), Some(START_BYTES_V2));
            assert_eq!(page[8..16], [2, 0, 0, 0, 168, 0, 0, 0]);
            assert!(page[START_BYTES_V2..].iter().all(|b| *b == 0xAA));
            page[START_BYTES_V2..].fill(0);
            assert_eq!(StartBlock::read(&page), Ok(block));
            // Le lecteur d'avant ne regarde que 168 octets.
            assert_eq!(StartBlock::read(&page[..START_BYTES_V2]), Ok(block));
        }
        for n in [9, 32] {
            let block = StartBlock::with_grants(None, grants(n)).unwrap();
            let mut page = [0xAAu8; START_BYTES + 8];
            assert_eq!(block.write(&mut page), Some(START_BYTES));
            assert_eq!(page[8..16], [3, 0, 0, 0, 40, 2, 0, 0]);
            assert!(page[START_BYTES..].iter().all(|b| *b == 0xAA));
            assert_eq!(StartBlock::read(&page), Ok(block));
            assert_eq!(block.grants().len(), n);
            assert_eq!(block.handle(Cap::Irq(n as u8)), Some(1 + n as u32));
            // Tronqué à la taille d'avant : refusé.
            assert_eq!(
                StartBlock::read(&page[..START_BYTES_V2]),
                Err(StartError::Truncated)
            );
        }
        assert_eq!(StartBlock::with_grants(None, grants(33)), None);
        // Version 2 qui annonce 9 capacités : refusée.
        let mut page = [0u8; START_BYTES];
        StartBlock::with_grants(None, grants(8))
            .unwrap()
            .write(&mut page)
            .unwrap();
        page[32] = 9;
        assert_eq!(StartBlock::read(&page), Err(StartError::BadCapabilities));
    }

    /// Ce qu'`init` ne peut pas avoir donné ne s'écrit pas.
    #[test]
    fn a_start_block_refuses_an_impossible_list() {
        let many = [Grant::absent(Cap::Dma); MAX_CAPS + 1];
        assert_eq!(StartBlock::with_grants(None, many), None);
        // Poignées 0 et 1 : nulle, et le processus lui-même.
        for handle in [0, 1] {
            assert_eq!(
                StartBlock::with_grants(None, [Grant::at(Cap::Dma, handle)]),
                None
            );
        }
        // Deux capacités à la même poignée.
        let twice = [Grant::at(Cap::Dma, 2), Grant::at(Cap::Acpi, 2)];
        assert_eq!(StartBlock::with_grants(None, twice), None);
        // `MAX_CAPS` capacités passent.
        let full = core::array::from_fn::<_, MAX_CAPS, _>(|i| {
            Grant::at(Cap::Irq(1 + i as u8), 2 + i as u32)
        });
        let block = StartBlock::with_grants(Some(Q35), full).unwrap();
        let mut page = [0u8; START_BYTES];
        block.write(&mut page).unwrap();
        assert_eq!(StartBlock::read(&page), Ok(block));
    }

    /// Une liste fausse est refusée à la lecture, par son erreur.
    #[test]
    fn a_wrong_capability_list_is_refused_by_name() {
        let mut page = [0u8; START_BYTES_V2];
        StartBlock::with_grants(None, driver_grants())
            .unwrap()
            .write(&mut page)
            .unwrap();
        let with = |at: usize, v: u8| {
            let mut p = page;
            p[at] = v;
            StartBlock::read(&p)
        };
        let bad = Err(StartError::BadCapabilities);
        // Nombre au-delà du maximum ; octets réservés non nuls.
        assert_eq!(with(32, MAX_CAPS as u8 + 1), bad);
        assert_eq!(with(36, 1), bad);
        // Genre inconnu, poignée 1, bourrage non nul, dans la première
        // entrée (octets 40 à 55).
        assert_eq!(with(40, 0xEE), bad);
        assert_eq!(with(48, 1), bad);
        assert_eq!(with(52, 1), bad);
        // Deux fois la même poignée (la deuxième entrée prend 2).
        assert_eq!(with(56 + 8, 2), bad);
        // Une entrée au-delà du nombre annoncé doit être nulle.
        assert_eq!(with(40 + 16 * 5, 1), bad);
        assert_eq!(with(START_BYTES_V2 - 1, 1), bad);
        // Un nombre plus petit laisse une entrée non nulle derrière lui.
        assert_eq!(with(32, 4), bad);
        for at in 32..START_BYTES_V2 {
            for v in [0u8, 1, 2, 0x7F, 0xFF] {
                let _ = with(at, v);
            }
        }
    }

    /// Le bloc est au-dessus de la pile, une page de garde entre les deux :
    /// tampon de messages, garde, 64 pages de pile, garde, bloc.
    #[test]
    fn the_start_block_sits_one_guard_page_above_the_stack() {
        let messages = 0x10_0000_0000;
        let stack_top = messages + (2 + 64) * 4096;
        assert_eq!(start_block_address(messages), stack_top + 4096);
    }
}

/// `log` : le journal du service. `init` garde la racine (10) pour
/// relancer ; ce n'est pas un privilège, une application peut l'avoir.
#[test]
fn a_service_log_is_declared_kept_for_restarts_and_open_to_applications() {
    let text = "\
[system]
reserve = 64M
[bureau]
source = boot:app
caps = [log]
quota = 4M
priority = app
restart = 3/1m
";
    let m = build(text).unwrap();
    assert_eq!(m.services()[0].caps(), &[Cap::Log]);
    assert_eq!(Cap::Log.start_index(), Some(10));
    assert!(!Cap::Log.privileged());
    assert_eq!(m.start_caps_needed(m.restartable()), 1 << 10 | 1 << 6);
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    // Un argument n'a pas de sens.
    let at = HEADER_BYTES + 96 + 4;
    b[at] = 1;
    assert_eq!(Manifest::read(&b[..n]), Err(BuildError::Malformed));
}

/// `power` (0.7.14) : la capacité d'arrêt, à l'indice de départ 11.
/// `init` la garde tant qu'un service qui la déclare peut être relancé ;
/// c'est un privilège, refusé à une application.
#[test]
fn the_smbios_capability_goes_to_one_service_only_and_never_to_an_application() {
    // 0.9.0 : la copie porte des numéros de série ; un seul service la
    // reçoit, et pas une application.
    let text = |band: &str, second: &str| {
        format!(
            "[system]\nreserve = 64M\n[inventory]\nsource = boot:app\ncaps = [smbios]\n\
             quota = 4M\npriority = {band}\nrestart = 3/1m\n\
             [other]\nsource = boot:app\ncaps = [{second}]\nquota = 4M\n\
             priority = service\nrestart = never\n"
        )
    };
    let m = build(&text("service", "log")).unwrap();
    assert_eq!(m.services()[0].caps(), &[Cap::Smbios]);
    assert_eq!(Cap::Smbios.start_index(), Some(12));
    assert!(Cap::Smbios.privileged());
    assert_eq!(m.start_caps_needed(1), 1 << 12 | 1 << 6);
    assert_eq!(
        build(&text("app", "log")),
        Err(BuildError::PrivilegedForApp { index: 0 })
    );
    assert_eq!(
        build(&text("service", "smbios")),
        Err(BuildError::SmbiosShared { index: 1 })
    );
    assert_eq!(
        format!("{}", BuildError::SmbiosShared { index: 1 }),
        "service 1: smbios already given to another service"
    );
    // Aller-retour binaire ; le genre 15 ne porte ni cible ni argument, et
    // un manifeste binaire qui le donne deux fois est refusé aussi.
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    let first = HEADER_BYTES + 96;
    assert_eq!(b[first], 15);
    let second = HEADER_BYTES + RECORD_BYTES + 96;
    let log = b[second];
    b[second] = 15;
    assert_eq!(
        Manifest::read(&b[..n]),
        Err(BuildError::SmbiosShared { index: 1 })
    );
    b[second] = log;
    b[first + 4] = 1;
    assert_eq!(Manifest::read(&b[..n]), Err(BuildError::Malformed));
}

#[test]
fn the_power_capability_is_declared_kept_for_restarts_and_refused_to_applications() {
    let text = |band: &str| {
        format!(
            "[system]\nreserve = 64M\n[bureau]\nsource = boot:app\ncaps = [power]\n\
             quota = 4M\npriority = {band}\nrestart = 3/1m\n"
        )
    };
    let m = build(&text("service")).unwrap();
    assert_eq!(m.services()[0].caps(), &[Cap::Power]);
    assert_eq!(Cap::Power.start_index(), Some(11));
    assert!(Cap::Power.privileged());
    assert_eq!(m.start_caps_needed(m.restartable()), 1 << 11 | 1 << 6);
    assert_eq!(
        build(&text("app")),
        Err(BuildError::PrivilegedForApp { index: 0 })
    );
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    // Un argument n'a pas de sens.
    let at = HEADER_BYTES + 96 + 4;
    b[at] = 1;
    assert_eq!(Manifest::read(&b[..n]), Err(BuildError::Malformed));
}

/// K4 (0.20.0) : la capacité de l'heure, déclarée `clock`, à l'indice 13,
/// refusée à une application ; elle traverse la forme binaire.
#[test]
fn the_clock_capability_is_declared_and_refused_to_applications() {
    let text = |band: &str| {
        format!(
            "[system]\nreserve = 64M\n[heure]\nsource = boot:app\ncaps = [clock]\n\
             quota = 1M\npriority = {band}\nrestart = 3/1m\n"
        )
    };
    let m = build(&text("service")).unwrap();
    assert_eq!(m.services()[0].caps(), &[Cap::Clock]);
    assert_eq!(Cap::Clock.start_index(), Some(13));
    assert!(Cap::Clock.privileged());
    assert!(!Cap::Clock.transmissible());
    assert_eq!(m.start_caps_needed(m.restartable()), 1 << 13 | 1 << 6);
    assert_eq!(
        build(&text("app")),
        Err(BuildError::PrivilegedForApp { index: 0 })
    );
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
}

#[test]
fn drivers_receive_bounded_ports_and_lines_in_the_declared_order() {
    let with = |s| {
        build(&boot_with(
            "caps = [receive]",
            &format!("caps = [receive, {s}]"),
        ))
    };
    let m = with("ports:0x60+1, ports:100+0x1, irq:1, irq:12, ports:65535+1").unwrap();
    assert_eq!(
        m.services()[0].caps(),
        &[
            Cap::Receive,
            Cap::Ports(96, 1),
            Cap::Ports(100, 1),
            Cap::Irq(1),
            Cap::Irq(12),
            Cap::Ports(65535, 1)
        ]
    );
    assert_eq!(
        m.start_caps_needed(m.restartable()),
        1 << 5 | 1 << 6 | 1 << 9
    );
    let mut b = [0; MAX_BYTES];
    let len = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..len]), Ok(m));
    let ports = HEADER_BYTES + 96 + 8;
    let irq = ports + 16;
    for (offset, value) in [(ports + 1, 1), (ports + 6, 0), (irq + 1, 2), (irq + 4, 1)] {
        let mut bad = b;
        bad[offset] = value;
        assert_eq!(Manifest::read(&bad[..len]), Err(BuildError::Malformed));
    }
    for bad in [
        "irq:0",
        "irq:2",
        "irq:16",
        "irq:257",
        "irq:-1",
        "ports:0x60",
        "ports:0+0",
        "ports:65535+2",
        "ports:65536+1",
        "ports:1+65536",
        "ports:1+2+3",
        "ports:+1",
        "ports:96+1, ports:0x60+1",
    ] {
        assert!(with(bad).is_err(), "{bad}");
    }
}

// Clôture de 0.7.16 : bornes et refus que les mutations de la crate
// laissaient passer.

/// Chaque genre refuse les octets qu'il n'emploie pas : un enregistrement
/// qui en porte n'est pas lu comme la capacité voisine.
#[test]
fn a_capability_record_with_stray_bytes_is_refused() {
    for kind in 1..=20u8 {
        let mut clean = [0u8; 8];
        clean[0] = kind;
        if kind == 11 {
            // Une plage de ports a un argument : 0x60, un port.
            clean[4..8].copy_from_slice(&(0x60u32 | 1 << 16).to_le_bytes());
        }
        assert!(Cap::decode(&clean).is_some(), "genre {kind}");
        // Octets permis : la cible (1) des genres 2, 3, 12 et 20, l'argument
        // (4 à 7) des genres 3, 11, 17 (0.29.0, l'empreinte d'une entrée)
        // et 20 (0.37.0, celle d'un pair).
        for at in 1..8 {
            let allowed = match kind {
                2 | 12 => at == 1,
                3 | 20 => at == 1 || at >= 4,
                11 | 17 => at >= 4,
                _ => false,
            };
            let mut b = clean;
            b[at] ^= 0x80;
            assert_eq!(
                Cap::decode(&b).is_some(),
                allowed,
                "genre {kind}, octet {at}"
            );
        }
    }
    assert_eq!(Cap::decode(&[0; 8]), None);
    assert_eq!(Cap::decode(&[21, 0, 0, 0, 0, 0, 0, 0]), None);
}

#[test]
fn bands_names_and_sources_have_exact_bounds() {
    assert_eq!(MAX_BYTES, 32 + 63 * (96 + 8 * 32));
    let bands = [Band::Kernel, Band::Service, Band::Session, Band::App];
    for (i, band) in bands.into_iter().enumerate() {
        assert_eq!(Band::from_u8(i as u8), Some(band));
    }
    assert_eq!(Band::from_u8(4), None);
    for good in ["a", "a-1", "abcdefghijklmno", "z9-"] {
        assert!(valid_name(good), "{good}");
    }
    for bad in [
        "",
        "1a",
        "-a",
        "aB",
        "a_b",
        "a b",
        "abcdefghijklmnop",
        "system",
    ] {
        assert!(!valid_name(bad), "{bad}");
    }
    assert!(valid_source("a"));
    assert!(valid_source(&"x".repeat(32)));
    for bad in [String::new(), "x".repeat(33), "a b".into(), "a\n".into()] {
        assert!(!valid_source(&bad), "{bad:?}");
    }
}

#[test]
fn start_capabilities_follow_each_live_service_whatever_its_place() {
    let text = "[system]\nreserve = 8M\n\
        [a]\nsource = boot:probes\nquota = 1M\ncaps = [dma]\nrestart = 5/30s\n\
        [b]\nsource = boot:probes\nquota = 1M\ncaps = [dma, acpi]\nrestart = 5/30s\n";
    let m = build(text).unwrap();
    let dma = Cap::Dma.start_index().unwrap();
    let acpi = Cap::Acpi.start_index().unwrap();
    // Le second seul, le premier seul, les deux : l'image et chaque
    // capacité une fois, jamais retirées par un second service.
    assert_eq!(m.start_caps_needed(0b10), 1 << 6 | 1 << dma | 1 << acpi);
    assert_eq!(m.start_caps_needed(0b01), 1 << 6 | 1 << dma);
    assert_eq!(m.start_caps_needed(0b11), 1 << 6 | 1 << dma | 1 << acpi);
}

#[test]
fn sixty_three_services_are_the_limit_and_read_back() {
    let mut text = String::from("[system]\nreserve = 1G\n");
    for i in 0..63 {
        text.push_str(&format!(
            "[s{i}]\nsource = boot:probes\nquota = rest:1%\nrestart = never\n"
        ));
    }
    let m = build(&text).unwrap();
    assert_eq!(m.services().len(), MAX_SERVICES);
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(n, MAX_BYTES);
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
}

#[test]
fn restart_and_budget_bounds_are_inclusive() {
    let with = |line: &str| build(&boot_with("restart = 5/30s", line));
    assert!(with("restart = 16/30s").is_ok());
    assert_eq!(
        with("restart = 17/30s"),
        Err(BuildError::BadRestart { index: 0 })
    );
    // Budget : 10 ms au moins, 64 périodes au plus, bornes comprises.
    for good in ["10ms/100ms", "6400ms/100ms", "50ms/100ms"] {
        assert!(
            with(&format!("restart = 5/30s\nbudget = {good}")).is_ok(),
            "{good}"
        );
    }
    for bad in ["9ms/100ms", "6401ms/100ms"] {
        assert_eq!(
            with(&format!("restart = 5/30s\nbudget = {bad}")),
            Err(BuildError::BadBudget { index: 0 }),
            "{bad}"
        );
    }
}

#[test]
fn a_rest_quota_below_100_and_a_never_restart_read_back_strictly() {
    let m = build(&boot_with("quota = rest:100%", "quota = rest:50%")).unwrap();
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    // `restart = never` : les octets de la fenêtre doivent être nuls.
    let never = (0..m.services().len())
        .find(|&i| m.services()[i].restart == Restart::Never)
        .unwrap();
    b[HEADER_BYTES + never * RECORD_BYTES + 70] = 1;
    assert_eq!(Manifest::read(&b[..n]), Err(BuildError::Malformed));
}

#[test]
fn a_dependency_named_twice_or_on_a_later_section_is_kept() {
    let m = build(&boot_with("after = [pong]", "after = [pong, pong]")).unwrap();
    let ping = m.find("ping").unwrap();
    let pong = m.find("pong").unwrap();
    assert!(pong < ping);
    assert_eq!(m.services()[ping].after, 1 << pong);
    // Une chaîne écrite à l'envers : chaque service garde celui qu'il
    // suit, à sa place dans l'ordre de lancement.
    let chain = "[system]\nreserve = 8M\n\
        [c]\nsource = boot:probes\nquota = 1M\nafter = [b]\nrestart = never\n\
        [b]\nsource = boot:probes\nquota = 1M\nafter = [a]\nrestart = never\n\
        [a]\nsource = boot:probes\nquota = 1M\nrestart = never\n";
    let m = build(chain).unwrap();
    let names: vec::Vec<_> = m.services().iter().map(|s| s.name()).collect();
    assert_eq!(names, ["a", "b", "c"]);
    let after: vec::Vec<_> = m.services().iter().map(|s| s.after).collect();
    assert_eq!(after, [0, 0b01, 0b10]);
    // Une fenêtre qui a compté une relance n'est plus vide.
    let mut w = RestartWindow::default();
    let policy = Restart::Window {
        count: 3,
        window_ns: 30,
    };
    assert!(w.allow(policy, 0));
    assert!(!w.is_empty());
}

/// `boot-entry:<nom>` (0.29.0) : une seule entrée de l'image, désignée
/// par l'empreinte de son nom ; elle survit à la forme binaire, demande
/// la capacité de départ de l'image (6), n'est jamais donnée à une
/// application, et deux fois la même entrée est refusée.
#[test]
fn a_boot_entry_is_declared_by_name() {
    let text = BOOT.replace(
        "caps = [endpoint:pong]",
        "caps = [boot-entry:firmware, boot-entry:other, endpoint:pong]",
    );
    let m = build(&text).unwrap();
    let ping = m.services().iter().find(|s| s.name() == "ping").unwrap();
    let firmware = Cap::BootEntry(entry_tag("firmware"));
    assert_eq!(ping.caps()[0], firmware);
    assert_ne!(ping.caps()[0], ping.caps()[1]);
    assert_eq!(firmware.start_index(), Some(6));
    assert!(firmware.privileged());
    assert!(!ping.gives(firmware), "refus par défaut");
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    assert_eq!(m.start_caps_needed(u64::MAX) & 1 << 6, 1 << 6);

    for bad in [
        "boot-entry:+give",
        "boot-entry:",
        "boot-entry:nom-beaucoup-trop-long-pour-une-entree-de-l-image",
    ] {
        let text = BOOT.replace("caps = [endpoint:pong]", &format!("caps = [{bad}]"));
        assert!(
            matches!(build(&text), Err(BuildError::BadValue { .. })),
            "{bad}"
        );
    }
    let twice = BOOT.replace(
        "caps = [endpoint:pong]",
        "caps = [boot-entry:firmware, boot-entry:firmware]",
    );
    assert!(matches!(build(&twice), Err(BuildError::TooManyCaps { .. })));
}

/// `peer:<nom>` (0.37.0, OB-7) : un serveur connaît l'indice d'un autre
/// service, celui qui étiquette ses appels, sans poignée vers lui ni
/// obligation qu'il reçoive ; l'ordre de lancement n'en dépend pas.
#[test]
fn a_peer_is_an_index_by_name_without_a_handle() {
    // Le client est écrit d'abord et lancé ensuite : son indice n'est pas
    // son rang dans le texte.
    let text = |caps: &str| {
        format!(
            "[system]\nreserve = 4M\n\n\
             [client]\nsource = boot:c\nafter = [server]\ncaps = [endpoint:server]\nquota = 1M\nrestart = never\n\n\
             [server]\nsource = boot:s\ncaps = [{caps}]\nquota = 1M\nrestart = never\n"
        )
    };
    let m = parse(&text("receive, peer:client")).unwrap();
    let (server, client) = (m.find("server").unwrap(), m.find("client").unwrap());
    assert!(client > server, "le pair est lancé après, sans cycle");
    let peer = Cap::Peer(client as u8, entry_tag("client"));
    assert_eq!(m.services()[server].caps(), [Cap::Receive, peer]);
    assert!(!peer.privileged() && !peer.transmissible());
    // Forme binaire.
    assert_eq!(Cap::decode(&peer.encode()), Some(peer));
    let mut out = [0; MAX_BYTES];
    let n = m.write(&mut out).unwrap();
    assert_eq!(Manifest::read(&out[..n]).unwrap(), m);
    // Dans le bloc de départ : l'indice par le nom, sans poignée.
    let block =
        crate::start::StartBlock::with_grants(None, [crate::start::Grant::absent(peer)]).unwrap();
    assert_eq!(block.peer("client"), Some(client as u8));
    assert_eq!(block.peer("other"), None);
    assert_eq!(block.handle(peer), None);
    // Refus : inconnu, soi-même, deux fois, `+give`.
    for caps in [
        "receive, peer:nobody",
        "receive, peer:server",
        "receive, peer:client, peer:client",
        "receive, peer:client+give",
        "receive, peer:",
    ] {
        assert!(parse(&text(caps)).is_err(), "{caps}");
    }
    // Un indice qui ne porte pas ce nom est refusé à la relecture.
    let mut forged = m;
    forged.services[server].caps[1] = Cap::Peer(client as u8, entry_tag("server"));
    assert!(forged.validate(None).is_err());
}

/// `boot-entry:<nom>+give` (0.37.0, demande du shell) : l'entrée se
/// transmet et se lance ; le drapeau ne vaut que pour elle, survit à la
/// forme binaire, et la même entrée avec et sans lui est refusée.
#[test]
fn a_boot_entry_may_be_given_on_one_by_one() {
    let with = |caps: &str| BOOT.replace("caps = [endpoint:pong]", &format!("caps = [{caps}]"));
    let m = build(&with(
        "boot-entry:ls+give, boot-entry:wifi.conf, endpoint:pong",
    ))
    .unwrap();
    let ping = m.services().iter().find(|s| s.name() == "ping").unwrap();
    let entry = |name| Cap::BootEntry(entry_tag(name));
    assert!(ping.gives(entry("ls")));
    assert!(!ping.gives(entry("wifi.conf")));
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    assert!(build(&with("boot-entry:ls+give, boot-entry:ls")).is_err());
}

/// L'empreinte d'un nom d'entrée est FNV-1a sur 32 bits : fixée, pour
/// qu'un manifeste construit hors de ce dépôt désigne la même entrée.
#[test]
fn the_entry_tag_is_fnv1a_32() {
    assert_eq!(entry_tag(""), 0x811C_9DC5);
    assert_eq!(entry_tag("a"), 0xE40C_292C);
    assert_eq!(entry_tag("foobar"), 0xBF9C_F968);
}

/// Un enregistrement binaire de genre 17 non canonique (cible ou octets
/// réservés non nuls) est refusé.
#[test]
fn a_boot_entry_record_is_read_strictly() {
    let mut b = Cap::BootEntry(7).encode();
    assert_eq!(Cap::decode(&b), Some(Cap::BootEntry(7)));
    b[1] = 1;
    assert_eq!(Cap::decode(&b), None);
    let mut b = Cap::BootEntry(7).encode();
    b[3] = 1;
    assert_eq!(Cap::decode(&b), None);
}

mod start_entry {
    use crate::start::{Grant, START_BYTES, StartBlock, StartError};
    use crate::{Cap, entry_tag};

    /// Le bloc de départ porte la longueur exacte d'une entrée donnée
    /// (`Grant::bytes`) ; `StartBlock::entry` la retrouve par son nom.
    /// Une longueur sur une autre capacité est refusée.
    #[test]
    fn the_start_block_carries_the_length_of_an_entry() {
        let firmware = Cap::BootEntry(entry_tag("firmware"));
        let block = StartBlock::with_grants(
            None,
            [Grant::at(Cap::Log, 2), Grant::entry(firmware, 3, 12_345)],
        )
        .unwrap();
        let mut b = [0u8; START_BYTES];
        let n = block.write(&mut b).unwrap();
        let read = StartBlock::read(&b[..n]).unwrap();
        assert_eq!(read, block);
        let g = read.entry("firmware").unwrap();
        assert_eq!((g.handle, g.bytes), (Some(3), 12_345));
        assert_eq!(read.entry("other"), None);
        assert_eq!(read.grants()[0].bytes, 0);

        // Une longueur sur le journal : bloc faux.
        let at = 40 + 12;
        b[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(StartBlock::read(&b[..n]), Err(StartError::BadCapabilities));
    }
}

/// `log-read` (0.31.0) : relire le journal du noyau. Capacité de départ
/// de la racine des journaux (10), forme binaire 18, refusée à la bande
/// `app`, jamais transmissible.
#[test]
fn log_read_is_a_privileged_reading_of_the_kernel_journal() {
    let text = BOOT.replace("caps = [endpoint:pong]", "caps = [log-read, endpoint:pong]");
    let m = build(&text).unwrap();
    let ping = m.services().iter().find(|s| s.name() == "ping").unwrap();
    assert_eq!(ping.caps()[0], Cap::LogRead);
    assert_eq!(Cap::LogRead.start_index(), Some(10));
    assert!(Cap::LogRead.privileged());
    assert!(!Cap::LogRead.transmissible());
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    assert_eq!(Cap::LogRead.encode()[0], 18);
    let give = BOOT.replace("caps = [endpoint:pong]", "caps = [log-read+give]");
    assert!(matches!(build(&give), Err(BuildError::BadValue { .. })));
    let app = BOOT.replace(
        "caps = [endpoint:pong]\nquota",
        "caps = [log-read]\npriority = app\nquota",
    );
    assert!(
        matches!(build(&app), Err(BuildError::PrivilegedForApp { .. })),
        "{app}"
    );
}

/// `stats` (0.32.0) : les statistiques du système en lecture seule.
/// Capacité de départ 14, forme binaire 19, refusée à la bande `app`,
/// jamais transmissible.
#[test]
fn stats_is_a_privileged_reading_of_the_whole_machine() {
    let text = BOOT.replace("caps = [endpoint:pong]", "caps = [stats, endpoint:pong]");
    let m = build(&text).unwrap();
    let ping = m.services().iter().find(|s| s.name() == "ping").unwrap();
    assert_eq!(ping.caps()[0], Cap::Stats);
    assert_eq!(Cap::Stats.start_index(), Some(14));
    assert!(Cap::Stats.privileged());
    assert!(!Cap::Stats.transmissible());
    let mut b = [0u8; MAX_BYTES];
    let n = m.write(&mut b).unwrap();
    assert_eq!(Manifest::read(&b[..n]), Ok(m));
    assert_eq!(Cap::Stats.encode()[0], 19);
    let give = BOOT.replace("caps = [endpoint:pong]", "caps = [stats+give]");
    assert!(matches!(build(&give), Err(BuildError::BadValue { .. })));
    let app = BOOT.replace(
        "caps = [endpoint:pong]\nquota",
        "caps = [stats]\npriority = app\nquota",
    );
    assert!(
        matches!(build(&app), Err(BuildError::PrivilegedForApp { .. })),
        "{app}"
    );
}

/// `peer:` chez un service visé par un `registry:` (0.37.0) : l'étiquette de
/// celui-ci est un masque de classes, qui peut valoir l'indice d'un autre
/// service. Refusé, quel que soit l'ordre des services.
#[test]
fn a_registry_server_cannot_name_a_peer_by_its_index() {
    let text = |driver: &str| {
        format!(
            "[system]\nreserve = 4M\n\n\
             [devmgr]\nsource = boot:d\ncaps = [receive, peer:driver]\nquota = 1M\nrestart = never\n\n\
             [driver]\nsource = boot:c\nafter = [devmgr]\ncaps = [{driver}]\nquota = 1M\nrestart = never\n"
        )
    };
    assert!(
        parse(&text("endpoint:devmgr"))
            .unwrap()
            .validate(None)
            .is_ok()
    );
    let err = parse(&text("registry:0x1"))
        .and_then(|m| m.validate(None))
        .expect_err("étiquettes ambiguës");
    assert_eq!(
        std::format!("{err}"),
        "service 0: peer index ambiguous with the class mask of a registry client"
    );
}
