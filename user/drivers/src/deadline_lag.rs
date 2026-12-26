//! Retard des échéances (scénarios `deadline-lag` et `deadline-lag-smp4`,
//! 0.39.0, demande B-BATTEMENT de l'assemblage) : une attente bornée finit
//! à son échéance, pas au battement qui la suit.
//!
//! 1. Au repos : [`COUNT`] échéances, de 5 µs à 5 ms, tour à tour par
//!    `wait`, `futex_wait` et un appel que personne ne reçoit ; puis
//!    [`FAR`] de 11 à 60 ms, que la roue passe à l'étage fin.
//! 2. Tous les cœurs pris par `deadline-spin`, moins prioritaire : les
//!    mêmes. L'échéance interrompt un fil qui calcule.
//! 3. [`SLEEPERS`] fils qui ne font que de très courtes pauses, dans la
//!    bande d'un fil qui calcule : il garde sa part du processeur.
//! 4. Un tel fil, puis un par cœur, plus urgents que le calcul de
//!    `deadline-spin` : leurs réveils l'interrompent au plus une fois par
//!    [`FLOOR_NS`] et par cœur.
//!
//! Aucune n'est servie en avance, aucune n'est perdue (compte du noyau :
//! trouvée passée sans qu'aucun cœur s'en soit chargé), et chaque cœur bat
//! encore à la fin. Le retard médian et celui de 9 échéances sur 10 sont
//! bornés ici, le plus grand est dit (il porte aussi ce que l'hôte prend à
//! la machine virtuelle). Une borne dépassée n'arrête rien : les pertes sont
//! comptées et dites dans tous les cas, avant ce jugement.
//!
//! Un cœur qui ne le permet pas (ARAT, TSC invariant) s'en tient au
//! battement : la sonde lit `CPUID` elle-même, dit si ce repli s'imposait, et
//! juge alors les échéances au battement.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

extern crate alloc;

use alloc::format;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use basalte_sys::heap::{ProcessHeap, heap_words};
use basalte_sys::start::StartWord;
use basalte_sys::{
    Error, INIT_SELF, STATS_CPU, STATS_CPU_WORDS, THREAD_SPEC_VERSION, ThreadSpec, call,
    call_until, clock_monotonic, cpu_count, debug_write, endpoint_create, futex_wait, handle_close,
    message_info, notification_create, process_exit, stats_read, thread_create, thread_exit, wait,
};

#[used]
static TEST_BUILD: [u8; 32] = *b"BASALTE-TEST-BUILD: deadline-lag";

#[global_allocator]
static HEAP: ProcessHeap<{ heap_words(4 << 20) }> = ProcessHeap::new();

/// Poignée `SEND` vers `deadline-spin` : première capacité déclarée.
const SPINNER: u64 = 2;
/// Capacité des statistiques : la deuxième.
const STATS: u64 = 3;
/// Échéances de chaque série : proches, lointaines, et proches quand le
/// battement les sert (10 ms chacune).
const COUNT: usize = 1000;
const FAR: usize = 60;
const COARSE_COUNT: usize = 200;
const US: u64 = 1_000;
const MS: u64 = 1_000_000;
/// Bornes du retard médian, et de celui de 9 échéances sur 10 ; les mêmes
/// quand le battement de 10 ms les sert.
const LIMITS: (u64, u64) = (100 * US, MS);
/// Celles des échéances lointaines : après des dizaines de millisecondes de
/// repos, le processeur de l'hôte dort profondément et son réveil prend à
/// lui seul cent à quatre cents microsecondes. La médiane d'échéances
/// restées dans la roue serait de 5 ms ; sur 60, une dizaine peut tomber
/// dans une même absence de l'hôte (tranches de 4 ms).
const FAR_LIMITS: (u64, u64) = (MS, 5 * MS);
const COARSE_LIMITS: (u64, u64) = (12 * MS, 30 * MS);
/// Repos le plus court entre deux interruptions d'échéance sur un cœur
/// occupé (`basalte_sched::EVENT_FLOOR_NS`).
const FLOOR_NS: u64 = 50 * US;
/// Fils de la troisième partie, leur pause, et sa durée.
const SLEEPERS: usize = 32;
const NAP_NS: u64 = US;
const FLOOD_NS: u64 = 300 * MS;
/// Part du processeur, en centièmes, que garde le fil qui calcule.
const KEPT: u64 = 40;
/// La même pour un calcul moins prioritaire que les dormeurs : entre deux
/// interruptions d'échéance, le dormeur réveillé passe aussi devant lui.
const RUSH_KEPT: u64 = 40;

/// Échéances demandées par les séries et les pauses, et bornes dépassées.
static ASKED: AtomicU64 = AtomicU64::new(0);
static OVER: AtomicU64 = AtomicU64::new(0);
static BROKEN: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static NAPS: AtomicU64 = AtomicU64::new(0);
/// Mot que rien ne change : `futex_wait` n'en sort qu'à l'échéance.
static STILL: AtomicU32 = AtomicU32::new(0);

/// La machine permet-elle les échéances fines ? Minuterie qui bat au repos
/// profond (ARAT) et TSC invariant, lus ici comme le noyau les lit.
fn allowed() -> bool {
    use core::arch::x86_64::__cpuid;
    __cpuid(0).eax >= 6
        && __cpuid(6).eax & 1 << 2 != 0
        && __cpuid(0x8000_0000).eax >= 0x8000_0007
        && __cpuid(0x8000_0007).edx & 1 << 8 != 0
}

/// Ce que dit le noyau d'un cœur.
struct Core {
    ticks: u64,
    events: u64,
    lost: u64,
    fine: bool,
}

/// Page de statistiques de chaque cœur.
fn cores(buffer: u64) -> Vec<Core> {
    let cpus = cpu_count().unwrap_or_else(|_| fail("cpu_count"));
    (0..cpus)
        .map(|cpu| {
            if stats_read(STATS, STATS_CPU, cpu) != Ok((STATS_CPU_WORDS, false)) {
                fail("stats_read");
            }
            // SAFETY: tampon de messages de ce fil, où le noyau vient
            // d'écrire `STATS_CPU_WORDS` mots.
            let word = |i: u64| unsafe { core::ptr::read_volatile((buffer + 8 * i) as *const u64) };
            Core {
                ticks: word(3) + word(4) + word(5),
                events: word(10),
                lost: word(11),
                fine: word(12) != 0,
            }
        })
        .collect()
}

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &str) -> ! {
    say(format!("deadline-lag: FAILED ({why})\n").as_bytes());
    process_exit(1)
}

/// Une borne de temps est dépassée : dit laquelle et continue. Un hôte
/// surchargé en est capable, une échéance perdue non : elles se comptent
/// d'abord, dans tous les cas ([`settle`]).
fn over_limit(why: &str) {
    say(format!("deadline-lag: over a limit ({why})\n").as_bytes());
    OVER.fetch_add(1, Ordering::Relaxed);
}

/// Une série d'échéances ; dit les retards, et juge.
fn series(name: &str, fine: bool, far: bool, buffer: u64, nap: u64, nobody: u64) {
    let count = match (far, fine) {
        (true, _) => FAR,
        (false, true) => COUNT,
        (false, false) => COARSE_COUNT,
    };
    let mut lags: Vec<u64> = Vec::with_capacity(count);
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    for i in 0..count {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        // Une sur deux courte : 5 à 105 µs ; l'autre jusqu'à 5 ms. Les
        // lointaines, de 11 à 60 ms.
        let (from, span) = match (far, i % 2) {
            (true, _) => (11 * MS, 49 * MS),
            (_, 0) => (5 * US, 100 * US),
            _ => (5 * US, 5 * MS),
        };
        let deadline = clock_monotonic() + from + seed % span;
        let end = match i % 3 {
            0 => wait(nap, deadline).map(|_| ()),
            1 => futex_wait(&STILL, 0, deadline),
            // SAFETY: `buffer` est le tampon de messages de ce fil, que
            // désigne son mot de départ.
            _ => unsafe {
                call_until(
                    buffer,
                    nobody,
                    message_info(0, 0, 0, false),
                    [0; 4],
                    deadline,
                )
            }
            .map(|_| ()),
        };
        let now = clock_monotonic();
        if end != Err(Error::TimedOut) {
            fail("a wait ended otherwise than by its deadline");
        }
        ASKED.fetch_add(1, Ordering::Relaxed);
        match now.checked_sub(deadline) {
            Some(lag) => lags.push(lag),
            None => fail("a deadline served early"),
        }
    }
    lags.sort_unstable();
    let over = lags.iter().filter(|&&l| l > LIMITS.0).count();
    let (median, most) = (lags[count / 2], lags[count * 9 / 10]);
    say(format!(
        "deadline-lag: {name}{}: {count} deadlines, late by {} us (median), {} us (9 in 10), {} us (99 in 100), {} us at most, {over} over 100 us\n",
        if far { " far" } else { "" },
        median / US,
        most / US,
        lags[count * 99 / 100] / US,
        lags[count - 1] / US,
    )
    .as_bytes());
    let limits = match (fine, far) {
        (true, false) => LIMITS,
        (true, true) => FAR_LIMITS,
        (false, _) => COARSE_LIMITS,
    };
    if median > limits.0 || most > limits.1 {
        over_limit("deadlines served late");
    }
}

basalte_sys::thread_entry!(sleeper_entry => sleeper);
/// De très courtes pauses, sans fin.
extern "C" fn sleeper(nap: u64) -> ! {
    while !STOP.load(Ordering::Relaxed) {
        if wait(nap, clock_monotonic() + NAP_NS) != Err(Error::TimedOut) {
            fail("a pause ended otherwise than by its deadline");
        }
        NAPS.fetch_add(1, Ordering::Relaxed);
        ASKED.fetch_add(1, Ordering::Relaxed);
    }
    thread_exit()
}

/// Tours de calcul faits en `ns`.
fn compute(ns: u64) -> u64 {
    let end = clock_monotonic() + ns;
    let mut turns = 0;
    while clock_monotonic() < end {
        turns += 1;
    }
    turns
}

/// `body` pendant que `sleepers` fils ne font que des pauses.
fn among_sleepers<T>(sleepers: usize, nap: u64, body: impl FnOnce() -> T) -> T {
    STOP.store(false, Ordering::Relaxed);
    NAPS.store(0, Ordering::Relaxed);
    let done = notification_create().unwrap_or_else(|_| fail("notification"));
    for i in 0..sleepers {
        let stack: &'static mut [u64] = Vec::leak(alloc::vec![0u64; 1024]);
        let spec = ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: sleeper_entry as *const () as u64,
            stack: stack.as_mut_ptr_range().end as u64,
            arg: nap,
            handles: done << 32,
            end_bits: 1 << i,
            ..ThreadSpec::default()
        };
        let thread =
            thread_create(u64::from(INIT_SELF), &spec).unwrap_or_else(|_| fail("thread_create"));
        let _ = handle_close(thread);
    }
    let result = body();
    STOP.store(true, Ordering::Relaxed);
    let (all, mut got) = ((1u64 << sleepers) - 1, 0);
    while got != all {
        got |= wait(done, clock_monotonic() + 60_000 * MS)
            .unwrap_or_else(|_| fail("sleepers never ended"));
    }
    let _ = handle_close(done);
    result
}

/// Les pauses des autres n'affament pas celui qui calcule.
fn flood(nap: u64) {
    let alone = compute(FLOOD_NS);
    let crowded = among_sleepers(SLEEPERS, nap, || compute(FLOOD_NS));
    let kept = crowded * 100 / alone.max(1);
    say(format!(
        "deadline-lag: {SLEEPERS} threads took {} pauses of 1 us, a computing thread kept {kept} hundredths of its pace\n",
        NAPS.load(Ordering::Relaxed)
    )
    .as_bytes());
    if kept < KEPT {
        over_limit("short deadlines starve a computing thread");
    }
}

/// Tours faits par `deadline-spin` depuis son départ, que le premier appel
/// donne.
fn turns() -> u64 {
    call(SPINNER, message_info(0, 0, 1, false), [0; 4])
        .unwrap_or_else(|_| fail("deadline-spin"))
        .words[0]
}

/// Attend `ns` sans calculer.
fn rest(nap: u64, ns: u64) {
    if wait(nap, clock_monotonic() + ns) != Err(Error::TimedOut) {
        fail("a wait ended otherwise than by its deadline");
    }
}

/// Des dormeurs plus urgents que le calcul l'interrompent à chaque réveil :
/// le repos imposé entre deux interruptions d'échéance borne leur nombre, et
/// le calcul avance.
///
/// Un dormeur, puis un par cœur. L'avancement n'est jugé que pour un :
/// plusieurs se relaient sur un cœur et l'occupent à eux seuls, par leur
/// priorité et non par leurs interruptions.
fn rush(fine: bool, buffer: u64, nap: u64) {
    let pace = || {
        let (start, before) = (clock_monotonic(), turns());
        rest(nap, FLOOD_NS);
        (turns() - before) * MS / (clock_monotonic() - start)
    };
    let alone = pace();
    let rushed = burst(1, fine, buffer, nap, pace);
    let kept = rushed * 100 / alone.max(1);
    say(
        format!("deadline-lag: less urgent threads kept {kept} hundredths of their pace\n")
            .as_bytes(),
    );
    if kept < RUSH_KEPT {
        over_limit("short deadlines starve less urgent threads");
    }
    let cpus = cores(buffer).len();
    if cpus > 1 {
        burst(cpus, fine, buffer, nap, || rest(nap, FLOOD_NS));
    }
}

/// `body` pendant que `sleepers` fils urgents ne font que des pauses ; juge
/// les interruptions d'échéance de chaque cœur.
fn burst<T>(sleepers: usize, fine: bool, buffer: u64, nap: u64, body: impl FnOnce() -> T) -> T {
    let before = cores(buffer);
    let start = clock_monotonic();
    let (result, pauses, after, took) = among_sleepers(sleepers, nap, || {
        let result = body();
        let pauses = NAPS.load(Ordering::Relaxed);
        (result, pauses, cores(buffer), clock_monotonic() - start)
    });
    let events = || (before.iter().zip(&after)).map(|(b, a)| a.events - b.events);
    let (most, all) = (events().max().unwrap_or(0), events().sum::<u64>());
    let bound = took / FLOOR_NS;
    say(format!(
        "deadline-lag: {sleepers} urgent threads took {pauses} pauses of 1 us in {} ms, at most {most} deadline interrupts per cpu for {bound} allowed\n",
        took / MS,
    )
    .as_bytes());
    // Un dixième de plus : les interruptions parties un peu tôt.
    if most > bound + bound / 10 {
        // Comptées à l'horloge de la machine : l'hôte n'y est pour rien.
        say(b"deadline-lag: deadline interrupts beyond their floor\n");
        BROKEN.store(true, Ordering::Relaxed);
    }
    // Sans rafale, le repos n'aurait rien borné.
    if fine && all < bound / 10 {
        over_limit("no burst of deadline interrupts");
    }
    result
}

/// Aucune échéance perdue, chaque cœur bat encore, et seulement ensuite les
/// bornes de temps ([`over_limit`]).
fn settle(buffer: u64, nap: u64) {
    let before = cores(buffer);
    rest(nap, 200 * MS);
    let after = cores(buffer);
    let lost: u64 = after.iter().map(|c| c.lost).sum();
    let all = ASKED.load(Ordering::Relaxed);
    say(format!("deadline-lag: lost {lost} of {all} deadlines\n").as_bytes());
    if lost != 0 {
        fail("deadlines lost");
    }
    if (before.iter().zip(&after)).any(|(b, a)| a.ticks < b.ticks + 5) {
        fail("a cpu without ticks");
    }
    say(b"deadline-lag: every cpu still ticks\n");
    if BROKEN.load(Ordering::Relaxed) {
        fail("the floor between deadline interrupts was not kept");
    }
    // `xtask` l'exige, sauf sur un hôte lui-même virtuel.
    match OVER.load(Ordering::Relaxed) {
        0 => say(b"deadline-lag: every time limit kept\n"),
        n => say(format!("deadline-lag: {n} time limits passed\n").as_bytes()),
    }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    let buffer = StartWord::decode(word).messages;
    let nap = notification_create().unwrap_or_else(|_| fail("notification"));
    let nobody = endpoint_create().unwrap_or_else(|_| fail("endpoint"));
    let fine = cores(buffer).iter().all(|c| c.fine);
    say(match (fine, allowed()) {
        (true, true) => b"deadline-lag: fine deadlines on every cpu\n".as_slice(),
        (true, false) => fail("fine deadlines on a machine that cannot keep them"),
        (false, false) => b"deadline-lag: served by the tick, as this machine requires\n",
        (false, true) => b"deadline-lag: served by the tick on a machine that allows more\n",
    });
    series("idle", fine, false, buffer, nap, nobody);
    series("idle", fine, true, buffer, nap, nobody);
    // Part de calcul de tous les cœurs, désormais.
    turns();
    series("busy", fine, false, buffer, nap, nobody);
    series("busy", fine, true, buffer, nap, nobody);
    flood(nap);
    rush(fine, buffer, nap);
    settle(buffer, nap);
    say(b"deadline-lag: none served early\n");
    process_exit(0)
}
