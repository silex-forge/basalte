//! Sonde `wall-clock` (0.20.0, demande K4) : un même programme, lancé deux
//! fois. Avec la capacité de l'heure (poignée 2, manifeste `clock`), il lit
//! l'heure du démarrage (RTC lue par le chargeur), la règle au
//! 2030-01-01T00:00:00Z et vérifie la page et l'appel. Sans elle (bande
//! `app`, aucune capacité), il attend de voir 2030 par la page de
//! l'horloge et par `clock_now(1)`, puis constate que `clock_set` lui est
//! refusé.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::{
    Error, INIT_CLOCK, ObjectType, Rights, clock_monotonic, clock_now, clock_set, clock_utc,
    debug_write, handle_info, info_word, process_exit,
};

#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: wall-clock";

/// Poignée de la première capacité du manifeste.
const FIRST_CAP: u64 = 2;
const SECOND: u64 = 1_000_000_000;
/// 2030-01-01T00:00:00Z, en ns.
const Y2030: u64 = 1_893_456_000 * SECOND;
/// 2020-01-01T00:00:00Z : une RTC lue avant est fausse.
const Y2020: u64 = 1_577_836_800 * SECOND;
const PATIENCE_NS: u64 = 10 * SECOND;

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(who: &[u8], why: &[u8]) -> ! {
    say(who);
    say(b": FAILED ");
    say(why);
    say(b"\n");
    process_exit(1)
}

/// Heure par la page et par l'appel, lues l'une après l'autre : à moins
/// d'une seconde d'écart.
fn both(who: &[u8]) -> (u64, u64) {
    let page = clock_utc().unwrap_or_else(|_| fail(who, b"(no wall time in the page)"));
    let call = clock_now(1).unwrap_or_else(|_| fail(who, b"(no wall time from the call)"));
    if call < page || call - page > SECOND {
        fail(who, b"(page and call disagree)");
    }
    (page, call)
}

fn setter() -> ! {
    let who = b"clock-set";
    let (boot, _) = both(who);
    if boot < Y2020 {
        fail(who, b"(boot wall time before 2020)");
    }
    say(b"clock-set: boot wall time read from the RTC, page and call agree\n");
    if clock_set(FIRST_CAP, Y2030).is_err() {
        fail(who, b"(clock_set)");
    }
    let (page, call) = both(who);
    if page < Y2030 || call > Y2030 + SECOND {
        fail(who, b"(wall time not moved)");
    }
    // Une heure qui précéderait le démarrage : refusée, rien ne change.
    if clock_set(FIRST_CAP, 0) != Err(Error::InvalidArgument) || both(who).0 < Y2030 {
        fail(who, b"(time before the boot accepted)");
    }
    say(b"clock-set: wall time set to 2030-01-01T00:00:00Z\n");
    process_exit(0)
}

fn reader() -> ! {
    let who = b"clock-read";
    let end = clock_monotonic() + PATIENCE_NS;
    while clock_utc().unwrap_or(0) < Y2030 {
        if clock_monotonic() > end {
            fail(who, b"(2030 never seen)");
        }
        core::hint::spin_loop();
    }
    let (page, call) = both(who);
    if page < Y2030 || call < Y2030 {
        fail(who, b"(2030 not seen by both)");
    }
    say(b"clock-read: 2030 seen without a capability, from the page and from clock_now(1)\n");
    for h in [FIRST_CAP, u64::from(INIT_CLOCK)] {
        if clock_set(h, Y2020).is_ok() {
            fail(who, b"(clock_set accepted without the capability)");
        }
    }
    if both(who).0 < Y2030 {
        fail(who, b"(wall time moved back)");
    }
    say(b"clock-read: clock_set refused without the capability\n");
    process_exit(0)
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_: u64) -> ! {
    let clock = info_word(ObjectType::Clock, Rights::MANAGE, false);
    match handle_info(FIRST_CAP, 0) {
        Ok(info) if info.word == clock => setter(),
        Ok(_) => fail(b"wall-clock", b"(unexpected first capability)"),
        Err(_) => reader(),
    }
}
