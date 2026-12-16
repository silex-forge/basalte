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
