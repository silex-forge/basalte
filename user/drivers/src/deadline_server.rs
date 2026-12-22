//! Serveur du scénario `call-deadline` (0.30.0, demande de l'audit de
//! l'assemblage) : un service lent. Étiquette 1 : il répond aussitôt, avec
//! le nombre d'appels reçus. Étiquette 2 : il garde l'appel sans répondre
//! et cesse de recevoir pendant [`STALL_MS`] (une seconde, large devant les échéances du client même sur un hôte chargé) ; l'appelant, à échéance, est
//! parti entre-temps. Sa réponse tardive doit être refusée (`BadState`,
//! comme pour un appelant mort) sans que rien ne casse pour lui : il
//! reprend ses réceptions, et ne reçoit jamais l'appel échu resté en file.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::{
    Error, clock_now, debug_write, message_info, notification_create, process_exit, receive, reply,
    wait,
};

#[used]
static TEST_BUILD: [u8; 35] = *b"BASALTE-TEST-BUILD: deadline-server";

/// Son point de réception : première capacité déclarée.
const ENDPOINT: u64 = 2;
/// Temps pendant lequel il garde l'appel d'étiquette 2 sans recevoir.
const STALL_MS: u64 = 1000;
const MS: u64 = 1_000_000;

fn say(line: &[u8]) {
    if debug_write(line).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"deadline-server: FAILED (");
    say(why);
    say(b")\n");
    process_exit(1)
}

fn label(info: u64) -> u64 {
    info >> 16 & 0xFFFF_FFFF
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_word: u64) -> ! {
    let nap = notification_create().unwrap_or_else(|_| fail(b"notification"));
    let mut seen = 0u64;
    let mut sequence = [0u64; 8];
    loop {
        let m = receive(ENDPOINT, u64::MAX).unwrap_or_else(|_| fail(b"receive"));
        if seen < sequence.len() as u64 {
            sequence[seen as usize] = m.words[0];
        }
        seen += 1;
        match label(m.info) {
            1 => {
                // Le numéro de chaque appel reçu, dans l'ordre : l'appel
                // échu en file n'y est pas.
                let mut packed = 0u64;
                for (i, s) in sequence.iter().take(seen.min(8) as usize).enumerate() {
                    packed |= (s & 0xFF) << (8 * i);
                }
                if reply(message_info(0, 0, 0, false), [seen, packed, 0, 0]).is_err() {
                    fail(b"reply");
                }
            }
            2 => {
                let now = clock_now(0).unwrap_or_else(|_| fail(b"clock"));
                if wait(nap, now + STALL_MS * MS) != Err(Error::TimedOut) {
                    fail(b"stall");
                }
                match reply(message_info(0, 0, 0, false), [0; 4]) {
                    Err(Error::BadState) => {
                        say(b"deadline-server: late reply refused (BadState), still serving\n")
                    }
                    Ok(()) => fail(b"late reply delivered to a caller gone at its deadline"),
                    Err(_) => fail(b"late reply: not BadState"),
                }
            }
            _ => fail(b"label"),
        }
    }
}
