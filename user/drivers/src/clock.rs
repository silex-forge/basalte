//! Sonde de l'horloge sans appel (scénario `clock-page`, 0.15.0, demande
//! A24 de Pyrite) : `basalte_sys::clock_monotonic` lit la page de
//! l'horloge que le noyau projette en lecture seule.
//!
//! - Accord avec `clock_now(0)` : encadrée par deux appels, la lecture de
//!   la page tombe entre eux, à chaque essai.
//! - Monotonie sur plusieurs fils : quatre fils lisent sans cesse, chacun
//!   vérifie qu'il ne voit jamais une valeur sous la dernière publiée par
//!   n'importe lequel (une lecture postérieure ne recule pas), préemptés
//!   les uns par les autres. Tous les fils des processus sont servis par
//!   le cœur 0 (`basalte_cap::CPUS`) : l'accord entre cœurs repose sur
//!   la synchronisation des TSC que le noyau mesure au démarrage (`smp:
//!   … tsc skew < …`), sous quatre processeurs ici.
//! - Lecture seule, jamais exécutable : essais de l'hôte (`basalte-cap`).
//! - Coût : la lecture de la page, moins chère que l'appel.
#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CLOCK_PAGE, CLOCK_TSC, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec,
    clock_monotonic, clock_now, debug_write, memory_create, memory_map, notification_create,
    process_exit, thread_create, thread_exit, wait,
};

#[used]
static TEST_BUILD: [u8; 31] = *b"BASALTE-TEST-BUILD: clock-probe";

/// Fils lecteurs.
const THREADS: u64 = 4;
/// Lectures par fil.
const READS: u64 = 200_000;
/// Pile de chaque fil (pages), au-dessus de l'image.
const STACK_VA: u64 = 64 << 30;
const STACK_PAGES: u64 = 4;
const PAGE: u64 = 4096;

/// Plus grande valeur publiée par un fil, et lectures sous elle.
static LAST: AtomicU64 = AtomicU64::new(0);
static BACKWARDS: AtomicU64 = AtomicU64::new(0);

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"clock: FAILED ", why, b"\n"]);
    process_exit(1)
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

basalte_sys::thread_entry!(reader_entry => reader);
/// Un fil lecteur : chaque lecture est au moins la plus grande valeur
/// publiée avant elle, par lui ou un autre.
extern "C" fn reader(_: u64) -> ! {
    for _ in 0..READS {
        let seen = LAST.load(Ordering::Acquire);
        let now = clock_monotonic();
        if now < seen {
            BACKWARDS.fetch_add(1, Ordering::Relaxed);
        }
        LAST.fetch_max(now, Ordering::AcqRel);
    }
    thread_exit()
}

/// Mot de la page (lecture brute), pour les drapeaux.
fn page_word(i: u64) -> u64 {
    // SAFETY: le noyau projette la page de l'horloge en lecture seule dans
    // tout espace (0.15.0) ; mot aligné de la page.
    unsafe { (*((CLOCK_PAGE + 8 * i) as *const AtomicU64)).load(Ordering::Acquire) }
}

/// Nanosecondes par appel de `f`, sur `n` appels, à l'horloge du noyau.
fn cost(n: u64, mut f: impl FnMut() -> u64) -> u64 {
    let start = clock_now(0).unwrap_or_else(|_| fail(b"clock_now"));
    let mut sink = 0u64;
    for _ in 0..n {
        sink = sink.wrapping_add(f());
    }
    core::hint::black_box(sink);
    (clock_now(0).unwrap_or_else(|_| fail(b"clock_now")) - start) / n
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_word: u64) -> ! {
    // La première lecture projette la page.
    let first = clock_monotonic();
    if page_word(1) & CLOCK_TSC == 0 {
        fail(b"the page does not give the clock");
    }
    // Accord avec l'appel, encadrée par deux appels.
    for _ in 0..10_000 {
        let before = clock_now(0).unwrap_or_else(|_| fail(b"clock_now"));
        let page = clock_monotonic();
        let after = clock_now(0).unwrap_or_else(|_| fail(b"clock_now"));
        if !(before <= page && page <= after) {
            fail(b"the page disagrees with clock_now");
        }
    }
    if clock_monotonic() < first {
        fail(b"backwards");
    }
    say(&[b"clock: the page agrees with clock_now over 10000 reads\n"]);
    // Plusieurs fils, préemptés les uns par les autres.
    let me = u64::from(INIT_SELF);
    let stack = memory_create(THREADS * STACK_PAGES).unwrap_or_else(|_| fail(b"stack"));
    if memory_map(
        me,
        stack,
        STACK_VA,
        0,
        THREADS * STACK_PAGES,
        ACCESS_READ | ACCESS_WRITE,
    )
    .is_err()
    {
        fail(b"stack map");
    }
    let done = notification_create().unwrap_or_else(|_| fail(b"notification"));
    for i in 0..THREADS {
        let spec = ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: reader_entry as *const () as u64,
            stack: STACK_VA + (i + 1) * STACK_PAGES * PAGE,
            arg: i,
            handles: done << 32,
            end_bits: 1 << i,
            ..ThreadSpec::default()
        };
        if thread_create(me, &spec).is_err() {
            fail(b"thread_create");
        }
    }
    let mut ended = 0;
    while ended != (1 << THREADS) - 1 {
        ended |= wait(done, u64::MAX).unwrap_or_else(|_| fail(b"wait"));
    }
    if BACKWARDS.load(Ordering::Relaxed) != 0 {
        fail(b"a thread saw the clock go backwards");
    }
    let mut a = [0; 20];
    say(&[
        b"clock: ",
        number(THREADS * READS, &mut a),
        b" reads on 4 threads, never backwards\n",
    ]);
    // Coût : la page contre l'appel.
    let page = cost(100_000, clock_monotonic);
    let call = cost(10_000, || clock_now(0).unwrap_or(0));
    if page >= call {
        fail(b"the page is not cheaper than the call");
    }
    let (mut a, mut b) = ([0; 20], [0; 20]);
    say(&[
        b"clock: read in ",
        number(page, &mut a),
        b" ns without a system call (clock_now: ",
        number(call, &mut b),
        b" ns)\n",
    ]);
    process_exit(0)
}
