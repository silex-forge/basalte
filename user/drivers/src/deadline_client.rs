//! Client du scénario `call-deadline` (0.30.0, demande de l'audit de
//! l'assemblage) : un appel à échéance (`basalte_sys::call_until`) rend
//! `TimedOut` quand le serveur tarde, que l'appel attende sa réponse ou
//! soit encore en file, sans rien casser chez le serveur.
//!
//! 1. Appel n° 1 servi à temps : la réponse arrive, aucune échéance ne
//!    tombe ensuite.
//! 2. Appel n° 2, que le serveur garde une seconde : `TimedOut` à 100 ms, pas
//!    avant.
//! 3. Appel n° 3 pendant que le serveur ne reçoit plus : il reste en file,
//!    `TimedOut` à 50 ms.
//! 4. Appel n° 4 sans échéance : servi ; le serveur a reçu les appels 1, 2
//!    et 4, jamais le 3.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::StartWord;
use basalte_sys::{
    Error, call, call_until, clock_now, debug_write, message_info, notification_create,
    process_exit, wait,
};

#[used]
static TEST_BUILD: [u8; 35] = *b"BASALTE-TEST-BUILD: deadline-client";

/// Poignée `SEND` vers le serveur : première capacité déclarée.
const SERVER: u64 = 2;
const MS: u64 = 1_000_000;

fn say(line: &[u8]) {
    if debug_write(line).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"deadline-client: FAILED (");
    say(why);
    say(b")\n");
    process_exit(1)
}

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"clock"))
}

fn decimal(mut n: u64, digits: &mut [u8; 20]) -> &[u8] {
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return &digits[at..];
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    let buffer = StartWord::decode(word).messages;
    let info = |label: u32| message_info(0, 0, label, false);
    let timed = |label: u32, number: u64, after_ms: u64| {
        let deadline = now() + after_ms * MS;
        // SAFETY: `buffer` est le tampon de messages de ce fil, que
        // désigne son mot de départ.
        unsafe { call_until(buffer, SERVER, info(label), [number, 0, 0, 0], deadline) }
    };

    // 1. Servi à temps ; l'échéance passée, rien ne tombe.
    match timed(1, 1, 1000) {
        Ok(m) if m.words[0] == 1 => {}
        _ => fail(b"call 1 not answered in time"),
    }
    let nap = notification_create().unwrap_or_else(|_| fail(b"notification"));
    let _ = wait(nap, now() + 20 * MS);
    say(b"deadline-client: answered before its deadline, nothing fell after\n");

    // 2. Gardé par le serveur : `TimedOut` à l'échéance, pas avant.
    let start = now();
    if timed(2, 2, 100) != Err(Error::TimedOut) {
        fail(b"call 2 not timed out");
    }
    let elapsed = now() - start;
    if elapsed < 100 * MS {
        fail(b"call 2 timed out early");
    }
    let mut digits = [0u8; 20];
    say(b"deadline-client: timed out awaiting its reply after ");
    say(decimal(elapsed / MS, &mut digits));
    say(b" ms (deadline 100 ms)\n");

    // 3. Le serveur ne reçoit plus : l'appel reste en file, puis sort.
    let start = now();
    if timed(1, 3, 50) != Err(Error::TimedOut) {
        fail(b"call 3 not timed out");
    }
    if now() - start < 50 * MS {
        fail(b"call 3 timed out early");
    }
    say(b"deadline-client: timed out in the queue (deadline 50 ms)\n");

    // 4. Sans échéance : servi ; le serveur n'a jamais reçu l'appel 3.
    match call(SERVER, info(1), [4, 0, 0, 0]) {
        Ok(m) if m.words[0] == 3 && m.words[1] == 0x04_02_01 => {}
        Ok(_) => fail(b"server saw calls other than 1, 2 and 4"),
        Err(_) => fail(b"call 4"),
    }
    say(b"deadline-client: server still serving, never received the expired call\n");
    process_exit(0)
}
