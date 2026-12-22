//! Enfant du fuzz de l'ABI (scénario `abi-fuzz`, 0.28.0), lancé par
//! `abi-fuzz` : il prépare quelques objets de chaque type (pour que des
//! poignées tirées au hasard en désignent), lance trois fils de plus, puis
//! chacun appelle le noyau au hasard avec des arguments hostiles. Il peut
//! mourir de ses propres appels (projection retirée sous lui, fautes) ou
//! rester bloqué : le parent le tue alors. Le noyau, lui, ne doit jamais
//! paniquer ni perdre une page.
//!
//! Arguments : `abi-fuzz-child <graine en hexadécimal> <appels par fil>`.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use core::arch::asm;

use basalte_sys::start::launch_block;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, endpoint_create,
    memory_create, memory_map, notification_create, process_create, process_exit, thread_create,
};

#[used]
static TEST_BUILD: [u8; 34] = *b"BASALTE-TEST-BUILD: abi-fuzz-child";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
/// Piles des fils de plus, chacune de `STACK_PAGES` pages.
const STACKS_VA: u64 = 5 << 40;
const STACK_PAGES: u64 = 16;
const THREADS: u64 = 3;
/// Mémoire de travail : une page que les appels peuvent viser.
const SCRATCH_VA: u64 = 6 << 40;

/// Numéros des appels, dont `interrupt_trigger` (débogage) ; `process_exit`
/// et `thread_exit` sont tirés rarement (ils finissent l'essai).
/// `debug_write` (72, débogage, absent de `dist`) n'est jamais tiré : ses
/// octets quelconques iraient au journal que le scénario lit.
const CALLS: [u64; 53] = [
    1, 2, 3, 4, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28, 29, 31, 32,
    40, 41, 42, 43, 44, 45, 50, 51, 52, 53, 55, 56, 60, 61, 62, 63, 64, 65, 66, 67, 70, 71, 73, 74,
    75, 76, 77, 78,
];
/// `debug_write`.
const DEBUG_WRITE: u64 = 72;

/// xorshift64* : assez pour tirer, rien de cryptographique.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Un argument hostile : poignée plausible, adresse limite, taille
/// extrême, drapeaux, ou mot quelconque.
fn hostile(r: &mut Random, near: u64) -> u64 {
    match r.below(12) {
        0 => r.below(40),
        1 => r.below(8),
        2 => [
            0,
            1,
            2,
            u64::MAX,
            u64::MAX - 1,
            1 << 63,
            1 << 32 | 2,
            0xFFFF,
            1 << 15,
        ][r.below(9) as usize],
        3 => [
            0x1000,
            0x7FFF_FFFF_F000,
            0x7FFF_FFFF_FFFF,
            0x8000_0000_0000,
            0xFFFF_8000_0000_0000,
            0xFFFF_FFFF_8000_0000,
            0xFFFF_FFFF_FFFF_F000,
            SCRATCH_VA,
            SCRATCH_VA + PAGE - 8,
        ][r.below(9) as usize],
        4 => near.wrapping_add(r.below(1 << 16)).wrapping_sub(1 << 15),
        5 => [
            0,
            1,
            511,
            512,
            513,
            1 << 20,
            1 << 40,
            1 << 52,
            u64::MAX / PAGE + 1,
        ][r.below(9) as usize],
        6 => 1 << r.below(64),
        7 => r.below(1 << 16),
        8 => SCRATCH_VA + r.below(PAGE),
        9 => (1 << r.below(64)) - 1,
        _ => r.next(),
    }
}

/// Le fil : `calls` appels tirés au hasard.
fn fuzz(seed: u64, calls: u64) {
    let mut r = Random(seed | 1);
    let near = core::ptr::addr_of!(r) as u64;
    for _ in 0..calls {
        let n = match r.below(1000) {
            // `process_exit` et `thread_exit` : un essai sur mille.
            0 => [23, 30][r.below(2) as usize],
            1..=40 => r.below(256),
            41..=45 => r.next(),
            _ => CALLS[r.below(CALLS.len() as u64) as usize],
        };
        let n = if n == DEBUG_WRITE { n + 1 } else { n };
        let args: [u64; 6] = core::array::from_fn(|_| hostile(&mut r, near));
        raw_syscall(n, args);
    }
}

/// Appel brut : numéro quelconque, connu ou non, six arguments ; les
/// registres rendus sont jetés.
fn raw_syscall(n: u64, a: [u64; 6]) {
    // SAFETY: `syscall` entre dans le noyau, qui ne touche que `rcx`,
    // `r11` et les registres de résultat déclarés détruits ici ; la pile
    // n'est pas utilisée. Ce que l'appel fait à la mémoire de ce processus
    // (projection retirée, protection changée) peut le faire fauter
    // ensuite : c'est l'essai, son processus en meurt et le parent le voit.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") n => _,
            inlateout("rdi") a[0] => _,
            inlateout("rsi") a[1] => _,
            inlateout("rdx") a[2] => _,
            inlateout("r10") a[3] => _,
            inlateout("r8") a[4] => _,
            inlateout("r9") a[5] => _,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
}

// Entrée d'un fil : pile alignée sur 16 par le noyau ; l'appel la
// remet comme après un `call` (`rsp + 8` aligné).
core::arch::global_asm!(
    ".globl fuzz_thread_entry",
    "fuzz_thread_entry:",
    "call {main}",
    "ud2",
    main = sym thread_main,
);

unsafe extern "C" {
    fn fuzz_thread_entry();
}

extern "C" fn thread_main(seed: u64) -> ! {
    fuzz(seed, u64::MAX);
    loop {
        core::hint::spin_loop();
    }
}

fn number(text: Option<&str>, radix: u32) -> u64 {
    text.and_then(|t| u64::from_str_radix(t, radix).ok())
        .unwrap_or_else(|| process_exit(2))
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: lancé par `basalte_sys::spawn`, `word` est son mot de départ.
    let launch = unsafe { launch_block(word) }.unwrap_or_else(|_| process_exit(2));
    let seed = number(launch.args().nth(1), 16);
    let calls = number(launch.args().nth(2), 10);
    // Des objets de chaque type, aux poignées basses.
    let scratch = memory_create(1).unwrap_or_else(|_| process_exit(3));
    let rw = ACCESS_READ | ACCESS_WRITE;
    if memory_map(ME, scratch, SCRATCH_VA, 0, 1, rw).is_err() {
        process_exit(3);
    }
    let _ = endpoint_create();
    let _ = notification_create();
    let _ = process_create(4 + 8, 3, 0, 0);
    let stacks = memory_create(THREADS * STACK_PAGES).unwrap_or_else(|_| process_exit(3));
    if memory_map(ME, stacks, STACKS_VA, 0, THREADS * STACK_PAGES, rw).is_err() {
        process_exit(3);
    }
    for t in 0..THREADS {
        let spec = ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: fuzz_thread_entry as *const () as u64,
            stack: STACKS_VA + (t + 1) * STACK_PAGES * PAGE,
            arg: seed.rotate_left(16 * (t as u32 + 1)) ^ t,
            ..ThreadSpec::default()
        };
        let _ = thread_create(ME, &spec);
    }
    fuzz(seed, calls);
    process_exit(0)
}
