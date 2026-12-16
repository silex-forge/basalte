//! Sonde du débit accordé (scénario `log-rate`, 0.14.0, A23) : déclaré
//! `log:rate=8K`, le journal du service accepte une rafale de deux
//! secondes à 8 Kio/s (16 Kio, quatre fois le défaut), puis 8 Kio par
//! seconde ; au-delà, `Busy` comme au défaut. Le défaut des autres
//! services ne change pas (scénario `service-log`).
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::{Cap, start_block};
use basalte_sys::{
    Error, LOG_BURST_BYTES, LOG_BYTES_PER_SECOND, LOG_LINE_COST, LOG_RATE_MAX, clock_now,
    log_write, notification_create, process_exit, wait,
};

#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: rate-probe";

/// Ligne de 100 octets : 132 comptés.
const LINE: &[u8; 100] = b"flood .......................................................................................... end";
const COST: u64 = 100 + LOG_LINE_COST;
const SECOND: u64 = 1_000_000_000;

fn fail(log: u64, why: &[u8]) -> ! {
    say(log, &[b"FAILED ", why]);
    process_exit(1)
}

/// Plus longue écriture d'affilée : sous une émulation chargée, une
/// ligne (série et écran) peut prendre plus que ce que le débit accordé
/// met à la regarnir, et `Busy` ne venir jamais.
const FLOOD_MS: u64 = 8_000;

/// Lignes acceptées d'affilée jusqu'au premier `Busy` (vrai) ou jusqu'à
/// [`FLOOD_MS`] (faux), et millisecondes passées.
fn flood(log: u64) -> (u64, bool, u64) {
    let ms = || clock_now(0).unwrap_or(0) / 1_000_000;
    let start = ms();
    let mut n = 0;
    loop {
        if ms() - start >= FLOOD_MS {
            return (n, false, ms() - start);
        }
        match log_write(log, LINE) {
            Ok(()) => n += 1,
            Err(Error::Busy) => return (n, true, ms() - start),
            Err(_) => fail(log, b"write"),
        }
    }
}

/// Plus d'octets acceptés en `spent` ms que le défaut n'en permettrait
/// jamais (sa rafale pleine, plus son débit), et pas plus que le débit
/// accordé depuis `available` octets.
fn granted_not_default(lines: u64, spent: u64, available: u64) -> bool {
    let bytes = lines * COST;
    let default_most = LOG_BURST_BYTES + (spent + 1) * LOG_BYTES_PER_SECOND / 1000 + COST;
    let granted_most = available + (spent + 1) * LOG_RATE_MAX / 1000 + COST;
    bytes > default_most && bytes <= granted_most
}

fn number(n: u64, out: &mut [u8; 20]) -> &[u8] {
    let mut at = out.len();
    let mut n = n;
    loop {
        at -= 1;
        out[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return &out[at..];
        }
    }
}

fn say(log: u64, parts: &[&[u8]]) {
    let mut line = [0u8; 120];
    let mut at = 0;
    for p in parts {
        line[at..at + p.len()].copy_from_slice(p);
        at += p.len();
    }
    // Le débit est épuisé par la rafale : attendre qu'il revienne.
    while log_write(log, &line[..at]) == Err(Error::Busy) {
        let n = notification_create().unwrap_or_else(|_| process_exit(1));
        let _ = wait(n, clock_now(0).unwrap_or(0) + SECOND / 10);
    }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: ce processus est un service lancé par `init` (manifeste
    // `rate-probe.silex`), `word` est son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| process_exit(1));
    let log = u64::from(block.handle(Cap::Log).unwrap_or_else(|| process_exit(1)));
    let notif = notification_create().unwrap_or_else(|_| fail(log, b"notification"));
    // Rafale : deux secondes de débit accordé (124 lignes à 8 Kio/s),
    // bien au-delà de celle du défaut (31). Écrire prend du temps (chaque
    // ligne passe aussi à l'écran), qui regarnit le journal : les bornes
    // tiennent compte du temps passé, au débit accordé comme au défaut.
    let default = LOG_BURST_BYTES / COST;
    let granted = 2 * LOG_RATE_MAX / COST;
    let (burst, busy, spent) = flood(log);
    if !granted_not_default(burst, spent, 2 * LOG_RATE_MAX) || (busy && burst < granted) {
        let mut a = [0; 20];
        say(log, &[b"burst of ", number(burst, &mut a)]);
        fail(log, b"burst is not the granted one");
    }
    // Une seconde de silence : le débit accordé regarnit le journal, plus
    // que le défaut ne le ferait.
    let _ = wait(notif, clock_now(0).unwrap_or(0) + SECOND);
    let (second, busy, spent) = flood(log);
    if !granted_not_default(second, spent, 2 * LOG_RATE_MAX)
        || (busy && second < (LOG_RATE_MAX - COST) / COST)
    {
        let mut a = [0; 20];
        say(log, &[b"refill of ", number(second, &mut a)]);
        fail(log, b"refill is not the granted one");
    }
    let (mut a, mut b, mut c) = ([0; 20], [0; 20], [0; 20]);
    say(
        log,
        &[
            b"granted 8 KiB/s: burst of ",
            number(burst, &mut a),
            b" lines (default ",
            number(default, &mut b),
            b"), ",
            number(second, &mut c),
            b" after one second",
        ],
    );
    process_exit(0)
}
