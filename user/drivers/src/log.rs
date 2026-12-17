//! Sonde du journal de service (scénario `service-log`), lancée sur un
//! noyau livré : aucun appel de développement, la seule voie vers le
//! journal du noyau est la capacité `log` du manifeste.
//!
//! Un échec s'écrit par le journal lui-même (`log-probe: FAILED …`), puis
//! la sonde sort en erreur : `init` arrête le système.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::{Cap, start_block};
use basalte_sys::{
    Error, INIT_LOG_ROOT, LOG_BURST_BYTES, LOG_BYTES_PER_SECOND, LOG_LINE_COST, LOG_LINE_MAX,
    ObjectType, Rights, clock_now, debug_write, handle_close, handle_duplicate, handle_info,
    info_word, log_create, log_write, notification_create, process_create, process_exit,
    process_grant, wait,
};

#[used]
static TEST_BUILD: [u8; 29] = *b"BASALTE-TEST-BUILD: log-probe";

/// Lignes de la rafale : la plus longue ligne permise, à son coût.
const BURST_LINES: u64 = LOG_BURST_BYTES / (LOG_LINE_MAX + LOG_LINE_COST);
/// Refus d'affilée laissés au compte du journal avant le silence.
const REFUSED: u64 = 5;

fn fail(log: u64, why: &[u8]) -> ! {
    let mut line = [0u8; 64];
    let head = b"FAILED ";
    line[..head.len()].copy_from_slice(head);
    let n = why.len().min(line.len() - head.len());
    line[head.len()..head.len() + n].copy_from_slice(&why[..n]);
    let _ = log_write(log, &line[..head.len() + n]);
    process_exit(1)
}

/// Attend `ns` sans rien écrire.
fn sleep(log: u64, ns: u64) {
    let n = notification_create().unwrap_or_else(|_| fail(log, b"notification"));
    let now = clock_now(0).unwrap_or_else(|_| fail(log, b"clock"));
    let _ = wait(n, now + ns);
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: ce processus est un service lancé par `init` (manifeste
    // `log-probe.silex`), `word` est son mot de départ.
    let Ok(block) = (unsafe { start_block(word) }) else {
        process_exit(2)
    };
    let Some(log) = block.handle(Cap::Log).map(u64::from) else {
        process_exit(3)
    };
    let check = |ok: bool, why: &[u8]| {
        if !ok {
            fail(log, why);
        }
    };

    // Noyau livré : l'appel de développement n'existe pas, le journal si.
    check(
        debug_write(b"log-probe: by debug_write\n").is_err(),
        b"debug_write present",
    );
    check(
        log_write(log, b"ready, no debug_write in this kernel").is_ok(),
        b"first line",
    );

    // La poignée : un journal, `WRITE` seul ; elle ne crée pas d'autre
    // journal, la racine n'est pas chez le service, un double n'ajoute
    // aucun droit.
    let info = handle_info(log, 0).unwrap_or_else(|_| fail(log, b"handle"));
    check(
        info.word == info_word(ObjectType::Log, Rights::WRITE, false),
        b"object type or rights",
    );
    check(
        log_create(log, b"other") == Err(Error::AccessDenied),
        b"log from a log",
    );
    check(
        log_create(u64::from(INIT_LOG_ROOT), b"other").is_err(),
        b"root reachable",
    );
    check(
        handle_duplicate(
            log,
            u64::from((Rights::WRITE | Rights::MANAGE).bits()),
            0,
            0,
        )
        .is_err(),
        b"rights gained",
    );
    // A22 (0.13.0) : déclaré `log` sans `+give`, le journal ne passe à
    // aucun enfant (`process_grant` exige `DUPLICATE`).
    let child = process_create(16, 1, 0, 0).unwrap_or_else(|_| fail(log, b"child"));
    let given = process_grant(child, log, u64::from(Rights::WRITE.bits()));
    let _ = handle_close(child);
    check(
        given == Err(Error::AccessDenied),
        b"log given without +give",
    );
    check(
        log_write(log, b"log without +give, not given to a child").is_ok(),
        b"give line",
    );
    // Bornes d'une ligne.
    check(
        log_write(log, b"") == Err(Error::InvalidArgument),
        b"empty line",
    );
    check(
        log_write(log, &[b'x'; LOG_LINE_MAX as usize + 1]) == Err(Error::InvalidArgument),
        b"long line",
    );
    check(log_write(log + 1, b"elsewhere").is_err(), b"another handle");
    // Une ligne ne peut pas en imiter une autre : la fin de ligne au
    // milieu du texte devient `?`, celle de la fin est retirée.
    check(
        log_write(log, b"one line\nkernel: forged\n").is_ok(),
        b"forged line",
    );

    // Débit : la rafale passe, puis le journal refuse. Sans borne, la
    // boucle s'arrête d'elle-même et la sonde échoue.
    let line = [b'='; LOG_LINE_MAX as usize];
    let (mut accepted, mut refused, mut busy) = (0u64, 0u64, 0u64);
    let started = clock_now(0).unwrap_or_else(|_| fail(log, b"clock"));
    while refused < REFUSED {
        match log_write(log, &line) {
            Ok(()) => (accepted, refused) = (accepted + 1, 0),
            Err(Error::Busy) => (refused, busy) = (refused + 1, busy + 1),
            Err(_) => fail(log, b"flood error"),
        }
        if accepted > 4 * BURST_LINES {
            let mut text = *b"0000 refusals in 000000 ms";
            let lasted = clock_now(0).unwrap_or(started) - started;
            for (at, digits, mut value) in [(3, 4, busy), (22, 6, lasted / 1_000_000)] {
                for digit in text[at + 1 - digits..=at].iter_mut().rev() {
                    *digit = b'0' + (value % 10) as u8;
                    value /= 10;
                }
            }
            let _ = log_write(log, &text);
            // Le journal est regarni entre-temps : la ligne passe.
            sleep(log, 1_000_000_000);
            fail(log, b"no rate limit");
        }
    }
    // Les lignes d'avant ont entamé la rafale : au plus `BURST_LINES`,
    // et pas beaucoup moins. Le journal se regarnit pendant la rafale :
    // sur un hôte chargé, où elle dure, ce débit s'ajoute à la borne.
    let lasted = clock_now(0).unwrap_or_else(|_| fail(log, b"clock")) - started;
    let refilled = lasted * LOG_BYTES_PER_SECOND / 1_000_000_000 / (LOG_LINE_MAX + LOG_LINE_COST);
    check(
        (BURST_LINES - 4..=BURST_LINES + 4 + refilled).contains(&accepted),
        b"burst size",
    );
    // Après un silence, le journal reprend et dit ce qu'il a refusé.
    sleep(log, 400_000_000);
    check(
        log_write(log, b"flood over, writing again").is_ok(),
        b"line after the flood",
    );
    // Ce que la rafale a mesuré, pour lire un échec sur un hôte lent.
    let mut line = *b"burst of 0000 lines in 000000 ms, 0000 refilled";
    for (at, digits, mut value) in [
        (12, 4, accepted),
        (28, 6, lasted / 1_000_000),
        (37, 4, refilled),
    ] {
        for digit in line[at - digits + 1..=at].iter_mut().rev() {
            *digit = b'0' + (value % 10) as u8;
            value /= 10;
        }
    }
    check(log_write(log, &line).is_ok(), b"measure line");
    check(log_write(log, b"at rest").is_ok(), b"last line");
    let n = notification_create().unwrap_or_else(|_| fail(log, b"notification"));
    loop {
        let _ = wait(n, u64::MAX);
    }
}
