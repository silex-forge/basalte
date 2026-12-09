//! `init` de l'archive `dist` de Basalte : premier processus du noyau livré,
//! qui n'a pas les appels de développement (`debug_write`). Il vérifie
//! sans rien écrire ce qu'il peut vérifier à ce jalon (horloge monotone,
//! notification : bits rendus puis effacés, échéance jamais en avance),
//! puis attend sans fin et sans échéance une notification que personne ne
//! signale : le cœur se repose et le noyau l'annonce (`kernel: idle, every
//! thread waiting without deadline`). Un échec termine le processus avec
//! un code non nul, que le noyau écrit (`kernel: init exited (code …)`).
//! Distinct de l'`init` de test (`user/init`), qui ne doit jamais entrer
//! dans l'archive.
//!
//! Fonctionnalité `exit-after-checks` (scénario `dist-checks`, jamais dans
//! l'archive : le programme porte alors la marque de test) : fin en code 0
//! juste après les vérifications, sans l'attente finale. Le noyau ne doit
//! pas avoir annoncé le repos pendant l'attente bornée des vérifications,
//! où une échéance est inscrite.
#![no_std]
#![no_main]

/// Marque d'un programme de test (`xtask`, `TEST_BUILD_MARKER`) : cette
/// variante n'entre jamais dans l'archive.
#[cfg(feature = "exit-after-checks")]
#[used]
static TEST_BUILD: [u8; 37] = *b"BASALTE-TEST-BUILD: dist init (exits)";

use basalte_sys::{Error, clock_now, notification_create, notify, process_exit, wait};

/// Codes de sortie d'un échec, un par vérification (jamais 0 : un `init`
/// fini en code 0 arrête la machine comme un succès).
const FAILED_CLOCK: u64 = 0xD157_0001;
const FAILED_CREATE: u64 = 0xD157_0002;
const FAILED_BITS: u64 = 0xD157_0003;
const FAILED_EMPTY: u64 = 0xD157_0004;
const FAILED_DEADLINE: u64 = 0xD157_0005;
const FAILED_FOREVER: u64 = 0xD157_0006;

/// Horloge monotone (`clock_now`, genre 0).
const MONOTONIC: u64 = 0;
/// Attente bornée de la vérification : 20 ms.
const DEADLINE_NS: u64 = 20_000_000;
/// Pas d'échéance (`wait`).
const NO_DEADLINE: u64 = u64::MAX;

/// Instant monotone, ou fin en `FAILED_CLOCK`.
fn now() -> u64 {
    clock_now(MONOTONIC).unwrap_or_else(|_| process_exit(FAILED_CLOCK))
}

/// Vérifications sans écriture : `Err(code)` à la première qui échoue ;
/// `Ok(notification)` à attendre ensuite.
fn checks() -> Result<u64, u64> {
    let start = now();
    if start == 0 || now() < start {
        return Err(FAILED_CLOCK);
    }
    let n = notification_create().map_err(|_| FAILED_CREATE)?;
    notify(n, 0b101).map_err(|_| FAILED_BITS)?;
    if wait(n, 0) != Ok(0b101) {
        return Err(FAILED_BITS);
    }
    if wait(n, 0) != Err(Error::WouldBlock) {
        return Err(FAILED_EMPTY);
    }
    let deadline = now() + DEADLINE_NS;
    if wait(n, deadline) != Err(Error::TimedOut) || now() < deadline {
        return Err(FAILED_DEADLINE);
    }
    Ok(n)
}

/// Point d'entrée, appelé par `_start` (`basalte-sys`).
#[unsafe(no_mangle)]
extern "C" fn basalte_main(_arg: u64, _messages: u64) -> ! {
    let n = checks().unwrap_or_else(|code| process_exit(code));
    if cfg!(feature = "exit-after-checks") {
        process_exit(0);
    }
    // Personne d'autre ne tient `n` : l'attente ne finit jamais. Si elle
    // finissait, c'est un défaut, et le processus ne doit pas boucler en
    // consommant le cœur.
    let _ = wait(n, NO_DEADLINE);
    process_exit(FAILED_FOREVER)
}
