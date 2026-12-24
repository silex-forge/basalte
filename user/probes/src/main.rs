//! Sondes de Basalte (jalons 1.5 à 1.7) : l'`init` de test des jalons 1.5
//! et 1.6, devenu au jalon 1.7 le service `probes`, lancé par le vrai
//! `init` depuis le manifeste `probes` avec les capacités de départ aux
//! mêmes indices (2 à 7). Il éprouve le noyau depuis l'anneau 3 et se
//! termine avec 0 ; `init` écrit alors `init: all checks passed`.
//!
//! Tâche 6 du jalon 1.5 : deux fils du même processus qui ne cèdent jamais
//! la main comptent chacun dans un mot et attendent de voir l'autre avancer
//! trois fois (seul un ordonnanceur préemptif les fait alterner) ; pendant
//! ce temps chacun vérifie ses registres (`xmm0`, moitié haute de `ymm0` si
//! AVX, mot de contrôle x87, `r12` à `r15`) et `fs:0`. Puis `thread_set_tls`
//! et des `thread_yield`, puis `clock_now`.
#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use basalte_abi::reference::reference_round;
use basalte_acpi::enumerate::{CopyView, RSDP_SIGNATURE};
use basalte_manifest::StartWord;
use basalte_manifest::start::{START_BYTES, StartBlock, start_block_address};
use basalte_sys::{
    ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, BUFFER_ACCEPT, CACHE_UNCACHED,
    CACHE_WRITE_COMBINING, CAUSE_EXITED, CAUSE_FAULT, CAUSE_KILLED, DUPLICATE_SET_TAG, EXIT_KILLED,
    EXIT_PANIC, Error, INFO_CACHE_SHIFT, INFO_CACHE_WRITE_COMBINING, INFO_NOTIFICATION,
    INIT_ACPI_TABLES, INIT_DMA_ARENA, INIT_FRAMEBUFFER, INIT_INTERRUPT_ROOT, INIT_KERNEL_LOG,
    INIT_SELF, MAX_MAP_PAGES, Message, ObjectType, PROCESS_CREATED, PROCESS_DEAD, PROCESS_RUNNING,
    Rights, Syscall, THREAD_SPEC_VERSION, ThreadSpec, USER_END, clock_now, debug_write,
    endpoint_create, endpoint_revoke, futex_wait, futex_wake, handle_close, handle_duplicate,
    handle_info, info_word, interrupt_ack, interrupt_bind, interrupt_create, interrupt_msi_message,
    interrupt_trigger, interrupt_trigger_at_rest, interrupt_trigger_stuck,
    interrupt_trigger_vector, memory_create, memory_derive, memory_map, memory_physical,
    memory_protect, memory_unmap, message_info, notification_bind, notification_create, notify,
    object_destroy, process_create, process_exit, process_fault, process_grant, process_kill,
    process_set_budget, process_start, process_status, reply, syscall, system_direct_switches,
    system_interrupt_counts, system_interrupt_strays, system_stats, thread_create, thread_exit,
    thread_set_tls, thread_yield, wait,
};
use basalte_sys::{call, receive, reply_receive};

mod smp;

/// Marque d'un programme de test (`xtask`, `TEST_BUILD_MARKER`) :
/// `cargo xtask dist` refuse une image de démarrage qui la porte (les
/// sondes n'entrent jamais dans l'archive).
#[used]
static TEST_BUILD: [u8; 26] = *b"BASALTE-TEST-BUILD: probes";

/// Motifs des deux fils (bit 0 : mode d'arrondi x87 différent).
const PATTERN_A: u64 = 0x5A5A_0000_1111_0000;
const PATTERN_B: u64 = 0xA5A5_0000_2222_0001;
const PATTERN_A2: u64 = 0x3C3C_0000_3333_0000;
/// Processus enfant : code, pile, page partagée, page sonde (même adresse
/// dans `init` pour la page partagée).
/// Base du noyau (`basalte_boot_info::KERNEL_BASE`), lue par une sonde.
const KERNEL_BASE: u64 = 0xFFFF_FFFF_8000_0000;
const CHILD_CODE_VA: u64 = 300 << 30;
const CHILD_STACK_VA: u64 = 301 << 30;
const SHARED_VA: u64 = 302 << 30;
const PROBE_VA: u64 = 303 << 30;
const PATTERN_C: u64 = 0xC3C3_0000_4444_0001;
/// Pile du second fil : 16 pages à 200 Gio (hors des plages d'`init`).
const STACK_VA: u64 = 200 << 30;
const STACK_PAGES: u64 = 16;

static COUNT_A: AtomicU64 = AtomicU64::new(0);
static COUNT_B: AtomicU64 = AtomicU64::new(0);
static DONE_A: AtomicU64 = AtomicU64::new(0);
static DONE_B: AtomicU64 = AtomicU64::new(0);
/// Résultat du second fil plus un (0 : pas fini).
static RESULT_B: AtomicU64 = AtomicU64::new(0);

/// Notification des deux fils en attente, et ce que chacun a reçu : bits,
/// et rang de réveil au-dessus du bit 32 (0 : pas encore réveillé).
static WAIT_ON: AtomicU64 = AtomicU64::new(0);
static WOKEN: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static WAKE_RANK: AtomicU64 = AtomicU64::new(0);

/// Bloc lu par `fs:0`.
#[repr(C, align(16))]
struct Tls([u64; 2]);

static TLS_A: Tls = Tls([PATTERN_A, 0]);
static TLS_B: Tls = Tls([PATTERN_B, 0]);
static TLS_A2: Tls = Tls([PATTERN_A2, 0]);

global_asm!(
    ".pushsection .text.basalte_spin_check,\"ax\",@progbits",
    // Code copié tel quel dans le processus enfant (indépendant de sa
    // position) : `basalte_child_entry`, puis `basalte_spin_check`.
    ".globl basalte_child_start",
    "basalte_child_start:",
    // rdi : page partagée (mots : 0 compteur d'init, 1 le mien, 2 fin
    // d'init, 3 ma fin, 4 mon résultat + 1, 5 mon `fs:0`, 6 motif, 7 AVX,
    // 8 page sonde retirée, 9 lectures de la sonde, 10 lecture périmée).
    "basalte_child_entry:",
    "mov rbx, rdi",
    "lea rdi, [rbx + 8]",
    "lea rsi, [rbx]",
    "mov rdx, [rbx + 48]",
    "mov rcx, [rbx + 56]",
    "lea r8, [rbx + 24]",
    "lea r9, [rbx + 16]",
    "call basalte_spin_check",
    "inc rax",
    "mov [rbx + 32], rax",
    // Lit la page sonde tant qu'elle est là ; une lecture servie après
    // l'annonce de son retrait est périmée.
    "movabs r12, {probe}",
    "5:",
    "mov r10, [rbx + 64]",
    "mov rax, [r12]",
    "test r10, r10",
    "jz 6f",
    "mov qword ptr [rbx + 80], 1",
    "6:",
    "inc qword ptr [rbx + 72]",
    "jmp 5b",
    ".globl basalte_spin_check",
    // rdi : mon compteur ; rsi : celui de l'autre ; rdx : motif ; rcx : AVX ;
    // r8 : mon drapeau de fin ; r9 : celui de l'autre (1 : fini, 2 : écart
    // vu). Rend 0, ou 1 si un registre ou `fs:0` a changé, ici ou chez
    // l'autre.
    "basalte_spin_check:",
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
    ".globl basalte_child_end",
    "basalte_child_end:",
    ".popsection",
    probe = const PROBE_VA,
);

global_asm!(
    ".pushsection .text.basalte_kids,\"ax\",@progbits",
    // Code copié tel quel dans les enfants de `tree_phase` (indépendant de
    // sa position) ; `rdi` : page partagée (mots : 0 notification à
    // signaler, 1 « a continué après `notify` », 2 poignée de soi-même, 3
    // « a repris après sa mise à mort », 4 notification de fin du
    // petit-enfant, 5 résultat de `thread_create` chez lui plus un, 6
    // résultat de `process_create` plus un, 7 poignée du petit-enfant ;
    // octet 512 : `ThreadSpec` de son fil).
    ".globl basalte_kids_start",
    "basalte_kids_start:",
    // Bande moins prioritaire : réveille `init` par `notify`, puis note
    // qu'il a continué.
    ".globl basalte_kid_notify",
    "basalte_kid_notify:",
    "mov rbx, rdi",
    "mov rdi, [rbx]",
    "mov esi, 1",
    "mov eax, {notify}",
    "syscall",
    "mov qword ptr [rbx + 8], 1",
    "2:",
    "pause",
    "jmp 2b",
    // Se tue pendant un appel : ne doit jamais reprendre.
    ".globl basalte_kid_self_kill",
    "basalte_kid_self_kill:",
    "mov rbx, rdi",
    "mov rdi, [rbx + 16]",
    "mov eax, {kill}",
    "syscall",
    "mov qword ptr [rbx + 24], 1",
    "3:",
    "pause",
    "jmp 3b",
    // Crée un petit-enfant (notification de fin reçue par
    // `process_grant`) et un fil chez lui, jamais démarré : sa référence
    // le garde en vie si personne ne le tue. Puis tourne.
    ".globl basalte_kid_tree",
    "basalte_kid_tree:",
    "mov rbx, rdi",
    "mov edi, {quota}",
    "mov esi, 1",
    "mov rdx, [rbx + 32]",
    "mov r10d, {bit}",
    "mov eax, {create}",
    "syscall",
    "inc rax",
    "mov [rbx + 48], rax",
    "mov [rbx + 56], rdi",
    "lea rsi, [rbx + 512]",
    "mov eax, {thread}",
    "syscall",
    "inc rax",
    "mov [rbx + 40], rax",
    "4:",
    "pause",
    "jmp 4b",
    // Sonde de `budget_phase` : tourne sans fin.
    ".globl basalte_kid_spin",
    "basalte_kid_spin:",
    "pause",
    "jmp basalte_kid_spin",
    // Mesure de `bench_phase` : cède sans fin.
    ".globl basalte_kid_yield",
    "basalte_kid_yield:",
    "mov eax, {yield_}",
    "syscall",
    "jmp basalte_kid_yield",
    // Parent de `orphan_phase` (mots 8 à 14 de la page partagée : 8
    // mémoire du code, 9 page partagée, 10 poignée `MANAGE` de soi-même,
    // 11 « prêt à démarrer l'enfant » (1) ou « échec » (2), 12 poignée de
    // soi chez l'enfant ;
    // octet 1024 : `ThreadSpec` du fil de l'enfant) : crée un enfant, y
    // projette code et page, lui donne sa propre poignée, y crée un fil,
    // le démarre, puis tourne.
    ".globl basalte_kid_orphan_parent",
    "basalte_kid_orphan_parent:",
    "mov rbx, rdi",
    "mov edi, {quota}",
    "xor esi, esi",
    "xor edx, edx",
    "xor r10d, r10d",
    "mov eax, {create}",
    "syscall",
    "test rax, rax",
    "jnz 9f",
    "mov r12, rdi",
    "mov rdi, r12",
    "mov rsi, [rbx + 64]",
    "mov rdx, {code_va}",
    "xor r10d, r10d",
    "mov r8d, 1",
    "mov r9d, {rx}",
    "mov eax, {map}",
    "syscall",
    "test rax, rax",
    "jnz 9f",
    "mov rdi, r12",
    "mov rsi, [rbx + 72]",
    "mov rdx, {shared_va}",
    "xor r10d, r10d",
    "mov r8d, 1",
    "mov r9d, {rw}",
    "mov eax, {map}",
    "syscall",
    "test rax, rax",
    "jnz 9f",
    "mov rdi, r12",
    "mov rsi, [rbx + 80]",
    "mov edx, {manage}",
    "mov eax, {grant}",
    "syscall",
    "test rax, rax",
    "jnz 9f",
    "mov [rbx + 96], rdi",
    "mov rdi, r12",
    "lea rsi, [rbx + 1024]",
    "mov eax, {thread}",
    "syscall",
    "test rax, rax",
    "jnz 9f",
    // « Prêt » est écrit AVANT le démarrage : l'enfant tue ce parent dès
    // qu'il tourne, et rien ne garantit que le parent reprenne entre le
    // retour de `process_start` et une écriture (0.8.1 : vu sous charge,
    // « parent ready 0 » alors que tout avait réussi).
    "mov qword ptr [rbx + 88], 1",
    "5:",
    "mov rdi, r12",
    "mov eax, {start}",
    "syscall",
    "cmp rax, {would_block}",
    "je 5b",
    "test rax, rax",
    "jnz 9f",
    "6:",
    "pause",
    "jmp 6b",
    "9:",
    "mov qword ptr [rbx + 88], 2",
    "jmp 6b",
    // Fil de l'enfant : charge un état étendu non initial (`xmm0` à
    // `xmm7`), le note (mot 13), tue son propre parent (mot 14 : résultat
    // plus un, s'il reprend avant que le démontage ne l'atteigne ; sur un
    // autre cœur, ce démontage peut le finir avant), puis calcule seul,
    // l'état toujours chargé, jusqu'à sa fin.
    ".globl basalte_kid_orphan_child",
    "basalte_kid_orphan_child:",
    "mov rbx, rdi",
    "mov rax, {pattern}",
    "movq xmm0, rax",
    "punpcklqdq xmm0, xmm0",
    "movdqa xmm1, xmm0",
    "movdqa xmm2, xmm0",
    "movdqa xmm3, xmm0",
    "movdqa xmm4, xmm0",
    "movdqa xmm5, xmm0",
    "movdqa xmm6, xmm0",
    "movdqa xmm7, xmm0",
    "mov qword ptr [rbx + 104], 1",
    "mov rdi, [rbx + 96]",
    "mov eax, {kill}",
    "syscall",
    "inc rax",
    "mov [rbx + 112], rax",
    "7:",
    "paddq xmm0, xmm1",
    "pause",
    "jmp 7b",
    ".globl basalte_kids_end",
    "basalte_kids_end:",
    ".popsection",
    notify = const Syscall::Notify.number(),
    kill = const Syscall::ProcessKill.number(),
    create = const Syscall::ProcessCreate.number(),
    thread = const Syscall::ThreadCreate.number(),
    yield_ = const Syscall::ThreadYield.number(),
    map = const Syscall::MemoryMap.number(),
    grant = const Syscall::ProcessGrant.number(),
    start = const Syscall::ProcessStart.number(),
    would_block = const Error::WouldBlock as u64,
    quota = const GRANDCHILD_QUOTA,
    bit = const END_GRANDCHILD,
    code_va = const KID_CODE_VA,
    shared_va = const KID_SHARED_VA,
    rx = const ACCESS_READ | ACCESS_EXECUTE,
    rw = const ACCESS_READ | ACCESS_WRITE,
    manage = const Rights::MANAGE.bits(),
    pattern = const ORPHAN_PATTERN,
);

global_asm!(
    ".pushsection .text.basalte_probes,\"ax\",@progbits",
    // Sondes fautives, copiées telles quelles dans un processus enfant
    // (indépendantes de leur position) ; chacune meurt d'une faute de page.
    ".globl basalte_probes_start",
    "basalte_probes_start:",
    // Déréférence de l'adresse 0.
    ".globl basalte_probe_null",
    "basalte_probe_null:",
    "xor eax, eax",
    ".globl basalte_faulting_load",
    "basalte_faulting_load:",
    "mov rax, [rax]",
    "ud2",
    // Pile qui déborde : empile sans fin jusqu'à la page sous la pile.
    ".globl basalte_probe_overflow",
    "basalte_probe_overflow:",
    "push rax",
    "jmp basalte_probe_overflow",
    // Lecture de la première page du noyau (`KERNEL_BASE`).
    ".globl basalte_probe_kernel",
    "basalte_probe_kernel:",
    "movabs rax, {kernel}",
    "mov rax, [rax]",
    "ud2",
    // `AC` levé (relu : sinon faute de page à 0), puis `ud2` : l'exception
    // entre par le chemin commun ; le noyau de développement panique si son
    // gestionnaire tourne avec `AC` (`clac` manquant).
    ".globl basalte_probe_ac",
    "basalte_probe_ac:",
    "pushfq",
    "or dword ptr [rsp], {ac}",
    "popfq",
    "pushfq",
    "pop rax",
    "test eax, {ac}",
    "jnz 2f",
    "xor eax, eax",
    "mov rax, [rax]",
    "2:",
    "ud2",
    // `AC` levé, puis tourne sans fin : les interruptions de la minuterie
    // (et la NMI du scénario `nmi-user`) arrivent avec `AC` levé.
    ".globl basalte_probe_ac_spin",
    "basalte_probe_ac_spin:",
    "pushfq",
    "or dword ptr [rsp], {ac}",
    "popfq",
    "3:",
    "pause",
    "jmp 3b",
    // `rsp` non canonique, puis des appels (numéro invalide) en boucle :
    // chaque retour par `sysretq` (appel) ou `iretq` (minuterie) rend ce
    // `rsp` sans que le noyau faute (relecture du jalon 1.5, mineur 1).
    ".globl basalte_probe_rsp_spin",
    "basalte_probe_rsp_spin:",
    "mov rax, {noncanonical}",
    "mov rsp, rax",
    "4:",
    "mov eax, 0xFFFF",
    "syscall",
    "jmp 4b",
    ".globl basalte_probes_end",
    "basalte_probes_end:",
    ".popsection",
    kernel = const KERNEL_BASE,
    ac = const RFLAGS_AC,
    noncanonical = const NONCANONICAL_RSP,
);

/// `rsp` non canonique de la sonde `basalte_probe_rsp_spin`.
const NONCANONICAL_RSP: u64 = 0x8000_0000_0000_0000;

/// `RFLAGS.AC` (bit 18).
const RFLAGS_AC: u32 = 1 << 18;

unsafe extern "C" {
    static basalte_probes_start: u8;
    static basalte_probes_end: u8;
    fn basalte_probe_null();
    static basalte_faulting_load: u8;
    fn basalte_probe_overflow();
    fn basalte_probe_kernel();
    fn basalte_probe_ac();
    fn basalte_probe_ac_spin();
    fn basalte_probe_rsp_spin();
    static basalte_kids_start: u8;
    static basalte_kids_end: u8;
    fn basalte_kid_notify();
    fn basalte_kid_self_kill();
    fn basalte_kid_tree();
    fn basalte_kid_spin();
    fn basalte_kid_yield();
    fn basalte_kid_orphan_parent();
    fn basalte_kid_orphan_child();
    static basalte_child_start: u8;
    static basalte_child_end: u8;
    fn basalte_child_entry();
    fn basalte_spin_check(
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
    unsafe { basalte_spin_check(mine, other, pattern, avx(), done, other_done) }
}

basalte_sys::thread_entry!(thread_b_entry => thread_b);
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
    say_numbers(&[(prefix, n)], b"");
}

/// Écrit chaque texte suivi de son nombre en décimal, puis `end` et un
/// saut de ligne (au plus 128 octets).
fn say_numbers(parts: &[(&[u8], u64)], end: &[u8]) {
    let mut buf = [0u8; 128];
    let mut at = 0;
    for (text, n) in parts {
        buf[at..at + text.len()].copy_from_slice(text);
        at += text.len();
        at = push_number(&mut buf, at, *n);
    }
    buf[at..at + end.len()].copy_from_slice(end);
    at += end.len();
    buf[at] = b'\n';
    say(&buf[..=at]);
}

/// Écrit `n` en décimal dans `buf` à partir de `at` ; rend la fin.
fn push_number(buf: &mut [u8], mut at: usize, n: u64) -> usize {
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
    at
}

/// Mot `i` de la page partagée.
fn shared(i: usize) -> &'static AtomicU64 {
    // SAFETY: la page partagée est projetée RW à `SHARED_VA` (alignée sur
    // une page) avant tout appel ; ses 512 mots ne sont lus et écrits
    // qu'atomiquement, ici et dans l'enfant.
    unsafe { &*((SHARED_VA as *const AtomicU64).add(i)) }
}

/// Deux processus qui ne cèdent jamais alternent en gardant chacun leurs
/// registres ; puis une page de l'enfant est retirée pendant qu'il est
/// inactif : rechargé, il ne doit plus la lire.
fn child_phase() {
    let me = u64::from(INIT_SELF);
    let rw = ACCESS_READ | ACCESS_WRITE;
    // Notification de fin de l'enfant : signalée quand il est `Dead`.
    let ended = notification_create().unwrap_or_else(|_| fail(b"probes: child FAILED\n"));
    let child =
        process_create(64, 0, ended, CHILD_END).unwrap_or_else(|_| fail(b"probes: child FAILED\n"));
    let code = memory_create(1).unwrap_or_else(|_| fail(b"probes: child code FAILED\n"));
    let page = memory_create(1).unwrap_or_else(|_| fail(b"probes: shared FAILED\n"));
    let stack = memory_create(4).unwrap_or_else(|_| fail(b"probes: child stack FAILED\n"));
    let probe = memory_create(1).unwrap_or_else(|_| fail(b"probes: probe FAILED\n"));
    // Code écrit par une projection RW d'init, retirée, puis projeté RX
    // chez l'enfant : la mémoire est scellée.
    let start = core::ptr::addr_of!(basalte_child_start) as u64;
    let len = core::ptr::addr_of!(basalte_child_end) as u64 - start;
    if len > 4096
        || memory_map(me, code, CHILD_CODE_VA, 0, 1, rw).is_err()
        || memory_map(me, page, SHARED_VA, 0, 1, rw).is_err()
    {
        fail(b"probes: child setup FAILED\n");
    }
    // SAFETY: `len` octets du texte d'init (lisible) vers la page de code
    // fraîchement projetée RW, sans recouvrement.
    unsafe {
        core::ptr::copy_nonoverlapping(start as *const u8, CHILD_CODE_VA as *mut u8, len as usize)
    };
    shared(5).store(PATTERN_C, Ordering::SeqCst);
    shared(6).store(PATTERN_C, Ordering::SeqCst);
    shared(7).store(avx(), Ordering::SeqCst);
    if memory_unmap(me, CHILD_CODE_VA, 1).is_err()
        || memory_map(
            child,
            code,
            CHILD_CODE_VA,
            0,
            1,
            ACCESS_READ | ACCESS_EXECUTE,
        )
        .is_err()
        || memory_map(me, code, CHILD_CODE_VA, 0, 1, rw).is_ok()
        || memory_map(child, page, SHARED_VA, 0, 1, rw).is_err()
        || memory_map(child, stack, CHILD_STACK_VA, 0, 4, rw).is_err()
        || memory_map(child, probe, PROBE_VA, 0, 1, ACCESS_READ).is_err()
    {
        fail(b"probes: child maps FAILED\n");
    }
    let entry = basalte_child_entry as *const () as u64 - start + CHILD_CODE_VA;
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry,
        stack: CHILD_STACK_VA + 4 * 4096,
        fs_base: SHARED_VA + 5 * 8,
        arg: SHARED_VA,
        ..ThreadSpec::default()
    };
    if thread_create(child, &spec).is_err() {
        fail(b"probes: child thread FAILED\n");
    }
    // Son fil attend `process_start`.
    if process_status(child).map(|s| s.state) != Ok(PROCESS_CREATED)
        || process_start(child).is_err()
    {
        fail(b"probes: child start FAILED\n");
    }
    // `fs:0` d'init vaut alors `PATTERN_A2` (après `thread_set_tls`).
    if thread_set_tls(core::ptr::from_ref(&TLS_A2) as u64).is_err() {
        fail(b"tls: FAILED\n");
    }
    let r = spin(shared(0), shared(1), PATTERN_A2, shared(2), shared(3));
    while shared(4).load(Ordering::SeqCst) == 0 {
        thread_yield();
    }
    if r != 0 || shared(4).load(Ordering::SeqCst) != 1 {
        fail(b"fpu: FAILED (registers or fs:0 seen across processes)\n");
    }
    // L'enfant lit sa page sonde ; init tourne, l'enfant est inactif : le
    // retrait doit évincer sa case, et son rechargement la vider.
    while shared(9).load(Ordering::SeqCst) < 1000 {
        thread_yield();
    }
    if memory_unmap(child, PROBE_VA, 1).is_err() {
        fail(b"pcid: unmap FAILED\n");
    }
    shared(8).store(1, Ordering::SeqCst);
    let reads = shared(9).load(Ordering::SeqCst);
    for _ in 0..20 {
        thread_yield();
    }
    if shared(10).load(Ordering::SeqCst) != 0 || shared(9).load(Ordering::SeqCst) > reads + 1 {
        fail(b"pcid: FAILED (a page removed while inactive was read after reload)\n");
    }
    say(b"pcid: page removed while inactive unreadable after reload\n");
    // L'enfant a fauté en relisant la page retirée : il meurt, lui seul
    // (init tourne), son démontage fini avant la notification.
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    if wait(ended, deadline) != Ok(CHILD_END) {
        fail(b"fault: FAILED (no end notification)\n");
    }
    let s = process_status(child).unwrap_or_else(|_| fail(b"fault: status FAILED\n"));
    // Lecture d'une page absente en mode utilisateur : code d'erreur 4.
    let expected = page_fault(4);
    if s.state != expected || s.code != PROBE_VA || s.used != 0 || s.cpu_ns == 0 {
        fail(b"fault: FAILED (status of the faulty child)\n");
    }
    say(b"fault: faulty child killed alone, dead with vector 14 at its address\n");
}

/// Bit de la notification de fin de l'enfant.
const CHILD_END: u64 = 1 << 3;

/// Fils en attente arrivés au seuil de leur `wait` (bit 0 ou 1).
static WAIT_ARRIVED: AtomicU64 = AtomicU64::new(0);

basalte_sys::thread_entry!(waiter_entry => waiter);
/// Fil en attente (`arg` : 0 ou 1) : `wait` sans échéance, puis note ses
/// bits et son rang de réveil.
extern "C" fn waiter(arg: u64) -> ! {
    WAIT_ARRIVED.fetch_or(1 << arg, Ordering::SeqCst);
    let bits = wait(WAIT_ON.load(Ordering::SeqCst), u64::MAX).unwrap_or(0);
    let rank = WAKE_RANK.fetch_add(1, Ordering::SeqCst) + 1;
    WOKEN[arg as usize & 1].store(bits | rank << 32, Ordering::SeqCst);
    thread_exit()
}

basalte_sys::thread_entry!(selector_setter_entry => selector_setter);
/// Fil qui charge le sélecteur de données de l'anneau 3 dans `DS`, `ES`,
/// `FS` et `GS`, puis sort.
extern "C" fn selector_setter(_arg: u64) -> ! {
    // SAFETY: 0x1b est le segment de données de l'anneau 3 (DPL 3, déjà
    // « accédé ») ; la base de `FS` de ce fil devient 0, sans usage ici.
    unsafe {
        asm!(
            "mov ds, {s:x}",
            "mov es, {s:x}",
            "mov fs, {s:x}",
            "mov gs, {s:x}",
            s = in(reg) 0x1bu16,
            options(nostack, preserves_flags),
        );
    }
    thread_exit()
}

/// Sélecteurs `DS`, `ES`, `FS`, `GS` de ce fil.
fn data_selectors() -> [u16; 4] {
    let (ds, es, fs, gs): (u16, u16, u16, u16);
    // SAFETY: lecture des registres de segment, sans effet.
    unsafe {
        asm!(
            "mov {0:x}, ds",
            "mov {1:x}, es",
            "mov {2:x}, fs",
            "mov {3:x}, gs",
            out(reg) ds,
            out(reg) es,
            out(reg) fs,
            out(reg) gs,
            options(nomem, nostack, preserves_flags),
        );
    }
    [ds, es, fs, gs]
}

/// Sélecteurs de données remis à zéro à chaque changement de fil
/// (relecture du jalon 1.5, noyau, M4) : ceux qu'un autre fil a chargés
/// ne passent jamais à celui qui reprend (canal caché entre processus).
fn selector_phase() {
    let done = notification_create().unwrap_or_else(|_| fail(b"selectors: create FAILED\n"));
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: selector_setter_entry as *const () as u64,
        stack: STACK_VA + STACK_PAGES / 2 * 4096,
        handles: done << 32,
        end_bits: 1,
        ..ThreadSpec::default()
    };
    if thread_create(u64::from(INIT_SELF), &spec).is_err() {
        fail(b"selectors: thread FAILED\n");
    }
    if wait(done, u64::MAX) != Ok(1) {
        fail(b"selectors: end FAILED\n");
    }
    if data_selectors() != [0; 4] {
        fail(b"selectors: FAILED (data selectors of another thread kept)\n");
    }
    let _ = handle_close(done);
}

/// Notifications : bits rendus et effacés ; une échéance jamais servie en
/// avance (init seul prêt : le cœur se repose jusqu'au battement) ; deux
/// fils en attente réveillés dans l'ordre d'arrivée, chacun avec ses bits.
fn wait_phase() {
    let n = notification_create().unwrap_or_else(|_| fail(b"wait: create FAILED\n"));
    if notify(n, 0b101).is_err()
        || notify(n, 0b10).is_err()
        || wait(n, 0) != Ok(0b111)
        || wait(n, 0) != Err(Error::WouldBlock)
    {
        fail(b"wait: bits FAILED\n");
    }
    let start = clock_now(0).unwrap_or(0);
    let deadline = start + 30_000_000;
    if wait(n, deadline) != Err(Error::TimedOut) || clock_now(0).unwrap_or(0) < deadline {
        fail(b"wait: deadline FAILED\n");
    }
    WAIT_ON.store(n, Ordering::SeqCst);
    // Fin de chaque fil signalée par sa notification de fin (bit 0 ou 1).
    let done = notification_create().unwrap_or_else(|_| fail(b"wait: create FAILED\n"));
    let pause = notification_create().unwrap_or_else(|_| fail(b"wait: create FAILED\n"));
    // La pile du second fil (fini) sert aux deux : 8 pages chacun.
    for i in 0..2 {
        let spec = ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: waiter_entry as *const () as u64,
            stack: STACK_VA + (i + 1) * STACK_PAGES / 2 * 4096,
            arg: i,
            handles: done << 32,
            end_bits: 1 << i,
            ..ThreadSpec::default()
        };
        if thread_create(u64::from(INIT_SELF), &spec).is_err() {
            fail(b"wait: thread FAILED\n");
        }
        // Le fil `i` attend avant que le suivant ne naisse : au seuil de
        // son `wait`, puis le temps d'y entrer (sur un seul cœur, le
        // tourniquet l'y mène ; sur plusieurs, il tourne ailleurs).
        while WAIT_ARRIVED.load(Ordering::SeqCst) & 1 << i == 0 {
            thread_yield();
        }
        if wait(pause, clock_now(0).unwrap_or(0) + 20_000_000) != Err(Error::TimedOut) {
            fail(b"wait: pause FAILED\n");
        }
    }
    let _ = handle_close(pause);
    let mut ended = 0;
    // Un réveil, puis sa fin, puis l'autre : les rangs ne se croisent pas
    // quand les deux fils tournent sur deux cœurs.
    for (bits, end) in [(1, 0b01), (2, 0b10)] {
        if notify(n, bits).is_err() {
            fail(b"wait: notify FAILED\n");
        }
        while ended & end == 0 {
            ended |= wait(done, u64::MAX).unwrap_or_else(|_| fail(b"wait: end FAILED\n"));
        }
    }
    if WOKEN[0].load(Ordering::SeqCst) != 1 | 1 << 32
        || WOKEN[1].load(Ordering::SeqCst) != 2 | 2 << 32
    {
        fail(b"wait: FAILED (waiters not woken in order of arrival)\n");
    }
    say(b"wait: deadline never early, waiters woken in order, thread ends notified\n");
    // Le cœur s'est reposé pendant l'échéance, réveillé par la minuterie.
    let root = u64::from(INIT_INTERRUPT_ROOT);
    match system_stats(root, 0) {
        Ok(s) if s.free > 0 && s.free <= s.total && s.idle_ns > 0 && s.cpus >= 1 => {
            if s.idle_timer_wakes == 0 {
                fail(b"idle: FAILED (no timer interrupt taken while resting)\n");
            }
        }
        _ => fail(b"stats: FAILED\n"),
    }
    say(b"idle: timer interrupts taken while the core rested\n");
    // Un cœur au-delà de ceux qui servent des fils (0.16.0 : tous les cœurs
    // en service) est refusé.
    let cpus = basalte_sys::cpu_count().unwrap_or(1);
    if system_stats(root, cpus).is_ok() || system_stats(u64::from(INIT_SELF), 0).is_ok() {
        fail(b"stats: FAILED (refusals)\n");
    }
    // A18 (0.12.0) : le nombre de cœurs, sans capacité, est celui que la
    // racine lit.
    if system_stats(root, 0).map(|s| s.cpus) != basalte_sys::cpu_count() {
        fail(b"stats: FAILED (cpu count without capability)\n");
    }
}
/// Adresse utilisateur jamais projetée (`futex_wait` y rend `BadAddress`).
const FUTEX_UNMAPPED_VA: u64 = 310 << 30;

/// Mot sur lequel attendent les fils de `futex_phase`.
static FUTEX_WORD: AtomicU32 = AtomicU32::new(0);
/// Fils de `futex_phase` réveillés avec le mot à 1.
static FUTEX_WOKEN: AtomicU64 = AtomicU64::new(0);

/// Fils de `futex_phase` arrivés au seuil de leur `futex_wait`.
static FUTEX_ARRIVED: AtomicU64 = AtomicU64::new(0);

basalte_sys::thread_entry!(futex_sleeper_entry => futex_sleeper);
/// Fil de `futex_phase` : attend tant que le mot vaut 0.
extern "C" fn futex_sleeper(_: u64) -> ! {
    FUTEX_ARRIVED.fetch_add(1, Ordering::SeqCst);
    if futex_wait(&FUTEX_WORD, 0, u64::MAX).is_ok() && FUTEX_WORD.load(Ordering::SeqCst) == 1 {
        FUTEX_WOKEN.fetch_add(1, Ordering::SeqCst);
    }
    thread_exit()
}

/// Attente par adresse : refus (alignement, adresse hors de l'espace ou
/// absente, valeur sur plus de 32 bits), mot différent, échéance ; puis
/// deux fils endormis réveillés par un seul `futex_wake(…, 2)` qui rend 2.
fn futex_phase() {
    let word = core::ptr::from_ref(&FUTEX_WORD) as u64;
    let raw = |addr: u64, value: u64, deadline: u64| {
        syscall(Syscall::FutexWait, [addr, value, deadline, 0, 0, 0]).result()
    };
    if raw(word + 2, 0, u64::MAX) != Err(Error::InvalidArgument)
        || raw(word, 1 << 32, u64::MAX) != Err(Error::InvalidArgument)
        || raw(0xFFFF_8000_0000_0000, 0, u64::MAX) != Err(Error::BadAddress)
        || raw(FUTEX_UNMAPPED_VA, 0, u64::MAX) != Err(Error::BadAddress)
        || futex_wait(&FUTEX_WORD, 5, u64::MAX) != Err(Error::WouldBlock)
        || futex_wake(&FUTEX_WORD, 1) != Ok(0)
    {
        fail(b"futex: refusals FAILED\n");
    }
    let deadline = clock_now(0).unwrap_or(0) + 20_000_000;
    if futex_wait(&FUTEX_WORD, 0, deadline) != Err(Error::TimedOut)
        || clock_now(0).unwrap_or(0) < deadline
    {
        fail(b"futex: deadline FAILED\n");
    }
    let done = notification_create().unwrap_or_else(|_| fail(b"futex: create FAILED\n"));
    for i in 0..2 {
        let spec = ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: futex_sleeper_entry as *const () as u64,
            stack: STACK_VA + (i + 1) * STACK_PAGES / 2 * 4096,
            handles: done << 32,
            end_bits: 1 << i,
            ..ThreadSpec::default()
        };
        if thread_create(u64::from(INIT_SELF), &spec).is_err() {
            fail(b"futex: thread FAILED\n");
        }
    }
    // Chacun s'endort : au seuil de son attente (sur un seul cœur, le
    // tourniquet l'y mène ; sur plusieurs, il tourne ailleurs), puis le
    // temps d'y entrer.
    while FUTEX_ARRIVED.load(Ordering::SeqCst) != 2 {
        thread_yield();
    }
    let deadline = clock_now(0).unwrap_or(0) + 20_000_000;
    while clock_now(0).unwrap_or(u64::MAX) < deadline {
        thread_yield();
    }
    FUTEX_WORD.store(1, Ordering::SeqCst);
    if futex_wake(&FUTEX_WORD, 2) != Ok(2) {
        fail(b"futex: FAILED (one wake did not take both sleepers)\n");
    }
    let mut ended = 0;
    while ended != 0b11 {
        ended |= wait(done, u64::MAX).unwrap_or_else(|_| fail(b"futex: end FAILED\n"));
    }
    if FUTEX_WOKEN.load(Ordering::SeqCst) != 2 {
        fail(b"futex: FAILED (a sleeper woke without the new value)\n");
    }
    say(b"futex: 2 woken by one wake, refusals and deadline checked\n");
}

/// Projection paresseuse : 640 pages (au-delà des 512 pages d'un appel du
/// jalon 1.4, assez peu pour la carte de 7 Mio du scénario `truncate`),
/// dont 520 prises à l'écriture (plus de 512 entrées).
const LAZY_VA: u64 = 304 << 30;
const LAZY_PAGES: u64 = 640;
const LAZY_TOUCHED: u64 = 520;

/// Pages prises à la demande : une projection de `LAZY_PAGES` pages en un
/// appel, des pages prises par l'écriture de l'anneau 3 et par une copie
/// du noyau (la `ThreadSpec` lue dans une page jamais touchée : son
/// contenu nul est refusé, pas son adresse), puis `memory_protect` et
/// `memory_unmap` repris à la suite jusqu'au bout, chacun en plusieurs
/// appels (plus de 512 entrées).
fn lazy_phase() {
    let me = u64::from(INIT_SELF);
    let m = memory_create(LAZY_PAGES).unwrap_or_else(|_| fail(b"lazy: FAILED (create)\n"));
    let rw = ACCESS_READ | ACCESS_WRITE;
    if memory_map(me, m, LAZY_VA, 0, LAZY_PAGES, rw).is_err() {
        fail(b"lazy: FAILED (map in one call)\n");
    }
    let word = |i: u64| (LAZY_VA + i * 4096) as *mut u64;
    for i in 0..LAZY_TOUCHED {
        // SAFETY: page de la projection inscriptible ci-dessus, prise à la
        // faute ; rien d'autre ne la désigne.
        unsafe { word(i).write_volatile(i + 1) };
    }
    // SAFETY: page de la projection, jamais touchée : nulle une fois prise.
    let spec = unsafe { &*(word(LAZY_PAGES - 1) as *const ThreadSpec) };
    if !matches!(thread_create(me, spec), Err(e) if e != Error::BadAddress) {
        fail(b"lazy: FAILED (kernel copy from an untouched page)\n");
    }
    // SAFETY: pages de la projection, en lecture.
    let read = |i: u64| unsafe { word(i).read_volatile() };
    if (0..LAZY_TOUCHED).any(|i| read(i) != i + 1) || read(LAZY_PAGES - 1) != 0 {
        fail(b"lazy: FAILED (contents)\n");
    }
    let mut calls = [0u64; 2];
    for (n, call) in calls.iter_mut().enumerate() {
        let mut done = 0;
        while done < LAZY_PAGES {
            let at = LAZY_VA + done * 4096;
            let left = LAZY_PAGES - done;
            let r = if n == 0 {
                memory_protect(me, at, left, ACCESS_READ)
            } else {
                memory_unmap(me, at, left)
            };
            match r {
                Ok(pages) if pages >= 1 && pages <= left => done += pages,
                _ => fail(b"lazy: FAILED (protect or unmap)\n"),
            }
            *call += 1;
        }
    }
    if calls[0] < 2 || calls[1] < 2 {
        fail(b"lazy: FAILED (work not bounded per call)\n");
    }
    if handle_close(m).is_err() {
        fail(b"lazy: FAILED (close)\n");
    }
    say(b"lazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\n");
}

/// Retire `pages` pages à `va` par appels bornés.
fn unmap_all(va: u64, pages: u64, failed: &[u8]) {
    let mut done = 0;
    while done < pages {
        match memory_unmap(u64::from(INIT_SELF), va + done * 4096, pages - done) {
            Ok(n) if n >= 1 => done += n,
            _ => fail(failed),
        }
    }
}

/// Pas de démontage servis jusqu'ici (`system_stats`).
fn reap_steps() -> u64 {
    match system_stats(u64::from(INIT_INTERRUPT_ROOT), 0) {
        Ok(s) => s.reap_steps,
        Err(_) => fail(b"big: FAILED (stats)\n"),
    }
}

/// Grosse mémoire : plus de 512 pages, toutes prises puis scellées (le
/// sceau rend `WouldBlock` tant qu'il n'est pas fini : on recommence), lue
/// par la projection exécutable, puis relâchée : sa mort est servie par
/// la liste de travail, en plusieurs pas.
const BIG_VA: u64 = 307 << 30;
const BIG_PAGES: u64 = 600;

fn big_phase() {
    let me = u64::from(INIT_SELF);
    let m = memory_create(BIG_PAGES).unwrap_or_else(|_| fail(b"big: FAILED (create)\n"));
    if memory_map(me, m, BIG_VA, 0, BIG_PAGES, ACCESS_READ | ACCESS_WRITE).is_err() {
        fail(b"big: FAILED (map)\n");
    }
    let word = |i: u64| (BIG_VA + i * 4096) as *mut u64;
    for i in 0..BIG_PAGES {
        // SAFETY: page de la projection inscriptible ci-dessus, prise à la
        // faute ; rien d'autre ne la désigne.
        unsafe { word(i).write_volatile(i + 1) };
    }
    unmap_all(BIG_VA, BIG_PAGES, b"big: FAILED (unmap)\n");
    let mut calls = 0;
    loop {
        calls += 1;
        match memory_map(me, m, BIG_VA, 0, BIG_PAGES, ACCESS_READ | ACCESS_EXECUTE) {
            Ok(()) => break,
            Err(Error::WouldBlock) if calls < 100 => {}
            Err(_) => fail(b"big: FAILED (seal)\n"),
        }
    }
    // SAFETY: pages de la projection exécutable (lisible), en lecture.
    let read = |i: u64| unsafe { word(i).read_volatile() };
    if calls < 2 || (0..BIG_PAGES).any(|i| read(i) != i + 1) {
        fail(b"big: FAILED (seal not resumed, or contents)\n");
    }
    unmap_all(BIG_VA, BIG_PAGES, b"big: FAILED (unmap)\n");
    let before = reap_steps();
    if handle_close(m).is_err() {
        fail(b"big: FAILED (close)\n");
    }
    // Rien de prêt : les cœurs finissent le démontage par pas, puis se
    // reposent. Attente par tranches de 20 ms jusqu'aux pas attendus, au
    // plus `PATIENCE_NS` : sous un hôte chargé, les processeurs simulés
    // peuvent rester suspendus plus de 20 ms (0.18.0, boot-smp8). Une mort
    // faite d'un seul pas n'en atteint jamais assez.
    let n = notification_create().unwrap_or_else(|_| fail(b"big: FAILED (wait)\n"));
    let end = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    loop {
        let deadline = clock_now(0).unwrap_or(0) + 20_000_000;
        if wait(n, deadline) != Err(Error::TimedOut) {
            fail(b"big: FAILED (wait)\n");
        }
        if reap_steps() - before >= BIG_PAGES / 64 {
            break;
        }
        if clock_now(0).unwrap_or(u64::MAX) >= end {
            fail(b"big: FAILED (death not cut into steps)\n");
        }
    }
    if handle_close(n).is_err() {
        fail(b"big: FAILED (wait)\n");
    }
    say(b"big: 600-page seal resumed on WouldBlock, its death served in bounded steps\n");
}

/// Enfants de `tree_phase` : code, page partagée (même adresse dans
/// `init`), quotas, bits de leurs notifications de fin.
const KID_CODE_VA: u64 = 305 << 30;
const KID_SHARED_VA: u64 = 306 << 30;
const KID_QUOTA: u64 = 64;
const GRANDCHILD_QUOTA: u64 = 16;
const END_NOTIFY: u64 = 1 << 0;
const END_SELF: u64 = 1 << 1;
const END_TREE: u64 = 1 << 2;
const END_GRANDCHILD: u64 = 1 << 3;

/// Mot `i` de la page partagée avec les enfants de `tree_phase`.
fn kid(i: usize) -> &'static AtomicU64 {
    // SAFETY: page projetée RW à `KID_SHARED_VA` (alignée sur une page)
    // avant tout appel ; ses mots ne sont lus et écrits qu'atomiquement.
    unsafe { &*((KID_SHARED_VA as *const AtomicU64).add(i)) }
}

/// Enfant de bande `band`, notification de fin `ends` (bit `bit`), code et
/// page partagée projetés ; son fil attend `process_start`.
fn spawn(band: u64, ends: u64, bit: u64, code: u64, page: u64, entry: u64) -> u64 {
    let child = process_create(KID_QUOTA, band, ends, bit)
        .unwrap_or_else(|_| fail(b"tree: FAILED (create)\n"));
    let start = core::ptr::addr_of!(basalte_kids_start) as u64;
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: entry - start + KID_CODE_VA,
        // Aucune pile utilisée : le haut de la page partagée.
        stack: KID_SHARED_VA + 4096,
        arg: KID_SHARED_VA,
        ..ThreadSpec::default()
    };
    let rx = ACCESS_READ | ACCESS_EXECUTE;
    if memory_map(child, code, KID_CODE_VA, 0, 1, rx).is_err()
        || memory_map(child, page, KID_SHARED_VA, 0, 1, ACCESS_READ | ACCESS_WRITE).is_err()
        || thread_create(child, &spec).is_err()
    {
        fail(b"tree: FAILED (setup)\n");
    }
    child
}

/// Démarre `child` ; `FAILED` sinon.
fn start_kid(child: u64) {
    if process_start(child).is_err() {
        fail(b"tree: FAILED (start)\n");
    }
}

/// Page de code des enfants (copie de `basalte_kids_start` à
/// `basalte_kids_end`, projetée RW le temps de l'écrire) et page partagée
/// avec eux, projetée RW à `KID_SHARED_VA`.
fn kids_code() -> (u64, u64) {
    let code = code_page(
        core::ptr::addr_of!(basalte_kids_start) as u64,
        core::ptr::addr_of!(basalte_kids_end) as u64,
        KID_CODE_VA,
    );
    let page = memory_create(1).unwrap_or_else(|_| fail(b"kids: FAILED (create)\n"));
    if memory_map(
        u64::from(INIT_SELF),
        page,
        KID_SHARED_VA,
        0,
        1,
        ACCESS_READ | ACCESS_WRITE,
    )
    .is_err()
    {
        fail(b"kids: FAILED (setup)\n");
    }
    (code, page)
}

/// Budget de la sonde de `budget_phase` : 20 ms par 100 ms.
const PROBE_TIME_NS: u64 = 20_000_000;
const PROBE_PERIOD_NS: u64 = 100_000_000;
/// Durée de l'épreuve, à l'horloge monotone.
const BUDGET_RUN_NS: u64 = 1_000_000_000;

/// Scénario `budget` (`rdi` = 1) : une sonde de bande 1 qui tourne sans
/// fin, au budget de 20 ms par 100 ms, pendant qu'`init` attend 1 s ; son
/// temps de processeur et ses mises en attente sont écrits, `xtask` les
/// borne. Réglages refusés : hors bornes, appelant sans `MANAGE`, après le
/// démarrage. Puis `init` sort (code 0).
fn budget_phase() -> ! {
    let (code, page) = kids_code();
    let probe = spawn(1, 0, 0, code, page, basalte_kid_spin as *const () as u64);
    let me = u64::from(INIT_SELF);
    if process_set_budget(probe, PROBE_TIME_NS, 10_000_000) != Err(Error::InvalidArgument)
        || process_set_budget(probe, 5_000_000, PROBE_PERIOD_NS) != Err(Error::InvalidArgument)
        || process_set_budget(me, PROBE_TIME_NS, PROBE_PERIOD_NS) != Err(Error::AccessDenied)
        || process_set_budget(probe, PROBE_TIME_NS, PROBE_PERIOD_NS).is_err()
    {
        fail(b"budget: FAILED (set)\n");
    }
    start_kid(probe);
    if process_set_budget(probe, PROBE_TIME_NS, PROBE_PERIOD_NS) != Err(Error::BadState) {
        fail(b"budget: FAILED (set after start)\n");
    }
    let n = notification_create().unwrap_or_else(|_| fail(b"budget: FAILED (create)\n"));
    let deadline = clock_now(0).unwrap_or(0) + BUDGET_RUN_NS;
    if wait(n, deadline) != Err(Error::TimedOut) {
        fail(b"budget: FAILED (wait)\n");
    }
    let s = process_status(probe).unwrap_or_else(|_| fail(b"budget: FAILED (status)\n"));
    if process_kill(probe).is_err() {
        fail(b"budget: FAILED (kill)\n");
    }
    say_numbers(
        &[
            (b"budget: ", s.cpu_ns / 1_000_000),
            (b" ms of cpu in ", BUDGET_RUN_NS / 1_000_000),
            (b" ms, throttled ", s.budget_waits),
        ],
        b" times",
    );
    process_exit(0)
}

/// Processus à deux bandes et sous-arbres : un enfant moins prioritaire
/// réveille `init` par `notify` et cède au retour de l'appel
/// (`need_resched`) ; un enfant qui se tue pendant un appel ne reprend
/// pas ; `process_kill` d'un enfant tue son petit-enfant (notification de
/// fin reçue par `process_grant`). Rend la page de code et la page
/// partagée des enfants.
fn tree_phase() -> (u64, u64) {
    let ends = notification_create().unwrap_or_else(|_| fail(b"tree: FAILED (create)\n"));
    let (code, page) = kids_code();
    // Deux bandes : l'enfant (bande 1) réveille `init` (bande 0).
    let woken = notification_create().unwrap_or_else(|_| fail(b"tree: FAILED (create)\n"));
    let low = spawn(
        1,
        ends,
        END_NOTIFY,
        code,
        page,
        basalte_kid_notify as *const () as u64,
    );
    let send = u64::from(Rights::SEND.bits());
    let granted =
        process_grant(low, woken, send).unwrap_or_else(|_| fail(b"tree: FAILED (grant)\n"));
    kid(0).store(granted, Ordering::SeqCst);
    start_kid(low);
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    let woke = wait(woken, deadline) == Ok(1);
    // Sur un cœur, `init` passe avant que l'appelant ne reprenne ; sur
    // plusieurs (0.16.0), l'enfant tourne sur un autre cœur, et `init` est
    // élu sur le sien pendant que l'appelant continue.
    if basalte_sys::cpu_count() == Ok(1) {
        if !woke || kid(1).load(Ordering::SeqCst) != 0 {
            fail(b"resched: FAILED (the woken thread waited for the caller)\n");
        }
        say(b"resched: a lower band woke init, which ran before the caller resumed\n");
    } else {
        if !woke {
            fail(b"resched: FAILED (init not woken)\n");
        }
        say(b"resched: a lower band woke init, which ran on its own core\n");
    }
    if process_kill(low).is_err() {
        fail(b"tree: FAILED (kill)\n");
    }
    // Mise à mort de soi-même pendant un appel (poignée reçue par grant).
    let me_kid = spawn(
        0,
        ends,
        END_SELF,
        code,
        page,
        basalte_kid_self_kill as *const () as u64,
    );
    let manage = u64::from(Rights::MANAGE.bits());
    let granted =
        process_grant(me_kid, me_kid, manage).unwrap_or_else(|_| fail(b"tree: FAILED (grant)\n"));
    kid(2).store(granted, Ordering::SeqCst);
    start_kid(me_kid);
    // Sous-arbre : l'enfant crée un petit-enfant et un fil chez lui, puis
    // il est tué.
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: KID_CODE_VA,
        stack: KID_SHARED_VA + 4096,
        ..ThreadSpec::default()
    };
    // SAFETY: octets 512 à 575 de la page partagée, projetée RW, que seul
    // l'enfant lira (après son démarrage).
    unsafe { ((KID_SHARED_VA + 512) as *mut ThreadSpec).write_volatile(spec) };
    let tree = spawn(
        0,
        ends,
        END_TREE,
        code,
        page,
        basalte_kid_tree as *const () as u64,
    );
    let granted =
        process_grant(tree, ends, send).unwrap_or_else(|_| fail(b"tree: FAILED (grant)\n"));
    kid(4).store(granted, Ordering::SeqCst);
    start_kid(tree);
    while kid(5).load(Ordering::SeqCst) == 0 {
        thread_yield();
    }
    if kid(5).load(Ordering::SeqCst) != 1
        || kid(6).load(Ordering::SeqCst) != 1
        || process_kill(tree).is_err()
    {
        fail(b"tree: FAILED (grandchild)\n");
    }
    let all = END_NOTIFY | END_SELF | END_TREE | END_GRANDCHILD;
    let mut got = 0;
    while got != all {
        match wait(ends, deadline) {
            Ok(bits) => got |= bits,
            Err(_) => {
                // Diagnostic : fins reçues, puis encore une minute.
                let first = got;
                let late = clock_now(0).unwrap_or(0) + 6 * PATIENCE_NS;
                while got != all {
                    match wait(ends, late) {
                        Ok(bits) => got |= bits,
                        Err(_) => break,
                    }
                }
                say_numbers(
                    &[
                        (b"tree: FAILED (ends: ", first),
                        (b" of ", all),
                        (b" in time, ", got),
                        (
                            b" a minute later, tree state ",
                            basalte_sys::process_status(tree).map_or(99, |s| s.state),
                        ),
                    ],
                    b")\n",
                );
                process_exit(EXIT_PANIC);
            }
        }
    }
    let killed = PROCESS_DEAD | CAUSE_KILLED << 8;
    for child in [low, me_kid, tree] {
        match process_status(child) {
            Ok(s) if s.state == killed && s.code == EXIT_KILLED && s.used == 0 => {}
            _ => fail(b"tree: FAILED (status)\n"),
        }
    }
    if kid(3).load(Ordering::SeqCst) != 0 {
        fail(b"tree: FAILED (a self-kill resumed)\n");
    }
    say(b"tree: kill took the subtree, granted handles used, a self-kill never resumed\n");
    (code, page)
}

/// Motif de l'état étendu du fil de `orphan_phase`.
const ORPHAN_PATTERN: u64 = 0x0F0F_0000_5555_0001;
const END_ORPHAN: u64 = 1 << 0;

/// Fil tué par le démontage d'un ancêtre, état étendu chargé (défaut de
/// 0.4.53, relecture C1) : `init` → P → C ; le fil de C charge `xmm0` à
/// `xmm7`, tue P (sa propre poignée, reçue de P) et calcule seul pendant
/// qu'`init` attend. Le démontage de P atteint C et finit ce fil : sa zone
/// XSAVE est rendue alors que son état est encore dans les registres.
/// Elle doit être oubliée avant (le noyau panique si une trame rendue
/// porte l'état chargé).
fn orphan_phase(code: u64, page: u64) {
    for i in 8..15 {
        kid(i).store(0, Ordering::SeqCst);
    }
    let start = core::ptr::addr_of!(basalte_kids_start) as u64;
    let entry = basalte_kid_orphan_child as *const () as u64;
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: entry - start + KID_CODE_VA,
        stack: KID_SHARED_VA + 4096,
        arg: KID_SHARED_VA,
        ..ThreadSpec::default()
    };
    // SAFETY: octets 1024 à 1087 de la page partagée, projetée RW, que seul
    // le parent lira (après son démarrage).
    unsafe { ((KID_SHARED_VA + 1024) as *mut ThreadSpec).write_volatile(spec) };
    let ends = notification_create().unwrap_or_else(|_| fail(b"orphan: FAILED (create)\n"));
    let parent = spawn(
        0,
        ends,
        END_ORPHAN,
        code,
        page,
        basalte_kid_orphan_parent as *const () as u64,
    );
    let map = Rights::MAP.bits() | Rights::READ.bits();
    let grants = [
        (code, u64::from(map | Rights::EXECUTE.bits())),
        (page, u64::from(map | Rights::WRITE.bits())),
        (
            parent,
            u64::from(Rights::MANAGE.bits() | Rights::DUPLICATE.bits()),
        ),
    ];
    for (i, (h, rights)) in grants.into_iter().enumerate() {
        let granted =
            process_grant(parent, h, rights).unwrap_or_else(|_| fail(b"orphan: FAILED (grant)\n"));
        kid(8 + i).store(granted, Ordering::SeqCst);
    }
    start_kid(parent);
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    if wait(ends, deadline) != Ok(END_ORPHAN) {
        fail(b"orphan: FAILED (end)\n");
    }
    let killed = PROCESS_DEAD | CAUSE_KILLED << 8;
    match process_status(parent) {
        Ok(s) if s.state == killed && s.used == 0 => {}
        _ => fail(b"orphan: FAILED (status)\n"),
    }
    let words = [11, 13, 14].map(|i| kid(i).load(Ordering::SeqCst));
    // Mot 14 : 1 si l'enfant a repris après `process_kill` (succès), 0 si
    // le démontage de son parent l'a fini avant (0.26.0 : vu sans KVM sur
    // 4 cœurs, rejoué à coup sûr en retardant l'écriture) ; un refus y
    // écrirait autre chose, et le parent ne serait pas tué (état exigé
    // plus haut).
    if words[..2] != [1, 1] || words[2] > 1 {
        say_numbers(
            &[
                (b"orphan: FAILED (setup or kill: parent ready ", words[0]),
                (b", child loaded ", words[1]),
                (b", kill result plus one ", words[2]),
            ],
            b")",
        );
        process_exit(EXIT_PANIC);
    }
    say(b"orphan: a computing grandchild killed its parent, its loaded state forgotten at its end\n");
}

const END_IDLE: u64 = 1 << 0;
const END_SPINNER: u64 = 1 << 1;

/// Démontage servi au battement (relecture, I1) : un enfant jamais
/// démarré est tué pendant qu'un autre calcule seul, sans appel, et
/// qu'`init` attend la fin du premier. Le démontage doit avancer d'un pas
/// à chaque battement, sans élection.
fn reap_phase(code: u64, page: u64) {
    let ends = notification_create().unwrap_or_else(|_| fail(b"reap: FAILED (create)\n"));
    let spin = basalte_kid_spin as *const () as u64;
    let idle = spawn(0, ends, END_IDLE, code, page, spin);
    let spinner = spawn(0, ends, END_SPINNER, code, page, spin);
    start_kid(spinner);
    if process_kill(idle).is_err() {
        fail(b"reap: FAILED (kill)\n");
    }
    let deadline = clock_now(0).unwrap_or(0) + 1_000_000_000;
    if wait(ends, deadline) != Ok(END_IDLE) {
        fail(b"reap: FAILED (teardown stalled behind a computing thread)\n");
    }
    // La fin du fileur n'est pas la propriété éprouvée : la patience
    // commune (0.17.3) plutôt que la seconde du démontage.
    if process_kill(spinner).is_err() {
        fail(b"reap: FAILED (spinner kill)\n");
    }
    let killed = clock_now(0).unwrap_or(0);
    let got = wait(ends, killed + PATIENCE_NS);
    if got != Ok(END_SPINNER) {
        // Diagnostic : fin tardive ou jamais, et l'état vu du fileur.
        let late = wait(ends, killed + 6 * PATIENCE_NS);
        let state = basalte_sys::process_status(spinner).map_or(99, |s| s.state);
        say_numbers(
            &[
                (
                    b"reap: FAILED (spinner: first wait ",
                    got.unwrap_or_else(|e| 1000 + e as u64),
                ),
                (b", then ", late.unwrap_or_else(|e| 1000 + e as u64)),
                (b" after ", (clock_now(0).unwrap_or(0) - killed) / 1_000_000),
                (b" ms, state ", state),
            ],
            b")\n",
        );
        process_exit(EXIT_PANIC);
    }
    say(b"reap: a killed child died while another computed alone\n");
}

/// Tampon de messages du fil initial, page projetée par `init` (adresse
/// reçue dans le mot de départ) : inscriptible, lisible, alignée. Celui
/// qu'`init` reçoit du noyau, `init` le vérifie lui-même.
fn messages_check(messages: u64) {
    if messages == 0 || !messages.is_multiple_of(4096) {
        fail(b"probes: message buffer FAILED (no address)\n");
    }
    let word = messages as *mut u64;
    // SAFETY: page projetée en lecture et écriture par le noyau pour ce
    // fil ; une page absente ferait mourir `init` d'une faute, que `xtask`
    // voit.
    let seen = unsafe {
        word.add(511).write_volatile(PATTERN_C);
        word.add(511).read_volatile()
    };
    if seen != PATTERN_C {
        fail(b"probes: message buffer FAILED\n");
    }
    // Tampon neuf : aucune poignée acceptée (M3). Le mot ne vaut que pour
    // un message (depuis 0.6.14) : le fil qui attend des poignées l'écrit
    // avant chaque réception ; le refus par défaut et le mot consommé sont
    // éprouvés par `ping` et `pong` (ligne `transfer:`).
    // SAFETY: même page, mot `BUFFER_ACCEPT` aligné, hors de la page.
    unsafe {
        let accept = (messages + BUFFER_ACCEPT) as *mut u64;
        if accept.read_volatile() != 0 {
            fail(b"probes: message buffer FAILED (accepts handles when new)\n");
        }
    }
}

/// Les appels du jalon 1.4 servis depuis l'anneau 3, chacun réussi puis
/// refusé au moins une fois.
fn calls_phase() {
    let bad = |what: &[u8]| -> ! {
        say(b"calls: ");
        say(what);
        fail(b" FAILED\n")
    };
    let r = |rights: Rights| u64::from(rights.bits());
    let mem = memory_create(2).unwrap_or_else(|_| bad(b"memory_create"));
    // `handle_duplicate` (2) avec réduction de droits, `handle_info` (3).
    let dup = handle_duplicate(mem, r(Rights::READ | Rights::DUPLICATE), 0, 0)
        .unwrap_or_else(|_| bad(b"handle_duplicate"));
    match handle_info(dup, 0) {
        Ok(i)
            if i.word == info_word(ObjectType::Memory, Rights::READ | Rights::DUPLICATE, false)
                && i.bytes == 2 * 4096
                && i.tag == 0 => {}
        _ => bad(b"handle_info"),
    }
    if handle_duplicate(dup, r(Rights::READ), 1, DUPLICATE_SET_TAG) != Err(Error::WrongType)
        || handle_info(0xFFFF, 0) != Err(Error::InvalidHandle)
    {
        bad(b"handle refusals");
    }
    // `memory_derive` (11) : une page, lecture seule ; hors de la source
    // ou `WC` sur une mémoire anonyme : refus.
    let derived = memory_derive(mem, 1, 1, r(Rights::READ), CACHE_UNCACHED)
        .unwrap_or_else(|_| bad(b"memory_derive"));
    if handle_info(derived, 0).map(|i| i.bytes) != Ok(4096)
        || memory_derive(mem, 1, 2, r(Rights::READ), CACHE_UNCACHED).is_ok()
        || memory_derive(mem, 0, 1, r(Rights::READ), CACHE_WRITE_COMBINING).is_ok()
    {
        bad(b"memory_derive");
    }
    // `memory_physical` (15) : `DMA` exigé ; l'arène manque quand la
    // carte n'a pas 16 Mio contigus (scénarios `truncate`, `unmapped`).
    let arena = u64::from(INIT_DMA_ARENA);
    match memory_physical(arena) {
        Ok(pa) if pa != 0 && pa.is_multiple_of(4096) => {}
        Err(Error::InvalidHandle) => {}
        _ => bad(b"memory_physical"),
    }
    if memory_physical(mem) != Err(Error::AccessDenied) {
        bad(b"memory_physical refusal");
    }
    // `endpoint_create` (40), étiquette posée par le détenteur de
    // `RECEIVE`, lue seulement sur preuve, refusée au simple `SEND`.
    let ep = endpoint_create().unwrap_or_else(|_| bad(b"endpoint_create"));
    let tagged = handle_duplicate(ep, r(Rights::SEND), 0x51_1E, DUPLICATE_SET_TAG)
        .unwrap_or_else(|_| bad(b"tagged duplicate"));
    let hidden = handle_info(tagged, 0);
    let shown = handle_info(tagged, ep);
    if hidden.map(|i| (i.tag, i.word >> 24 & 1)) != Ok((0, 1))
        || shown.map(|i| (i.tag, i.word >> 24 & 1)) != Ok((0x51_1E, 0))
        || handle_duplicate(tagged, r(Rights::SEND), 1, DUPLICATE_SET_TAG)
            != Err(Error::AccessDenied)
    {
        bad(b"endpoint tags");
    }
    // `interrupt_create` (60) au cœur 0, `interrupt_msi_message` (63) :
    // adresse de l'APIC local, donnée qui porte le vecteur.
    let root = u64::from(INIT_INTERRUPT_ROOT);
    let irq = interrupt_create(root, 0).unwrap_or_else(|_| bad(b"interrupt_create"));
    match interrupt_msi_message(irq) {
        Ok((address, data)) if address & 0xFFF0_0000 == 0xFEE0_0000 && data & 0xFF >= 32 => {}
        _ => bad(b"interrupt_msi_message"),
    }
    // Cœur hors de toute borne (un cœur en service est accepté depuis
    // 0.26.0, scénarios iommu-smp4 et iommu-none-smp4).
    if interrupt_create(root, 64) != Err(Error::InvalidArgument)
        || interrupt_msi_message(root) != Err(Error::InvalidArgument)
    {
        bad(b"interrupt refusals");
    }
    // `object_destroy` (4) : `MANAGE` exigé ; vide toutes les poignées.
    if object_destroy(tagged) != Err(Error::AccessDenied) || object_destroy(ep).is_err() {
        bad(b"object_destroy");
    }
    if handle_info(tagged, 0) != Err(Error::InvalidHandle) {
        bad(b"object_destroy left a handle");
    }
    for h in [tagged, ep] {
        let _ = handle_close(h);
    }
    for h in [irq, derived, dup, mem] {
        if handle_close(h).is_err() {
            bad(b"handle_close");
        }
    }
    say(b"calls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\n");
}

/// Page de code neuve : copie des octets `[start, end)` du texte d'`init`,
/// écrite par une projection RW à `va` retirée ensuite (la mémoire, plus
/// inscriptible chez personne, se projette alors exécutable).
fn code_page(start: u64, end: u64, va: u64) -> u64 {
    let len = end - start;
    let code = memory_create(1).unwrap_or_else(|_| fail(b"code: FAILED (create)\n"));
    if len > 4096
        || memory_map(
            u64::from(INIT_SELF),
            code,
            va,
            0,
            1,
            ACCESS_READ | ACCESS_WRITE,
        )
        .is_err()
    {
        fail(b"code: FAILED (setup)\n");
    }
    // SAFETY: `len` octets du texte d'init (lisible) vers la page de code
    // fraîchement projetée RW, sans recouvrement.
    unsafe { core::ptr::copy_nonoverlapping(start as *const u8, va as *mut u8, len as usize) };
    unmap_all(va, 1, b"code: FAILED (unmap)\n");
    code
}

/// Écrit `prefix`, `n` en hexadécimal, `end` et un saut de ligne.
fn say_hex(prefix: &[u8], n: u64, end: &[u8]) {
    let mut buf = [0u8; 128];
    buf[..prefix.len()].copy_from_slice(prefix);
    let mut at = prefix.len();
    let digits = (64 - n.leading_zeros()).div_ceil(4).max(1);
    for i in (0..digits).rev() {
        buf[at] = b"0123456789abcdef"[(n >> (4 * i) & 0xF) as usize];
        at += 1;
    }
    buf[at..at + end.len()].copy_from_slice(end);
    at += end.len();
    buf[at] = b'\n';
    say(&buf[..=at]);
}

/// Sondes fautives : code à `PROBE_CODE_VA`, pile d'une page à
/// `PROBE_STACK_VA` sans rien dessous, dans chaque processus sonde.
const PROBE_CODE_VA: u64 = 320 << 30;
const PROBE_STACK_VA: u64 = 321 << 30;
/// Bit de la notification de fin d'une sonde.
const PROBE_END: u64 = 1 << 4;

/// Mot d'état d'un processus mort d'une faute de page de code d'erreur
/// `error` (bits 0 présente, 1 écriture, 2 utilisateur).
const fn page_fault(error: u64) -> u64 {
    PROCESS_DEAD | CAUSE_FAULT << 8 | 14 << 16 | error << 24
}

/// Lance la sonde `entry` (dans la page `code`) dans un processus neuf,
/// attend sa fin et rend son mot d'état et l'adresse de sa faute.
fn run_probe(code: u64, entry: u64) -> (u64, u64) {
    let (child, stack, ended) = start_probe(code, entry);
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    if wait(ended, deadline) != Ok(PROBE_END) {
        fail(b"fault: FAILED (probe never ended)\n");
    }
    if entry == basalte_probe_null as *const () as u64 {
        // K4 : un accès à zéro par une instruction d'adresse connue.
        // Intervertir l'adresse de la faute et celle du code doit se voir.
        let offset = core::ptr::addr_of!(basalte_faulting_load) as u64
            - core::ptr::addr_of!(basalte_probes_start) as u64;
        let f = process_fault(child).unwrap_or_else(|_| fail(b"fault: FAILED (page 1)\n"));
        if (f.state, f.address, f.rip) != (page_fault(4), 0, PROBE_CODE_VA + offset) {
            fail(b"fault: FAILED (faulting instruction)\n");
        }
        // Page 2 (0.12.0) : l'identifiant, jamais nul, plus grand pour
        // l'enfant créé après `init` ; les autres pages restent refusées.
        let me = basalte_sys::process_id(u64::from(INIT_SELF)).unwrap_or(0);
        if me == 0 || !basalte_sys::process_id(child).is_ok_and(|id| id > me) {
            fail(b"fault: FAILED (process id page)\n");
        }
        // Page 3 (0.37.0) : le quota, le même que celui de la page 0.
        let account = process_status(child);
        if !basalte_sys::process_quota(child).is_ok_and(|q| {
            q.reserved == 0 && account.is_ok_and(|s| (s.used, s.limit) == (q.used, q.limit))
        }) {
            fail(b"fault: FAILED (quota page)\n");
        }
        for page in [4, 1 << 32, u64::MAX] {
            if syscall(Syscall::ProcessStatus, [child, page, 0, 0, 0, 0]).result()
                != Err(Error::InvalidArgument)
            {
                fail(b"fault: FAILED (unknown status page)\n");
            }
        }
        say(b"fault: exact instruction checked, unknown status pages refused\n");
    }
    end_probe(child, stack, ended)
}

/// Mot d'état et adresse de faute du processus `child` de la sonde, ses
/// poignées fermées.
fn end_probe(child: u64, stack: u64, ended: u64) -> (u64, u64) {
    let s = process_status(child).unwrap_or_else(|_| fail(b"fault: FAILED (status)\n"));
    for h in [child, stack, ended] {
        if handle_close(h).is_err() {
            fail(b"fault: FAILED (close)\n");
        }
    }
    (s.state, s.code)
}

/// Lance la sonde `entry` (dans la page `code`) dans un processus neuf ;
/// rend le processus, la pile et la notification de sa fin.
fn start_probe(code: u64, entry: u64) -> (u64, u64, u64) {
    let ended = notification_create().unwrap_or_else(|_| fail(b"fault: FAILED (notification)\n"));
    let child = process_create(KID_QUOTA, 0, ended, PROBE_END)
        .unwrap_or_else(|_| fail(b"fault: FAILED (create)\n"));
    let stack = memory_create(1).unwrap_or_else(|_| fail(b"fault: FAILED (stack)\n"));
    let start = core::ptr::addr_of!(basalte_probes_start) as u64;
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: entry - start + PROBE_CODE_VA,
        stack: PROBE_STACK_VA + 4096,
        ..ThreadSpec::default()
    };
    if memory_map(
        child,
        code,
        PROBE_CODE_VA,
        0,
        1,
        ACCESS_READ | ACCESS_EXECUTE,
    )
    .is_err()
        || memory_map(
            child,
            stack,
            PROBE_STACK_VA,
            0,
            1,
            ACCESS_READ | ACCESS_WRITE,
        )
        .is_err()
        || thread_create(child, &spec).is_err()
        || process_start(child).is_err()
    {
        fail(b"fault: FAILED (probe setup)\n");
    }
    (child, stack, ended)
}

/// Trois sondes tuées par leur faute, lue par `process_status` (cause,
/// vecteur, code d'erreur, adresse), le système continuant : déréférence
/// de 0, pile qui déborde, lecture de `KERNEL_BASE` (page absente de la
/// vue utilisateur en mode isolé, présente et réservée au superviseur
/// sinon ; `xtask` exige le mot du mode de la ligne `cpu: kpti`).
fn fault_phase() {
    let code = code_page(
        core::ptr::addr_of!(basalte_probes_start) as u64,
        core::ptr::addr_of!(basalte_probes_end) as u64,
        PROBE_CODE_VA,
    );
    // Lecture absente en mode utilisateur : 4 ; écriture : 6 ; lecture
    // d'une page présente du superviseur : 5.
    if run_probe(code, basalte_probe_null as *const () as u64) != (page_fault(4), 0) {
        fail(b"fault: FAILED (null probe)\n");
    }
    say(b"fault: probe killed (page fault at 0x0)\n");
    let (state, at) = run_probe(code, basalte_probe_overflow as *const () as u64);
    if state != page_fault(6) || at != PROBE_STACK_VA - 8 {
        fail(b"fault: FAILED (stack overflow probe)\n");
    }
    say_hex(b"fault: probe killed (stack overflow at 0x", at, b")");
    let (state, at) = run_probe(code, basalte_probe_kernel as *const () as u64);
    let how: &[u8] = match state {
        s if s == page_fault(4) => b"not present",
        s if s == page_fault(5) => b"protection",
        _ => fail(b"fault: FAILED (kernel read probe)\n"),
    };
    if at != KERNEL_BASE {
        fail(b"fault: FAILED (kernel read probe)\n");
    }
    say(b"fault: probe killed (kernel read at 0xffffffff80000000, ");
    say(how);
    say(b")\n");
    // Code invalide (6), sans code d'erreur, à l'anneau 3 avec `AC` levé.
    let (state, at) = run_probe(code, basalte_probe_ac as *const () as u64);
    let ud = PROCESS_DEAD | CAUSE_FAULT << 8 | 6 << 16;
    if state != ud || !(PROBE_CODE_VA..PROBE_CODE_VA + 4096).contains(&at) {
        fail(b"fault: FAILED (ac probe)\n");
    }
    // Interruptions de la minuterie reçues à l'anneau 3 avec `AC` levé.
    let (child, stack, ended) = start_probe(code, basalte_probe_ac_spin as *const () as u64);
    let deadline = clock_now(0).unwrap_or(0) + 30_000_000;
    if wait(ended, deadline) != Err(Error::TimedOut) || process_kill(child).is_err() {
        fail(b"fault: FAILED (ac spin probe)\n");
    }
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    if wait(ended, deadline) != Ok(PROBE_END) {
        fail(b"fault: FAILED (ac spin probe never ended)\n");
    }
    let _ = end_probe(child, stack, ended);
    // `rsp` non canonique rendu par `sysretq` et `iretq`.
    let (child, stack, ended) = start_probe(code, basalte_probe_rsp_spin as *const () as u64);
    let deadline = clock_now(0).unwrap_or(0) + 30_000_000;
    if wait(ended, deadline) != Err(Error::TimedOut) || process_kill(child).is_err() {
        fail(b"fault: FAILED (rsp spin probe)\n");
    }
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    if wait(ended, deadline) != Ok(PROBE_END) {
        fail(b"fault: FAILED (rsp spin probe never ended)\n");
    }
    let _ = end_probe(child, stack, ended);
    if handle_close(code).is_err() {
        fail(b"fault: FAILED (close)\n");
    }
    say(b"fault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\n");
}

/// Argument d'`init` du scénario `nmi-user` (noyau `selftest-nmi`).
const ARG_NMI: u64 = 3;

/// Scénario `nmi-user` : une sonde par cœur tourne à l'anneau 3 avec `AC`
/// levé ; l'hôte, sur la ligne `nmi: probe spinning with ac set`, envoie
/// une NMI par le moniteur de QEMU (qui ne la donne qu'à un cœur) ; le
/// noyau la décrit (`nmi: taken in ring 3 …`) et arrête QEMU en succès.
/// Sans NMI pendant 10 s, échec.
fn nmi_phase() -> ! {
    let code = code_page(
        core::ptr::addr_of!(basalte_probes_start) as u64,
        core::ptr::addr_of!(basalte_probes_end) as u64,
        PROBE_CODE_VA,
    );
    // Une sonde par cœur (0.16.0) : la NMI de l'hôte trouve la sienne en
    // anneau 3 sur le cœur qui la reçoit, quel qu'il soit.
    let entry = basalte_probe_ac_spin as *const () as u64;
    let (_child, _stack, ended) = start_probe(code, entry);
    for _ in 1..basalte_sys::cpu_count().unwrap_or(1) {
        let _ = start_probe(code, entry);
    }
    say(b"nmi: probe spinning with ac set\n");
    let deadline = clock_now(0).unwrap_or(0) + 10_000_000_000;
    let _ = wait(ended, deadline);
    fail(b"nmi: FAILED (no nmi while the probe spun)\n")
}

/// Projection géante : à `VM_VA`, au plus 4 Gio.
const VM_VA: u64 = 1 << 40;
const VM_MAX_PAGES: u64 = 1 << 20;

/// Une `Memory` de min(4 Gio, trois quarts des trames libres) projetée par
/// tranches de 1 Gio (la borne d'une projection paresseuse depuis 0.35.0,
/// `MAX_LAZY_MAP_PAGES`, tables réservées à chaque appel), sa première et
/// sa dernière page touchées et relues, puis retirée par morceaux et
/// relâchée.
fn vm_phase() {
    let me = u64::from(INIT_SELF);
    let free = system_stats(u64::from(INIT_INTERRUPT_ROOT), 0)
        .map(|s| s.free)
        .unwrap_or_else(|_| fail(b"vm: FAILED (stats)\n"));
    let pages = (free - free / 4).min(VM_MAX_PAGES);
    let m = memory_create(pages).unwrap_or_else(|_| fail(b"vm: FAILED (create)\n"));
    let mut done = 0;
    while done < pages {
        let n = (pages - done).min(basalte_abi::MAX_LAZY_MAP_PAGES);
        let va = VM_VA + done * 4096;
        if memory_map(me, m, va, done, n, ACCESS_READ | ACCESS_WRITE).is_err() {
            fail(b"vm: FAILED (map)\n");
        }
        done += n;
    }
    let first = VM_VA as *mut u64;
    let last = (VM_VA + (pages - 1) * 4096) as *mut u64;
    // SAFETY: première et dernière page de la projection inscriptible
    // ci-dessus, prises à la faute ; rien d'autre ne les désigne.
    let seen = unsafe {
        first.write_volatile(PATTERN_A);
        last.write_volatile(PATTERN_B);
        (first.read_volatile(), last.read_volatile())
    };
    if seen != (PATTERN_A, PATTERN_B) {
        fail(b"vm: FAILED (contents)\n");
    }
    unmap_all(VM_VA, pages, b"vm: FAILED (unmap)\n");
    if handle_close(m).is_err() {
        fail(b"vm: FAILED (close)\n");
    }
    say_numbers(
        &[(b"vm: ", pages / 256)],
        b" MiB mapped, first and last page touched",
    );
}

/// Arguments hostiles : chacun rend son erreur, le noyau ne panique pas.
fn abi_phase() {
    let me = u64::from(INIT_SELF);
    let rw = ACCESS_READ | ACCESS_WRITE;
    let valid = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: thread_b_entry as *const () as u64,
        stack: STACK_VA + STACK_PAGES * 4096,
        ..ThreadSpec::default()
    };
    let spec_at = |at: u64| syscall(Syscall::ThreadCreate, [me, at, 0, 0, 0, 0]).result();
    let m = memory_create(2).unwrap_or_else(|_| fail(b"abi: FAILED (create)\n"));
    let refused = [
        // Pointeurs dans la moitié haute ou qui franchissent `USER_END`.
        spec_at(KERNEL_BASE) == Err(Error::BadAddress),
        spec_at(USER_END - 32) == Err(Error::BadAddress),
        syscall(Syscall::DebugWrite, [KERNEL_BASE, 8, 0, 0, 0, 0]).result()
            == Err(Error::BadAddress),
        // `ThreadSpec` à `entry` ou `fs_base` non canonique.
        thread_create(
            me,
            &ThreadSpec {
                entry: 1 << 47,
                ..valid
            },
        ) == Err(Error::InvalidArgument),
        thread_create(
            me,
            &ThreadSpec {
                fs_base: 1 << 63,
                ..valid
            },
        ) == Err(Error::InvalidArgument),
        // La page à `USER_END` (jamais projetable) et une plage qui y entre.
        memory_map(me, m, USER_END, 0, 1, rw).is_err(),
        memory_map(me, m, USER_END - 4096, 0, 2, rw).is_err(),
        // Droits et accès inventés.
        handle_duplicate(m, 1 << 12, 0, 0).is_err(),
        memory_derive(m, 0, 1, 1 << 12, CACHE_UNCACHED).is_err(),
        memory_map(me, m, STACK_VA - 16 * 4096, 0, 1, 1 << 3).is_err(),
    ];
    if refused.iter().any(|ok| !ok) || handle_close(m).is_err() {
        fail(b"abi: FAILED\n");
    }
    say(b"abi: hostile arguments refused\n");
}

/// Argument d'`init` du scénario `budget` (noyau `selftest-budget`).
const ARG_BUDGET: u64 = 1;
/// Argument d'`init` des scénarios `bench*` (noyau `bench`).
const ARG_BENCH: u64 = 2;
/// Tours d'une tranche de `bench_phase`.
const BENCH_ROUNDS: u64 = 1_000;
/// Tranches de chaque mesure de `bench_phase` : le minimum de leurs
/// moyennes est rapporté (une préemption de l'hôte ne touche qu'une
/// tranche).
const BENCH_BATCHES: u64 = 10;
/// Écart (ns) entre les débuts de deux tranches, comblé par une attente
/// active : les tranches s'étalent sur 250 ms, au-delà d'un ralentissement
/// passager de l'hôte (fréquence qui monte, autre charge).
const BENCH_GAP_NS: u64 = 25_000_000;

/// Minimum, sur `BENCH_BATCHES` tranches de `BENCH_ROUNDS` tours étalées
/// de `BENCH_GAP_NS`, du temps moyen d'un tour de `round` divisé par
/// `per_round`.
fn bench_min(per_round: u64, mut round: impl FnMut()) -> u64 {
    let first = now();
    (0..BENCH_BATCHES)
        .map(|i| {
            while now() < first + i * BENCH_GAP_NS {
                core::hint::spin_loop();
            }
            let start = now();
            for _ in 0..BENCH_ROUNDS {
                round();
            }
            (now() - start) / (per_round * BENCH_ROUNDS)
        })
        .min()
        .unwrap_or(0)
}
/// Tours du travail de référence ([`basalte_abi::reference`]) mesurés
/// après chaque tranche (0.24.0).
const REFERENCE_ROUNDS: u64 = 1_000;

/// Cycles du TSC de `REFERENCE_ROUNDS` tours du travail de référence.
fn reference_cycles(seed: &mut u64) -> u64 {
    let start = user_rdtsc();
    for _ in 0..REFERENCE_ROUNDS {
        *seed = reference_round(*seed);
    }
    user_rdtsc() - start
}

/// Temps (ns) d'un tour du travail de référence, au minimum de
/// [`BENCH_BATCHES`] tranches de [`REFERENCE_ROUNDS`] tours ; écrit
/// `bench: reference <n> ns`. `xtask` y rapporte le temps du démarrage
/// (0.24.0) : un minimum, pris le cœur en régime, que l'hôte ne peut
/// qu'allonger ; le démarrage rapporté à lui ne peut donc pas paraître
/// plus court qu'il n'est.
fn reference_ns() -> u64 {
    let mut seed = 1;
    let ns = (0..BENCH_BATCHES)
        .map(|_| {
            let start = now();
            for _ in 0..REFERENCE_ROUNDS {
                seed = reference_round(seed);
            }
            (now() - start) / REFERENCE_ROUNDS
        })
        .min()
        .unwrap_or(0);
    say_numbers(&[(b"bench: reference ", ns)], b" ns");
    ns
}

/// Médiane de `values` (réordonnées).
fn median_of(values: &mut [u64]) -> u64 {
    values.sort_unstable();
    values.get(values.len() / 2).copied().unwrap_or(0)
}

/// Comme `bench_min`, et en plus le rapport (‰) du tour moyen d'une
/// tranche au travail de référence mesuré juste après elle, à la médiane
/// des tranches (0.24.0 ; un minimum retiendrait une tranche où l'hôte a
/// ralenti le cœur entre la mesure et sa référence). Les deux mesures d'une tranche se suivent à moins
/// d'une milliseconde : l'hôte les fait tourner à la même fréquence, que
/// le rapport annule. Relevé : un même démarrage voit le changement de
/// processus à 1 720 ns puis à 4 260 ns (fréquence du cœur hôte divisée
/// par 2,3, le coût d'un `rdtsc` passant de 7,4 à 17 ns), et le rapport
/// reste à 4 000 à 4 350 ‰.
fn bench_ratio(per_round: u64, mut round: impl FnMut()) -> (u64, u64) {
    let first = now();
    let mut seed = 1;
    let mut ns = u64::MAX;
    let mut ratios = [0; BENCH_BATCHES as usize];
    for (i, ratio) in (0..BENCH_BATCHES).zip(ratios.iter_mut()) {
        while now() < first + i * BENCH_GAP_NS {
            core::hint::spin_loop();
        }
        let (start, c0) = (now(), user_rdtsc());
        for _ in 0..BENCH_ROUNDS {
            round();
        }
        let (end, c1) = (now(), user_rdtsc());
        let reference = reference_cycles(&mut seed);
        ns = ns.min((end - start) / (per_round * BENCH_ROUNDS));
        let cost = u128::from(c1 - c0) * u128::from(REFERENCE_ROUNDS) * 1000;
        let unit = u128::from(per_round * BENCH_ROUNDS) * u128::from(reference.max(1));
        *ratio = u64::try_from(cost / unit).unwrap_or(u64::MAX);
    }
    (ns, median_of(&mut ratios))
}

/// Fin demandée au fil de `bench_phase`.
static BENCH_STOP: AtomicU64 = AtomicU64::new(0);

basalte_sys::thread_entry!(bench_yielder_entry => bench_yielder);
/// Second fil de `bench_phase` : cède jusqu'à la fin demandée.
extern "C" fn bench_yielder(_: u64) -> ! {
    while BENCH_STOP.load(Ordering::SeqCst) == 0 {
        thread_yield();
    }
    thread_exit()
}

/// ns de l'horloge monotone.
fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"bench: FAILED (clock)\n"))
}

/// Mesures (scénarios `bench`, `bench-kpti`, `bench-flat`), `init` seul
/// avec ses aides : aller-retour d'un appel nul (numéro sans service,
/// `process_set_cpus`, qui rend `NotSupported` après l'entrée, le verrou
/// et le compte du temps) ; changement de fil (deux fils d'`init` qui se
/// cèdent la main : deux changements par tour) ; changement de processus
/// (`init` et un enfant de même bande qui se cèdent la main). Chaque
/// changement compte un `thread_yield` entier (entrée, élection, sortie).
fn bench_phase() -> ! {
    let me = u64::from(INIT_SELF);
    reference_ns();
    let (call, call_ratio) = bench_ratio(1, || {
        let _ = syscall(Syscall::ProcessSetCpus, [0; 6]);
    });
    let stack = memory_create(STACK_PAGES).unwrap_or_else(|_| fail(b"bench: FAILED (stack)\n"));
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: bench_yielder_entry as *const () as u64,
        stack: STACK_VA + STACK_PAGES * 4096,
        ..ThreadSpec::default()
    };
    if memory_map(
        me,
        stack,
        STACK_VA,
        0,
        STACK_PAGES,
        ACCESS_READ | ACCESS_WRITE,
    )
    .is_err()
        || thread_create(me, &spec).is_err()
    {
        fail(b"bench: FAILED (thread)\n");
    }
    thread_yield();
    let (thread, thread_ratio) = bench_ratio(2, thread_yield);
    // Le fil voit la fin au tour suivant et se termine.
    BENCH_STOP.store(1, Ordering::SeqCst);
    thread_yield();
    let (code, page) = kids_code();
    let child = spawn(0, 0, 0, code, page, basalte_kid_yield as *const () as u64);
    start_kid(child);
    thread_yield();
    let (process, process_ratio) = bench_ratio(2, thread_yield);
    if process_kill(child).is_err() {
        fail(b"bench: FAILED (kill)\n");
    }
    let round_trip = bench_round_trip();
    say_numbers(
        &[
            (b"bench: null call ", call),
            (b" ns, thread switch ", thread),
            (b" ns, process switch ", process),
        ],
        b" ns",
    );
    // Les mêmes, rapportées au travail de référence : ce que `xtask` juge.
    say_numbers(
        &[
            (b"bench: relative null call ", call_ratio),
            (b", thread switch ", thread_ratio),
            (b", process switch ", process_ratio),
        ],
        b" (per mille of the reference)",
    );
    say_numbers(&[(b"bench: ipc round trip ", round_trip)], b" ns");
    process_exit(0)
}

/// Mot que le serveur de `bench_round_trip` ajoute à chaque appel.
const BENCH_STEP: u64 = 1;

basalte_sys::thread_entry!(bench_server_entry => bench_server);
/// Serveur de `bench_round_trip` : répond à chaque appel le mot reçu plus
/// [`BENCH_STEP`], 8 octets, sans poignée.
extern "C" fn bench_server(ep: u64) -> ! {
    let bad = || -> ! { fail(b"bench: FAILED (server)\n") };
    let mut m = receive(ep, u64::MAX).unwrap_or_else(|_| bad());
    loop {
        m = reply_receive(ep, msg_info(8, 0), [m.words[0] + BENCH_STEP, 0, 0, 0])
            .unwrap_or_else(|_| bad());
    }
}

/// Aller-retour d'un message (`init` appelle, 8 octets sans poignée, un
/// enfant de même bande en `reply_receive`), comme les autres mesures de
/// `bench_phase` ; chaque réponse est contrôlée.
fn bench_round_trip() -> u64 {
    let bad = || -> ! { fail(b"bench: FAILED (round trip)\n") };
    let ep = endpoint_create().unwrap_or_else(|_| bad());
    let ended = notification_create().unwrap_or_else(|_| bad());
    let (image, n) = image_segments();
    let run = ChildRun {
        entry: bench_server_entry,
        band: 0,
        ep,
        rights: Rights::RECEIVE,
        threads: 1,
    };
    let (server, _owned) = message_child(&image[..n], ended, 1, run);
    let mut word = 0;
    let ns = bench_min(1, || match call(ep, msg_info(8, 0), [word, 0, 0, 0]) {
        Ok(m) if m.words[0] == word + BENCH_STEP => word = m.words[0],
        _ => bad(),
    });
    if process_kill(server).is_err() {
        bad();
    }
    ns
}

/// Temps de processeur de la racine compté depuis le lancement de son
/// fil (relecture, M5) : jamais plus que le temps écoulé depuis l'entrée
/// du noyau (compté depuis la mise sous tension, il le dépasserait).
fn cpu_time_check() {
    let s = process_status(u64::from(INIT_SELF))
        .unwrap_or_else(|_| fail(b"probes: cpu time FAILED (status)\n"));
    if s.cpu_ns > clock_now(0).unwrap_or(0) {
        fail(b"probes: cpu time FAILED (counted from before the kernel)\n");
    }
}

// ---- Messages (jalon 1.6) ----
//
// `ping` et `pong` sont des points d'entrée de l'image d'`init`, lancés
// chacun dans un processus enfant distinct où les segments de l'image sont
// projetés aux mêmes adresses (texte et données en lecture seule partagés,
// scellés ; données inscriptibles copiées pour chacun). Les programmes
// séparés, chargés depuis l'image de démarrage, viennent au jalon 1.7.

unsafe extern "C" {
    /// En-tête ELF d'`init`, au début de son premier segment (défini par
    /// l'éditeur de liens).
    static __ehdr_start: u8;
}

/// Fenêtre d'`init` où une copie est écrite avant d'être retirée.
const COPY_VA: u64 = 330 << 30;
/// Tampon de messages et pile d'un enfant de messages.
const MSG_BUFFER_VA: u64 = 331 << 30;
const MSG_STACK_VA: u64 = 332 << 30;
const MSG_STACK_PAGES: u64 = 4;
/// Bits de fin de `ping` et de `pong`.
const END_PING: u64 = 1 << 0;
const END_PONG: u64 = 1 << 1;
/// Mot `info` d'un message de `len` octets et `handles` poignées.
const fn msg_info(len: u64, handles: u64) -> u64 {
    message_info(len, handles, 0, false)
}

/// Segment chargeable de l'image d'`init` : `Memory`, adresse, pages,
/// accès (`ACCESS_*`).
#[derive(Clone, Copy, Default)]
struct Segment {
    mem: u64,
    va: u64,
    pages: u64,
    access: u64,
}

/// Copie de `pages` pages lues à `va` dans une `Memory` neuve, écrite par
/// une projection RW à `COPY_VA` retirée ensuite.
fn copy_pages(va: u64, pages: u64) -> u64 {
    let mem = memory_create(pages).unwrap_or_else(|_| fail(b"ping: FAILED (copy)\n"));
    if memory_map(
        u64::from(INIT_SELF),
        mem,
        COPY_VA,
        0,
        pages,
        ACCESS_READ | ACCESS_WRITE,
    )
    .is_err()
    {
        fail(b"ping: FAILED (copy map)\n");
    }
    // SAFETY: `pages` pages de l'image d'`init` (projetées, lisibles) vers
    // la `Memory` neuve projetée RW à `COPY_VA`, sans recouvrement.
    unsafe {
        core::ptr::copy_nonoverlapping(
            va as *const u8,
            COPY_VA as *mut u8,
            (pages * 4096) as usize,
        );
    }
    unmap_all(COPY_VA, pages, b"ping: FAILED (copy unmap)\n");
    mem
}

/// Segments `PT_LOAD` de l'image d'`init`, lus dans ses en-têtes de
/// programme (projetés avec le premier segment) : ceux sans écriture
/// copiés une fois (partagés par les enfants, scellés à leur projection
/// exécutable), les autres notés sans copie (`mem` 0 : copiés pour chaque
/// enfant par [`message_child`]).
fn image_segments() -> ([Segment; 6], usize) {
    let base = core::ptr::addr_of!(__ehdr_start) as u64;
    // L'en-tête ELF et ses en-têtes de programme sont dans le premier
    // segment d'`init`, projeté en lecture ; lus en octets.
    let read = |at: u64, n: usize| -> u64 {
        let mut b = [0u8; 8];
        // SAFETY: `n` ≤ 8 octets de l'en-tête ou des en-têtes de programme
        // (premier segment, projeté en lecture) vers un tableau local.
        unsafe { core::ptr::copy_nonoverlapping((base + at) as *const u8, b.as_mut_ptr(), n) };
        u64::from_le_bytes(b)
    };
    let (phoff, phnum) = (read(0x20, 8), read(0x38, 2));
    let mut segments = [Segment::default(); 6];
    let mut n = 0;
    for i in 0..phnum {
        let ph = phoff + 56 * i;
        if read(ph, 4) != 1 {
            continue;
        }
        let flags = read(ph + 4, 4);
        let (start, size) = (base + read(ph + 16, 8), read(ph + 40, 8));
        let va = start & !4095;
        let pages = (start + size).div_ceil(4096) - va / 4096;
        let access = match flags & 7 {
            4 => ACCESS_READ,
            5 => ACCESS_READ | ACCESS_EXECUTE,
            6 => ACCESS_READ | ACCESS_WRITE,
            _ => fail(b"ping: FAILED (segment flags)\n"),
        };
        if n == segments.len() {
            fail(b"ping: FAILED (segments)\n");
        }
        let mem = if access & ACCESS_WRITE == 0 {
            copy_pages(va, pages)
        } else {
            0
        };
        segments[n] = Segment {
            mem,
            va,
            pages,
            access,
        };
        n += 1;
    }
    (segments, n)
}

/// Ce qu'exécute un enfant de [`message_child`] : point d'entrée, bande,
/// sa poignée de l'`Endpoint` (réduite à ses droits) en argument, et
/// nombre de fils (au plus [`CHILD_THREADS`]).
#[derive(Clone, Copy)]
struct ChildRun {
    entry: basalte_sys::ThreadEntry,
    band: u64,
    ep: u64,
    rights: Rights,
    threads: u64,
}

/// Fils d'un enfant de [`message_child`], au plus ; poignées qu'il rend.
const CHILD_THREADS: u64 = 4;
const CHILD_OWNED: usize = 16;
/// Écart entre les piles des fils d'un enfant.
const CHILD_STACK_STRIDE: u64 = 16 * 4096;

/// Processus enfant dont chaque fil `i` (`run.threads` fils) exécute
/// `run.entry(h | i << 32)` dans la bande `run.band`, où `h` est sa poignée
/// de `run.ep` réduite à `run.rights` : segments de l'image projetés, pile
/// à `MSG_STACK_VA + i * CHILD_STACK_STRIDE`, tampon de messages à
/// `MSG_BUFFER_VA + i * 4096` ; démarré. Rend le processus et les poignées
/// à fermer à sa fin (lui compris ; 0 : aucune).
fn message_child(
    image: &[Segment],
    ended: u64,
    bit: u64,
    run: ChildRun,
) -> (u64, [u64; CHILD_OWNED]) {
    let ChildRun {
        entry,
        band,
        ep,
        rights,
        threads,
    } = run;
    let bad = || -> ! { fail(b"ping: FAILED (child setup)\n") };
    if threads == 0 || threads > CHILD_THREADS || image.len() > 6 {
        bad();
    }
    let child = process_create(KID_QUOTA, band, ended, bit).unwrap_or_else(|_| bad());
    // Lui, ses segments inscriptibles copiés, puis la pile et le tampon de
    // chaque fil.
    let mut owned = [0u64; CHILD_OWNED];
    owned[0] = child;
    for (i, s) in image.iter().enumerate() {
        let mem = if s.mem == 0 {
            owned[1 + i] = copy_pages(s.va, s.pages);
            owned[1 + i]
        } else {
            s.mem
        };
        if memory_map(child, mem, s.va, 0, s.pages, s.access).is_err() {
            bad();
        }
    }
    let rw = ACCESS_READ | ACCESS_WRITE;
    let h = process_grant(child, ep, u64::from(rights.bits())).unwrap_or_else(|_| bad());
    for i in 0..threads {
        let stack = memory_create(MSG_STACK_PAGES).unwrap_or_else(|_| bad());
        let buffer = memory_create(1).unwrap_or_else(|_| bad());
        let stack_va = MSG_STACK_VA + i * CHILD_STACK_STRIDE;
        let spec = ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: entry as *const () as u64,
            stack: stack_va + MSG_STACK_PAGES * 4096,
            arg: h | i << 32,
            handles: buffer,
            ..ThreadSpec::default()
        };
        if memory_map(child, stack, stack_va, 0, MSG_STACK_PAGES, rw).is_err()
            || memory_map(child, buffer, MSG_BUFFER_VA + i * 4096, 0, 1, rw).is_err()
            || thread_create(child, &spec).is_err()
        {
            bad();
        }
        let at = 7 + 2 * i as usize;
        (owned[at], owned[at + 1]) = (stack, buffer);
    }
    if process_start(child).is_err() {
        bad();
    }
    (child, owned)
}

/// Octets `[at, at + n)` du tampon de messages d'un enfant.
fn buffer_bytes(at: u64, n: usize) -> &'static [u8] {
    // SAFETY: le tampon de messages du fil est projeté RW à
    // `MSG_BUFFER_VA` (une page) ; `at + n` ≤ 4096 aux appels ; le noyau
    // n'y écrit que pendant un appel de ce fil.
    unsafe { core::slice::from_raw_parts((MSG_BUFFER_VA + at) as *const u8, n) }
}

/// Écrit `bytes` à l'octet `at` du tampon de messages.
fn buffer_write(at: u64, bytes: &[u8]) {
    // SAFETY: comme `buffer_bytes`, en écriture.
    unsafe {
        core::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            (MSG_BUFFER_VA + at) as *mut u8,
            bytes.len(),
        );
    }
}

basalte_sys::thread_entry!(ping_main_entry => ping_main);
/// `ping` : un appel (« ping », 1) dont la réponse doit porter 2, puis un
/// appel qui déplace quatre poignées, droits réduits par leurs masques ;
/// elles ont quitté sa table au retour.
extern "C" fn ping_main(ep: u64) -> ! {
    say(b"ping: sending 1\n");
    buffer_write(0, b"ping");
    match call(ep, msg_info(4, 0), [1, 0, 0, 0]) {
        Ok(m)
            if m.words[0] == 2
                && m.label == 0
                && m.info == msg_info(4, 0)
                && buffer_bytes(0, 4) == b"pong" => {}
        _ => fail(b"ping: FAILED (reply)\n"),
    }
    say(b"ping: received 2\n");
    let bad = || -> ! { fail(b"transfer: FAILED (sender)\n") };
    let handles = [
        memory_create(1).unwrap_or_else(|_| bad()),
        notification_create().unwrap_or_else(|_| bad()),
        endpoint_create().unwrap_or_else(|_| bad()),
        memory_create(1).unwrap_or_else(|_| bad()),
    ];
    let bits = |r: Rights| r.bits();
    let masks = [
        bits(Rights::READ | Rights::TRANSFER),
        bits(Rights::SEND),
        bits(Rights::SEND | Rights::TRANSFER),
        0,
    ];
    for i in 0..4 {
        buffer_write(256 + 4 * i as u64, &(handles[i] as u32).to_le_bytes());
        buffer_write(272 + 2 * i as u64, &masks[i].to_le_bytes());
    }
    // `mr0` = 3, `mr1` le mot de la quatrième (masque 0 : droits
    // gardés) : `pong` vérifie les droits installés et répond 1.
    let kept = handle_info(handles[3], 0).unwrap_or_else(|_| bad()).word;
    // `pong` n'accepte encore aucune poignée (tampon neuf, M3) : l'appel
    // échoue ici, rien ne part ; puis `pong`, prévenu par un appel sans
    // poignée, en accepte quatre.
    if call(ep, msg_info(0, 4), [3, kept, 0, 0]).map(|_| ()) != Err(Error::AccessDenied)
        || handles.iter().any(|&h| handle_info(h, 0).is_err())
    {
        fail(b"transfer: FAILED (not refused by a receiver accepting none)\n");
    }
    match call(ep, msg_info(0, 0), [4, 0, 0, 0]) {
        Ok(m) if m.words[0] == 4 => {}
        _ => fail(b"transfer: FAILED (accept)\n"),
    }
    // La réponse a remis à zéro la zone des poignées : réécrite.
    for (i, &h) in handles.iter().enumerate() {
        buffer_write(256 + 4 * i as u64, &(h as u32).to_le_bytes());
    }
    match call(ep, msg_info(0, 4), [3, kept, 0, 0]) {
        Ok(m) if m.words[0] == 1 => {}
        _ => fail(b"transfer: FAILED (receiver)\n"),
    }
    if handles
        .iter()
        .any(|&h| handle_info(h, 0) != Err(Error::InvalidHandle))
    {
        fail(b"transfer: FAILED (a handle stayed with the sender)\n");
    }
    // `pong` avait accepté quatre poignées pour un message : le mot est
    // consommé (relecture de 0.6.2 à 0.6.9, m1). Une cinquième, dans un
    // appel de plus, est refusée ici, sans réveiller `pong`, et reste.
    let fifth = notification_create().unwrap_or_else(|_| bad());
    buffer_write(256, &(fifth as u32).to_le_bytes());
    buffer_write(272, &0u16.to_le_bytes());
    if call(ep, msg_info(0, 1), [7, 0, 0, 0]).map(|_| ()) != Err(Error::AccessDenied)
        || handle_info(fifth, 0).is_err()
    {
        fail(b"transfer: FAILED (accept not spent by the message it let in)\n");
    }
    // Sens de la réponse (M3) : `ping` n'accepte encore aucune poignée ;
    // `pong` essaie de lui rendre la quatrième, refusée sans réveiller
    // `ping`, puis répond sans poignée. `ping` en accepte une ensuite et
    // la reçoit par la réponse suivante, droits intacts.
    match call(ep, msg_info(0, 0), [5, 0, 0, 0]) {
        Ok(m) if m.words[0] == 5 && m.info == msg_info(0, 0) => {}
        _ => fail(b"transfer: FAILED (reply refused)\n"),
    }
    buffer_write(BUFFER_ACCEPT, &1u64.to_le_bytes());
    let m = call(ep, msg_info(0, 0), [6, 0, 0, 0])
        .unwrap_or_else(|_| fail(b"transfer: FAILED (reply moved)\n"));
    let b = buffer_bytes(256, 4);
    let got = u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if m.words[0] != 6
        || m.info != msg_info(0, 1)
        || handle_info(got, 0).map(|i| i.word) != Ok(kept)
    {
        fail(b"transfer: FAILED (reply handle)\n");
    }
    say(b"transfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\n");
    surface_sender(ep);
    process_exit(0)
}

/// Surface d'une fenêtre, côté client : une page créée et projetée en
/// écriture, dont un double sans `WRITE` part dans un message. Le client
/// garde sa poignée et sa projection ; ce qu'il écrit ensuite est lu par
/// le receveur sans nouvel échange de mémoire.
const SURFACE_VA: u64 = 342 << 30;
const SURFACE_PEER_VA: u64 = 343 << 30;
const SURFACE_FIRST: u64 = 0x5157_FACE;
const SURFACE_SECOND: u64 = 0x00C0_FFEE;

fn surface_sender(ep: u64) {
    let bad = || -> ! { fail(b"surface: FAILED (sender)\n") };
    let bits = |r: Rights| r.bits();
    let me = u64::from(INIT_SELF);
    let surface = memory_create(1).unwrap_or_else(|_| bad());
    if memory_map(me, surface, SURFACE_VA, 0, 1, ACCESS_READ | ACCESS_WRITE).is_err() {
        bad();
    }
    let pixel = SURFACE_VA as *mut u64;
    // SAFETY: page projetée en lecture et en écriture à `SURFACE_VA`
    // juste au-dessus, jusqu'à la fin du processus.
    unsafe { pixel.write_volatile(SURFACE_FIRST) };
    let shared = bits(Rights::READ | Rights::MAP);
    let double = handle_duplicate(surface, u64::from(shared | bits(Rights::TRANSFER)), 0, 0)
        .unwrap_or_else(|_| bad());
    buffer_write(256, &(double as u32).to_le_bytes());
    buffer_write(272, &shared.to_le_bytes());
    match call(ep, msg_info(0, 1), [8, SURFACE_FIRST, 0, 0]) {
        Ok(m) if m.words[0] == 8 => {}
        _ => fail(b"surface: FAILED (first read by the receiver)\n"),
    }
    if handle_info(double, 0) != Err(Error::InvalidHandle) || handle_info(surface, 0).is_err() {
        fail(b"surface: FAILED (handles after the transfer)\n");
    }
    // SAFETY: comme plus haut.
    unsafe { pixel.write_volatile(SURFACE_SECOND) };
    match call(ep, msg_info(0, 0), [9, SURFACE_SECOND, 0, 0]) {
        Ok(m) if m.words[0] == 9 => {}
        _ => fail(b"surface: FAILED (second read by the receiver)\n"),
    }
    say(b"surface: one page shared by handle, read-only for the receiver, written by one and read live by the other\n");
}

/// Surface d'une fenêtre, côté compositeur : la poignée reçue n'a que
/// `READ` et `MAP`, la projection en écriture est refusée, la page lue
/// porte ce que le client y a écrit avant chaque appel.
fn surface_receiver(ep: u64) {
    let bad = |why: &[u8]| -> ! {
        say(b"surface: FAILED ");
        fail(why)
    };
    let m = receive(ep, u64::MAX).unwrap_or_else(|_| bad(b"(receive)\n"));
    let b = buffer_bytes(256, 4);
    let surface = u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let me = u64::from(INIT_SELF);
    let rights = info_word(ObjectType::Memory, Rights::READ | Rights::MAP, false);
    if m.words[0] != 8
        || m.info != msg_info(0, 1)
        || handle_info(surface, 0).map(|i| i.word) != Ok(rights)
    {
        bad(b"(received handle)\n");
    }
    if memory_map(
        me,
        surface,
        SURFACE_PEER_VA,
        0,
        1,
        ACCESS_READ | ACCESS_WRITE,
    ) != Err(Error::AccessDenied)
        || memory_map(me, surface, SURFACE_PEER_VA, 0, 1, ACCESS_READ).is_err()
    {
        bad(b"(mapping)\n");
    }
    // SAFETY: page projetée en lecture à `SURFACE_PEER_VA` juste
    // au-dessus, jusqu'à la fin du processus.
    let seen = || unsafe { (SURFACE_PEER_VA as *const u64).read_volatile() };
    if seen() != m.words[1] {
        bad(b"(first content)\n");
    }
    let m = reply_receive(ep, msg_info(0, 0), [8, 0, 0, 0]).unwrap_or_else(|_| bad(b"(reply)\n"));
    if m.words[0] != 9 || seen() != m.words[1] {
        bad(b"(content not live)\n");
    }
    if reply(msg_info(0, 0), [9, 0, 0, 0]).is_err() {
        bad(b"(last reply)\n");
    }
}

basalte_sys::thread_entry!(pong_main_entry => pong_main);
/// `pong` : reçoit l'appel de `ping`, répond 2 (« pong »), puis reçoit
/// les quatre poignées et vérifie leurs types et droits réduits.
extern "C" fn pong_main(ep: u64) -> ! {
    match receive(ep, u64::MAX) {
        Ok(m) if m.words[0] == 1 && m.info == msg_info(4, 0) && buffer_bytes(0, 4) == b"ping" => {}
        _ => fail(b"pong: FAILED (receive)\n"),
    }
    say(b"pong: received 1, replying 2\n");
    buffer_write(0, b"pong");
    let m = reply_receive(ep, msg_info(4, 0), [2, 0, 0, 0])
        .unwrap_or_else(|_| fail(b"transfer: FAILED (receive)\n"));
    // Appel sans poignée (après le refus vu par `ping`) : quatre poignées
    // acceptées désormais (`BUFFER_ACCEPT`, M3).
    if m.words[0] != 4 || m.info != msg_info(0, 0) {
        fail(b"transfer: FAILED (accept call)\n");
    }
    buffer_write(BUFFER_ACCEPT, &4u64.to_le_bytes());
    let m = reply_receive(ep, msg_info(0, 0), [4, 0, 0, 0])
        .unwrap_or_else(|_| fail(b"transfer: FAILED (receive)\n"));
    let mut got = [0u64; 4];
    for (i, h) in got.iter_mut().enumerate() {
        let b = buffer_bytes(256 + 4 * i as u64, 4);
        *h = u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    }
    let word = |h: u64| handle_info(h, 0).map(|i| i.word);
    let ok = m.words[0] == 3
        && m.info == msg_info(0, 4)
        && word(got[0])
            == Ok(info_word(
                ObjectType::Memory,
                Rights::READ | Rights::TRANSFER,
                false,
            ))
        && word(got[1]) == Ok(info_word(ObjectType::Notification, Rights::SEND, false))
        // Étiquette d'une `Endpoint` cachée sans preuve `RECEIVE`.
        && word(got[2])
            == Ok(info_word(
                ObjectType::Endpoint,
                Rights::SEND | Rights::TRANSFER,
                true,
            ))
        && word(got[3]) == Ok(m.words[1]);
    if !ok {
        fail(b"transfer: FAILED (rights)\n");
    }
    let m = reply_receive(ep, msg_info(0, 0), [1, 0, 0, 0])
        .unwrap_or_else(|_| fail(b"transfer: FAILED (reply)\n"));
    // `ping` (tampon neuf) n'accepte aucune poignée : la réponse qui en
    // porte une échoue ici, la poignée reste, l'appel reste tenu.
    buffer_write(256, &(got[3] as u32).to_le_bytes());
    if m.words[0] != 5
        || reply(msg_info(0, 1), [5, 0, 0, 0]) != Err(Error::AccessDenied)
        || handle_info(got[3], 0).is_err()
    {
        fail(b"transfer: FAILED (reply not refused)\n");
    }
    let m = reply_receive(ep, msg_info(0, 0), [5, 0, 0, 0])
        .unwrap_or_else(|_| fail(b"transfer: FAILED (reply)\n"));
    buffer_write(256, &(got[3] as u32).to_le_bytes());
    // Une poignée acceptée pour le message suivant : la surface.
    buffer_write(BUFFER_ACCEPT, &1u64.to_le_bytes());
    if m.words[0] != 6
        || reply(msg_info(0, 1), [6, 0, 0, 0]).is_err()
        || handle_info(got[3], 0) != Err(Error::InvalidHandle)
    {
        fail(b"transfer: FAILED (reply handle kept)\n");
    }
    surface_receiver(ep);
    process_exit(0)
}

/// `ping` et `pong` dans deux enfants autour d'une `Endpoint` d'`init` ;
/// tous deux doivent sortir avec le code 0.
fn messages_phase() {
    let ep = endpoint_create().unwrap_or_else(|_| fail(b"ping: FAILED (endpoint)\n"));
    let ended = notification_create().unwrap_or_else(|_| fail(b"ping: FAILED (notification)\n"));
    let (image, n) = image_segments();
    let image = &image[..n];
    let run = |entry, rights| ChildRun {
        entry,
        band: 0,
        ep,
        rights,
        threads: 1,
    };
    let (pong, pong_owned) = message_child(
        image,
        ended,
        END_PONG,
        run(pong_main_entry, Rights::RECEIVE),
    );
    let (ping, ping_owned) =
        message_child(image, ended, END_PING, run(ping_main_entry, Rights::SEND));
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    let mut got = 0;
    while got != END_PING | END_PONG {
        got |= wait(ended, deadline).unwrap_or_else(|_| fail(b"ping: FAILED (never ended)\n"));
    }
    for child in [ping, pong] {
        match process_status(child) {
            Ok(s) if s.state == PROCESS_DEAD | CAUSE_EXITED << 8 && s.code == 0 => {}
            _ => fail(b"ping: FAILED (status)\n"),
        }
    }
    for owned in [ping_owned, pong_owned] {
        close_owned(&owned);
    }
    departure_check(image, ended);
    multi_check(image, ended);
    notify_check(image, ended);
    timeout_check();
    peer_check(image, ended);
    revoke_check(image, ended);
    fast_check(image, ended);
    window_check(image, ended);
    uaf_check(image, ended);
    lend_check(image, ended);
    smp::smp_check(image, ended);
    for s in image.iter().filter(|s| s.mem != 0) {
        let _ = handle_close(s.mem);
    }
    retry_check(ep);
    for h in [ep, ended] {
        let _ = handle_close(h);
    }
}

// ---- Interruption livrée par notification (jalon 1.6, tâche 5) ----

/// Bit de fin du serveur de `notify:`.
const END_NOTIFY_SERVER: u64 = 1 << 7;
/// Bits que l'interruption de `notify:` signale à sa notification.
const NOTIFY_BITS: u64 = 1 << 3;

basalte_sys::thread_entry!(notify_server_entry => notify_server);
/// Serveur de `notify:` : reçoit l'appel d'`init` (mot 1), y répond 2 et
/// attend dans le même appel (`reply_receive`) ; l'interruption que
/// déclenche ensuite `init` le réveille par la notification liée à son
/// `Endpoint` (`NOTIFICATION` seul dans `info`, bits dans l'étiquette).
/// Code de sortie : 0, 1 si l'appel est faux, 2 si le réveil l'est.
extern "C" fn notify_server(ep: u64) -> ! {
    let ep = ep & 0xFFFF_FFFF;
    match receive(ep, u64::MAX) {
        Ok(m) if m.words[0] == 1 && m.info & INFO_NOTIFICATION == 0 => {}
        _ => process_exit(1),
    }
    match reply_receive(ep, msg_info(0, 0), [2, 0, 0, 0]) {
        Ok(m) if m.info == INFO_NOTIFICATION && m.label == NOTIFY_BITS && m.words == [0; 4] => {
            process_exit(0)
        }
        _ => process_exit(2),
    }
}

/// `notify:` : une interruption liée à une notification, elle-même liée à
/// l'`Endpoint` d'un serveur qui attend en réception, réveille ce serveur
/// par le réveil différé du noyau. Puis, le serveur parti, `init` reçoit
/// lui-même sur l'`Endpoint` : un second déclenchement avant
/// l'acquittement ne signale rien ; l'acquittement le livre aussitôt ; le
/// suivant, sans déclenchement, ne livre rien.
fn notify_check(image: &[Segment], ended: u64) {
    let bad = |what: &[u8]| -> ! {
        say(b"notify: ");
        say(what);
        fail(b" FAILED\n")
    };
    let ep = endpoint_create().unwrap_or_else(|_| bad(b"(setup)"));
    let n = notification_create().unwrap_or_else(|_| bad(b"(setup)"));
    let irq =
        interrupt_create(u64::from(INIT_INTERRUPT_ROOT), 0).unwrap_or_else(|_| bad(b"(setup)"));
    if notification_bind(n, ep).is_err() || interrupt_bind(irq, n, NOTIFY_BITS).is_err() {
        bad(b"(bind)");
    }
    // Liée, la notification ne s'attend plus par `wait`.
    if wait(n, 0) != Err(Error::BadState) {
        bad(b"(wait on a bound notification)");
    }
    let run = ChildRun {
        entry: notify_server_entry,
        band: 0,
        ep,
        rights: Rights::RECEIVE,
        threads: 1,
    };
    let (server, owned) = message_child(image, ended, END_NOTIFY_SERVER, run);
    // Au retour de l'appel, le serveur attend déjà (`reply_receive`).
    match call(ep, msg_info(0, 0), [1, 0, 0, 0]) {
        Ok(m) if m.words[0] == 2 => {}
        _ => bad(b"(call)"),
    }
    if interrupt_trigger(irq).is_err() {
        bad(b"(trigger)");
    }
    child_end(
        ended,
        END_NOTIFY_SERVER,
        server,
        &owned,
        b"notify: server FAILED\n",
    );
    let bound = |m: Result<Message, Error>| matches!(m, Ok(m) if m.info == INFO_NOTIFICATION && m.label == NOTIFY_BITS);
    // Porte signalée, pas acquittée : un déclenchement ne livre rien.
    if interrupt_trigger(irq).is_err() || receive(ep, 0).map(|_| ()) != Err(Error::WouldBlock) {
        bad(b"(signal before ack)");
    }
    // L'acquittement livre l'interruption qui attendait.
    if interrupt_ack(irq).is_err() || !bound(receive(ep, 0)) {
        bad(b"(pending interrupt not delivered by ack)");
    }
    if interrupt_ack(irq).is_err() || receive(ep, 0).map(|_| ()) != Err(Error::WouldBlock) {
        bad(b"(signal without interrupt)");
    }
    // Porte armée : l'interruption est livrée à la sortie même de l'appel
    // qui la déclenche (réveil différé à la sortie de l'interruption).
    if interrupt_trigger(irq).is_err() || !bound(receive(ep, 0)) {
        bad(b"(interrupt not delivered on its exit)");
    }
    // Le vecteur est rendu porte signalée (pas d'acquittement) : repris par
    // une nouvelle `Interrupt`, il est lié porte armée et livre aussitôt.
    let vector = |irq| interrupt_msi_message(irq).map(|(_, data)| data & 0xFF);
    let old = vector(irq).unwrap_or_else(|_| bad(b"(vector)"));
    let _ = handle_close(irq);
    // Les vecteurs sont pris à tour de rôle : un tour complet au plus pour
    // retrouver celui-là.
    let mut irq = 0;
    for _ in 0..256 {
        irq =
            interrupt_create(u64::from(INIT_INTERRUPT_ROOT), 0).unwrap_or_else(|_| bad(b"(setup)"));
        if vector(irq) == Ok(old) {
            break;
        }
        let _ = handle_close(irq);
        irq = 0;
    }
    if irq == 0 {
        bad(b"(vector not reused)");
    }
    if interrupt_bind(irq, n, NOTIFY_BITS).is_err()
        || interrupt_trigger(irq).is_err()
        || !bound(receive(ep, 0))
    {
        bad(b"(reused vector kept its former gate)");
    }
    // Reçue pendant le repos du cœur (`init` seul, qui attend) : servie par
    // l'élection, sous le verrou, avant de rendormir le cœur.
    let _ = interrupt_ack(irq);
    if interrupt_trigger_at_rest(irq).is_err()
        || !bound(receive(ep, clock_now(0).unwrap_or(0) + PATIENCE_NS))
    {
        bad(b"(interrupt during rest not delivered)");
    }
    for h in [irq, n, ep] {
        let _ = handle_close(h);
    }
    say(b"notify: interrupt woke server\n");
}

/// Passages directs de tous les cœurs qui servent des fils (0.16.0 : un
/// appel et sa réponse passent sur le cœur de l'appelant, quel qu'il soit).
fn all_direct_switches(root: u64) -> Result<u64, Error> {
    let cpus = basalte_sys::cpu_count().unwrap_or(1);
    (0..cpus).try_fold(0, |sum, cpu| Ok(sum + system_direct_switches(root, cpu)?))
}

// ---- Chemin rapide compté (relecture finale du jalon 1.6, I3) ----

/// Bit de fin du serveur de `fast:`.
const END_FAST: u64 = 1 << 9;
/// Allers-retours de `fast:`, et passages directs exigés sur les
/// `2 × FAST_ROUNDS` bascules (les battements de la minuterie qui tombent
/// pendant la série font passer quelques bascules par l'élection).
const FAST_ROUNDS: u64 = 200;
const FAST_LEAST: u64 = 2 * FAST_ROUNDS * 3 / 4;

/// Poignées de l'objet que `fast:` détruit avant sa seconde série : 64
/// sont révoquées par `object_destroy`, le reste par la liste de travail
/// du cœur, d'un pas de 64 par battement — une trentaine de battements,
/// bien plus que la série.
const FAST_HANDLES: u64 = 2000;
/// Essais de la seconde série (0.17.1) : un cœur pas encore occupé par
/// [`occupy_other_cores`] (hôte chargé, vu sous TCG en `boot-smp8`) peut
/// vider la liste avant la fin de la série ; elle ne prouve alors rien et
/// est refaite avec un nouvel objet.
const FAST_TRIES: u32 = 5;

/// `fast:` : `init` appelle `FAST_ROUNDS` fois un serveur enfant de même
/// bande en `reply_receive` ; le compteur de passages directs du noyau
/// (`system_stats`, page `SYSTEM_STATS_SCHED`) doit avoir avancé d'au
/// moins [`FAST_LEAST`] : le chemin rapide est réellement pris (avant
/// 0.6.3, le couper ne faisait échouer aucun scénario). Indépendant de
/// l'horloge. La ligne dit le compte mesuré (relecture de 0.6.2 à 0.6.9,
/// m3 : elle annonçait 200 allers-retours directs pour 300 bascules
/// exigées sur 400).
///
/// Seconde série (relecture, I-1) : la même, pendant que la liste de
/// travail du cœur révoque les poignées d'un objet détruit. Jusqu'à
/// 0.6.11 une liste non vide coupait le chemin rapide de tout le cœur
/// (aucune bascule directe) ; elle n'y change plus rien. La liste est
/// encore au travail après la série : les pas du démontage comptés
/// ensuite le prouvent ; sinon la série est refaite, [`FAST_TRIES`] fois
/// au plus (0.17.1).
fn fast_check(image: &[Segment], ended: u64) {
    let bad = |what: &[u8]| -> ! {
        say(b"fast: ");
        say(what);
        fail(b" FAILED\n")
    };
    let root = u64::from(INIT_INTERRUPT_ROOT);
    // Les autres cœurs occupés : aucun ne vide la liste de travail pendant
    // la série en s'y reposant.
    let busy_cores = occupy_other_cores(image, ended);
    let ep = endpoint_create().unwrap_or_else(|_| bad(b"(setup)"));
    let run = ChildRun {
        entry: bench_server_entry,
        band: 0,
        ep,
        rights: Rights::RECEIVE,
        threads: 1,
    };
    let (server, owned) = message_child(image, ended, END_FAST, run);
    let mut word = 0;
    let mut round = || match call(ep, msg_info(8, 0), [word, 0, 0, 0]) {
        Ok(m) if m.words[0] == word + BENCH_STEP => word = m.words[0],
        _ => bad(b"(reply)"),
    };
    // Premier appel hors du compte : le serveur n'attend peut-être pas
    // encore.
    round();
    let mut series = || {
        let before = all_direct_switches(root).unwrap_or_else(|_| bad(b"(stats)"));
        for _ in 0..FAST_ROUNDS {
            round();
        }
        all_direct_switches(root).unwrap_or_else(|_| bad(b"(stats)")) - before
    };
    let direct = series();
    let steps = || match system_stats(root, 0) {
        Ok(stats) => stats.reap_steps,
        Err(_) => bad(b"(stats)"),
    };
    let (mut busy, mut pending) = (0, 0);
    for _ in 0..FAST_TRIES {
        // Un objet à 2 000 poignées, détruit : sa révocation reste à la
        // liste de travail.
        let victim = notification_create().unwrap_or_else(|_| bad(b"(victim)"));
        let all = handle_info(victim, 0)
            .unwrap_or_else(|_| bad(b"(victim)"))
            .word
            >> 8
            & 0xFFFF;
        for _ in 1..FAST_HANDLES {
            if handle_duplicate(victim, all, 0, 0).is_err() {
                bad(b"(victim handles)");
            }
        }
        if object_destroy(victim).is_err() {
            bad(b"(destroy)");
        }
        busy = series();
        let left = steps();
        // Chaque cession donne un pas à la liste : elle se vide.
        for _ in 0..FAST_HANDLES / 64 + 8 {
            thread_yield();
        }
        pending = steps() - left;
        if pending > 0 {
            break;
        }
    }
    if process_kill(server).is_err() {
        bad(b"(kill)");
    }
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    while wait(ended, deadline).unwrap_or_else(|_| bad(b"(end)")) & END_FAST == 0 {}
    close_owned(&owned);
    let _ = handle_close(ep);
    release_other_cores(ended, busy_cores, b"fast: (busy end) FAILED\n");
    if direct < FAST_LEAST || busy < FAST_LEAST || pending == 0 {
        say_numbers(
            &[
                (b"fast: ", direct),
                (b" then ", busy),
                (b" direct switches of ", 2 * FAST_ROUNDS),
                (b", ", pending),
            ],
            b" teardown steps left FAILED\n",
        );
        fail(b"");
    }
    say_numbers(
        &[(b"fast: ", direct), (b" of ", 2 * FAST_ROUNDS)],
        b" switches direct\n",
    );
    say_numbers(
        &[
            (b"fast: ", busy),
            (b" of ", 2 * FAST_ROUNDS),
            (b" switches direct while a teardown had ", pending),
        ],
        b" steps left\n",
    );
}

// ---- Révocation par étiquette (jalon 1.6, tâche 6) ----

/// Bit de fin du détenteur de `revoke:`.
const END_REVOKE_HOLDER: u64 = 1 << 8;
/// Étiquette visée par `revoke:`, et une voisine épargnée.
const REVOKED_TAG: u64 = 0x5A;
const SPARED_TAG: u64 = 0x5B;
/// Poignées d'une révocation qui demande plusieurs appels (64 cases
/// examinées par appel).
const REVOKE_MANY: u64 = 150;
/// Poignée que le fil de `revoke:` transporte dans son appel en file.
static REVOKE_CARRIED: AtomicU64 = AtomicU64::new(0);

basalte_sys::thread_entry!(carrying_worker_entry => carrying_worker);
/// Fil d'`init` (place `slot`) : appelle `ep` en transférant
/// [`REVOKE_CARRIED`] ; l'appel attend en file, la poignée encore dans la
/// table d'`init`.
extern "C" fn carrying_worker(arg: u64) -> ! {
    let (ep, slot) = (arg & 0xFFFF_FFFF, (arg >> 32) as usize);
    let h = REVOKE_CARRIED.load(Ordering::SeqCst);
    // SAFETY: tampon de messages de ce fil, projeté RW à `worker_va(slot)`
    // par `worker` avant sa création.
    unsafe {
        ((worker_va(slot) + 256) as *mut u32).write_volatile(h as u32);
        ((worker_va(slot) + 272) as *mut u16).write_volatile(0);
    }
    worker_done(slot, call(ep, msg_info(0, 1), [0; 4]))
}

basalte_sys::thread_entry!(revoke_holder_entry => revoke_holder);
/// Détenteur de `revoke:` (bande 1) : tient une poignée étiquetée
/// `REVOKED_TAG` (`arg`) et cède jusqu'à ce qu'elle soit morte ([`PATIENCE_NS`] au
/// plus). Code de sortie : 0, ou 1 si elle a survécu.
extern "C" fn revoke_holder(h: u64) -> ! {
    let h = h & 0xFFFF_FFFF;
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    while handle_info(h, 0).is_ok() {
        if clock_now(0).unwrap_or(u64::MAX) > deadline {
            process_exit(1)
        }
        thread_yield();
    }
    process_exit(0)
}

/// `revoke:` : quatre poignées étiquetées `REVOKED_TAG` dans deux
/// processus (deux d'`init`, une d'un enfant, une que transporte un appel
/// d'`init` en file sur une autre `Endpoint`) ; une voisine (`SPARED_TAG`)
/// et la poignée du serveur restent. Un fil d'`init` appelle `ep` par une
/// poignée visée : son appel attend en file. `endpoint_revoke` en rend
/// cinq (quatre poignées, un appel annulé, relecture du jalon 1.6, I1) :
/// l'appelant en file sort avec `InvalidHandle` sans que personne reçoive ;
/// l'appel qui transporte une poignée vidée échoue (`InvalidHandle`) quand
/// `init` le reçoit ; l'enfant voit la sienne morte. Pendant une
/// révocation, une poignée visée ne se crée pas (`Busy`, I2) : vérifié
/// entre deux reprises de la révocation longue.
fn revoke_check(image: &[Segment], ended: u64) {
    let bad = |what: &[u8]| -> ! {
        say(b"revoke: ");
        say(what);
        fail(b" FAILED\n")
    };
    let setup = || -> ! { bad(b"(setup)") };
    let tag = |ep, rights: Rights, tag| {
        handle_duplicate(ep, u64::from(rights.bits()), tag, DUPLICATE_SET_TAG)
            .unwrap_or_else(|_| setup())
    };
    let ep = endpoint_create().unwrap_or_else(|_| setup());
    let ep2 = endpoint_create().unwrap_or_else(|_| setup());
    let own = tag(ep, Rights::SEND, REVOKED_TAG);
    let spared = tag(ep, Rights::SEND, SPARED_TAG);
    let carried = tag(ep, Rights::SEND | Rights::TRANSFER, REVOKED_TAG);
    let given = tag(ep, Rights::SEND | Rights::DUPLICATE, REVOKED_TAG);
    let calling = tag(ep, Rights::SEND, REVOKED_TAG);
    let run = ChildRun {
        entry: revoke_holder_entry,
        band: 1,
        ep: given,
        rights: Rights::SEND,
        threads: 1,
    };
    let (holder, holder_owned) = message_child(image, ended, END_REVOKE_HOLDER, run);
    let _ = handle_close(given);
    REVOKE_CARRIED.store(carried, Ordering::SeqCst);
    let worker_owned = [
        worker(0, carrying_worker_entry, ep2),
        worker(1, calling_worker_entry, calling),
    ];
    // La sentinelle (bande 1) ne finit qu'une fois le fil d'`init` en file.
    let sentinel_run = ChildRun {
        entry: sentinel_main_entry,
        band: 1,
        ep: ep2,
        rights: Rights::SEND,
        threads: 1,
    };
    let (sentinel, sentinel_owned) = message_child(image, ended, END_SENTINEL, sentinel_run);
    child_end(
        ended,
        END_SENTINEL,
        sentinel,
        &sentinel_owned,
        b"revoke: (sentinel) FAILED\n",
    );
    // Sur plusieurs cœurs, la sentinelle tourne à côté du fil appelant et
    // peut finir avant qu'il ne soit en file (vu sous charge, 0.17.3 :
    // quatre rendus au lieu de cinq) : il est attendu en file.
    workers_waiting(1..2, b"revoke: (caller not queued) FAILED\n");
    match endpoint_revoke(ep, 0xFF, REVOKED_TAG) {
        Ok(5) => {}
        _ => bad(b"(count)"),
    }
    if handle_info(own, 0) != Err(Error::InvalidHandle)
        || handle_info(carried, 0) != Err(Error::InvalidHandle)
        || handle_info(spared, 0).is_err()
        || handle_info(ep, 0).is_err()
    {
        bad(b"(handles)");
    }
    // L'appel en file ne peut plus être livré : son fil reçoit
    // `InvalidHandle`, la réception refaite ne trouve plus rien.
    if receive(ep2, 0).map(|_| ()) != Err(Error::WouldBlock) {
        bad(b"(queued call delivered)");
    }
    worker_end(0..2, &worker_owned, b"revoke: (worker) FAILED\n");
    if WORKER_RESULT[0].load(Ordering::SeqCst) != Error::InvalidHandle.code() + 1 {
        bad(b"(queued caller)");
    }
    // L'appel fait par une poignée révoquée est annulé, jamais livré.
    if WORKER_RESULT[1].load(Ordering::SeqCst) != Error::InvalidHandle.code() + 1
        || receive(ep, 0).map(|_| ()) != Err(Error::WouldBlock)
    {
        bad(b"(revoked call)");
    }
    child_end(
        ended,
        END_REVOKE_HOLDER,
        holder,
        &holder_owned,
        b"revoke: (holder) FAILED\n",
    );
    // Plus de poignées qu'un appel n'en examine : `endpoint_revoke` de
    // `basalte_sys` reprend jusqu'à la fin (`rsi` = 1 entre-temps).
    for _ in 0..REVOKE_MANY {
        tag(ep, Rights::SEND, SPARED_TAG + 1);
    }
    // Un premier pas, puis une poignée visée refusée (`Busy`), puis la
    // reprise jusqu'à la fin.
    let first = syscall(Syscall::EndpointRevoke, [ep, 0xFF, SPARED_TAG + 1, 0, 0, 0]);
    let more = first.more[0];
    let step = first.result().unwrap_or_else(|_| bad(b"(first step)"));
    if more == 0
        || handle_duplicate(
            ep,
            u64::from(Rights::SEND.bits()),
            SPARED_TAG + 1,
            DUPLICATE_SET_TAG,
        ) != Err(Error::Busy)
    {
        bad(b"(refused during)");
    }
    if endpoint_revoke(ep, 0xFF, SPARED_TAG + 1).map(|n| n + step) != Ok(REVOKE_MANY) {
        bad(b"(resumed count)");
    }
    for h in [spared, ep, ep2] {
        let _ = handle_close(h);
    }
    say(b"revoke: 4 handles closed (1 queued), 1 queued call cancelled\n");
}

// ---- Fenêtres bornées (relecture du jalon 1.6, C1) ----

/// Mémoire de 4 pages de `window:`, projetée dans `init`.
const WINDOW_VA: u64 = 336 << 30;
/// Bit de fin de l'enfant de `window:`.
const END_WINDOW: u64 = 1 << 6;

basalte_sys::thread_entry!(window_kid_thread_entry => window_kid_thread);
/// Fil créé par l'enfant de `window:` avec un tampon permis : finit aussitôt.
extern "C" fn window_kid_thread(_: u64) -> ! {
    thread_exit()
}

basalte_sys::thread_entry!(window_kid_entry => window_kid);
/// Enfant de `window:` : il ne tient qu'une fenêtre d'une page (`arg`,
/// bits 0–31) d'une mémoire de 4 pages d'`init`. Un fil dont le tampon de
/// messages serait la page 1, 2, 3 ou `u64::MAX` de cette fenêtre (hors
/// d'elle) est refusé (`InvalidArgument`) ; la page 0 est permise. Code de
/// sortie : 0, ou le rang de la première page mal servie (plus 1).
extern "C" fn window_kid(arg: u64) -> ! {
    let window = arg & 0xFFFF_FFFF;
    let me = u64::from(INIT_SELF);
    let spec = |page| ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: window_kid_thread_entry as *const () as u64,
        // Pile du fil permis : la page du tampon de messages de ce fil, qu'il
        // n'emploie pas (il finit aussitôt).
        stack: MSG_BUFFER_VA + 4096,
        handles: window,
        message_page: page,
        ..ThreadSpec::default()
    };
    for (i, page) in [1, 2, 3, u64::MAX].into_iter().enumerate() {
        if thread_create(me, &spec(page)) != Err(Error::InvalidArgument) {
            process_exit(1 + i as u64)
        }
    }
    if thread_create(me, &spec(0)).is_err() {
        process_exit(9)
    }
    process_exit(0)
}

/// `window:` (C1) : un enfant qui ne tient qu'une fenêtre de la page 1
/// d'une mémoire de 4 pages ne peut pas y déclarer de tampon de messages
/// hors d'elle ; la page 3, marquée par `init`, reste intacte.
fn window_check(image: &[Segment], ended: u64) {
    let bad = |what: &[u8]| -> ! {
        say(b"window: FAILED ");
        fail(what)
    };
    let rw = ACCESS_READ | ACCESS_WRITE;
    let mem = memory_create(4).unwrap_or_else(|_| bad(b"(setup)\n"));
    let me = u64::from(INIT_SELF);
    if memory_map(me, mem, WINDOW_VA, 0, 4, rw).is_err() {
        bad(b"(map)\n");
    }
    const MARK: u64 = 0x5EC2_E75E_C2E7;
    // SAFETY: quatre pages projetées RW à `WINDOW_VA` juste au-dessus.
    unsafe { ((WINDOW_VA + 3 * 4096) as *mut u64).write_volatile(MARK) };
    let rights = Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE;
    let window = memory_derive(mem, 1, 1, u64::from(rights.bits()), 0)
        .unwrap_or_else(|_| bad(b"(derive)\n"));
    let (kid, owned) = message_child(
        image,
        ended,
        END_WINDOW,
        ChildRun {
            entry: window_kid_entry,
            band: 0,
            ep: window,
            rights: Rights::READ | Rights::WRITE | Rights::MAP,
            threads: 1,
        },
    );
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    while wait(ended, deadline).unwrap_or_else(|_| bad(b"(never ended)\n")) & END_WINDOW == 0 {}
    match process_status(kid) {
        Ok(s) if s.state == PROCESS_DEAD | CAUSE_EXITED << 8 && s.code == 0 => {}
        Ok(s) if s.state == PROCESS_DEAD | CAUSE_EXITED << 8 && s.code == 9 => {
            bad(b"(page 0 refused)\n")
        }
        _ => bad(b"(buffer outside its window accepted)\n"),
    }
    // SAFETY: comme ci-dessus.
    if unsafe { ((WINDOW_VA + 3 * 4096) as *const u64).read_volatile() } != MARK {
        bad(b"(page 3 written)\n");
    }
    close_owned(&owned);
    unmap_all(WINDOW_VA, 4, b"window: FAILED (unmap)\n");
    for h in [window, mem] {
        let _ = handle_close(h);
    }
    say(b"window: buffer outside its window refused\n");
}

/// Bit de fin de l'enfant de `uaf:`.
const END_UAF: u64 = 1 << 10;
/// Essais de `uaf:` : un battement peut démonter l'enfant avant l'appel.
const UAF_TRIES: u32 = 50;
/// Objets neufs créés après l'attaque de `uaf:`.
const UAF_FRESH: usize = 16;
/// Le fil 0 de l'enfant de `uaf:` arrive à sa réception (copie de
/// l'enfant ; celle d'`init` reste nulle).
static UAF_RECEIVING: AtomicU64 = AtomicU64::new(0);
/// Tampon de messages du fil initial d'`init` (pour `uaf:`).
static MESSAGES: AtomicU64 = AtomicU64::new(0);

basalte_sys::thread_entry!(dying_receiver_entry => dying_receiver);
/// Enfant de `uaf:` : le fil 0 attend en `receive` et n'est jamais servi
/// (il reste en file quand `init` tue le processus) ; le fil 1 ferme la
/// seule poignée `RECEIVE` de l'`Endpoint`, puis cède sans fin.
///
/// Sur plusieurs cœurs (0.16.0), les deux fils tournent ensemble : le fil 1
/// ne ferme qu'une fois le fil 0 arrivé à sa réception, plus 20 ms (sinon
/// la réception, sur une poignée déjà fermée, rendrait aussitôt une
/// erreur et le fil 0 « reprendrait »).
extern "C" fn dying_receiver(arg: u64) -> ! {
    let (h, thread) = (arg & 0xFFFF_FFFF, arg >> 32);
    if thread == 0 {
        UAF_RECEIVING.store(1, Ordering::SeqCst);
        let _ = receive(h, u64::MAX);
        fail(b"uaf: FAILED (the dying receiver ran again)\n");
    }
    while UAF_RECEIVING.load(Ordering::SeqCst) == 0 {
        thread_yield();
    }
    let settle = clock_now(0).unwrap_or(0) + 20_000_000;
    while clock_now(0).unwrap_or(u64::MAX) < settle {
        thread_yield();
    }
    let _ = handle_close(h);
    loop {
        thread_yield();
    }
}

/// `uaf:` (relecture de 0.6.2 à 0.6.9, C1) : l'attaque d'un processus
/// sans privilège contre l'`Endpoint`. Un enfant a un receveur en file et
/// a fermé sa poignée `RECEIVE` ; `init` le tue (`process_kill` : le
/// démontage est différé, le receveur reste en file) et appelle aussitôt
/// en déplaçant dans le message **sa propre poignée, la dernière** : livrée
/// à un mourant, elle est fermée, et plus rien ne tient l'objet que
/// l'appelant qui attend sa réponse. Il doit le tenir jusqu'à sa sortie
/// (`PeerClosed` quand le démontage atteint le receveur). Un noyau qui
/// rend l'enregistrement avant écrit dans de la mémoire libérée puis le
/// rend deux fois : deux objets neufs partageraient alors la même case —
/// ici seize notifications neuves gardent chacune son seul bit.
fn uaf_check(image: &[Segment], ended: u64) {
    // Sur plusieurs cœurs (0.16.0), un cœur qui se repose sert la liste de
    // travail aussitôt le receveur tué : plus de mourant en file à
    // atteindre.
    let busy = occupy_other_cores(image, ended);
    uaf_tries(image, ended);
    release_other_cores(ended, busy, b"uaf: FAILED (busy end)\n");
}

/// Bit de fin du premier enfant qui occupe les autres cœurs (le second :
/// le bit suivant).
const END_BUSY: u64 = 1 << 16;

/// Sur plusieurs cœurs (0.16.0) : un enfant dont les fils de la bande 1
/// occupent les autres cœurs sans jamais passer devant ceux de la bande 0
/// (un cœur qui se repose donnerait son temps à la liste de travail).
fn occupy_other_cores(image: &[Segment], ended: u64) -> Busy {
    let mut others = basalte_sys::cpu_count().unwrap_or(1).saturating_sub(1);
    let mut busy = [None; BUSY_CHILDREN];
    for (i, b) in busy.iter_mut().enumerate() {
        let threads = others.min(CHILD_THREADS);
        if threads == 0 {
            break;
        }
        others -= threads;
        let ep = endpoint_create().unwrap_or_else(|_| fail(b"busy: FAILED (endpoint)\n"));
        let run = ChildRun {
            entry: busy_main_entry,
            band: 1,
            ep,
            rights: Rights::RECEIVE,
            threads,
        };
        *b = Some(message_child(image, ended, END_BUSY << i, run));
        let _ = handle_close(ep);
    }
    busy
}

/// Enfants d'[`occupy_other_cores`] : deux au plus, assez pour huit cœurs.
const BUSY_CHILDREN: usize = 2;
type Busy = [Option<(u64, [u64; CHILD_OWNED])>; BUSY_CHILDREN];

/// Fin de l'enfant d'[`occupy_other_cores`], tué pendant que ses fils
/// tournent sur les autres cœurs.
fn release_other_cores(ended: u64, busy: Busy, failed: &[u8]) {
    for (i, b) in busy.iter().enumerate() {
        let Some((child, owned)) = b else { continue };
        if process_kill(*child).is_err() {
            fail(failed);
        }
        let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
        while wait(ended, deadline).unwrap_or_else(|_| fail(failed)) & END_BUSY << i == 0 {}
        close_owned(owned);
    }
}

basalte_sys::thread_entry!(busy_main_entry => busy_main);
/// Fil qui calcule sans fin (bande 1), jusqu'à la mort de son processus.
extern "C" fn busy_main(_: u64) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// Essais de `uaf:` (au plus [`UAF_TRIES`]).
fn uaf_tries(image: &[Segment], ended: u64) {
    let bad = |why: &[u8]| -> ! {
        say(b"uaf: FAILED ");
        fail(why)
    };
    let messages = MESSAGES.load(Ordering::SeqCst);
    for _ in 0..UAF_TRIES {
        let ep = endpoint_create().unwrap_or_else(|_| bad(b"(endpoint)\n"));
        let run = ChildRun {
            entry: dying_receiver_entry,
            band: 0,
            ep,
            rights: Rights::RECEIVE,
            threads: 2,
        };
        let (child, owned) = message_child(image, ended, END_UAF, run);
        // `init` ne garde qu'une poignée sans `RECEIVE` : la seule de
        // l'`Endpoint` une fois celle de l'enfant fermée.
        let rights = Rights::SEND | Rights::TRANSFER | Rights::DUPLICATE;
        let send = handle_duplicate(ep, u64::from(rights.bits()), 0, 0)
            .unwrap_or_else(|_| bad(b"(duplicate)\n"));
        if handle_close(ep).is_err() {
            bad(b"(close)\n");
        }
        let ep = send;
        // Même bande : chaque `thread_yield` donne un tour à chaque fil de
        // l'enfant ; après dix, le fil 0 attend et le fil 1 a fermé. Sur
        // plusieurs cœurs (0.16.0), ses fils tournent ailleurs : 40 ms,
        // plus que la pause de 20 ms de son fil 1.
        let settle = clock_now(0).unwrap_or(0) + 40_000_000;
        let mut turns = 0;
        while turns < 10 || clock_now(0).unwrap_or(u64::MAX) < settle {
            thread_yield();
            turns += 1;
        }
        if process_status(child).map(|s| s.state & 0xFF) != Ok(PROCESS_RUNNING)
            || process_kill(child).is_err()
        {
            bad(b"(kill)\n");
        }
        // SAFETY: tampon de messages du fil initial (une page inscriptible
        // projetée par le noyau) : première poignée à déplacer et son
        // masque (0 : droits gardés), mots alignés dans la page.
        unsafe {
            ((messages + 256) as *mut u32).write_volatile(ep as u32);
            ((messages + 272) as *mut u16).write_volatile(0);
        }
        let reply = call(ep, msg_info(0, 1), [0; 4]).map(|_| ());
        let moved = handle_info(ep, 0) == Err(Error::InvalidHandle);
        let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
        while wait(ended, deadline).unwrap_or_else(|_| bad(b"(child end)\n")) & END_UAF == 0 {}
        close_owned(&owned);
        if !moved {
            // Le fil 0 n'attendait pas encore, ou le fil 1 n'avait pas
            // fermé : `PeerClosed` immédiat, rien n'est parti ; on
            // recommence.
            let _ = handle_close(ep);
            continue;
        }
        if reply != Err(Error::PeerClosed) {
            bad(b"(the call to a dying receiver did not end with PeerClosed)\n");
        }
        let mut fresh = [0u64; UAF_FRESH];
        for f in &mut fresh {
            *f = notification_create().unwrap_or_else(|_| bad(b"(fresh objects)\n"));
        }
        for (i, &f) in fresh.iter().enumerate() {
            if notify(f, 1 << i).is_err() {
                bad(b"(notify)\n");
            }
        }
        for (i, &f) in fresh.iter().enumerate() {
            if wait(f, 0) != Ok(1 << i) || handle_close(f).is_err() {
                bad(b"(a freed record was given to two objects)\n");
            }
        }
        say(b"uaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\n");
        return;
    }
    bad(b"(never reached a dying receiver)\n")
}

// ---- Fin d'un prêteur (0.10.2) ----

/// Bit de fin du prêteur de `lend:`.
const END_LENDER: u64 = 1 << 12;
/// Mémoire prêtée, côté prêteur et côté emprunteur (`init`).
const LEND_VA: u64 = 345 << 30;
const LEND_PEER_VA: u64 = 346 << 30;
/// Projection refusée après la mort du prêteur (jamais faite).
const LEND_LATE_VA: u64 = 347 << 30;
const LEND_PAGES: u64 = 4;
const LEND_PATTERN: u64 = 0x1E4D_0000_7777_0001;
/// Mot `mr0` de l'appel qui prête.
const LEND_WORD: u64 = 0x1E4D;

/// Marque de la page `i` de la mémoire prêtée.
const fn lend_mark(i: u64) -> u64 {
    LEND_PATTERN ^ i
}

/// Prêteur : crée et marque une mémoire de [`LEND_PAGES`] pages, en confie
/// un double (`READ`, `MAP`, `DUPLICATE`) à `init` par un appel sur `ep`,
/// et rend la main quand `init` l'a projetée et a répondu. Il garde sa
/// poignée et sa projection : il meurt en les tenant.
fn lend(ep: u64) {
    let me = u64::from(INIT_SELF);
    let mem = memory_create(LEND_PAGES).unwrap_or_else(|_| process_exit(1));
    let rw = ACCESS_READ | ACCESS_WRITE;
    if memory_map(me, mem, LEND_VA, 0, LEND_PAGES, rw).is_err() {
        process_exit(2)
    }
    for i in 0..LEND_PAGES {
        // SAFETY: `LEND_PAGES` pages projetées RW à `LEND_VA` juste
        // au-dessus, jusqu'à la fin du processus.
        unsafe { ((LEND_VA + i * 4096) as *mut u64).write_volatile(lend_mark(i)) };
    }
    let lent = Rights::READ | Rights::MAP | Rights::DUPLICATE;
    let double = handle_duplicate(mem, u64::from((lent | Rights::TRANSFER).bits()), 0, 0)
        .unwrap_or_else(|_| process_exit(3));
    buffer_write(256, &(double as u32).to_le_bytes());
    buffer_write(272, &lent.bits().to_le_bytes());
    match call(ep, msg_info(0, 1), [LEND_WORD, 0, 0, 0]) {
        Ok(m) if m.words[0] == LEND_WORD => {}
        _ => process_exit(4),
    }
}

basalte_sys::thread_entry!(lender_exits_entry => lender_exits);
/// Prêteur qui sort normalement (code 0).
extern "C" fn lender_exits(ep: u64) -> ! {
    lend(ep & 0xFFFF_FFFF);
    process_exit(0)
}

basalte_sys::thread_entry!(lender_panics_entry => lender_panics);
/// Prêteur qui panique (gestionnaire de `basalte-sys` : `EXIT_PANIC`).
extern "C" fn lender_panics(ep: u64) -> ! {
    lend(ep & 0xFFFF_FFFF);
    panic!()
}

basalte_sys::thread_entry!(lender_over_quota_entry => lender_over_quota);
/// Prêteur qui épuise son quota, puis meurt de ce refus comme un service
/// dont l'allocation échoue (panique).
extern "C" fn lender_over_quota(ep: u64) -> ! {
    lend(ep & 0xFFFF_FFFF);
    loop {
        if memory_create(1).is_err() {
            panic!()
        }
    }
}

/// Trames libres du système.
fn free_frames() -> u64 {
    match system_stats(u64::from(INIT_INTERRUPT_ROOT), 0) {
        Ok(s) => s.free,
        Err(_) => fail(b"lend: FAILED (stats)\n"),
    }
}

/// Trames libres une fois achevées les morts des sondes précédentes : la
/// liste de travail avance à chaque élection, le compte doit rester le
/// même sur [`QUIET_YIELDS`] cessions de suite ([`PATIENCE_NS`] au plus).
fn quiet_frames() -> u64 {
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    let (mut last, mut same) = (free_frames(), 0);
    while same < QUIET_YIELDS && clock_now(0).unwrap_or(u64::MAX) < deadline {
        thread_yield();
        let now = free_frames();
        same = if now == last { same + 1 } else { 0 };
        last = now;
    }
    last
}

/// Cessions sans changement des trames libres qui font le calme.
const QUIET_YIELDS: u32 = 50;

/// Un tour de `lend:` : un enfant prête une mémoire à `init`, qui la
/// projette, puis meurt par `entry`. Sa fin doit arriver aussitôt (avec le
/// code `code`) alors qu'`init` tient encore la mémoire ; `init` survit,
/// sa projection garde les pages marquées, et tout nouvel usage de la
/// poignée prêtée est refusé (`PeerClosed`). Une fois tout fermé, chaque
/// trame est revenue.
fn lend_round(image: &[Segment], ended: u64, entry: basalte_sys::ThreadEntry, code: u64) {
    let bad = |why: &[u8]| -> ! {
        say(b"lend: FAILED ");
        fail(why)
    };
    let me = u64::from(INIT_SELF);
    let messages = MESSAGES.load(Ordering::SeqCst);
    let before = quiet_frames();
    let ep = endpoint_create().unwrap_or_else(|_| bad(b"(endpoint)\n"));
    let run = ChildRun {
        entry,
        band: 0,
        ep,
        rights: Rights::SEND,
        threads: 1,
    };
    let (lender, owned) = message_child(image, ended, END_LENDER, run);
    // SAFETY: tampon de messages du fil initial d'`init` (une page
    // inscriptible projetée par le noyau), mot `BUFFER_ACCEPT` aligné.
    unsafe { ((messages + BUFFER_ACCEPT) as *mut u64).write_volatile(1) };
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    let m = receive(ep, deadline).unwrap_or_else(|_| bad(b"(receive)\n"));
    // SAFETY: même page ; première poignée reçue, mot aligné.
    let lent = u64::from(unsafe { ((messages + 256) as *const u32).read_volatile() });
    if m.words[0] != LEND_WORD
        || m.info != msg_info(0, 1)
        || memory_map(me, lent, LEND_PEER_VA, 0, LEND_PAGES, ACCESS_READ).is_err()
    {
        bad(b"(lent memory)\n");
    }
    let marked = || {
        (0..LEND_PAGES).all(|i| {
            // SAFETY: `LEND_PAGES` pages projetées en lecture à
            // `LEND_PEER_VA` juste au-dessus, jusqu'au `unmap_all` plus bas.
            let seen = unsafe { ((LEND_PEER_VA + i * 4096) as *const u64).read_volatile() };
            seen == lend_mark(i)
        })
    };
    if !marked() || reply(msg_info(0, 0), [LEND_WORD, 0, 0, 0]).is_err() {
        bad(b"(first read)\n");
    }
    // La fin du prêteur, alors qu'`init` tient sa mémoire et sa projection.
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    loop {
        match wait(ended, deadline) {
            Ok(bits) if bits & END_LENDER != 0 => break,
            Ok(_) => {}
            Err(_) => bad(b"(the lender's end was never reported while its memory was held)\n"),
        }
    }
    match process_status(lender) {
        Ok(s) if s.state == PROCESS_DEAD | CAUSE_EXITED << 8 && s.code == code => {}
        _ => bad(b"(lender status)\n"),
    }
    // L'emprunteur survit : sa projection garde les pages, intactes même
    // après une mémoire neuve écrite (aucune trame rendue ni réutilisée)…
    let fresh = memory_create(LEND_PAGES).unwrap_or_else(|_| bad(b"(fresh memory)\n"));
    if memory_map(
        me,
        fresh,
        LEND_LATE_VA,
        0,
        LEND_PAGES,
        ACCESS_READ | ACCESS_WRITE,
    )
    .is_err()
    {
        bad(b"(fresh map)\n");
    }
    for i in 0..LEND_PAGES {
        // SAFETY: `LEND_PAGES` pages projetées RW à `LEND_LATE_VA` juste
        // au-dessus.
        unsafe { ((LEND_LATE_VA + i * 4096) as *mut u64).write_volatile(!lend_mark(i)) };
    }
    unmap_all(LEND_LATE_VA, LEND_PAGES, b"lend: FAILED (fresh unmap)\n");
    if handle_close(fresh).is_err() || !marked() {
        bad(b"(lent pages changed after the lender's end)\n");
    }
    // … et tout nouvel usage de la poignée prêtée est refusé.
    let read = u64::from(Rights::READ.bits());
    if memory_map(me, lent, LEND_LATE_VA, 0, 1, ACCESS_READ) != Err(Error::PeerClosed)
        || handle_duplicate(lent, read, 0, 0) != Err(Error::PeerClosed)
        || memory_derive(lent, 0, 1, read, 0) != Err(Error::PeerClosed)
    {
        bad(b"(lent handle still usable after the lender's end)\n");
    }
    close_owned(&owned);
    unmap_all(LEND_PEER_VA, LEND_PAGES, b"lend: FAILED (unmap)\n");
    if handle_close(lent).is_err() || handle_close(ep).is_err() {
        bad(b"(close)\n");
    }
    // Chaque trame revient (la mort d'une mémoire est servie par pas).
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    while free_frames() != before {
        if clock_now(0).unwrap_or(u64::MAX) > deadline {
            say_numbers(
                &[
                    (b"lend: FAILED (frames: ", before),
                    (b" free before, ", free_frames()),
                ],
                b" after)",
            );
            process_exit(EXIT_PANIC)
        }
        thread_yield();
    }
}

/// `lend:` : la fin d'un prêteur dont la mémoire est tenue ailleurs, par
/// sortie, par panique et après un quota épuisé.
fn lend_check(image: &[Segment], ended: u64) {
    lend_round(image, ended, lender_exits_entry, 0);
    lend_round(image, ended, lender_panics_entry, EXIT_PANIC);
    lend_round(image, ended, lender_over_quota_entry, EXIT_PANIC);
    say(b"lend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\n");
}

/// Ferme les poignées rendues par [`message_child`] (0 : aucune).
fn close_owned(owned: &[u64]) {
    for &h in owned.iter().filter(|&&h| h != 0) {
        if handle_close(h).is_err() {
            fail(b"ping: FAILED (close)\n");
        }
    }
}

/// Fils d'`init` des contrôles d'échanges : la place `slot` a son tampon de
/// messages à `worker_va(slot)` et sa pile juste au-dessus ; chaque fil
/// note son issue (code + 1, 1 : succès) et le mot `mr0` reçu.
const WORKER_VA: u64 = 335 << 30;
const WORKERS: usize = 8;
static WORKER_RESULT: [AtomicU64; WORKERS] = [const { AtomicU64::new(0) }; WORKERS];
static WORKER_WORD: [AtomicU64; WORKERS] = [const { AtomicU64::new(0) }; WORKERS];
/// Levé par un fil de place juste avant son appel ou sa réception
/// (0.16.0) : sur plusieurs cœurs, une sentinelle de la bande 1 ne prouve
/// plus que les fils d'`init` attendent.
static WORKER_STARTED: [AtomicBool; WORKERS] = [const { AtomicBool::new(false) }; WORKERS];

/// Temps laissé à un événement attendu (fin d'un enfant, réception,
/// réveil) avant de conclure à un défaut : 10 s depuis 0.17.3 (2 s
/// avant ; dépassé sous un hôte trois fois surchargé, sans KVM). Un
/// passage sain n'attend jamais aussi longtemps.
const PATIENCE_NS: u64 = 10_000_000_000;

/// Temps laissé à un fil d'un autre cœur pour entrer dans son attente
/// (0.17.3 : 50 ms au lieu de 20 ; sous un hôte trois fois surchargé,
/// un processeur simulé peut rester suspendu plus de 20 ms).
const SETTLE_NS: u64 = 50_000_000;

/// Cède pendant [`SETTLE_NS`] : un fil d'un autre cœur qui va attendre
/// (en file d'une `Endpoint`) a eu le temps d'y entrer.
fn settle() {
    let settled = clock_now(0).unwrap_or(0) + SETTLE_NS;
    while clock_now(0).unwrap_or(u64::MAX) < settled {
        thread_yield();
    }
}

/// Attend que les fils des places `slots` aient levé leur drapeau, puis
/// cède encore [`SETTLE_NS`] : chacun a eu le temps d'entrer dans son
/// attente.
fn workers_waiting(slots: core::ops::Range<usize>, failed: &[u8]) {
    let start = clock_now(0).unwrap_or(0);
    let deadline = start + PATIENCE_NS;
    while slots
        .clone()
        .any(|s| !WORKER_STARTED[s].load(Ordering::SeqCst))
    {
        if clock_now(0).unwrap_or(u64::MAX) >= deadline {
            fail(failed);
        }
        thread_yield();
    }
    settle();
}

const fn worker_va(slot: usize) -> u64 {
    WORKER_VA + slot as u64 * 0x10_0000
}

/// Note l'issue `r` d'un échange du fil de la place `slot`.
fn worker_done(slot: usize, r: Result<Message, Error>) -> ! {
    let code = match r {
        Ok(m) => {
            WORKER_WORD[slot].store(m.words[0], Ordering::SeqCst);
            0
        }
        Err(e) => e.code(),
    };
    WORKER_RESULT[slot].store(code + 1, Ordering::SeqCst);
    thread_exit()
}

basalte_sys::thread_entry!(calling_worker_entry => calling_worker);
/// `arg` : `Endpoint` (bits 0–31) et place (bits 32–63). Appelle avec sa
/// place en `mr0`.
extern "C" fn calling_worker(arg: u64) -> ! {
    let (ep, slot) = (arg & 0xFFFF_FFFF, (arg >> 32) as usize);
    WORKER_STARTED[slot].store(true, Ordering::SeqCst);
    worker_done(slot, call(ep, msg_info(0, 0), [slot as u64, 0, 0, 0]))
}

basalte_sys::thread_entry!(receiving_worker_entry => receiving_worker);
/// Comme [`calling_worker_entry`], en réception sans échéance.
extern "C" fn receiving_worker(arg: u64) -> ! {
    let (ep, slot) = (arg & 0xFFFF_FFFF, (arg >> 32) as usize);
    WORKER_STARTED[slot].store(true, Ordering::SeqCst);
    worker_done(slot, receive(ep, u64::MAX))
}

/// Fil d'`init` à la place `slot` qui exécute `entry(ep | slot << 32)` ;
/// rend son tampon et sa pile (à rendre par [`worker_end`]).
fn worker(slot: usize, entry: basalte_sys::ThreadEntry, ep: u64) -> [u64; 2] {
    let bad = || -> ! { fail(b"worker: FAILED (setup)\n") };
    WORKER_RESULT[slot].store(0, Ordering::SeqCst);
    WORKER_WORD[slot].store(0, Ordering::SeqCst);
    WORKER_STARTED[slot].store(false, Ordering::SeqCst);
    let (me, rw) = (u64::from(INIT_SELF), ACCESS_READ | ACCESS_WRITE);
    let buffer = memory_create(1).unwrap_or_else(|_| bad());
    let stack = memory_create(MSG_STACK_PAGES).unwrap_or_else(|_| bad());
    let va = worker_va(slot);
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: entry as *const () as u64,
        stack: va + (1 + MSG_STACK_PAGES) * 4096,
        arg: ep | (slot as u64) << 32,
        handles: buffer,
        ..ThreadSpec::default()
    };
    if memory_map(me, buffer, va, 0, 1, rw).is_err()
        || memory_map(me, stack, va + 4096, 0, MSG_STACK_PAGES, rw).is_err()
        || thread_create(me, &spec).is_err()
    {
        bad();
    }
    [buffer, stack]
}

/// Attend l'issue des fils des places `slots` (échéance [`PATIENCE_NS`]), puis rend
/// leurs tampons et leurs piles.
fn worker_end(slots: core::ops::Range<usize>, owned: &[[u64; 2]], failed: &[u8]) {
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    for slot in slots.clone() {
        while WORKER_RESULT[slot].load(Ordering::SeqCst) == 0 {
            if clock_now(0).unwrap_or(u64::MAX) >= deadline {
                fail(failed);
            }
            thread_yield();
        }
    }
    for (slot, mems) in slots.zip(owned) {
        unmap_all(worker_va(slot), 1 + MSG_STACK_PAGES, failed);
        for &m in mems {
            let _ = handle_close(m);
        }
    }
}

/// Bits de fin du serveur qui meurt en tenant un appel et de la
/// sentinelle.
const END_HOLDER: u64 = 1 << 2;
const END_SENTINEL: u64 = 1 << 3;

basalte_sys::thread_entry!(holder_main_entry => holder_main);
/// Serveur qui meurt en tenant un appel : reçoit, puis sort sans répondre
/// (code 0 s'il a reçu, 1 sinon).
extern "C" fn holder_main(ep: u64) -> ! {
    process_exit(u64::from(receive(ep, u64::MAX).is_err()))
}

basalte_sys::thread_entry!(sentinel_main_entry => sentinel_main);
/// Sentinelle : sort aussitôt. Dans la bande 1, elle n'est élue que quand
/// aucun fil d'`init` (bande 0) n'est prêt : sa fin prouve que chacun
/// attend (en file d'une `Endpoint`, ici).
extern "C" fn sentinel_main(_: u64) -> ! {
    process_exit(0)
}

/// Attend le bit `bit` de `ended` ([`PATIENCE_NS`] au plus), puis la fin de `child`
/// avec le code 0 ; ferme ses poignées.
fn child_end(ended: u64, bit: u64, child: u64, owned: &[u64], failed: &[u8]) {
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    while wait(ended, deadline).unwrap_or_else(|_| fail(failed)) & bit == 0 {}
    match process_status(child) {
        Ok(s) if s.state == PROCESS_DEAD | CAUSE_EXITED << 8 && s.code == 0 => {}
        _ => fail(failed),
    }
    close_owned(owned);
}

/// Sorties d'attente sous QEMU, sans hypothèse sur les battements : sur un
/// cœur, les fils d'`init` (bande 0) appellent ou reçoivent avant qu'un
/// enfant de la bande 1 ne soit élu ; sur plusieurs (0.16.0), l'enfant
/// tourne à côté : les appels restants sont attendus avec une échéance,
/// et la destruction attend que chaque fil soit entré dans son attente
/// ([`workers_waiting`]).
///
/// 1. Un serveur (bande 1) meurt en tenant un appel alors que deux autres
///    attendent en file : le plus ancien reçoit `PeerClosed`, les deux
///    autres restent en file et `init` les sert ensuite.
/// 2. Deux `Endpoint` détruites, l'une avec deux appelants en file
///    (`PeerClosed`), l'autre avec deux receveurs (`InvalidHandle`).
fn departure_check(image: &[Segment], ended: u64) {
    let death = b"death: FAILED\n";
    let ep = endpoint_create().unwrap_or_else(|_| fail(death));
    let (holder, holder_owned) = message_child(
        image,
        ended,
        END_HOLDER,
        ChildRun {
            entry: holder_main_entry,
            band: 1,
            ep,
            rights: Rights::RECEIVE,
            threads: 1,
        },
    );
    let callers: [[u64; 2]; 3] =
        core::array::from_fn(|slot| worker(slot, calling_worker_entry, ep));
    child_end(ended, END_HOLDER, holder, &holder_owned, death);
    // Les deux autres appels, servis dans leur ordre d'arrivée. Attendus
    // jusqu'à [`PATIENCE_NS`] (0.16.0) : sur plusieurs cœurs, le serveur tourne à côté
    // d'`init` et peut recevoir puis mourir avant que les trois appelants
    // ne soient en file.
    let mut served = [usize::MAX; 2];
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    for s in &mut served {
        match receive(ep, deadline) {
            Ok(m) if m.words[0] < 3 => *s = m.words[0] as usize,
            _ => fail(death),
        }
        if reply(msg_info(0, 0), [100 + *s as u64, 0, 0, 0]).is_err() {
            fail(death);
        }
    }
    if receive(ep, 0) != Err(Error::WouldBlock) {
        fail(death);
    }
    worker_end(0..3, &callers, death);
    let held = (0..3).find(|x| !served.contains(x)).unwrap_or(usize::MAX);
    for slot in 0..3 {
        let (result, word) = (
            WORKER_RESULT[slot].load(Ordering::SeqCst),
            WORKER_WORD[slot].load(Ordering::SeqCst),
        );
        let ok = if slot == held {
            result == Error::PeerClosed.code() + 1
        } else {
            result == 1 && word == 100 + slot as u64
        };
        if !ok || served[0] == served[1] {
            fail(death);
        }
    }
    let _ = handle_close(ep);
    say(b"death: server died holding 1 call (peer closed), 2 queued calls kept\n");
    let destroy = b"destroy: FAILED\n";
    let e1 = endpoint_create().unwrap_or_else(|_| fail(destroy));
    let e2 = endpoint_create().unwrap_or_else(|_| fail(destroy));
    let mut owned = [[0u64; 2]; 4];
    for (i, o) in owned.iter_mut().enumerate() {
        *o = if i < 2 {
            worker(3 + i, calling_worker_entry, e1)
        } else {
            worker(3 + i, receiving_worker_entry, e2)
        };
    }
    let (sentinel, sentinel_owned) = message_child(
        image,
        ended,
        END_SENTINEL,
        ChildRun {
            entry: sentinel_main_entry,
            band: 1,
            ep: e1,
            rights: Rights::SEND,
            threads: 1,
        },
    );
    child_end(
        ended,
        END_SENTINEL,
        sentinel,
        &sentinel_owned,
        b"destroy: FAILED (sentinel)\n",
    );
    workers_waiting(3..7, b"destroy: FAILED (workers not waiting)\n");
    if object_destroy(e1).is_err() || object_destroy(e2).is_err() {
        fail(destroy);
    }
    worker_end(3..7, &owned, b"destroy: FAILED (workers not ended)\n");
    let codes = [Error::PeerClosed, Error::InvalidHandle];
    for (i, result) in WORKER_RESULT[3..7].iter().enumerate() {
        if result.load(Ordering::SeqCst) != codes[i / 2].code() + 1 {
            fail(b"destroy: FAILED (wrong result)\n");
        }
    }
    say(b"destroy: 2 queued callers closed, 2 queued receivers refused\n");
}

/// `timeout:` : une réception sans appelant, d'échéance 30 ms, rend
/// `TimedOut` jamais avant l'échéance (horloge) et au plus un battement
/// après elle, compté en battements de la minuterie reçus pendant le repos
/// du cœur (relecture du jalon 1.6, M4) : un compteur que la charge de
/// l'hôte ne peut que réduire (QEMU privé de processeur saute des
/// battements, il n'en ajoute pas), là où une borne de l'horloge murale
/// échouait sous la charge sans défaut du noyau.
fn timeout_check() {
    const DELAY: u64 = 30_000_000;
    const TICK: u64 = 10_000_000;
    let bad = |what: &[u8]| -> ! {
        say(b"timeout: FAILED ");
        fail(what)
    };
    let root = u64::from(INIT_INTERRUPT_ROOT);
    let wakes = || {
        system_stats(root, 0)
            .map(|s| s.idle_timer_wakes)
            .unwrap_or_else(|_| bad(b"(stats)\n"))
    };
    let ep = endpoint_create().unwrap_or_else(|_| bad(b"(setup)\n"));
    let before = wakes();
    let start = clock_now(0).unwrap_or_else(|_| bad(b"(clock)\n"));
    let got = receive(ep, start + DELAY);
    let end = clock_now(0).unwrap_or_else(|_| bad(b"(clock)\n"));
    let ticks = wakes() - before;
    if got != Err(Error::TimedOut) {
        bad(b"(result)\n");
    }
    if end < start + DELAY {
        bad(b"(early)\n");
    }
    // Battements pendant l'attente : ceux de l'échéance (DELAY / TICK),
    // un pour la fraction du battement de départ, un de retard au plus.
    // Au moins un : le cœur s'est bien reposé, la borne a compté.
    if ticks == 0 {
        bad(b"(no tick counted)\n");
    }
    if ticks > DELAY / TICK + 2 {
        bad(b"(late)\n");
    }
    let _ = handle_close(ep);
    say(b"timeout: ok\n");
}

/// Bit de fin du serveur de `peer:`.
const END_PEER: u64 = 1 << 5;
/// Poignées `SEND` (avec `TRANSFER`) de l'`Endpoint` de synchronisation de
/// `peer:`, une par appelant : celui que le serveur reçoit déplace la
/// sienne vers lui.
static PEER_SYNC: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

basalte_sys::thread_entry!(peer_caller_entry => peer_caller);
/// Appelant de `peer:` (`arg` comme [`calling_worker_entry`]) : offre sa poignée
/// [`PEER_SYNC`] au serveur avec son appel.
extern "C" fn peer_caller(arg: u64) -> ! {
    let (ep, slot) = (arg & 0xFFFF_FFFF, (arg >> 32) as usize);
    let at = worker_va(slot);
    // SAFETY: tampon de messages de ce fil, projeté RW à `worker_va(slot)`
    // par `worker` avant sa création.
    unsafe {
        ((at + 256) as *mut u32).write_volatile(PEER_SYNC[slot].load(Ordering::SeqCst) as u32);
        ((at + 272) as *mut u16).write_volatile(0);
    }
    worker_done(slot, call(ep, msg_info(0, 1), [slot as u64, 0, 0, 0]))
}

basalte_sys::thread_entry!(peer_server_entry => peer_server);
/// Serveur de `peer:` : reçoit un appel (qui lui apporte une poignée
/// `SEND` de l'`Endpoint` de synchronisation), puis, sans répondre, appelle
/// `init` par elle : il est tué là, entre `receive` et `reply`.
extern "C" fn peer_server(ep: u64) -> ! {
    // Reçoit la poignée de synchronisation : en accepte une (M3).
    buffer_write(BUFFER_ACCEPT, &1u64.to_le_bytes());
    if receive(ep, u64::MAX).is_err() {
        process_exit(1)
    }
    let b = buffer_bytes(256, 4);
    let sync = u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let _ = call(sync, msg_info(0, 0), [0; 4]);
    process_exit(2)
}

/// `peer:` (`PeerClosed`, N6) : le serveur (bande 1), seul détenteur de
/// `RECEIVE`, tient un appel et un second attend en file quand `init` le
/// tue par `process_kill`. L'appelant servi reçoit `PeerClosed` (cas (a) :
/// le fil qui tenait l'appel meurt), l'appelant en file aussi (cas (b) :
/// la dernière poignée `RECEIVE` fermée par le démontage) ; un appel
/// suivant échoue aussitôt, et la réponse d'`init` à l'appel du serveur
/// mort rend `BadState`. Ordre par les bandes : les deux appels d'`init`
/// (bande 0) sont en file avant que le serveur ne soit élu. Lequel des
/// deux le serveur reçoit n'est pas fixé — un battement peut suspendre le
/// premier fil avant son appel, vu en émulation pure sous charge (0.7.17) :
/// chacun offre donc sa poignée de synchronisation, et le serveur prend
/// celle de l'appel qu'il tient.
fn peer_check(image: &[Segment], ended: u64) {
    let peer = b"peer: FAILED\n";
    let ep = endpoint_create().unwrap_or_else(|_| fail(peer));
    let sync = endpoint_create().unwrap_or_else(|_| fail(peer));
    let send = handle_duplicate(ep, u64::from(Rights::SEND.bits()), 0, 0);
    let Ok(send) = send else { fail(peer) };
    for slot in &PEER_SYNC {
        let sync_send = handle_duplicate(
            sync,
            u64::from((Rights::SEND | Rights::TRANSFER).bits()),
            0,
            0,
        );
        slot.store(sync_send.unwrap_or_else(|_| fail(peer)), Ordering::SeqCst);
    }
    let (server, server_owned) = message_child(
        image,
        ended,
        END_PEER,
        ChildRun {
            entry: peer_server_entry,
            band: 1,
            ep,
            rights: Rights::RECEIVE,
            threads: 1,
        },
    );
    // Le serveur est désormais le seul détenteur de `RECEIVE`.
    if handle_close(ep).is_err() {
        fail(peer);
    }
    let callers = [
        worker(0, peer_caller_entry, send),
        worker(1, peer_caller_entry, send),
    ];
    // Le serveur tient le premier appel et attend sa réponse d'`init`.
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    if receive(sync, deadline).is_err() {
        // Ce qu'est devenu le serveur dit pourquoi : sorti de lui-même
        // (code 2), il a reçu l'autre appel en premier ; vivant, il n'a
        // pas eu le processeur.
        let st = process_status(server).unwrap_or_else(|_| fail(peer));
        say_numbers(
            &[
                (
                    b"peer: FAILED (server not at its call in time: state ",
                    st.state,
                ),
                (b" code ", st.code),
                (b" cpu ns ", st.cpu_ns),
            ],
            b")",
        );
        process_exit(EXIT_PANIC);
    }
    if process_kill(server).is_err() {
        fail(b"peer: FAILED (kill)\n");
    }
    while wait(ended, deadline)
        .unwrap_or_else(|_| fail(b"peer: FAILED (server end not notified in time)\n"))
        & END_PEER
        == 0
    {}
    match process_status(server) {
        Ok(s) if s.state == PROCESS_DEAD | CAUSE_KILLED << 8 => {}
        _ => fail(b"peer: FAILED (server status)\n"),
    }
    close_owned(&server_owned);
    worker_end(0..2, &callers, b"peer: FAILED (callers not ended)\n");
    // Appel suivant, plus aucun détenteur de `RECEIVE` : refusé aussitôt.
    // Fait par un fil auxiliaire attendu avec échéance (relecture du jalon
    // 1.6, M5) : un appel mis en file au lieu d'être refusé donne une ligne
    // `FAILED`, pas le seul délai du scénario.
    let late = [worker(2, calling_worker_entry, send)];
    worker_end(2..3, &late, b"peer: FAILED (call not refused)\n");
    let closed = Error::PeerClosed.code() + 1;
    if WORKER_RESULT[..3]
        .iter()
        .any(|r| r.load(Ordering::SeqCst) != closed)
    {
        fail(b"peer: FAILED (a caller did not get PeerClosed)\n");
    }
    if reply(msg_info(0, 0), [0; 4]) != Err(Error::BadState) {
        fail(b"peer: FAILED (reply to the dead server)\n");
    }
    // La poignée de l'appel resté en file n'a pas bougé ; l'autre est
    // partie avec le serveur, sa fermeture échoue sans conséquence.
    for h in [send, sync]
        .into_iter()
        .chain(PEER_SYNC.iter().map(|s| s.load(Ordering::SeqCst)))
    {
        let _ = handle_close(h);
    }
    say(b"peer: closed ok\n");
}

/// Mot `mr0` d'un appel qui arrête un receveur de `multi` : il répond son
/// nombre d'appels servis et son rang, puis finit.
const MULTI_STOP: u64 = u64::MAX;
const MULTI_RECEIVERS: u64 = 3;
const MULTI_CALLERS: usize = 3;
/// Appels de chaque fil appelant, et appels seuls d'`init` d'abord.
const MULTI_CALLS: u64 = 8;
const MULTI_ALONE: u64 = 6;
const END_MULTI: u64 = 1 << 4;

basalte_sys::thread_entry!(multi_receiver_entry => multi_receiver);
/// Receveur de `multi` (`arg` : poignée de l'`Endpoint`, rang du fil en
/// bits 32 à 63) : renvoie à chaque appel son `mr0` et son rang, en
/// `reply_receive` ; à `MULTI_STOP`, répond son compte et son rang, puis
/// finit. Une réception en échec termine l'enfant (code 1).
extern "C" fn multi_receiver(arg: u64) -> ! {
    let (ep, rank) = (arg & 0xFFFF_FFFF, arg >> 32);
    let mut served = 0;
    let mut got = receive(ep, u64::MAX);
    loop {
        let word = got.map_or_else(|_| process_exit(1), |m| m.words[0]);
        if word == MULTI_STOP {
            if reply(msg_info(0, 0), [served, rank, 0, 0]).is_err() {
                process_exit(2);
            }
            thread_exit()
        }
        served += 1;
        got = reply_receive(ep, msg_info(0, 0), [word, rank, 0, 0]);
    }
}

basalte_sys::thread_entry!(multi_caller_entry => multi_caller);
/// Appelant de `multi` (`arg` : `Endpoint`, place) : huit appels, chacun
/// d'un mot qui le désigne (place et rang de l'appel) ; chaque réponse doit
/// le renvoyer (sinon elle est allée à un autre appelant) avec le rang d'un
/// receveur.
extern "C" fn multi_caller(arg: u64) -> ! {
    let (ep, slot) = (arg & 0xFFFF_FFFF, arg >> 32);
    for seq in 0..MULTI_CALLS {
        let token = slot << 32 | seq;
        match call(ep, msg_info(0, 0), [token, 0, 0, 0]) {
            Ok(m) if m.words[0] == token && m.words[1] < MULTI_RECEIVERS => {}
            r => worker_done(slot as usize, r.and(Err(Error::BadState))),
        }
    }
    let done = Message {
        label: 0,
        info: 0,
        words: [0; 4],
    };
    worker_done(slot as usize, Ok(done))
}

/// N19 sous QEMU : trois fils receveurs d'un enfant (bande 0), tous en
/// attente avant le premier appel (une sentinelle de la bande 1 le
/// prouve), servent trente appels. D'abord six appels d'`init` seul, l'un
/// après l'autre : receveurs servis dans l'ordre d'arrivée, chacun revient
/// en queue de file après sa réponse (avant l'appel suivant : il attend
/// avant que l'appelant ne reprenne), donc les rangs tournent avec une
/// période de trois, tous distincts sur trois appels (un ordre inversé
/// servirait toujours le même). Puis trois fils d'`init`, huit appels
/// chacun, mêlés : chaque appelant reçoit ses propres réponses. Trois
/// appels d'arrêt rendent le compte de chaque receveur (somme 30, chacun
/// au moins un, rangs distincts).
fn multi_check(image: &[Segment], ended: u64) {
    let bad = b"multi: FAILED\n";
    let ep = endpoint_create().unwrap_or_else(|_| fail(bad));
    let child_run = |entry, band, rights, threads| ChildRun {
        entry,
        band,
        ep,
        rights,
        threads,
    };
    let (server, server_owned) = message_child(
        image,
        ended,
        END_MULTI,
        child_run(multi_receiver_entry, 0, Rights::RECEIVE, MULTI_RECEIVERS),
    );
    let (sentinel, sentinel_owned) = message_child(
        image,
        ended,
        END_SENTINEL,
        child_run(sentinel_main_entry, 1, Rights::SEND, 1),
    );
    child_end(ended, END_SENTINEL, sentinel, &sentinel_owned, bad);
    // Sur plusieurs cœurs (0.17.3), les receveurs tournent à côté : la
    // sentinelle ne prouve plus qu'ils attendent, ni qu'un receveur qui
    // vient de répondre est revenu en file avant l'appel suivant (vu sous
    // un hôte trois fois surchargé). Un temps leur est laissé avant
    // chaque appel.
    let several = basalte_sys::cpu_count().unwrap_or(1) > 1;
    let mut order = [0u64; MULTI_ALONE as usize];
    for (i, rank) in order.iter_mut().enumerate() {
        if several {
            settle();
        }
        match call(ep, msg_info(0, 0), [i as u64, 0, 0, 0]) {
            Ok(m) if m.words[0] == i as u64 && m.words[1] < MULTI_RECEIVERS => *rank = m.words[1],
            _ => fail(bad),
        }
    }
    let turns = order[0] != order[1] && order[1] != order[2] && order[0] != order[2];
    if !turns || order[..3] != order[3..] {
        fail(b"multi: FAILED (receivers not served in arrival order)\n");
    }
    let callers: [[u64; 2]; MULTI_CALLERS] =
        core::array::from_fn(|slot| worker(slot, multi_caller_entry, ep));
    worker_end(0..MULTI_CALLERS, &callers, bad);
    if WORKER_RESULT[..MULTI_CALLERS]
        .iter()
        .any(|r| r.load(Ordering::SeqCst) != 1)
    {
        fail(bad);
    }
    let (mut total, mut ranks) = (0, 0u64);
    for _ in 0..MULTI_RECEIVERS {
        match call(ep, msg_info(0, 0), [MULTI_STOP, 0, 0, 0]) {
            Ok(m) if m.words[0] >= 1 && m.words[1] < MULTI_RECEIVERS => {
                total += m.words[0];
                ranks |= 1 << m.words[1];
            }
            _ => fail(bad),
        }
    }
    if total != MULTI_ALONE + MULTI_CALLERS as u64 * MULTI_CALLS
        || ranks != (1 << MULTI_RECEIVERS) - 1
    {
        fail(bad);
    }
    child_end(ended, END_MULTI, server, &server_owned, bad);
    let _ = handle_close(ep);
    say_numbers(
        &[
            (b"multi: ", MULTI_RECEIVERS),
            (b" receivers served ", total),
        ],
        b" calls",
    );
}

/// Fil d'`init` dont l'appel attend en file pendant que sa poignée est
/// fermée (`retry_check`) : note le code rendu (+ 1).
static RETRY_RESULT: AtomicU64 = AtomicU64::new(0);
const RETRY_BUFFER_VA: u64 = 333 << 30;
const RETRY_STACK_VA: u64 = 334 << 30;

basalte_sys::thread_entry!(retry_caller_entry => retry_caller);
/// `arg` : `Endpoint` (bits 0–31) et poignée à envoyer (bits 32–63).
extern "C" fn retry_caller(arg: u64) -> ! {
    let (ep, h) = (arg & 0xFFFF_FFFF, arg >> 32);
    // SAFETY: tampon de messages de ce fil, projeté RW à
    // `RETRY_BUFFER_VA` par `retry_check` avant sa création.
    unsafe {
        ((RETRY_BUFFER_VA + 256) as *mut u32).write_volatile(h as u32);
        ((RETRY_BUFFER_VA + 272) as *mut u16).write_volatile(0);
    }
    // Premier appel, mis en file avant la réception : rendu par `receive`
    // lui-même (le receveur est le fil courant).
    match call(ep, msg_info(0, 0), [7, 8, 9, 10]) {
        Ok(m) if m.words[0] == 11 => {}
        _ => {
            RETRY_RESULT.store(u64::MAX, Ordering::SeqCst);
            thread_exit()
        }
    }
    let code = match call(ep, msg_info(0, 1), [0; 4]) {
        Ok(_) => 0,
        Err(e) => e.code(),
    };
    RETRY_RESULT.store(code + 1, Ordering::SeqCst);
    thread_exit()
}

/// Appels en file : un fil d'`init` appelle `ep`, attend en file, et
/// `receive(ep, 0)` rend son message (étiquette, `info`, mots) ; la
/// réponse lui revient. Réception refaite : il appelle de nouveau avec une
/// poignée fermée, attend en file ; `receive(ep, 0)` ne peut pas le
/// livrer, le réveille avec `InvalidHandle` et reprend (le noyau refait
/// l'appel sur son instruction `syscall`) : plus personne, `WouldBlock`.
/// Aucune hypothèse sur le moment des battements : `init` ne fait que des
/// réceptions sans attente, répétées.
fn retry_check(ep: u64) {
    let bad = |what: &[u8]| -> ! {
        say(b"ping: retried receive ");
        say(what);
        fail(b" FAILED\n")
    };
    let me = u64::from(INIT_SELF);
    let rw = ACCESS_READ | ACCESS_WRITE;
    let h = notification_create().unwrap_or_else(|_| bad(b"(setup)"));
    let buffer = memory_create(1).unwrap_or_else(|_| bad(b"(setup)"));
    let stack = memory_create(MSG_STACK_PAGES).unwrap_or_else(|_| bad(b"(setup)"));
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: retry_caller_entry as *const () as u64,
        stack: RETRY_STACK_VA + MSG_STACK_PAGES * 4096,
        arg: ep | h << 32,
        handles: buffer,
        ..ThreadSpec::default()
    };
    if memory_map(me, buffer, RETRY_BUFFER_VA, 0, 1, rw).is_err()
        || memory_map(me, stack, RETRY_STACK_VA, 0, MSG_STACK_PAGES, rw).is_err()
        || thread_create(me, &spec).is_err()
    {
        bad(b"(setup)");
    }
    // Réceptions sans attente, répétées jusqu'à l'appel : `init` n'attend
    // jamais en réception, donc tout message reçu l'est d'un appel en file
    // (livré au fil courant), quel que soit le moment où un battement
    // interrompt l'appelant. Borné par une échéance.
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    let in_time = || clock_now(0).unwrap_or(u64::MAX) < deadline;
    let first = loop {
        match receive(ep, 0) {
            Err(Error::WouldBlock) if in_time() => thread_yield(),
            got => break got,
        }
    };
    let expected = Message {
        label: 0,
        info: msg_info(0, 0),
        words: [7, 8, 9, 10],
    };
    if first != Ok(expected) || reply(msg_info(0, 0), [11, 0, 0, 0]).is_err() {
        bad(b"(queued call)");
    }
    // Second appel, sa poignée fermée avant ou après sa mise en file : seule
    // une réception d'`init` peut le finir (livraison refusée, appelant
    // réveillé avec `InvalidHandle`, réception refaite) ; chacune rend
    // `WouldBlock`, jamais un message.
    if handle_close(h).is_err() {
        bad(b"(close)");
    }
    while RETRY_RESULT.load(Ordering::SeqCst) == 0 {
        if receive(ep, 0) != Err(Error::WouldBlock) || !in_time() {
            bad(b"(receive)");
        }
        thread_yield();
    }
    if RETRY_RESULT.load(Ordering::SeqCst) != Error::InvalidHandle.code() + 1 {
        bad(b"(caller)");
    }
    unmap_all(RETRY_BUFFER_VA, 1, b"ping: FAILED (unmap)\n");
    unmap_all(RETRY_STACK_VA, MSG_STACK_PAGES, b"ping: FAILED (unmap)\n");
    for m in [buffer, stack] {
        let _ = handle_close(m);
    }
}

// ---- Tempête d'interruptions (scénario `irq-storm`, jalon 1.6) ----

/// Argument d'`init` du scénario `irq-storm` (noyau `selftest-irq-storm`).
const ARG_IRQ_STORM: u64 = 4;
/// Déclenchements de la tempête, sans attendre les acquittements.
const STORM_TRIGGERS: u64 = 10_000;
/// Pile et tampon du fil qui déclenche.
const STORM_STACK_VA: u64 = 337 << 30;
const STORM_BUFFER_VA: u64 = 338 << 30;
/// Le fil déclencheur a fini ses `STORM_TRIGGERS` déclenchements.
static STORM_DONE: AtomicU64 = AtomicU64::new(0);
/// Le serveur a tout acquitté, rien ne reste en attente : le dernier
/// déclenchement peut partir.
static STORM_IDLE: AtomicU64 = AtomicU64::new(0);
/// Le fil déclencheur a échoué (1) ou envoyé le dernier déclenchement (2).
static STORM_LAST: AtomicU64 = AtomicU64::new(0);

basalte_sys::thread_entry!(storm_trigger_entry => storm_trigger);
/// Fil déclencheur : `STORM_TRIGGERS` déclenchements d'affilée (sans
/// attendre le serveur, qui ne tourne qu'à son tour), puis, quand le
/// serveur est au repos, un dernier qui doit lui parvenir.
extern "C" fn storm_trigger(irq: u64) -> ! {
    for _ in 0..STORM_TRIGGERS {
        if interrupt_trigger(irq).is_err() {
            STORM_LAST.store(1, Ordering::Release);
            thread_exit()
        }
    }
    STORM_DONE.store(1, Ordering::Release);
    let deadline = clock_now(0).unwrap_or(0) + 5_000_000_000;
    while STORM_IDLE.load(Ordering::Acquire) == 0 {
        if clock_now(0).unwrap_or(u64::MAX) > deadline {
            STORM_LAST.store(1, Ordering::Release);
            thread_exit()
        }
        thread_yield();
    }
    let last = if interrupt_trigger(irq).is_ok() { 2 } else { 1 };
    STORM_LAST.store(last, Ordering::Release);
    thread_exit()
}

/// `irq-storm` : un fil d'`init` déclenche 10 000 interruptions du même
/// vecteur sans attendre ; le fil principal attend la notification liée,
/// vérifie qu'aucun second signal n'arrive avant son acquittement (porte
/// signalée), acquitte, recommence. Chaque attente a une échéance : une
/// interruption perdue la dépasse. Le dernier déclenchement, envoyé quand
/// tout est acquitté, doit arriver.
fn irq_storm_phase() -> ! {
    let bad = |what: &[u8]| -> ! {
        say(b"irq-storm: ");
        say(what);
        fail(b" FAILED\n")
    };
    let me = u64::from(INIT_SELF);
    let rw = ACCESS_READ | ACCESS_WRITE;
    let n = notification_create().unwrap_or_else(|_| bad(b"(setup)"));
    let irq =
        interrupt_create(u64::from(INIT_INTERRUPT_ROOT), 0).unwrap_or_else(|_| bad(b"(setup)"));
    let stack = memory_create(MSG_STACK_PAGES).unwrap_or_else(|_| bad(b"(setup)"));
    let buffer = memory_create(1).unwrap_or_else(|_| bad(b"(setup)"));
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: storm_trigger_entry as *const () as u64,
        stack: STORM_STACK_VA + MSG_STACK_PAGES * 4096,
        arg: irq,
        handles: buffer,
        ..ThreadSpec::default()
    };
    if interrupt_bind(irq, n, 1).is_err()
        || memory_map(me, stack, STORM_STACK_VA, 0, MSG_STACK_PAGES, rw).is_err()
        || memory_map(me, buffer, STORM_BUFFER_VA, 0, 1, rw).is_err()
        || thread_create(me, &spec).is_err()
    {
        bad(b"(setup)");
    }
    let mut signals = 0u64;
    // Un signal : attendu avant l'échéance, aucun autre avant
    // l'acquittement.
    // `owed` : un signal est dû avant l'échéance, son absence est une
    // interruption perdue ; sinon l'attente peut finir sans signal.
    let mut serve = |deadline: u64, owed: bool| -> bool {
        match wait(n, deadline) {
            Ok(1) => {}
            Err(Error::WouldBlock) if deadline == 0 => return false,
            Err(Error::TimedOut) if !owed => return false,
            _ => bad(b"(interrupt lost)"),
        }
        if wait(n, 0) != Err(Error::WouldBlock) {
            bad(b"(two signals without an ack)");
        }
        signals += 1;
        if interrupt_ack(irq).is_err() {
            bad(b"(ack)");
        }
        true
    };
    let after = |ns: u64| clock_now(0).unwrap_or(0) + ns;
    let soon = || after(5_000_000_000);
    // Tant que le fil déclenche, aucun signal n'est dû à un instant donné :
    // son dernier déclenchement peut être servi et acquitté avant qu'il
    // n'ait écrit `STORM_DONE`, et plus rien ne vient ensuite. Jusqu'à
    // 0.8.0 la boucle exigeait un signal de plus après avoir lu la fin et
    // annonçait à tort une interruption perdue (vu sans KVM sous
    // surcharge ; rejoué à coup sûr en retardant le dernier déclenchement).
    // Une interruption vraiment perdue laisse la porte fermée : le
    // déclenchement d'après le repos, lui, est dû et n'arriverait pas.
    let mut quiet_until = soon();
    while STORM_DONE.load(Ordering::Acquire) != 1 {
        if serve(after(10_000_000), false) {
            quiet_until = soon();
        } else if clock_now(0).unwrap_or(u64::MAX) > quiet_until {
            // Ni signal ni fin pendant cinq secondes.
            bad(b"(storm stalled)");
        }
    }
    // Plus aucun déclenchement : ce qui reste arrive sans attendre —
    // l'acquittement a pu livrer une dernière interruption en attente.
    while serve(0, false) {}
    STORM_IDLE.store(1, Ordering::Release);
    serve(soon(), true);
    while STORM_LAST.load(Ordering::Acquire) == 0 {
        thread_yield();
    }
    if STORM_LAST.load(Ordering::Acquire) != 2 || STORM_DONE.load(Ordering::Acquire) != 1 {
        bad(b"(trigger thread)");
    }
    if !(2..=STORM_TRIGGERS + 1).contains(&signals) {
        bad(b"(signal count)");
    }
    say_numbers(
        &[
            (b"irq-storm: ", STORM_TRIGGERS + 1),
            (b" triggers, ", signals),
        ],
        b" signals, one per ack\n",
    );
    ack_releases_check(irq, n);
    foreign_vectors_check(irq);
    stuck_line_check();
    process_exit(0)
}

/// Battements d'une ligne coincée (`stuck_line_check`) : la tempête dure
/// plus que tout le contrôle.
const STUCK_TICKS: u64 = 100;
/// Battements pendant lesquels `init` regarde la tempête, avant de tuer le
/// pilote puis après.
const STUCK_WATCH: u64 = 10;
/// Bit de fin du pilote fautif.
const END_STORM: u64 = 1 << 11;

basalte_sys::thread_entry!(stuck_driver_entry => stuck_driver);
/// Pilote fautif de `irq-storm` (processus enfant) : lie le vecteur à sa
/// notification, coince la ligne, n'acquitte jamais et calcule sans fin.
extern "C" fn stuck_driver(arg: u64) -> ! {
    let irq = arg & 0xFFFF_FFFF;
    let bound = notification_create().and_then(|n| interrupt_bind(irq, n, 1));
    if bound.is_err() || interrupt_trigger_stuck(irq, STUCK_TICKS).is_err() {
        fail(b"irq-storm: stuck line FAILED (driver)\n");
    }
    loop {
        core::hint::spin_loop();
    }
}

/// Vecteurs étrangers levés depuis l'anneau 3 (relecture de 0.6.2 à
/// 0.6.9, s1) : le périphérique simulé vise 255, 32, 17 et 21 au lieu de
/// son vecteur. Chacun est compté et clos, `init` reprend ; les trois
/// derniers, étranglés, arrivent à un battement d'écart.
fn foreign_vectors_check(irq: u64) {
    let bad = |what: &[u8]| -> ! {
        say(b"irq-storm: foreign vectors ");
        say(what);
        fail(b" FAILED\n")
    };
    let root = u64::from(INIT_INTERRUPT_ROOT);
    let counts = || system_interrupt_strays(root, 0).unwrap_or_else(|_| bad(b"(stats)"));
    let (s0, f0, _) = counts();
    for v in [255, 32, 17, 21] {
        if interrupt_trigger_vector(irq, v).is_err() {
            bad(b"(trigger)");
        }
    }
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    loop {
        let (s, f, _) = counts();
        if f - f0 == 4 && s - s0 == 4 {
            break;
        }
        if f - f0 > 4 || clock_now(0).unwrap_or(u64::MAX) > deadline {
            bad(b"(count)");
        }
    }
    say(b"irq-storm: 4 foreign vectors counted and closed (255, 32, 17, 21)\n");
}

/// L'acquittement relâche le vecteur étranglé, sans attendre le battement
/// suivant. Trois déclenchements d'affilée : le premier est signalé, le
/// deuxième, relevé sans acquittement, fait étrangler le vecteur, le
/// troisième reste donc en attente à l'APIC ; deux interruptions reçues.
/// L'acquittement le laisse passer aussitôt : trois. (Un battement tombé
/// entre les déclenchements laisse passer le troisième plus tôt : l'essai
/// est refait.)
fn ack_releases_check(irq: u64, n: u64) {
    let bad = |what: &[u8]| -> ! {
        say(b"irq-storm: ack ");
        say(what);
        fail(b" FAILED\n")
    };
    let root = u64::from(INIT_INTERRUPT_ROOT);
    let received = || {
        system_interrupt_counts(root, 0)
            .unwrap_or_else(|_| bad(b"(stats)"))
            .0
    };
    for _ in 0..20 {
        let before = received();
        for _ in 0..3 {
            if interrupt_trigger(irq).is_err() {
                bad(b"(trigger)");
            }
        }
        let held = received() - before;
        if wait(n, 0) != Ok(1) || interrupt_ack(irq).is_err() {
            bad(b"(signal)");
        }
        let after = received() - before;
        // L'acquittement a signalé l'interruption retenue : acquittée à
        // son tour, la porte est de nouveau armée pour l'essai suivant.
        if wait(n, 0) != Ok(1) || interrupt_ack(irq).is_err() {
            bad(b"(held signal)");
        }
        let _ = wait(n, 0);
        let _ = interrupt_ack(irq);
        if after != 3 {
            bad(b"(third interrupt not delivered at the ack)");
        }
        if held == 2 {
            say(b"irq-storm: ack released the throttled vector at once\n");
            return;
        }
    }
    bad(b"(never two interrupts before the ack)")
}

/// Ligne coincée (relecture de 0.6.2 à 0.6.9, m5 ; S1 de la relecture
/// finale du jalon 1.6) : un pilote, dans un processus enfant, lie un
/// vecteur puis coince sa ligne — elle se relève à chaque fin
/// d'interruption pendant `STUCK_TICKS` battements — et n'acquitte jamais.
/// Jusqu'à 0.6.12, plus aucun fil n'avançait pendant la tempête (chaque
/// retour vers l'anneau 3 était aussitôt interrompu) : personne ne pouvait
/// tuer le pilote. Le noyau masque maintenant le vecteur relevé sans
/// acquittement, jusqu'au battement suivant : `init` avance à côté de la
/// tempête, compte au plus deux interruptions par battement, tue le
/// pilote, rend le vecteur, et la ligne toujours levée, devenue parasite,
/// reste bornée de même.
fn stuck_line_check() {
    let bad = |what: &[u8]| -> ! {
        say(b"irq-storm: stuck line ");
        say(what);
        fail(b" FAILED\n")
    };
    let root = u64::from(INIT_INTERRUPT_ROOT);
    let counts = || system_interrupt_counts(root, 0).unwrap_or_else(|_| bad(b"(stats)"));
    let strays = || system_interrupt_strays(root, 0).unwrap_or_else(|_| bad(b"(stats)"));
    // `loops` tours d'`init` et les interruptions reçues pendant `ticks`
    // battements au moins.
    let watch = |ticks: u64| -> (u64, u64, u64) {
        let (d0, t0) = counts();
        let mut loops = 0u64;
        loop {
            let (d, t) = counts();
            if t - t0 >= ticks {
                return (d - d0, t - t0, loops);
            }
            loops += 1;
        }
    };
    let ended = notification_create().unwrap_or_else(|_| bad(b"(setup)"));
    let irq = interrupt_create(root, 0).unwrap_or_else(|_| bad(b"(setup)"));
    let (image, n) = image_segments();
    let (d0, t0) = counts();
    let throttled = strays().2;
    let run = ChildRun {
        entry: stuck_driver_entry,
        band: 0,
        ep: irq,
        rights: Rights::RECEIVE | Rights::MANAGE,
        threads: 1,
    };
    let (driver, owned) = message_child(&image[..n], ended, END_STORM, run);
    // Le pilote tourne (même bande) et coince la ligne ; dès qu'`init`
    // reprend, la tempête est en cours.
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    while strays().2 == throttled {
        if clock_now(0).unwrap_or(u64::MAX) > deadline {
            bad(b"(no throttled storm seen)");
        }
        thread_yield();
    }
    // Depuis le début : jamais plus de deux interruptions par battement.
    let (d1, t1) = counts();
    if d1 - d0 > 2 * (t1 - t0) + 4 {
        bad(b"(not throttled before init ran)");
    }
    // `init` avance à côté de la tempête.
    let (held, ticks, loops) = watch(STUCK_WATCH);
    if held > 2 * ticks + 2 || held < ticks / 2 {
        bad(b"(interrupts per tick)");
    }
    if loops < 100 {
        bad(b"(init did not run beside the storm)");
    }
    // Et tue le pilote, qui n'a jamais cessé de calculer.
    if process_status(driver).map(|s| s.state & 0xFF) != Ok(PROCESS_RUNNING)
        || process_kill(driver).is_err()
    {
        bad(b"(kill)");
    }
    // Vecteur rendu : la ligne, toujours levée, n'a plus d'objet ; ses
    // interruptions sont parasites, bornées de même. (Rendu avant la fin
    // du pilote : le vecteur tient la notification qu'il a payée, et un
    // processus ne finit de mourir que son compte vide.)
    if handle_close(irq).is_err() {
        bad(b"(close)");
    }
    let deadline = clock_now(0).unwrap_or(0) + PATIENCE_NS;
    while wait(ended, deadline).unwrap_or_else(|_| bad(b"(driver end)")) & END_STORM == 0 {}
    close_owned(&owned);
    let (s0, _, _) = strays();
    let (after, ticks_after, _) = watch(STUCK_WATCH);
    // Les parasites sont lus après la dernière lecture de `watch` : une
    // interruption de plus peut tomber entre les deux (vu sans KVM).
    let stray = strays().0 - s0;
    if after > 2 * ticks_after + 2 || stray == 0 || stray > after + 1 {
        say_numbers(
            &[
                (b"irq-storm: ", after),
                (b" interrupts, ", stray),
                (b" strays in ", ticks_after),
            ],
            b" ticks\n",
        );
        bad(b"(strays per tick)");
    }
    say_numbers(
        &[
            (b"irq-storm: stuck line throttled to ", held),
            (b" interrupts in ", ticks),
            (b" ticks, init ran ", loops),
        ],
        b" loops beside it\n",
    );
    say_numbers(
        &[
            (b"irq-storm: driver killed during the storm, then ", stray),
            (b" strays in ", ticks_after),
        ],
        b" ticks\n",
    );
}

// ---- Banc de l'aller-retour (scénario `ipc-bench`, jalon 1.6) ----

/// Argument d'`init` des scénarios `ipc-bench` (noyau `ipc-bench`).
const ARG_IPC_BENCH: u64 = 5;
/// Appels de chauffe, puis appels mesurés.
const IPC_WARMUP: u64 = 1_000;
const IPC_CALLS: usize = 100_000;
/// Poignées vidées par la mesure de `endpoint_revoke`.
const IPC_REVOKED: u64 = 1_000;
/// Mesures du banc (cycles du TSC, une par appel), projetées ici.
const IPC_SAMPLES_VA: u64 = 341 << 30;
const IPC_SAMPLES_PAGES: u64 = (IPC_CALLS as u64 * 4).div_ceil(4096);

/// TSC lu dans l'anneau 3 (`CR4.TSD` baissé par le noyau), sérialisé
/// avant par `lfence`.
fn user_rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: `lfence; rdtsc` ne lit que le compteur ; permis à l'anneau 3.
    unsafe {
        core::arch::asm!("lfence", "rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack));
    }
    u64::from(hi) << 32 | u64::from(lo)
}

/// `ipc-bench` : `init` (client) appelle un serveur enfant de même bande
/// en `reply_receive` ; 1 000 appels de chauffe, puis 100 000 appels de 8
/// octets sans poignée, chacun encadré par `rdtsc` ; cycles convertis en
/// ns par `clock_now` lu avant et après la série ; médiane écrite avec les
/// protections actives (`protections` : bits 0 à 2, isolation, PCID,
/// IBPB). Chaque réponse est contrôlée.
fn ipc_bench_phase(protections: u64) -> ! {
    let bad = |what: &[u8]| -> ! {
        say(b"ipc: ");
        say(what);
        fail(b" FAILED\n")
    };
    reference_ns();
    let ep = endpoint_create().unwrap_or_else(|_| bad(b"(setup)"));
    let ended = notification_create().unwrap_or_else(|_| bad(b"(setup)"));
    let samples_mem = memory_create(IPC_SAMPLES_PAGES).unwrap_or_else(|_| bad(b"(setup)"));
    let rw = ACCESS_READ | ACCESS_WRITE;
    if memory_map(
        u64::from(INIT_SELF),
        samples_mem,
        IPC_SAMPLES_VA,
        0,
        IPC_SAMPLES_PAGES,
        rw,
    )
    .is_err()
    {
        bad(b"(setup)");
    }
    // SAFETY: `IPC_SAMPLES_PAGES` pages projetées RW à `IPC_SAMPLES_VA`,
    // à `init` seul, assez pour `IPC_CALLS` mots de 32 bits.
    let samples = unsafe { core::slice::from_raw_parts_mut(IPC_SAMPLES_VA as *mut u32, IPC_CALLS) };
    let (image, n) = image_segments();
    let run = ChildRun {
        entry: bench_server_entry,
        band: 0,
        ep,
        rights: Rights::RECEIVE,
        threads: 1,
    };
    let (server, _owned) = message_child(&image[..n], ended, 1, run);
    let mut word = 0;
    let mut round = || match call(ep, msg_info(8, 0), [word, 0, 0, 0]) {
        Ok(m) if m.words[0] == word + BENCH_STEP => word = m.words[0],
        _ => bad(b"(reply)"),
    };
    for _ in 0..IPC_WARMUP {
        round();
    }
    let irq_root = u64::from(INIT_INTERRUPT_ROOT);
    let d0 = all_direct_switches(irq_root).unwrap_or_else(|_| bad(b"(stats)"));
    // Rapport (‰) de la médiane de chaque tranche de la série au travail
    // de référence mesuré juste après elle, à la médiane des tranches
    // (0.24.0, voir `bench_ratio`).
    let mut seed = 1;
    let mut ratios = [0; BENCH_BATCHES as usize];
    let (t0, c0) = (clock_now(0).unwrap_or(0), user_rdtsc());
    for (chunk, ratio) in samples
        .chunks_mut(IPC_CALLS / BENCH_BATCHES as usize)
        .zip(ratios.iter_mut())
    {
        for s in chunk.iter_mut() {
            let a = user_rdtsc();
            round();
            *s = u32::try_from(user_rdtsc() - a).unwrap_or(u32::MAX);
        }
        let reference = reference_cycles(&mut seed);
        chunk.sort_unstable();
        let median = u64::from(chunk[chunk.len() / 2]);
        *ratio = median * REFERENCE_ROUNDS * 1000 / reference.max(1);
    }
    let ratio = median_of(&mut ratios);
    let (c1, t1) = (user_rdtsc(), clock_now(0).unwrap_or(0));
    let d1 = all_direct_switches(irq_root).unwrap_or_else(|_| bad(b"(stats)"));
    if process_kill(server).is_err() || c1 <= c0 || t1 <= t0 {
        bad(b"(clock)");
    }
    samples.sort_unstable();
    let mid = IPC_CALLS / 2;
    let cycles = (u64::from(samples[mid - 1]) + u64::from(samples[mid])) / 2;
    let ns = (u128::from(cycles) * u128::from(t1 - t0) / u128::from(c1 - c0)) as u64;
    let on = |bit: u64, yes: &'static [u8], no: &'static [u8]| -> &'static [u8] {
        if protections & bit != 0 { yes } else { no }
    };
    // Une seule ligne : le banc la lit entière.
    let mut line = [0u8; 128];
    let mut at = 0;
    for (text, n) in [
        (b"ipc: round trip " as &[u8], ns),
        (b" ns (median of ", IPC_CALLS as u64),
    ] {
        line[at..at + text.len()].copy_from_slice(text);
        at = push_number(&mut line, at + text.len(), n);
    }
    for part in [
        b", kpti " as &[u8],
        on(1, b"on", b"off"),
        b", pcid ",
        on(2, b"on", b"off"),
        b", ibpb ",
        on(4, b"on", b"absent"),
        b")\n",
    ] {
        line[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    }
    say(&line[..at]);
    // Bascules de la série mesurée faites par passage direct (deux par
    // aller-retour) : `xtask` exige au moins 99 % (relecture finale, I3).
    say_numbers(
        &[
            (b"ipc: direct switches ", d1 - d0),
            (b" of ", 2 * IPC_CALLS as u64),
        ],
        b"\n",
    );
    // Coût d'une révocation par poignée vidée (N15, « à mesurer ») :
    // `IPC_REVOKED` poignées étiquetées, vidées par `endpoint_revoke`
    // (64 cases par appel, repris jusqu'à la fin), `BENCH_BATCHES` fois,
    // chaque fois suivie du travail de référence (0.24.0) : minimum des
    // temps, médiane des rapports (‰ de la révocation des `IPC_REVOKED`
    // poignées au tour de référence).
    let mut cycles = u64::MAX;
    let mut revoke_ratios = [0; BENCH_BATCHES as usize];
    for revoke_ratio in &mut revoke_ratios {
        for _ in 0..IPC_REVOKED {
            if handle_duplicate(ep, u64::from(Rights::SEND.bits()), 1, DUPLICATE_SET_TAG).is_err() {
                bad(b"(revoke setup)");
            }
        }
        let a = user_rdtsc();
        let emptied = endpoint_revoke(ep, u64::MAX, 1);
        let spent = user_rdtsc() - a;
        if emptied != Ok(IPC_REVOKED) {
            bad(b"(revoke count)");
        }
        let reference = reference_cycles(&mut seed);
        cycles = cycles.min(spent);
        *revoke_ratio = spent * REFERENCE_ROUNDS * 1000 / reference.max(1);
    }
    let revoke_ratio = median_of(&mut revoke_ratios);
    let per = (u128::from(cycles) * u128::from(t1 - t0) / u128::from(c1 - c0)) as u64 / IPC_REVOKED;
    say_numbers(
        &[(b"ipc: revoke ", per), (b" ns per handle (", IPC_REVOKED)],
        b" handles)",
    );
    // Ce que `xtask` juge.
    say_numbers(
        &[
            (b"ipc: relative round trip ", ratio),
            (b", revoke of ", IPC_REVOKED),
            (b" handles ", revoke_ratio),
        ],
        b" (per mille of the reference)",
    );
    process_exit(0)
}

// ---- Copie des tables ACPI (jalon 1.7, N10) ----

/// Adresse où la sonde `acpi-ro` projette la copie des tables.
const ACPI_VA: u64 = 340 << 30;

/// Projection du tampon GOP (sonde `framebuffer-rw`, E4).
const FB_VA: u64 = 344 << 30;

/// Projection du journal du noyau (sonde `dmesg-ro`, 0.6.21).
const LOG_VA: u64 = 348 << 30;

/// Vrai si le journal `log` finit par `needle`, boucle du tampon comprise.
fn log_ends_with(log: &basalte_boot_info::dmesg::Log<'_>, needle: &[u8]) -> bool {
    let (first, second) = (log.first, log.second);
    let total = first.len() + second.len();
    let at = |i: usize| {
        if i < first.len() {
            first[i]
        } else {
            second[i - first.len()]
        }
    };
    total >= needle.len()
        && needle
            .iter()
            .enumerate()
            .all(|(j, b)| at(total - needle.len() + j) == *b)
}

/// `dmesg-ro` (0.6.21) : le journal du noyau reçu à l'indice 8 fait seize
/// pages, se projette en lecture seule (projection inscriptible refusée),
/// se relit par `basalte_boot_info::dmesg::parse` comme le chargeur relit
/// la région préservée, commence à la bannière tant que rien n'a été
/// recouvert, et suit le noyau : chaque ligne que la sonde vient d'écrire
/// y est la dernière.
fn dmesg_phase() {
    use basalte_boot_info::dmesg::{PRESERVED_LOG_BYTES, parse};
    let bad = |why: &[u8]| -> ! {
        let mut line = [0u8; 64];
        let head = b"dmesg-ro: FAILED ";
        line[..head.len()].copy_from_slice(head);
        line[head.len()..head.len() + why.len()].copy_from_slice(why);
        fail(&line[..head.len() + why.len()])
    };
    let log = u64::from(INIT_KERNEL_LOG);
    let info = handle_info(log, 0).unwrap_or_else(|_| bad(b"(no log)\n"));
    let pages = info.bytes / 4096;
    let me = u64::from(INIT_SELF);
    // `init` le tient avec `DUPLICATE` et le donne sans, comme les tables.
    let rights = Rights::READ | Rights::MAP;
    if info.bytes != PRESERVED_LOG_BYTES as u64
        || info.word != info_word(ObjectType::Memory, rights, false)
        || memory_map(me, log, LOG_VA, 0, pages, ACCESS_READ | ACCESS_WRITE)
            != Err(Error::AccessDenied)
        || memory_map(me, log, LOG_VA, 0, pages + 1, ACCESS_READ).is_ok()
        || memory_map(me, log, LOG_VA, 0, pages, ACCESS_READ).is_err()
    {
        bad(b"(rights)\n");
    }
    let mut bytes = 0;
    for marker in [
        &b"dmesg-ro: first line looked for in the kernel log\n"[..],
        &b"dmesg-ro: second line, the log follows the kernel\n"[..],
    ] {
        say(marker);
        // SAFETY: seize pages projetées en lecture à `LOG_VA` ci-dessus et
        // retirées après la dernière lecture ; le noyau, seul écrivain, n'y
        // écrit que pendant un appel de ce fil (un seul cœur, aucun autre
        // fil ne parle pendant cette sonde) : pas entre `say` et la fin de
        // cette lecture.
        let region =
            unsafe { core::slice::from_raw_parts(LOG_VA as *const u8, PRESERVED_LOG_BYTES) };
        let read = parse(region).unwrap_or_else(|_| bad(b"(format)\n"));
        if read.panicked()
            || (read.lost == 0 && !read.first.starts_with(b"silex "))
            || !log_ends_with(&read, marker)
        {
            bad(b"(content)\n");
        }
        bytes = read.len() as u64;
    }
    unmap_all(LOG_VA, pages, b"dmesg-ro: FAILED (unmap)\n");
    say_numbers(
        &[(b"dmesg-ro: ", bytes)],
        b" bytes of kernel log read at index 8, live, writable map refused",
    );
}

/// `acpi-ro` (jalon 1.7, N10) : la copie des tables ACPI reçue à
/// l'indice 7 se projette en lecture seule, se lit par `basalte-acpi`
/// comme les tables d'origine (RSDP, XSDT et MADT vérifiées, APIC local à
/// l'adresse de `q35`, DSDT présente), et sa projection inscriptible est
/// refusée.
fn acpi_phase() {
    let bad = |why: &[u8]| -> ! {
        let mut line = [0u8; 64];
        let head = b"acpi-ro: FAILED ";
        line[..head.len()].copy_from_slice(head);
        line[head.len()..head.len() + why.len()].copy_from_slice(why);
        fail(&line[..head.len() + why.len()])
    };
    let tables = u64::from(INIT_ACPI_TABLES);
    let info = handle_info(tables, 0).unwrap_or_else(|_| bad(b"(no copy)\n"));
    let pages = info.bytes / 4096;
    let me = u64::from(INIT_SELF);
    // `init` la tient avec `DUPLICATE` (il la donne) et la donne sans :
    // un service la lit, il ne la redonne pas.
    let rights = Rights::READ | Rights::MAP;
    if info.word != info_word(ObjectType::Memory, rights, false)
        || memory_map(me, tables, ACPI_VA, 0, pages, ACCESS_READ | ACCESS_WRITE)
            != Err(Error::AccessDenied)
        || memory_map(me, tables, ACPI_VA, 0, pages, ACCESS_READ).is_err()
    {
        bad(b"(rights)\n");
    }
    // SAFETY: `info.bytes` octets projetés en lecture à `ACPI_VA` à
    // l'instant et retirés après la dernière lecture ; personne ne les
    // écrit (mémoire scellée).
    let copy = unsafe { core::slice::from_raw_parts(ACPI_VA as *const u8, info.bytes as usize) };
    let mut view = CopyView::parse(copy).unwrap_or_else(|_| bad(b"(copy)\n"));
    let count = view.tables().count() as u64;
    let rsdp = view
        .find(&RSDP_SIGNATURE)
        .unwrap_or_else(|| bad(b"(rsdp)\n"))
        .addr;
    let lapic = basalte_acpi::walk(&mut view, rsdp)
        .unwrap_or_else(|_| bad(b"(walk)\n"))
        .madt
        .local_apic_address;
    if view.find(b"DSDT").is_none() {
        bad(b"(no DSDT)\n");
    }
    unmap_all(ACPI_VA, pages, b"acpi-ro: FAILED (unmap)\n");
    let mut prefix = [0u8; 64];
    let head = b"acpi-ro: ";
    prefix[..head.len()].copy_from_slice(head);
    let at = push_number(&mut prefix, head.len(), count);
    let tail = b" tables copied, MADT local APIC at 0x";
    prefix[at..at + tail.len()].copy_from_slice(tail);
    say_hex(&prefix[..at + tail.len()], lapic, b", writable map refused");
}

/// Sonde `framebuffer-rw` (E4, jalon 1.7) : la géométrie lue dans le bloc
/// de départ (`size` : largeur | hauteur << 32, `layout` : pas | format <<
/// 32, comme `init` les reçoit dans `rdx` et `r8`) décrit le tampon de l'indice 4 (`READ`, `WRITE`, `MAP`,
/// `DUPLICATE`, `TRANSFER` depuis 0.7.15, assez grand) ; le premier et le dernier pixel s'écrivent
/// et se relisent, puis reprennent leur valeur. Sans tampon : géométrie
/// nulle et indice 4 vide.
fn framebuffer_phase(size: u64, layout: u64) {
    let fb = u64::from(INIT_FRAMEBUFFER);
    let (width, height) = (size & 0xFFFF_FFFF, size >> 32);
    let (stride, format) = (layout & 0xFFFF_FFFF, layout >> 32);
    let Ok(info) = handle_info(fb, 0) else {
        if size != 0 || layout != 0 {
            fail(b"framebuffer-rw: FAILED (geometry without buffer)\n");
        }
        say(b"framebuffer-rw: none\n");
        return;
    };
    let rights = Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE | Rights::TRANSFER;
    let bytes = stride * height * 4;
    // Le noyau le dérive en écriture combinée, et `handle_info` le dit
    // (0.37.0).
    let combined = INFO_CACHE_WRITE_COMBINING << INFO_CACHE_SHIFT;
    if info.word != info_word(ObjectType::Memory, rights, false) | combined
        || width == 0
        || height == 0
        || stride < width
        || format > 1
        || info.bytes < bytes
    {
        fail(b"framebuffer-rw: FAILED (geometry or rights)\n");
    }
    let pages = bytes.div_ceil(4096);
    let me = u64::from(INIT_SELF);
    // Mémoire de périphérique : au plus `MAX_MAP_PAGES` pages par appel.
    let mut done = 0;
    while done < pages {
        let n = (pages - done).min(MAX_MAP_PAGES);
        let va = FB_VA + done * 4096;
        if let Err(e) = memory_map(me, fb, va, done, n, ACCESS_READ | ACCESS_WRITE) {
            say_hex(b"framebuffer-rw: FAILED (map, error 0x", e as u64, b")");
            process_exit(EXIT_PANIC);
        }
        done += n;
    }
    let last = ((height - 1) * stride + width - 1) * 4;
    for at in [0, last] {
        let pixel = (FB_VA + at) as *mut u32;
        // SAFETY: `pixel` est dans les `pages` pages projetées en lecture
        // et écriture à `FB_VA` à l'instant (`at + 4 <= bytes`), alignée
        // sur 4 octets ; mémoire de périphérique : accès volatils.
        let ok = unsafe {
            let old = pixel.read_volatile();
            pixel.write_volatile(0x00FF_00FF);
            let seen = pixel.read_volatile();
            pixel.write_volatile(old);
            seen == 0x00FF_00FF
        };
        if !ok {
            fail(b"framebuffer-rw: FAILED (pixel)\n");
        }
    }
    unmap_all(FB_VA, pages, b"framebuffer-rw: FAILED (unmap)\n");
    let mut line = [0u8; 96];
    let head = b"framebuffer-rw: ";
    line[..head.len()].copy_from_slice(head);
    let mut at = push_number(&mut line, head.len(), width);
    line[at] = b'x';
    at = push_number(&mut line, at + 1, height);
    let tail = b", first and last pixels written and read back\n";
    line[at..at + tail.len()].copy_from_slice(tail);
    say(&line[..at + tail.len()]);
}

/// Bloc de départ écrit par `init` ([`start_block_address`]) : lu et
/// validé, et sa projection est en lecture seule sans écriture possible
/// (`init` l'a projeté par une poignée sans `WRITE`). Rend la géométrie du
/// tampon d'écran comme les registres d'E4 (`rdx`, `r8` ; 0 et 0 sans
/// tampon).
fn start_block(messages: u64) -> (u64, u64) {
    let at = start_block_address(messages);
    // SAFETY: page projetée en lecture par `init` avant le démarrage de ce
    // processus, pour toute sa vie ; personne ne l'écrit. Une page absente
    // ferait mourir `probes` d'une faute, qu'`init` dit.
    let bytes = unsafe { core::slice::from_raw_parts(at as *const u8, START_BYTES) };
    let Ok(block) = StartBlock::read(bytes) else {
        fail(b"probes: start block FAILED\n");
    };
    let rw = ACCESS_READ | ACCESS_WRITE;
    if memory_protect(u64::from(INIT_SELF), at, 1, rw) != Err(Error::AccessDenied) {
        fail(b"probes: start block FAILED (writable)\n");
    }
    block.framebuffer.map_or((0, 0), |g| g.registers())
}

/// Point d'entrée, appelé par `_start` (`basalte-sys`) avec dans `rdi` le
/// mot de départ donné par `init` ([`StartWord`]) : relances faites, 16
/// bits bas du mot de départ d'`init` (octet bas : 0, ou la phase d'un
/// scénario ; bits 8 à 10 : protections actives), page du tampon de
/// messages.
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    let start = StartWord::decode(word);
    let messages = start.messages;
    messages_check(messages);
    MESSAGES.store(messages, Ordering::SeqCst);
    cpu_time_check();
    let (fb_size, fb_layout) = start_block(messages);
    // Octet bas : la phase ; bits 8 à 10 : protections actives (banc).
    let arg = u64::from(start.init_word);
    let (arg, protections) = (arg & 0xFF, arg >> 8);
    if arg == ARG_IPC_BENCH {
        ipc_bench_phase(protections)
    }
    if arg == ARG_BUDGET {
        budget_phase()
    }
    if arg == ARG_BENCH {
        bench_phase()
    }
    if arg == ARG_NMI {
        nmi_phase()
    }
    if arg == ARG_IRQ_STORM {
        irq_storm_phase()
    }
    let me = u64::from(INIT_SELF);
    let stack = memory_create(STACK_PAGES).unwrap_or_else(|_| fail(b"probes: stack FAILED\n"));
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
        fail(b"probes: stack map FAILED\n");
    }
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: thread_b_entry as *const () as u64,
        stack: STACK_VA + STACK_PAGES * 4096,
        fs_base: core::ptr::from_ref(&TLS_B) as u64,
        ..ThreadSpec::default()
    };
    if thread_create(me, &spec).is_err() {
        fail(b"probes: thread_create FAILED\n");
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
    child_phase();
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
    wait_phase();
    selector_phase();
    futex_phase();
    lazy_phase();
    big_phase();
    let (code, page) = tree_phase();
    orphan_phase(code, page);
    reap_phase(code, page);
    calls_phase();
    messages_phase();
    fault_phase();
    vm_phase();
    abi_phase();
    acpi_phase();
    dmesg_phase();
    framebuffer_phase(fb_size, fb_layout);
    process_exit(0)
}
