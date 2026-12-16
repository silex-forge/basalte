//! Bloc de lancement : écriture, relecture, et tout bloc faux refusé sans
//! panique.

extern crate std;

use std::vec;
use std::vec::Vec;

use super::*;
use crate::start::{START_BYTES, StartBlock};

fn spec() -> LaunchSpec<'static> {
    LaunchSpec {
        args: &["child", "un", "deux trois", "é"],
        env: &[("LANG", "fr_FR.UTF-8"), ("VIDE", "")],
        cwd: "/data",
        named: &[("stdout", 2), ("fs", 5)],
    }
}

fn written(s: &LaunchSpec<'_>) -> Vec<u8> {
    let mut out = vec![0xAA; s.size().unwrap() + 16];
    let n = s.write(&mut out).unwrap();
    assert_eq!(n, s.size().unwrap());
    assert!(out[n..].iter().all(|b| *b == 0xAA), "rien au-delà");
    out.truncate(n);
    out
}

#[test]
fn a_block_is_read_back_as_written() {
    let b = written(&spec());
    let l = Launch::read(&b).unwrap();
    assert_eq!(
        l.args().collect::<Vec<_>>(),
        ["child", "un", "deux trois", "é"]
    );
    assert_eq!(
        l.env().collect::<Vec<_>>(),
        [("LANG", "fr_FR.UTF-8"), ("VIDE", "")]
    );
    assert_eq!(l.var("LANG"), Some("fr_FR.UTF-8"));
    assert_eq!(l.var("ABSENT"), None);
    assert_eq!(l.cwd(), "/data");
    assert_eq!(l.named().collect::<Vec<_>>(), [("stdout", 2), ("fs", 5)]);
    assert_eq!(l.handle("fs"), Some(5));
    assert_eq!(l.counts(), (4, 2, 2));
    // Un bloc vide est valide.
    let empty = written(&LaunchSpec::default());
    assert_eq!(empty.len(), HEADER_BYTES);
    let l = Launch::read(&empty).unwrap();
    assert_eq!(l.args().count() + l.env().count() + l.named().count(), 0);
    assert_eq!(Launch::EMPTY.args().count(), 0);
}

#[test]
fn the_writer_refuses_what_the_reader_would_refuse() {
    let many: Vec<&str> = vec!["a"; MAX_ARGS + 1];
    let big = "x".repeat(MAX_ARGS_BYTES + 1);
    let long_name = "n".repeat(NAME_MAX + 1);
    let cwd = "c".repeat(MAX_CWD_BYTES + 1);
    let cases: [(LaunchSpec<'_>, LaunchError); 11] = [
        (
            LaunchSpec {
                args: &many,
                ..spec()
            },
            LaunchError::TooManyArgs,
        ),
        (
            LaunchSpec {
                args: &[&big],
                ..spec()
            },
            LaunchError::BadArg,
        ),
        (
            LaunchSpec {
                env: &[("", "v")],
                ..spec()
            },
            LaunchError::BadVar,
        ),
        (
            LaunchSpec {
                env: &[("A=B", "v")],
                ..spec()
            },
            LaunchError::BadVar,
        ),
        (
            LaunchSpec {
                env: &[("A\0", "v")],
                ..spec()
            },
            LaunchError::BadVar,
        ),
        (
            LaunchSpec {
                cwd: &cwd,
                ..spec()
            },
            LaunchError::BadCwd,
        ),
        (
            LaunchSpec {
                named: &[("a", 1)],
                ..spec()
            },
            LaunchError::BadNamed,
        ),
        (
            LaunchSpec {
                named: &[("a", 2), ("b", 2)],
                ..spec()
            },
            LaunchError::BadNamed,
        ),
        (
            LaunchSpec {
                named: &[("a", 2), ("a", 3)],
                ..spec()
            },
            LaunchError::BadNamed,
        ),
        (
            LaunchSpec {
                named: &[(&long_name, 2)],
                ..spec()
            },
            LaunchError::BadNamed,
        ),
        (
            LaunchSpec {
                named: &[("é", 2)],
                ..spec()
            },
            LaunchError::BadNamed,
        ),
    ];
    for (s, e) in cases {
        assert_eq!(s.size(), Err(e));
        // Une page suffit : le refus vient avant toute écriture, et une
        // sortie plus grande rendrait l'essai trop long sous Miri.
        let mut out = vec![0xAA; 4096];
        assert_eq!(s.write(&mut out), Err(e));
        assert!(out.iter().all(|b| *b == 0xAA), "rien d'écrit");
    }
    let mut short = vec![0; spec().size().unwrap() - 1];
    assert_eq!(spec().write(&mut short), Err(LaunchError::Truncated));
    // Aux bornes : accepté.
    let full: Vec<&str> = vec![""; MAX_ARGS];
    let at = "y".repeat(MAX_ARGS_BYTES);
    for s in [
        LaunchSpec {
            args: &full,
            ..spec()
        },
        LaunchSpec {
            args: &[&at],
            ..spec()
        },
    ] {
        let b = written(&s);
        assert!(b.len() <= MAX_LAUNCH_BYTES);
        Launch::read(&b).unwrap();
    }
}

/// Le bloc de `spec()` avec l'octet `at` remplacé par `v`.
fn poked(at: usize, v: u8) -> Vec<u8> {
    let mut b = written(&spec());
    b[at] = v;
    b
}

fn set_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

#[test]
fn a_hostile_block_is_refused_without_panic() {
    let good = written(&spec());
    assert_eq!(Launch::read(&good[..7]), Err(LaunchError::Truncated));
    assert_eq!(Launch::read(&poked(0, b'X')), Err(LaunchError::BadMagic));
    assert_eq!(Launch::read(&poked(8, 9)), Err(LaunchError::BadVersion));
    // Longueur : plus que les octets, sous l'en-tête, au-delà du plafond.
    for len in [good.len() as u32 + 1, 3, u32::MAX] {
        let mut b = good.clone();
        set_u32(&mut b, 12, len);
        assert_eq!(Launch::read(&b), Err(LaunchError::BadLength), "{len}");
    }
    // Nombres hostiles.
    let mut b = good.clone();
    set_u32(&mut b, 16, MAX_ARGS as u32 + 1);
    assert_eq!(Launch::read(&b), Err(LaunchError::TooManyArgs));
    let mut b = good.clone();
    set_u32(&mut b, 16, 5);
    assert!(Launch::read(&b).is_err());
    let mut b = good.clone();
    set_u32(&mut b, 20, u32::MAX);
    assert_eq!(Launch::read(&b), Err(LaunchError::TooManyVars));
    let mut b = good.clone();
    set_u32(&mut b, 24, MAX_NAMED as u32 + 1);
    assert_eq!(Launch::read(&b), Err(LaunchError::BadNamed));
    let mut b = good.clone();
    set_u32(&mut b, 28, MAX_CWD_BYTES as u32 + 1);
    assert_eq!(Launch::read(&b), Err(LaunchError::BadCwd));
    // Longueur d'un argument qui dépasse le bloc.
    let mut b = good.clone();
    set_u32(&mut b, HEADER_BYTES, u32::MAX);
    assert_eq!(Launch::read(&b), Err(LaunchError::BadArg));
    // UTF-8 invalide dans un argument (« child » → 0xFF).
    assert_eq!(
        Launch::read(&poked(HEADER_BYTES + 4, 0xFF)),
        Err(LaunchError::BadArg)
    );
    // Clé avec « = » : « LANG » → « L=NG ».
    let key_at = good.windows(4).position(|w| w == b"LANG").unwrap();
    assert_eq!(
        Launch::read(&poked(key_at + 1, b'=')),
        Err(LaunchError::BadVar)
    );
    // Poignée nommée 1 (lui-même), puis la même poignée deux fois.
    let n = good.len();
    let mut b = good.clone();
    set_u32(&mut b, n - 4, 1);
    assert_eq!(Launch::read(&b), Err(LaunchError::BadNamed));
    let mut b = good.clone();
    set_u32(&mut b, n - 4, 2);
    assert_eq!(Launch::read(&b), Err(LaunchError::BadNamed));
    // Octets en trop après la dernière entrée.
    let mut b = good.clone();
    b.push(0);
    set_u32(&mut b, 12, good.len() as u32 + 1);
    assert_eq!(Launch::read(&b), Err(LaunchError::Trailing));
    // Toutes les troncatures : refusées, jamais de panique.
    for cut in 0..good.len() {
        let mut b = good[..cut].to_vec();
        if cut >= 16 {
            set_u32(&mut b, 12, cut as u32);
        }
        assert!(Launch::read(&b).is_err(), "{cut}");
    }
}

#[test]
fn the_mark_sits_in_the_start_page_beyond_what_version_2_readers_see() {
    const { assert!(LAUNCH_MARK_AT >= START_BYTES) };
    let mut page = vec![0u8; 4096];
    StartBlock::new(None).write(&mut page).unwrap();
    assert_eq!(read_mark(&page), Ok(None), "sans marque : pas de bloc");
    write_mark(&mut page, 300).unwrap();
    assert_eq!(read_mark(&page), Ok(Some(300)));
    // Un lecteur du bloc de départ version 2 ne voit pas la marque.
    assert_eq!(StartBlock::read(&page), Ok(StartBlock::new(None)));
    let mut bad = page.clone();
    bad[LAUNCH_MARK_AT] = b'X';
    assert_eq!(read_mark(&bad), Err(LaunchError::BadMagic));
    let mut bad = page.clone();
    bad[LAUNCH_MARK_AT + 8] = 2;
    assert_eq!(read_mark(&bad), Err(LaunchError::BadVersion));
    for len in [0, HEADER_BYTES - 1, MAX_LAUNCH_BYTES + 1] {
        let mut bad = page.clone();
        write_mark(&mut bad, len).unwrap();
        assert_eq!(read_mark(&bad), Err(LaunchError::BadLength), "{len}");
    }
    assert_eq!(
        read_mark(&page[..LAUNCH_MARK_AT + 4]),
        Err(LaunchError::Truncated)
    );
    assert_eq!(
        launch_block_address(0x1000_0000),
        start_block_address(0x1000_0000) + 8192
    );
}

const NS: Namespace<'static> = Namespace {
    inherit: true,
    entries: &[("/data", 6), ("/", 7), ("/src/silex é", 8)],
};

fn written_in(s: &LaunchSpec<'_>, ns: &Namespace<'_>) -> Vec<u8> {
    let mut out = vec![0xAA; s.size_in(ns).unwrap() + 16];
    let n = s.write_in(ns, &mut out).unwrap();
    assert!(out[n..].iter().all(|b| *b == 0xAA), "rien au-delà");
    out.truncate(n);
    out
}

/// A4 (0.13.0) : l'espace de noms fait un bloc de version 2 ; sans lui le
/// bloc reste en version 1, octet pour octet celui de 0.12.0.
#[test]
fn a_namespace_makes_a_version_2_block_and_reads_back() {
    let b = written_in(&spec(), &NS);
    assert_eq!(b[8..12], LAUNCH_VERSION_NAMESPACE.to_le_bytes());
    let l = Launch::read(&b).unwrap();
    assert_eq!(l.namespace().collect::<Vec<_>>(), NS.entries);
    assert!(l.inherits());
    assert_eq!(l.args().count(), 4);
    assert_eq!(l.handle("fs"), Some(5));
    let closed = written_in(
        &spec(),
        &Namespace {
            inherit: false,
            ..NS
        },
    );
    assert!(!Launch::read(&closed).unwrap().inherits());
    // Héritable sans entrée : version 2 aussi.
    let only_flag = written_in(
        &spec(),
        &Namespace {
            inherit: true,
            entries: &[],
        },
    );
    assert!(Launch::read(&only_flag).unwrap().inherits());
    let v1 = written_in(&spec(), &Namespace::NONE);
    assert_eq!(v1, written(&spec()));
    assert_eq!(v1[8..12], LAUNCH_VERSION.to_le_bytes());
    let l = Launch::read(&v1).unwrap();
    assert_eq!((l.namespace().count(), l.inherits()), (0, false));
}

#[test]
fn the_writer_refuses_a_bad_namespace() {
    for entries in [
        &[("data", 6)][..],
        &[("/data/", 6)],
        &[("//data", 6)],
        &[("/a/./b", 6)],
        &[("/a/../b", 6)],
        &[("/a\0", 6)],
        &[("", 6)],
        &[("/data", 1)],
        &[("/data", 6), ("/data", 7)],
        &[("/data", 6), ("/src", 6)],
    ] {
        let ns = Namespace {
            inherit: false,
            entries,
        };
        assert_eq!(
            spec().size_in(&ns),
            Err(LaunchError::BadNamespace),
            "{entries:?}"
        );
        let mut out = vec![0xAA; 4096];
        assert_eq!(
            spec().write_in(&ns, &mut out),
            Err(LaunchError::BadNamespace)
        );
        assert!(out.iter().all(|b| *b == 0xAA), "rien d'écrit");
    }
    let long = std::format!("/{}", "p".repeat(MAX_PREFIX_BYTES));
    let entries = [(long.as_str(), 6)];
    let ns = Namespace {
        inherit: false,
        entries: &entries,
    };
    assert_eq!(spec().size_in(&ns), Err(LaunchError::BadNamespace));
    let many: Vec<(std::string::String, u32)> = (0..=MAX_NAMESPACE)
        .map(|i| (std::format!("/n{i}"), 2 + i as u32))
        .collect();
    let refs: Vec<(&str, u32)> = many.iter().map(|(p, h)| (p.as_str(), *h)).collect();
    let ns = Namespace {
        inherit: false,
        entries: &refs,
    };
    assert_eq!(spec().size_in(&ns), Err(LaunchError::BadNamespace));
    let ns = Namespace {
        inherit: false,
        entries: &refs[..MAX_NAMESPACE],
    };
    let b = written_in(&spec(), &ns);
    assert!(b.len() <= MAX_LAUNCH_BYTES);
    assert_eq!(Launch::read(&b).unwrap().namespace().count(), MAX_NAMESPACE);
}

#[test]
fn a_hostile_namespace_is_refused_without_panic() {
    let good = written_in(&spec(), &NS);
    let v1_len = written(&spec()).len();
    // Drapeau inconnu, nombre au-delà de la borne.
    for (at, v) in [
        (v1_len, 2),
        (v1_len, 0x8000_0001),
        (v1_len + 4, MAX_NAMESPACE as u32 + 1),
    ] {
        let mut b = good.clone();
        set_u32(&mut b, at, v);
        assert_eq!(Launch::read(&b), Err(LaunchError::BadNamespace), "{at} {v}");
    }
    // Préfixe « /data » (le dernier : le dossier courant est le même) →
    // « /d.ta » permis, « /dat/ » refusé, « .data » refusé.
    let p = good.windows(5).rposition(|w| w == b"/data").unwrap();
    let poke = |at: usize, v: u8| {
        let mut b = good.clone();
        b[at] = v;
        Launch::read(&b).map(|_| ())
    };
    assert_eq!(poke(p + 2, b'.'), Ok(()));
    assert_eq!(poke(p + 4, b'/'), Err(LaunchError::BadNamespace));
    assert_eq!(poke(p, b'.'), Err(LaunchError::BadNamespace));
    assert_eq!(poke(p + 1, 0xFF), Err(LaunchError::BadNamespace));
    // Dernière poignée : 1, puis celle d'une autre entrée.
    let n = good.len();
    for h in [1, 6] {
        let mut b = good.clone();
        set_u32(&mut b, n - 4, h);
        assert_eq!(Launch::read(&b), Err(LaunchError::BadNamespace), "{h}");
    }
    // Un bloc de version 1 avec une section d'espace de noms : octets de trop.
    let mut b = good.clone();
    set_u32(&mut b, 8, LAUNCH_VERSION);
    assert_eq!(Launch::read(&b), Err(LaunchError::Trailing));
    // Toutes les troncatures de la section.
    for cut in v1_len..good.len() {
        let mut b = good[..cut].to_vec();
        set_u32(&mut b, 12, cut as u32);
        assert!(Launch::read(&b).is_err(), "{cut}");
    }
}
