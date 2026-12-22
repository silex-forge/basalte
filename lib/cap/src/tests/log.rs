use super::*;

use basalte_abi::{LOG_BURST_BYTES, LOG_BYTES_PER_SECOND, LOG_LINE_COST, LOG_LINE_MAX};

const LOG_ROOT: u64 = basalte_abi::INIT_LOG_ROOT as u64;
const SECOND: u64 = 1_000_000_000;

fn with_root() -> (Kernel<TestMachine>, ProcessRef) {
    let mut k = kernel(256);
    let root = k.root();
    k.install_log_root().unwrap();
    (k, root)
}

/// La racine ne s'écrit pas ; un journal porte le nom donné à sa création,
/// et seul un nom de service (minuscules, chiffres, tirets, 15 octets au
/// plus) est accepté : aucun nom ne peut imiter une autre ligne.
#[test]
fn a_log_is_created_from_the_root_with_a_service_name() {
    let (mut k, root) = with_root();
    assert_eq!(k.install_log_root(), Err(Error::Busy));
    assert_eq!(
        k.sys_log_write(&root, LOG_ROOT, 10, 0).map(|_| ()),
        Err(Error::AccessDenied)
    );
    let account = k.account(&root);
    for bad in [
        b"".as_slice(),
        b"sixteen-bytes-ab",
        b"Bureau",
        b"a b",
        b"a:b",
        b"a\nb",
        b"-a",
    ] {
        assert_eq!(
            k.sys_log_create(&root, LOG_ROOT, bad),
            Err(Error::InvalidArgument),
            "{bad:?}"
        );
    }
    assert_eq!(k.sys_log_create(&root, 1, b"bureau"), Err(Error::WrongType));
    assert_eq!(k.account(&root), account);
    let log = k.sys_log_create(&root, LOG_ROOT, b"bureau").unwrap();
    let line = k.sys_log_write(&root, log, 10, 0).unwrap();
    assert_eq!(line.name(), b"bureau");
    assert_eq!(line.dropped, 0);
    // Un journal n'en crée pas d'autre.
    assert_eq!(
        k.sys_log_create(&root, log, b"other"),
        Err(Error::AccessDenied)
    );
    let long = k
        .sys_log_create(&root, LOG_ROOT, b"fifteen-bytes-1")
        .unwrap();
    assert_eq!(
        k.sys_log_write(&root, long, 1, 0).unwrap().name(),
        b"fifteen-bytes-1"
    );
    k.sys_handle_close(&root, log).unwrap();
    k.sys_handle_close(&root, long).unwrap();
    assert_eq!(k.account(&root), account);
    check(&k, &[&root]);
}

/// Écrire demande `WRITE` ; une ligne vide ou trop longue est refusée sans
/// rien débiter.
#[test]
fn a_line_needs_the_write_right_and_a_bounded_length() {
    let (mut k, root) = with_root();
    let log = k.sys_log_create(&root, LOG_ROOT, b"bureau").unwrap();
    for len in [0, LOG_LINE_MAX + 1, u64::MAX] {
        assert_eq!(
            k.sys_log_write(&root, log, len, 0).map(|_| ()),
            Err(Error::InvalidArgument)
        );
    }
    let mute = k
        .sys_handle_duplicate(&root, log, u64::from(Rights::DUPLICATE.bits()), 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_log_write(&root, mute, 10, 0).map(|_| ()),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_log_write(&root, 1, 10, 0).map(|_| ()),
        Err(Error::WrongType)
    );
    assert!(k.sys_log_write(&root, log, LOG_LINE_MAX, 0).is_ok());
}

/// Débit borné : une rafale de `LOG_BURST_BYTES`, puis
/// `LOG_BYTES_PER_SECOND` ; chaque ligne coûte sa longueur et
/// `LOG_LINE_COST`. Une ligne refusée est comptée, et la suivante acceptée
/// dit combien l'ont été.
#[test]
fn a_log_is_bounded_in_rate_and_says_how_many_lines_it_dropped() {
    let (mut k, root) = with_root();
    let log = k.sys_log_create(&root, LOG_ROOT, b"bureau").unwrap();
    let start = 5 * SECOND;
    let cost = 100 + LOG_LINE_COST;
    let burst = LOG_BURST_BYTES / cost;
    for _ in 0..burst {
        assert_eq!(k.sys_log_write(&root, log, 100, start).unwrap().dropped, 0);
    }
    for _ in 0..3 {
        assert_eq!(
            k.sys_log_write(&root, log, 100, start).map(|_| ()),
            Err(Error::Busy)
        );
    }
    // Une seconde plus tard : le débit d'une seconde, pas la rafale.
    let later = start + SECOND;
    let line = k.sys_log_write(&root, log, 100, later).unwrap();
    assert_eq!(line.dropped, 3);
    let per_second = (LOG_BURST_BYTES % cost + LOG_BYTES_PER_SECOND) / cost;
    for _ in 1..per_second {
        assert_eq!(k.sys_log_write(&root, log, 100, later).unwrap().dropped, 0);
    }
    assert_eq!(
        k.sys_log_write(&root, log, 100, later).map(|_| ()),
        Err(Error::Busy)
    );
    // Un long silence ne donne jamais plus que la rafale.
    let much_later = later + 3600 * SECOND;
    assert_eq!(
        k.sys_log_write(&root, log, 100, much_later)
            .unwrap()
            .dropped,
        1
    );
    for _ in 1..burst {
        assert!(k.sys_log_write(&root, log, 100, much_later).is_ok());
    }
    assert_eq!(
        k.sys_log_write(&root, log, 100, much_later).map(|_| ()),
        Err(Error::Busy)
    );
}

/// Le débit est celui du journal, pas de la poignée : un double n'y gagne
/// rien, et un autre journal n'en souffre pas.
#[test]
fn the_rate_belongs_to_the_log_not_to_the_handle() {
    let (mut k, root) = with_root();
    let log = k.sys_log_create(&root, LOG_ROOT, b"noisy").unwrap();
    let quiet = k.sys_log_create(&root, LOG_ROOT, b"quiet").unwrap();
    let rights = u64::from((Rights::WRITE | Rights::DUPLICATE).bits());
    let twin = k.sys_handle_duplicate(&root, log, rights, 0, 0).unwrap();
    while k.sys_log_write(&root, log, LOG_LINE_MAX, 0).is_ok() {}
    assert_eq!(
        k.sys_log_write(&root, twin, LOG_LINE_MAX, 0).map(|_| ()),
        Err(Error::Busy)
    );
    assert_eq!(
        k.sys_log_write(&root, quiet, 10, 0).unwrap().name(),
        b"quiet"
    );
}

/// A23 (0.14.0) : un débit accordé à la création, entre le défaut et
/// `LOG_RATE_MAX` ; la rafale suit (deux secondes de débit). 0 vaut le
/// défaut ; au-dessus du plafond ou sous le défaut : refusé, rien de pris.
#[test]
fn a_log_rate_is_granted_at_creation_within_the_kernel_ceiling() {
    use basalte_abi::LOG_RATE_MAX;
    let (mut k, root) = with_root();
    let before = k.account(&root);
    for rate in [LOG_RATE_MAX + 1, LOG_BYTES_PER_SECOND - 1, 1, u64::MAX] {
        assert_eq!(
            k.sys_log_create_rate(&root, LOG_ROOT, b"essais", rate),
            Err(Error::InvalidArgument),
            "{rate}"
        );
    }
    assert_eq!(k.account(&root), before);
    let fast = k
        .sys_log_create_rate(&root, LOG_ROOT, b"essais", LOG_RATE_MAX)
        .unwrap();
    let default = k.sys_log_create_rate(&root, LOG_ROOT, b"autre", 0).unwrap();
    let start = 5 * SECOND;
    let cost = 100 + LOG_LINE_COST;
    let count = |k: &mut Kernel<TestMachine>, log: u64, at: u64| {
        let mut n = 0;
        while k.sys_log_write(&root, log, 100, at).is_ok() {
            n += 1;
        }
        n
    };
    assert_eq!(count(&mut k, fast, start), 2 * LOG_RATE_MAX / cost);
    assert_eq!(count(&mut k, default, start), LOG_BURST_BYTES / cost);
    // Une seconde plus tard : le débit accordé, et le défaut ailleurs.
    let later = start + SECOND;
    let fast_left = 2 * LOG_RATE_MAX % cost;
    assert_eq!(
        count(&mut k, fast, later),
        (fast_left + LOG_RATE_MAX) / cost
    );
    let default_left = LOG_BURST_BYTES % cost;
    assert_eq!(
        count(&mut k, default, later),
        (default_left + LOG_BYTES_PER_SECOND) / cost
    );
}

/// `log_read` (0.31.0) : le journal du noyau se relit par la racine des
/// journaux avec `READ` ; la copie qu'en donne `init` (`log-read`) n'a
/// que `READ` et ne crée aucun journal. Les octets rendus par le noyau
/// arrivent au début du tampon de messages. Un journal de service, une
/// racine sans `READ` ou un autre objet ne lisent rien ; sans tampon,
/// `BadState` ; un curseur au-delà de l'écrit, `InvalidArgument`. Rien
/// n'est débité.
#[test]
fn the_kernel_journal_is_read_through_the_root_with_read() {
    let (mut k, root) = with_root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let (t, frame) = super::messages::buffered(&mut k, &root, me);
    let bare = k.thread_new(&root, XSAVE).unwrap();
    let read = u64::from(Rights::READ.bits());
    let account = k.account(&root);
    let reader = k.sys_handle_duplicate(&root, LOG_ROOT, read, 0, 0).unwrap();
    let journal = |out: &mut [u8; 256]| {
        out[..9].copy_from_slice(b"kernel: x");
        Some((9, 109, 3))
    };
    assert_eq!(k.sys_log_read(&root, &t, reader, journal), Ok((9, 109, 3)));
    assert_eq!(
        k.r(frame + basalte_abi::BUFFER_DATA),
        u64::from_le_bytes(*b"kernel: ")
    );
    assert_eq!(k.r(frame + basalte_abi::BUFFER_DATA + 8), u64::from(b'x'));
    assert_eq!(
        k.sys_log_read(&root, &t, LOG_ROOT, journal),
        Ok((9, 109, 3))
    );
    assert_eq!(
        k.sys_log_read(&root, &t, reader, |_| None),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_log_create(&root, reader, b"intrus"),
        Err(Error::AccessDenied),
        "lire n'est pas créer"
    );
    assert_eq!(
        k.sys_log_read(&root, &bare, reader, journal),
        Err(Error::BadState)
    );
    let manage = u64::from(Rights::MANAGE.bits());
    let blind = k
        .sys_handle_duplicate(&root, LOG_ROOT, manage, 0, 0)
        .unwrap();
    let log = k.sys_log_create(&root, LOG_ROOT, b"bureau").unwrap();
    for (h, e) in [
        (blind, Error::AccessDenied),
        (log, Error::AccessDenied),
        (1, Error::WrongType),
        (0x7777, Error::InvalidHandle),
    ] {
        assert_eq!(
            k.sys_log_read(&root, &t, h, |_| panic!("rien n'est lu")),
            Err(e)
        );
    }
    for h in [reader, blind, log] {
        k.sys_handle_close(&root, h).unwrap();
    }
    assert_eq!(k.account(&root), account);
    k.thread_finished(t);
    k.thread_finished(bare);
    settle(&mut k);
    check(&k, &[&root]);
}
