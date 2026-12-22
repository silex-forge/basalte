//! Sonde du scénario `log-read` (0.31.0, demande du Terminal de Jaspe) :
//! un service qui déclare `log-read` relit le journal du noyau par
//! `log_read`, curseur tenu par lui.
//!
//! 1. La capacité est la racine des journaux avec `READ` seul : elle ne
//!    crée ni n'écrit aucun journal.
//! 2. Depuis le curseur 0, il retrouve les lignes du démarrage et la
//!    sienne, écrite par son journal de service ; au bout, une lecture ne
//!    rend rien sans attendre, et le curseur ne bouge pas.
//! 3. Une ligne écrite ensuite est lue seule, à partir du curseur ; un
//!    second curseur lit la même fin sans gêner le premier.
//! 4. Après plus de 64 Kio écrits, une lecture depuis le curseur 0 dit
//!    combien d'octets ont été perdus et reprend au plus ancien gardé.
//! 5. Un curseur au-delà de ce qui a été écrit est refusé.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::{Cap, StartWord, start_block};
use basalte_sys::{
    Error, Rights, clock_now, debug_write, handle_info, log_create, log_read, log_write,
    notification_create, process_exit, wait,
};

#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: log-reader";

/// Taille du journal du noyau (`basalte_boot_info::dmesg::TEXT_BYTES`).
const JOURNAL_BYTES: u64 = 65_472;

fn say(line: &[u8]) {
    if debug_write(line).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"log-reader: FAILED (");
    say(why);
    say(b")\n");
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

/// Lit tout le journal depuis `cursor`, rend le curseur de la fin et les
/// octets perdus ; `found` reçoit vrai pour chaque motif vu (une fenêtre
/// glissante garde la fin du morceau précédent : un motif à cheval sur
/// deux lectures est vu).
fn read_all(
    h: u64,
    buffer: u64,
    mut cursor: u64,
    wanted: &[&[u8]],
    found: &mut [bool],
) -> (u64, u64) {
    let mut window = [0u8; 512];
    let mut kept = 0usize;
    let mut lost = 0;
    loop {
        let got = log_read(h, cursor).unwrap_or_else(|_| fail(b"log_read"));
        lost += got.lost;
        if got.len == 0 {
            check(got.next == cursor, b"cursor moved at the end");
            return (cursor, lost);
        }
        check(
            got.len <= 256 && got.next == cursor + got.lost + got.len,
            b"cursor arithmetic",
        );
        // SAFETY: tampon de messages de ce fil, `got.len` octets écrits
        // par le noyau à son début.
        let chunk = unsafe { core::slice::from_raw_parts(buffer as *const u8, got.len as usize) };
        window[kept..kept + chunk.len()].copy_from_slice(chunk);
        let filled = kept + chunk.len();
        for (w, f) in wanted.iter().zip(found.iter_mut()) {
            *f |= window[..filled].windows(w.len()).any(|x| x == *w);
        }
        kept = filled.min(255);
        window.copy_within(filled - kept..filled, 0);
        cursor = got.next;
    }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    let buffer = StartWord::decode(word).messages;
    // SAFETY: service lancé par `init`, `word` est son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block"));
    let h = u64::from(
        block
            .handle(Cap::LogRead)
            .unwrap_or_else(|| fail(b"log-read")),
    );
    let log = u64::from(block.handle(Cap::Log).unwrap_or_else(|| fail(b"log")));

    // 0. Le service sans `log-read` a dit son refus : lu ici même, par
    // le journal (rappelé toutes les 10 ms, cinq secondes au plus), ce
    // qui ordonne aussi la sortie du scénario.
    let nap = notification_create().unwrap_or_else(|_| fail(b"notification"));
    let mut blind = [false];
    for _ in 0..500 {
        read_all(
            h,
            buffer,
            0,
            &[b"log-blind: no handle reads the kernel journal"],
            &mut blind,
        );
        if blind[0] {
            break;
        }
        let now = clock_now(0).unwrap_or_else(|_| fail(b"clock"));
        let _ = wait(nap, now + 10_000_000);
    }
    check(blind[0], b"log-blind never said its line");

    // 1. `READ` seul.
    let info = handle_info(h, 0).unwrap_or_else(|_| fail(b"handle_info"));
    check(
        Rights::from_bits(info.word >> 8 & 0xFFFF) == Some(Rights::READ),
        b"rights",
    );
    check(
        log_create(h, b"intrus") == Err(Error::AccessDenied),
        b"log_create",
    );
    check(log_write(h, b"x") == Err(Error::AccessDenied), b"log_write");
    say(b"log-reader: READ only, creates and writes nothing\n");

    // 2. Le démarrage et sa propre ligne, puis rien sans attendre.
    check(log_write(log, b"marker 7f3a").is_ok(), b"own line");
    let mut found = [false; 3];
    let (end, _) = read_all(
        h,
        buffer,
        0,
        &[b"init: started", b"log-reader: marker 7f3a", b"silex "],
        &mut found,
    );
    check(found == [true; 3], b"boot lines or own line not read");
    // `read_all` s'arrête sur une lecture vide : rien n'a attendu.
    say(b"log-reader: boot lines and its own line read from cursor 0, nothing more without waiting\n");

    // 3. La suite à partir du curseur ; un second curseur ne gêne pas le
    // premier (d'autres lignes peuvent s'intercaler : `log-blind` tourne).
    say(b"log-reader: one more line\n");
    let mut seen = [false];
    let (next, lost) = read_all(h, buffer, end, &[b"log-reader: one more line\n"], &mut seen);
    check(seen[0] && lost == 0 && next > end, b"next line");
    let tail = log_read(h, next - 5).unwrap_or_else(|_| fail(b"second cursor"));
    check(
        tail.len >= 5 && tail.next >= next && tail.lost == 0,
        b"second cursor",
    );
    let again = log_read(h, next - 5).unwrap_or_else(|_| fail(b"second cursor again"));
    check(again.len >= 5 && again.next >= next, b"second cursor again");
    say(b"log-reader: each cursor its own, the next line read from the cursor\n");

    // 4. Plus que le journal ne tient : les octets perdus sont dits.
    let line = [b'.'; 99];
    let mut written = 0;
    while written < JOURNAL_BYTES + 4096 {
        say(&line);
        say(b"\n");
        written += 100;
    }
    let mut none = [false; 0];
    let (_, lost) = read_all(h, buffer, 0, &[], &mut none);
    check(lost > 0, b"nothing lost after 64 KiB");
    say(b"log-reader: overwritten bytes reported as lost, reading resumes at the oldest kept\n");

    // 5. Au-delà de l'écrit.
    check(
        log_read(h, u64::MAX) == Err(Error::InvalidArgument),
        b"cursor beyond the end",
    );
    say(b"log-reader: a cursor beyond the end refused\n");
    process_exit(0)
}
