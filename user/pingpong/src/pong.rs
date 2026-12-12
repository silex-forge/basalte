//! `pong` (jalon 1.7) : serveur de `ping`. Il reçoit sur son `Endpoint`
//! (indice 2, `RECEIVE` seul, donné par `init`), répond la valeur reçue
//! plus un, et **plante juste après sa première réponse** quand il n'a
//! jamais été relancé (mot de départ : zéro relance) ; relancé, il sert
//! pour toujours. Avec `restart-limit`, il plante à chaque démarrage,
//! avant de recevoir.
#![no_std]
#![no_main]

use basalte_manifest::StartWord;
use basalte_sys::{debug_write, message_info, process_exit, receive, reply};

/// Marque d'un programme de test (`xtask`, `TEST_BUILD_MARKER`).
#[used]
static TEST_BUILD: [u8; 24] = *b"BASALTE-TEST-BUILD: pong";

/// Poignée `RECEIVE` de son `Endpoint` : première capacité.
const ENDPOINT: u64 = 2;

fn say(line: &[u8]) {
    if debug_write(line).is_err() {
        process_exit(1);
    }
}

/// Écrit `n` en décimal dans `buf` à partir de `at` ; rend la fin.
fn push_number(buf: &mut [u8], mut at: usize, n: u64) -> usize {
    let mut digits = [0u8; 20];
    let mut len = 0;
    let mut rest = n;
    loop {
        digits[len] = b'0' + (rest % 10) as u8;
        len += 1;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    while len > 0 && at < buf.len() {
        len -= 1;
        buf[at] = digits[len];
        at += 1;
    }
    at
}

/// Écrit chaque texte suivi de son nombre, puis `end`.
fn say_numbers(parts: &[(&[u8], u64)], end: &[u8]) {
    let mut buf = [0u8; 96];
    let mut at = 0;
    for (text, n) in parts {
        buf[at..at + text.len()].copy_from_slice(text);
        at = push_number(&mut buf, at + text.len(), *n);
    }
    buf[at..at + end.len()].copy_from_slice(end);
    say(&buf[..at + end.len()]);
}

/// Faute voulue : écriture à l'adresse 8, jamais projetée.
fn crash() -> ! {
    // SAFETY: aucune : l'écriture faute, le noyau tue le processus
    // (c'est le but) ; rien ne s'exécute après.
    unsafe { core::ptr::without_provenance_mut::<u64>(8).write_volatile(0) };
    process_exit(1)
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    let start = StartWord::decode(word);
    if start.restarts > 0 {
        say_numbers(&[(b"pong: started (restart ", start.restarts)], b")\n");
    }
    if cfg!(feature = "restart-limit") {
        crash()
    }
    let mut served = 0u64;
    loop {
        let Ok(message) = receive(ENDPOINT, u64::MAX) else {
            say(b"pong: FAILED (receive)\n");
            process_exit(1)
        };
        let value = message.words[0];
        say_numbers(
            &[(b"pong: received ", value), (b", replying ", value + 1)],
            b"\n",
        );
        if reply(message_info(0, 0, 0, false), [value + 1, 0, 0, 0]).is_err() {
            say(b"pong: FAILED (reply)\n");
            process_exit(1)
        }
        served += 1;
        if start.restarts == 0 && served == 1 {
            crash()
        }
    }
}
