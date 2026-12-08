//! `init` de test de Silex (jalon 1.5) : premier processus, chargé par le
//! noyau depuis l'image de démarrage (`\silex\boot.img`). Remplacé au
//! jalon 1.7.
//!
//! Tâche 6 : deux fils du même processus qui ne cèdent jamais la main
//! comptent chacun dans un mot et attendent de voir l'autre avancer trois
//! fois (seul un ordonnanceur préemptif les fait alterner) ; pendant ce
//! temps chacun vérifie ses registres (`xmm0`, moitié haute de `ymm0` si
//! AVX, mot de contrôle x87, `r12` à `r15`) et `fs:0`. Puis `thread_set_tls`
//! et des `thread_yield`, puis `clock_now`.
#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU64, Ordering};

use silex_sys::{
    ACCESS_READ, ACCESS_WRITE, EXIT_PANIC, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, clock_now,
    debug_write, memory_create, memory_map, process_exit, thread_create, thread_exit,
    thread_set_tls, thread_yield,
};

/// Motifs des deux fils (bit 0 : mode d'arrondi x87 différent).
const PATTERN_A: u64 = 0x5A5A_0000_1111_0000;
const PATTERN_B: u64 = 0xA5A5_0000_2222_0001;
const PATTERN_A2: u64 = 0x3C3C_0000_3333_0000;
/// Pile du second fil : 16 pages à 200 Gio (hors des plages d'`init`).
const STACK_VA: u64 = 200 << 30;
const STACK_PAGES: u64 = 16;

static COUNT_A: AtomicU64 = AtomicU64::new(0);
static COUNT_B: AtomicU64 = AtomicU64::new(0);
static DONE_A: AtomicU64 = AtomicU64::new(0);
static DONE_B: AtomicU64 = AtomicU64::new(0);
/// Résultat du second fil plus un (0 : pas fini).
static RESULT_B: AtomicU64 = AtomicU64::new(0);

/// Bloc lu par `fs:0`.
#[repr(C, align(16))]
struct Tls([u64; 2]);

static TLS_A: Tls = Tls([PATTERN_A, 0]);
static TLS_B: Tls = Tls([PATTERN_B, 0]);
static TLS_A2: Tls = Tls([PATTERN_A2, 0]);

global_asm!(
    ".pushsection .text.silex_spin_check,\"ax\",@progbits",
    ".globl silex_spin_check",
    // rdi : mon compteur ; rsi : celui de l'autre ; rdx : motif ; rcx : AVX ;
    // r8 : mon drapeau de fin ; r9 : celui de l'autre (1 : fini, 2 : écart
    // vu). Rend 0, ou 1 si un registre ou `fs:0` a changé, ici ou chez
    // l'autre.
    "silex_spin_check:",
    "push rbx",
    "push rbp",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "sub rsp, 24",
    "mov r12, rdx",
    "mov r13, rdx",
    "not r13",
    "mov r14, rdx",
    "rol r14, 17",
    "mov r15, rdx",
    "ror r15, 9",
    "mov [rsp + 16], rcx",
    "movq xmm0, r12",
    "movq xmm1, r13",
    "punpcklqdq xmm0, xmm1",
    "test rcx, rcx",
    "jz 1f",
    "vinsertf128 ymm0, ymm0, xmm0, 1",
    "1:",
    "mov eax, r12d",
    "and eax, 1",
    "shl eax, 10",
    "or eax, 0x037F",
    "mov [rsp], ax",
    "fldcw [rsp]",
    "mov rbx, [rsi]",
    "xor ebp, ebp",
    "2:",
    "inc qword ptr [rdi]",
    // L'autre a vu un écart (drapeau 2) : on s'arrête aussi.
    "cmp qword ptr [r9], 2",
    "je 8f",
    "movq rax, xmm0",
    "cmp rax, r12",
    "jne 8f",
    "pshufd xmm2, xmm0, 0xEE",
    "movq rax, xmm2",
    "cmp rax, r13",
    "jne 8f",
    "cmp qword ptr [rsp + 16], 0",
    "je 3f",
    "vextractf128 xmm2, ymm0, 1",
    "movq rax, xmm2",
    "cmp rax, r12",
    "jne 8f",
    "pshufd xmm2, xmm2, 0xEE",
    "movq rax, xmm2",
    "cmp rax, r13",
    "jne 8f",
    "3:",
    "fnstcw [rsp + 8]",
    "movzx eax, word ptr [rsp + 8]",
    "mov ecx, r12d",
    "and ecx, 1",
    "shl ecx, 10",
    "or ecx, 0x037F",
    "cmp eax, ecx",
    "jne 8f",
    "mov rax, r12",
    "rol rax, 17",
    "cmp rax, r14",
    "jne 8f",
    "mov rax, r12",
    "ror rax, 9",
    "cmp rax, r15",
    "jne 8f",
    "mov rax, qword ptr fs:[0]",
    "cmp rax, r12",
    "jne 8f",
    "mov rax, [rsi]",
    "cmp rax, rbx",
    "je 4f",
    "mov rbx, rax",
    "inc ebp",
    "4:",
    "cmp ebp, 3",
    "jb 2b",
    "mov qword ptr [r8], 1",
    "cmp qword ptr [r9], 0",
    "je 2b",
    "xor eax, eax",
    "jmp 9f",
    "8:",
    "mov eax, 1",
    "mov qword ptr [r8], 2",
    "9:",
    "add rsp, 24",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbp",
    "pop rbx",
    "ret",
    ".popsection",
);

unsafe extern "C" {
    fn silex_spin_check(
        mine: *const AtomicU64,
        other: *const AtomicU64,
        pattern: u64,
        avx: u64,
        my_done: *const AtomicU64,
        other_done: *const AtomicU64,
    ) -> u64;
}

/// AVX utilisable : annoncé (`CPUID.1:ECX` bit 28), `OSXSAVE` (bit 27),
/// et `XCR0` porte SSE et AVX (bits 1 et 2).
fn avx() -> u64 {
    let ecx: u32;
    // SAFETY: `cpuid` est permis en anneau 3 ; `rbx` est sauvé à la main
    // (réservé par LLVM).
    unsafe {
        asm!(
            "mov {s}, rbx",
            "cpuid",
            "mov rbx, {s}",
            s = out(reg) _,
            inout("eax") 1u32 => _,
            inout("ecx") 0u32 => ecx,
            out("edx") _,
            options(nostack, preserves_flags),
        );
    }
    if ecx & (1 << 28) == 0 || ecx & (1 << 27) == 0 {
        return 0;
    }
    let xcr0: u32;
    // SAFETY: `xgetbv` permis en anneau 3 quand `CR4.OSXSAVE` est levé
    // (bit 27 vu ci-dessus).
    unsafe {
        asm!("xgetbv", in("ecx") 0u32, out("eax") xcr0, out("edx") _, options(nomem, nostack, preserves_flags));
    }
    u64::from(xcr0 & 6 == 6)
}

/// Mot à `fs:0`.
fn fs0() -> u64 {
    let v: u64;
    // SAFETY: la base de `FS` du fil désigne un bloc `Tls` de ce programme.
    unsafe {
        asm!("mov {v}, qword ptr fs:[0]", v = out(reg) v, options(nostack, readonly, preserves_flags))
    };
    v
}

fn spin(
    mine: &AtomicU64,
    other: &AtomicU64,
    pattern: u64,
    done: &AtomicU64,
    other_done: &AtomicU64,
) -> u64 {
    // SAFETY: la fonction en assembleur ne lit et n'écrit que les quatre
    // mots désignés (atomiques, vivants : statiques) et sa pile ; elle
    // rend les registres préservés de l'ABI.
    unsafe { silex_spin_check(mine, other, pattern, avx(), done, other_done) }
}

/// Second fil : `rdi` = 0.
extern "C" fn thread_b(_arg: u64) -> ! {
    let r = spin(&COUNT_B, &COUNT_A, PATTERN_B, &DONE_B, &DONE_A);
    RESULT_B.store(r + 1, Ordering::SeqCst);
    thread_exit()
}

fn say(line: &[u8]) {
    if debug_write(line).is_err() {
        process_exit(EXIT_PANIC);
    }
}

fn fail(line: &[u8]) -> ! {
    say(line);
    process_exit(EXIT_PANIC)
}

/// Écrit `prefix`, `n` en décimal, puis un saut de ligne.
fn say_number(prefix: &[u8], n: u64) {
    let mut buf = [0u8; 64];
    let mut at = prefix.len();
    buf[..at].copy_from_slice(prefix);
    let mut digits = [0u8; 20];
    let mut len = 0;
    let mut v = n;
    loop {
        digits[len] = b'0' + (v % 10) as u8;
        len += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for d in digits[..len].iter().rev() {
        buf[at] = *d;
        at += 1;
    }
    buf[at] = b'\n';
    say(&buf[..=at]);
}

/// Point d'entrée, appelé par `_start` (`silex-sys`) avec `rdi` = 0.
#[unsafe(no_mangle)]
extern "C" fn silex_main(_arg: u64) -> ! {
    say(b"init: hello\n");
    let me = u64::from(INIT_SELF);
    let stack = memory_create(STACK_PAGES).unwrap_or_else(|_| fail(b"init: stack FAILED\n"));
    if memory_map(
        me,
        stack,
        STACK_VA,
        0,
        STACK_PAGES,
        ACCESS_READ | ACCESS_WRITE,
    )
    .is_err()
    {
        fail(b"init: stack map FAILED\n");
    }
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: thread_b as *const () as u64,
        stack: STACK_VA + STACK_PAGES * 4096,
        fs_base: core::ptr::from_ref(&TLS_B) as u64,
        ..ThreadSpec::default()
    };
    if thread_create(me, &spec).is_err() {
        fail(b"init: thread_create FAILED\n");
    }
    if thread_set_tls(core::ptr::from_ref(&TLS_A) as u64).is_err() {
        fail(b"tls: FAILED\n");
    }
    let r = spin(&COUNT_A, &COUNT_B, PATTERN_A, &DONE_A, &DONE_B);
    while RESULT_B.load(Ordering::SeqCst) == 0 {
        thread_yield();
    }
    if r != 0 || RESULT_B.load(Ordering::SeqCst) != 1 {
        fail(b"fpu: FAILED (registers or fs:0 of one thread seen by the other)\n");
    }
    say(b"sched: alternated 3 times\n");
    // Nouvelle base, puis des changements de fil : `fs:0` la suit.
    if thread_set_tls(core::ptr::from_ref(&TLS_A2) as u64).is_err() || fs0() != PATTERN_A2 {
        fail(b"tls: FAILED\n");
    }
    for _ in 0..3 {
        thread_yield();
    }
    if fs0() != PATTERN_A2 || thread_set_tls(1 << 47).is_ok() {
        fail(b"tls: FAILED\n");
    }
    say(b"tls: ok\n");
    say(b"fpu: ok\n");
    let early = clock_now(0).unwrap_or(0);
    let late = clock_now(0).unwrap_or(0);
    if early == 0 || late < early || clock_now(2).is_ok() {
        fail(b"clock: FAILED\n");
    }
    match clock_now(1) {
        Ok(ns) => say_number(b"clock: utc ", ns / 1_000_000_000),
        Err(_) => say(b"clock: utc absent\n"),
    }
    process_exit(0)
}
