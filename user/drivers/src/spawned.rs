//! Enfant du scénario `spawn` (0.12.0), lancé par `spawner` : son premier
//! argument dit ce qu'il éprouve.
//!
//! - `args` : il relit son bloc de lancement (arguments, environnement,
//!   dossier, poignée nommée `note`, qu'il signale), lit son identifiant
//!   au noyau et le nombre de cœurs sans capacité, puis sort avec son
//!   identifiant pour code : le parent le compare à celui que le noyau lui
//!   donne.
//! - `overflow` : il pose un relais de faute sur une pile de secours, puis
//!   déborde de sa pile ; le relais reconnaît la page de garde et écrit la
//!   ligne de `std`, puis sort avec le code 42.
//! - `fault` : il écrit à l'adresse 0x10, sans relais : le parent lit la
//!   faute.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_sys::start::{StartWord, launch_block, start_block};
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, INIT_SELF, LOG_LINE_MAX, cpu_count, debug_write, log_write,
    memory_create, memory_map, notify, process_exit, process_id, thread_set_fault_handler,
};

#[used]
static TEST_BUILD: [u8; 27] = *b"BASALTE-TEST-BUILD: spawned";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
/// Pile de secours du relais de faute.
const ALT_VA: u64 = 3 << 40;
const ALT_PAGES: u64 = 4;
const OVERFLOWED: u64 = 42;
/// Page de garde sous la pile, connue du relais.
static GUARD: AtomicU64 = AtomicU64::new(0);

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"spawned: FAILED (", why, b")\n"]);
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: ce processus est lancé par `basalte_sys::spawn`, qui projette
    // le bloc de départ et le bloc de lancement comme `init` ; `word` est
    // son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block"));
    check(block.grants().is_empty(), b"start block grants");
    // SAFETY: idem.
    let launch = unsafe { launch_block(word) }.unwrap_or_else(|_| fail(b"launch block"));
    match launch.args().nth(1) {
        Some("args") => {
            let mut args = launch.args();
            check(
                [
                    args.next(),
                    args.next(),
                    args.next(),
                    args.next(),
                    args.next(),
                ] == [
                    Some("spawned"),
                    Some("args"),
                    Some("un"),
                    Some("deux trois"),
                    None,
                ],
                b"arguments",
            );
            let mut env = launch.env();
            check(
                [env.next(), env.next(), env.next()]
                    == [Some(("SILEX", "1")), Some(("LANG", "fr")), None],
                b"environment",
            );
            check(launch.cwd() == "/data", b"directory");
            let note = launch
                .handle("note")
                .unwrap_or_else(|| fail(b"named handle"));
            check(launch.named().count() == 1, b"named handles");
            check(notify(u64::from(note), 2).is_ok(), b"notify");
            check(cpu_count().is_ok_and(|n| n >= 1), b"cpu count");
            let id = process_id(ME).unwrap_or_else(|_| fail(b"own id"));
            say(&[b"spawned: args spawned|args|un|deux trois, env SILEX=1 LANG=fr, cwd /data, handle note; cpu count and own id read without capability\n"]);
            process_exit(id)
        }
        Some("log") => {
            // Journal du parent (`log+give`) et espace de noms héritable.
            let log = launch.handle("log").unwrap_or_else(|| fail(b"no log"));
            let mut ns = launch.namespace();
            check(
                [
                    ns.next().map(|e| e.0),
                    ns.next().map(|e| e.0),
                    ns.next().map(|e| e.0),
                ] == [Some("/data"), Some("/"), None],
                b"namespace",
            );
            check(launch.inherits(), b"namespace not inheritable");
            check(
                log_write(
                    u64::from(log),
                    b"child of spawner, writing through the log it was given",
                )
                .is_ok(),
                b"log write",
            );
            say(&[b"spawned: namespace /data and / read, inheritable\n"]);
            process_exit(0)
        }
        Some("talk") => {
            // Prévient son parent, puis écrit la plus longue ligne : le
            // parent le tue pendant ce temps (constat B5).
            let log = launch.handle("log").unwrap_or_else(|| fail(b"no log"));
            let note = launch.handle("note").unwrap_or_else(|| fail(b"no note"));
            check(notify(u64::from(note), 2).is_ok(), b"notify");
            let _ = log_write(u64::from(log), &[b'~'; LOG_LINE_MAX as usize]);
            loop {
                core::hint::spin_loop();
            }
        }
        Some("overflow") => overflow(word),
        Some("fault") => {
            // SAFETY: écriture volontaire à une adresse jamais projetée :
            // la faute termine le processus.
            unsafe { core::ptr::write_volatile(0x10 as *mut u64, 1) };
            fail(b"no fault")
        }
        _ => fail(b"mode"),
    }
}

/// Pose le relais de faute sur une pile de secours, puis déborde.
fn overflow(word: u64) -> ! {
    let messages = StartWord::decode(word).messages;
    // Disposition de `basalte_uspace` : tampon de messages, page de garde,
    // puis la pile.
    GUARD.store(messages + PAGE, Ordering::Relaxed);
    let alt = memory_create(ALT_PAGES).unwrap_or_else(|_| fail(b"alt stack"));
    check(
        memory_map(ME, alt, ALT_VA, 0, ALT_PAGES, ACCESS_READ | ACCESS_WRITE).is_ok(),
        b"alt stack map",
    );
    let handler = on_fault as extern "C" fn(u64, u64, u64, u64) -> ! as usize as u64;
    check(
        thread_set_fault_handler(handler, ALT_VA + ALT_PAGES * PAGE).is_ok(),
        b"fault handler",
    );
    let _ = deeper(core::hint::black_box(1));
    fail(b"no overflow")
}

/// Récursion que le compilateur ne peut pas réduire : chaque niveau garde
/// 512 octets sur la pile.
#[inline(never)]
fn deeper(n: u64) -> u64 {
    let frame = core::hint::black_box([n; 64]);
    if frame[3] == u64::MAX {
        return 0;
    }
    deeper(frame[5] + 1).wrapping_add(frame[0])
}

/// Relais de faute : la faute de page dans la page de garde est le
/// débordement de la pile, comme le reconnaît `std`.
extern "C" fn on_fault(address: u64, _rip: u64, vector: u64, _error: u64) -> ! {
    let guard = GUARD.load(Ordering::Relaxed);
    let in_guard = (guard..guard + PAGE).contains(&address);
    if vector == 14 && in_guard {
        say(&[b"spawned: thread 'main' has overflowed its stack (fault in the guard page, reported to the process itself)\n"]);
        process_exit(OVERFLOWED)
    }
    fail(b"fault outside the guard page")
}
