//! Charge des scénarios `deadline-lag` (0.39.0) : au premier appel reçu,
//! un fil de calcul sans fin par cœur, dans la bande la moins prioritaire ;
//! chaque appel rend le nombre de tours qu'ils ont faits.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_sys::{
    INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, cpu_count, debug_write, message_info, process_exit,
    receive, reply, thread_create,
};

#[used]
static TEST_BUILD: [u8; 33] = *b"BASALTE-TEST-BUILD: deadline-spin";

/// Son point de réception : première capacité déclarée.
const ENDPOINT: u64 = 2;
/// Cœurs servis au plus, et mots de la pile de chaque fil.
const CPUS: usize = 16;
const STACK: usize = 512;

#[repr(C, align(16))]
struct Stacks([[u64; STACK]; CPUS]);
/// Tours de chaque fil, chacun sur sa ligne de cache.
#[repr(align(64))]
struct Turns(AtomicU64);
static TURNS: [Turns; CPUS] = [const { Turns(AtomicU64::new(0)) }; CPUS];
static mut STACKS: Stacks = Stacks([[0; STACK]; CPUS]);

fn fail() -> ! {
    let _ = debug_write(b"deadline-spin: FAILED\n");
    process_exit(1)
}

basalte_sys::thread_entry!(spin_entry => spin);
extern "C" fn spin(i: u64) -> ! {
    let turns = &TURNS[i as usize].0;
    loop {
        turns.fetch_add(1, Ordering::Relaxed);
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_: u64) -> ! {
    if receive(ENDPOINT, u64::MAX).is_err() {
        fail();
    }
    let cpus = cpu_count().unwrap_or_else(|_| fail()) as usize;
    for i in 0..cpus.min(CPUS) {
        let stack = (&raw mut STACKS) as u64 + (8 * STACK * (i + 1)) as u64;
        let spec = ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: spin_entry as *const () as u64,
            stack,
            arg: i as u64,
            ..ThreadSpec::default()
        };
        if thread_create(u64::from(INIT_SELF), &spec).is_err() {
            fail();
        }
    }
    loop {
        let turns = TURNS.iter().map(|t| t.0.load(Ordering::Relaxed)).sum();
        if reply(message_info(0, 0, 1, false), [turns, 0, 0, 0]).is_err()
            || receive(ENDPOINT, u64::MAX).is_err()
        {
            process_exit(0)
        }
    }
}
