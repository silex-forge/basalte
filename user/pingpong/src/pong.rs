//! `pong` (jalon 1.7) : serveur de `ping`. Il reçoit sur son `Endpoint`
//! (indice 2, `RECEIVE` seul, donné par `init`), répond la valeur reçue
//! plus un, et **plante juste après sa première réponse** quand il n'a
//! jamais été relancé (mot de départ : zéro relance) ; relancé une fois,
//! il **sort avec le code 7** après sa première réponse ; relancé deux
//! fois, il répond une fois puis **sort avec le code définitif** (3) :
//! `init` ne le relance plus. Il plante en écrivant dans ses propres
//! relocalisations, qu'`init` a remises en lecture seule : si l'écriture
//! passe, il le dit (`FAILED`). Avec `restart-limit`, il plante à chaque démarrage,
//! avant de recevoir.
#![no_std]
#![no_main]

#[cfg(feature = "supervisor-death")]
mod supervisor;

use basalte_manifest::{EXIT_DEFINITIVE, StartWord};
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

/// Code de sortie du `pong` relancé une fois : non nul, `init` le relance.
const EXIT_CODE: u64 = 7;

/// Cible de [`RELOCATED`] : son adresse n'est connue qu'au chargement.
static TARGET: u8 = 0;

/// Un pointeur à reloger : l'éditeur de liens le range dans la partie des
/// données qu'`init` remet en lecture seule une fois les relocalisations
/// appliquées (`PT_GNU_RELRO`).
#[used]
static RELOCATED: [&u8; 1] = [&TARGET];

/// Faute voulue : écriture dans [`RELOCATED`], en lecture seule depuis le
/// chargement. Si elle passe, `init` a oublié de reprotéger : dit, et
/// sortie en échec.
fn crash() -> ! {
    let relocated = (&raw const RELOCATED).cast_mut().cast::<u64>();
    // SAFETY: aucune : la page est en lecture seule, l'écriture faute et
    // le noyau tue le processus (c'est le but). Si elle ne faute pas, rien
    // ne relit `RELOCATED` : le processus sort aussitôt.
    unsafe { relocated.write_volatile(0) };
    say(b"pong: FAILED (wrote into its read-only relocations)\n");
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
    #[cfg(feature = "supervisor-death")]
    if supervisor::probe(start.restarts).is_err() {
        say(b"supervisor: FAILED (child or IRQ)\n");
        process_exit(1);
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
        if served == 1 {
            match start.restarts {
                0 => crash(),
                1 => process_exit(EXIT_CODE),
                // Sortie définitive (E7) : `init` ne relance pas.
                _ => process_exit(EXIT_DEFINITIVE),
            }
        }
    }
}
