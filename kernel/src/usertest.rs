//! Autotest de l'anneau 3 (jalon 1.5, `entry: ok`) : un court programme
//! sans dépendance, copié dans une page en lecture seule et exécutable d'un
//! processus de test, passe par toutes les entrées et sorties :
//!
//! 1. `syscall` (registres connus, un mot poussé sur sa pile) : le cadre
//!    rangé est vérifié ; le noyau lit la pile par `usercopy` (SMAP levé
//!    le temps de la copie), vérifie qu'une lecture sans `stac` faute, que
//!    l'écriture de la page de code et la lecture d'une page absente
//!    rendent `BadAddress`, réécrit le mot, rend deux valeurs ; sortie par
//!    `sysretq` ;
//! 2. `syscall` : les valeurs rendues, le mot réécrit et les registres
//!    préservés sont vérifiés ; le noyau rend l'adresse d'une page du
//!    noyau ;
//! 3. lecture de cette adresse : faute de page venue de l'anneau 3 (code
//!    d'erreur « présente, utilisateur ») ; reprise par `iretq` plus loin ;
//! 4. `hlt` : instruction privilégiée, `#GP` venu de l'anneau 3 ;
//!    reprise par `iretq` sur une seconde lecture de la page du noyau, qui
//!    doit fauter de même ;
//! 5. `syscall` placé dans les deux derniers octets de la dernière page
//!    projetable (sous `USER_TOP`) : `rip` rendu = `USER_TOP`, sortie par
//!    `iretq` ;
//! 6. l'exécution à `USER_TOP` faute à l'anneau 3 (jamais de panique du
//!    noyau) ; reprise sur la boucle ;
//! 7. boucle : le battement de la minuterie l'interrompt depuis l'anneau
//!    3, fin de l'autotest.
//!
//! Chaque entrée inattendue, ou un écart, termine l'autotest en panique qui
//! le nomme. Une interruption avant l'étape 5 est servie et le programme
//! reprend.

use core::arch::global_asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use silex_abi::{ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, Error, Rights};
use silex_boot_info::PHYS_OFFSET;
use silex_paging::PhysAddr;
use silex_trap::{
    GENERAL_PROTECTION, PAGE_FAULT, TIMER_VECTOR, TrapFrame, USER_CODE_SELECTOR, USER_DATA_SELECTOR,
};

use crate::entry::{self, B_KERNEL_STACK, SYSCALL_VECTOR};
use crate::{frames, objects, takeover, usercopy};

/// Page de code et page de pile du programme de test.
const CODE_VA: u64 = 0x40_0000;
const STACK_VA: u64 = 0x80_0000;
const STACK_TOP: u64 = STACK_VA + 4096;
/// Dernière page projetable : un `syscall` dans ses deux derniers octets.
const TOP_VA: u64 = silex_uspace::USER_TOP - 4096;
const TOP_SYSCALL: u64 = silex_uspace::USER_TOP - 2;
/// Étape de la boucle finale.
const SPIN_STAGE: u8 = 7;
/// Page projetée puis retirée, seule dans l'entrée 3 de la racine.
const LONE_VA: u64 = 3 << 39;

/// Numéros d'appel du programme (hors de la table des appels système :
/// seul l'autotest les voit).
const CALL_A: u64 = 0x5113_0001;
const CALL_B: u64 = 0x5113_0002;
/// Mot poussé par le programme, puis mot que le noyau écrit à sa place.
const STACK_WORD: u64 = 0x1234_5678;
const NEW_WORD: u64 = 0x0BAD_CAFE_F00D_0001;
/// Valeurs rendues par le premier appel (`rax`, `rdi`).
const RESULT_A: u64 = 0xA5A5_0000_0000_0001;
const RESULT_B: u64 = 0x5A5A_0000_0000_0002;

/// Code d'erreur de faute de page : page présente (bit 0), accès depuis
/// l'anneau 3 (bit 2) — SDM vol. 3A, 4.7. Tables isolées, la page du
/// noyau n'existe pas dans la vue utilisateur : bit 0 nul.
const PF_PRESENT: u64 = 0b001;
const PF_USER: u64 = 0b100;

fn kernel_read_code() -> u64 {
    if crate::features::kpti_on() {
        PF_USER
    } else {
        PF_PRESENT | PF_USER
    }
}

global_asm!(
    ".pushsection .rodata.silex_user_probe,\"a\",@progbits",
    ".p2align 4",
    ".globl silex_user_probe",
    ".hidden silex_user_probe",
    "silex_user_probe:",
    "push {stack_word}",
    "mov eax, {call_a}",
    "mov edi, 0x1111",
    "mov esi, 0x2222",
    "mov edx, 0x3333",
    "mov r10d, 0x4444",
    "mov r8d, 0x5555",
    "mov r9d, 0x6666",
    "mov ebx, 0x7777",
    "mov ebp, 0x8888",
    "mov r12d, 0x9999",
    "mov r13d, 0xAAAA",
    "mov r14d, 0xBBBB",
    "mov r15d, 0xCCCC",
    "syscall",
    ".globl silex_user_probe_after_a",
    ".hidden silex_user_probe_after_a",
    "silex_user_probe_after_a:",
    "mov r8, rax",
    "mov r9, rdi",
    "pop r10",
    "mov eax, {call_b}",
    "syscall",
    ".globl silex_user_probe_read_kernel",
    ".hidden silex_user_probe_read_kernel",
    "silex_user_probe_read_kernel:",
    "mov rax, qword ptr [rdi]",
    ".globl silex_user_probe_privileged",
    ".hidden silex_user_probe_privileged",
    "silex_user_probe_privileged:",
    "hlt",
    ".globl silex_user_probe_read_kernel_again",
    ".hidden silex_user_probe_read_kernel_again",
    "silex_user_probe_read_kernel_again:",
    "mov rax, qword ptr [rdi]",
    ".globl silex_user_probe_spin",
    ".hidden silex_user_probe_spin",
    "silex_user_probe_spin:",
    "pause",
    "jmp silex_user_probe_spin",
    ".globl silex_user_probe_end",
    ".hidden silex_user_probe_end",
    "silex_user_probe_end:",
    ".popsection",
    // `silex_user_test_enter(frame = rdi, context = rsi) -> rax` : garde
    // les registres préservés, `rsp` et `rflags` dans `context`, masque les
    // interruptions, fait passer les entrées sous la pile courante, et sort
    // vers l'anneau 3. `silex_user_test_leave(context = rdi, value = rsi)`
    // reprend là, `rax` = `value`.
    ".pushsection .text.silex_user_test,\"ax\",@progbits",
    ".p2align 4",
    ".globl silex_user_test_enter",
    ".hidden silex_user_test_enter",
    "silex_user_test_enter:",
    "mov qword ptr [rsi], rbx",
    "mov qword ptr [rsi + 8], rbp",
    "mov qword ptr [rsi + 16], r12",
    "mov qword ptr [rsi + 24], r13",
    "mov qword ptr [rsi + 32], r14",
    "mov qword ptr [rsi + 40], r15",
    "mov qword ptr [rsi + 48], rsp",
    "pushfq",
    "pop qword ptr [rsi + 56]",
    "cli",
    "lea rax, [rsp - 256]",
    "and rax, -16",
    "mov qword ptr gs:[{kernel_stack}], rax",
    "jmp silex_exit_to_user",
    ".p2align 4",
    ".globl silex_user_test_leave",
    ".hidden silex_user_test_leave",
    "silex_user_test_leave:",
    "mov rbx, qword ptr [rdi]",
    "mov rbp, qword ptr [rdi + 8]",
    "mov r12, qword ptr [rdi + 16]",
    "mov r13, qword ptr [rdi + 24]",
    "mov r14, qword ptr [rdi + 32]",
    "mov r15, qword ptr [rdi + 40]",
    "mov rsp, qword ptr [rdi + 48]",
    "push qword ptr [rdi + 56]",
    "popfq",
    "mov rax, rsi",
    "ret",
    ".popsection",
    stack_word = const STACK_WORD,
    call_a = const CALL_A,
    call_b = const CALL_B,
    kernel_stack = const B_KERNEL_STACK,
);

unsafe extern "C" {
    static silex_user_probe: u8;
    static silex_user_probe_after_a: u8;
    static silex_user_probe_read_kernel: u8;
    static silex_user_probe_privileged: u8;
    static silex_user_probe_read_kernel_again: u8;
    static silex_user_probe_spin: u8;
    static silex_user_probe_end: u8;
    fn silex_user_test_enter(frame: *mut TrapFrame, context: *mut [u64; 8]) -> usize;
    fn silex_user_test_leave(context: *mut [u64; 8], value: usize) -> !;
}

/// Adresse dans la page de code du programme de l'octet `label` de sa copie
/// dans le noyau.
fn user_address(label: *const u8) -> u64 {
    CODE_VA + (label as u64 - (&raw const silex_user_probe) as u64)
}

/// Donnée du seul fil de l'autotest, partagée avec l'assembleur.
#[repr(C, align(16))]
struct Shared<T>(UnsafeCell<T>);

// SAFETY: un seul cœur ; le contexte et le cadre ne sont touchés que par
// `run` et par les entrées du fil de l'autotest, qui s'excluent (le fil ne
// tourne que pendant `silex_user_test_enter`, interruptions du noyau
// masquées).
unsafe impl<T> Sync for Shared<T> {}

static CONTEXT: Shared<[u64; 8]> = Shared(UnsafeCell::new([0; 8]));
static FRAME: Shared<TrapFrame> = Shared(UnsafeCell::new(TrapFrame {
    r15: 0,
    r14: 0,
    r13: 0,
    r12: 0,
    r11: 0,
    r10: 0,
    r9: 0,
    r8: 0,
    rbp: 0,
    rdi: 0,
    rsi: 0,
    rdx: 0,
    rcx: 0,
    rbx: 0,
    rax: 0,
    vector: 0,
    error_code: 0,
    rip: 0,
    cs: 0,
    rflags: 0,
    rsp: 0,
    ss: 0,
}));

/// Étape attendue (0 à `SPIN_STAGE`).
static STAGE: AtomicU8 = AtomicU8::new(0);
/// Interruptions servies pendant que le programme tournait.
static INTERRUPTS: AtomicUsize = AtomicUsize::new(0);

/// Écarts possibles, rendus par `silex_user_test_leave` (indice + 1).
const FAILURES: [&str; 14] = [
    "unexpected entry",
    "first syscall frame",
    "usercopy read of the user stack",
    "kernel read without stac did not fault (SMAP)",
    "usercopy write of the user stack",
    "usercopy write to a read-only page",
    "usercopy read of an unmapped page",
    "second syscall frame",
    "user read of kernel memory did not fault",
    "privileged instruction did not fault",
    "timer interrupt frame",
    "usercopy outside the user range",
    "syscall below USER_TOP",
    "fetch at USER_TOP did not fault in ring 3",
];

/// Lance le programme de test et vérifie chacune de ses entrées ; panique
/// `entry: ring-3 self-test failed: <écart>` sinon. Après `objects::init`
/// et `entry::init`.
pub fn run() {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let root = k.root();
    let start = (k.account(&root), frames::counts().0);
    let code = frames::alloc_zeroed(0).unwrap_or_else(|| panic!("entry: no frame"));
    let top = frames::alloc_zeroed(0).unwrap_or_else(|| panic!("entry: no frame"));
    // SAFETY: trame prise à l'instant, à personne d'autre, projetée
    // inscriptible dans la projection physique ; deux octets à la fin.
    unsafe {
        core::ptr::copy_nonoverlapping(
            [0x0F_u8, 0x05].as_ptr(),
            (PHYS_OFFSET + top.as_u64() + 4094) as *mut u8,
            2,
        );
    }
    let probe = (&raw const silex_user_probe) as usize;
    let len = (&raw const silex_user_probe_end) as usize - probe;
    // SAFETY: la trame vient d'être prise, à personne d'autre, projetée
    // inscriptible dans la projection physique ; le programme fait moins
    // d'une page (vérifié par `copy_nonoverlapping` sur `len`, borné
    // ci-dessous), lu dans `.rodata`.
    unsafe {
        assert!(len <= 4096);
        core::ptr::copy_nonoverlapping(
            probe as *const u8,
            (PHYS_OFFSET + code.as_u64()) as *mut u8,
            len,
        );
    }
    let fail = |what: &str| -> ! { panic!("entry: ring-3 self-test setup failed: {what}") };
    let child = k
        .sys_process_create(&root, 16, 1, 0, 0)
        .unwrap_or_else(|_| fail("process_create"));
    let cp = k
        .process_of(&root, child)
        .unwrap_or_else(|_| fail("process_of"));
    let rights = Rights::READ | Rights::EXECUTE | Rights::MAP;
    let text = k
        .read_only_memory(&root, code.as_u64(), 1, rights)
        .unwrap_or_else(|_| fail("read_only_memory"));
    let top_text = k
        .read_only_memory(&root, top.as_u64(), 1, rights)
        .unwrap_or_else(|_| fail("read_only_memory"));
    let stack = k
        .sys_memory_create(&root, 1, 0, 0)
        .unwrap_or_else(|_| fail("memory_create"));
    if k.sys_memory_map(
        &root,
        child,
        text,
        CODE_VA,
        0,
        1,
        ACCESS_READ | ACCESS_EXECUTE,
    )
    .is_err()
        || k.sys_memory_map(
            &root,
            child,
            stack,
            STACK_VA,
            0,
            1,
            ACCESS_READ | ACCESS_WRITE,
        )
        .is_err()
        || k.sys_memory_map(
            &root,
            child,
            top_text,
            TOP_VA,
            0,
            1,
            ACCESS_READ | ACCESS_EXECUTE,
        )
        .is_err()
    {
        fail("memory_map");
    }
    if !k.user_view_ok(&cp) {
        fail("user view of the test process");
    }
    // Une projection seule dans son entrée de racine, puis retirée : ses
    // tables reviennent à l'allocateur, l'entrée de racine doit quitter les
    // deux vues avant le passage à l'anneau 3 (défaut de 0.4.18).
    if k.sys_memory_map(&root, child, stack, LONE_VA, 0, 1, ACCESS_READ)
        .is_err()
        || k.sys_memory_unmap(&root, child, LONE_VA, 1).is_err()
    {
        fail("lone mapping");
    }
    if !k.user_view_ok(&cp) {
        fail("user view after unmapping a lone mapping");
    }
    let space = k.space_root(&cp).unwrap_or_else(|_| fail("space_root"));
    drop(guard);
    let kernel = takeover::active_root();
    takeover::load_root(PhysAddr::new(space));
    let frame = FRAME.0.get();
    // SAFETY: le fil de l'autotest ne tourne pas : personne d'autre ne
    // touche le cadre.
    unsafe {
        *frame = TrapFrame {
            rip: CODE_VA,
            cs: u64::from(USER_CODE_SELECTOR | 3),
            rflags: entry::user_rflags(0),
            rsp: STACK_TOP,
            ss: u64::from(USER_DATA_SELECTOR | 3),
            ..*frame
        };
    }
    STAGE.store(0, Ordering::SeqCst);
    let old_stack = entry::kernel_stack();
    entry::set_frame(frame);
    entry::prepare_views();
    // SAFETY: le cadre désigne le début du programme, sélecteurs de
    // l'anneau 3, pile utilisateur projetée ; l'espace du processus de test
    // est chargé (moitié haute du noyau comprise). Les entrées passent
    // sous la pile courante et finissent par `silex_user_test_leave`, qui
    // rétablit registres préservés, `rsp` et `rflags`.
    let outcome = unsafe { silex_user_test_enter(frame, CONTEXT.0.get()) };
    entry::set_kernel_stack(old_stack);
    takeover::load_root(kernel);
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let root = k.root();
    if k.sys_object_destroy(&root, child).is_err()
        || k.sys_handle_close(&root, text).is_err()
        || k.sys_handle_close(&root, top_text).is_err()
        || k.sys_handle_close(&root, stack).is_err()
    {
        fail("teardown");
    }
    k.put(cp);
    frames::free(code, 0);
    frames::free(top, 0);
    if (k.account(&root), frames::counts().0) != start {
        fail("account or free frames not restored");
    }
    k.put(root);
    drop(guard);
    if outcome != 0 {
        panic!("entry: ring-3 self-test failed: {}", FAILURES[outcome - 1]);
    }
}

/// Termine l'autotest : reprend `run` avec `outcome` (0 : réussi).
fn finish(outcome: usize) -> ! {
    // SAFETY: le contexte a été rempli par `silex_user_test_enter`, dont
    // la pile est intacte (les entrées tournent en dessous) ; interruptions
    // masquées jusqu'au `popfq`.
    unsafe { silex_user_test_leave(CONTEXT.0.get(), outcome) }
}

fn failed(index: usize) -> ! {
    finish(index + 1)
}

/// Reprend le programme avec le cadre `f`.
fn resume(f: &mut TrapFrame) -> ! {
    // SAFETY: `f` est le cadre du fil de l'autotest, `rip` dans sa page de
    // code, sélecteurs de l'anneau 3 ; son espace est actif.
    unsafe { entry::exit_to_user(f) }
}

/// Entrée du programme de test : `interrupted` si c'était une interruption
/// déjà servie.
pub fn entered(f: &mut TrapFrame, interrupted: bool) -> ! {
    let stage = STAGE.load(Ordering::SeqCst);
    let user_cs = u64::from(USER_CODE_SELECTOR | 3);
    let user_ss = u64::from(USER_DATA_SELECTOR | 3);
    let hardware = f.cs == user_cs && f.ss == user_ss;
    if interrupted {
        INTERRUPTS.fetch_add(1, Ordering::Relaxed);
        if stage == SPIN_STAGE && f.vector == u64::from(TIMER_VECTOR) {
            let spin = user_address(&raw const silex_user_probe_spin);
            let end = user_address(&raw const silex_user_probe_end);
            if !hardware || !(spin..end).contains(&f.rip) || f.rsp != STACK_TOP {
                failed(10);
            }
            finish(0);
        }
        // Le programme est arrivé à la boucle sans l'entrée attendue : la
        // lecture du noyau ou l'instruction privilégiée n'a pas fauté.
        let spin = user_address(&raw const silex_user_probe_spin);
        if stage < SPIN_STAGE
            && (spin..user_address(&raw const silex_user_probe_end)).contains(&f.rip)
        {
            failed(if stage == 3 { 9 } else { 8 });
        }
        resume(f);
    }
    match stage {
        0 => first_call(f),
        1 => second_call(f),
        2 if f.vector == u64::from(PAGE_FAULT)
            && hardware
            && f.error_code & (PF_PRESENT | PF_USER) == kernel_read_code()
            && f.rip == user_address(&raw const silex_user_probe_read_kernel) =>
        {
            f.rip = user_address(&raw const silex_user_probe_privileged);
            STAGE.store(3, Ordering::SeqCst);
            resume(f)
        }
        2 => failed(8),
        3 if f.vector == u64::from(GENERAL_PROTECTION)
            && hardware
            && f.rip == user_address(&raw const silex_user_probe_privileged) =>
        {
            f.rip = user_address(&raw const silex_user_probe_read_kernel_again);
            STAGE.store(4, Ordering::SeqCst);
            resume(f)
        }
        3 => failed(9),
        // Même lecture après une sortie par `iretq` (la première suivait
        // `sysretq`) : les deux sorties chargent la vue utilisateur.
        4 if f.vector == u64::from(PAGE_FAULT)
            && hardware
            && f.error_code & (PF_PRESENT | PF_USER) == kernel_read_code()
            && f.rip == user_address(&raw const silex_user_probe_read_kernel_again) =>
        {
            f.rip = TOP_SYSCALL;
            STAGE.store(5, Ordering::SeqCst);
            resume(f)
        }
        4 => failed(8),
        // `syscall` à `USER_TOP - 2` : `rip` rendu = `USER_TOP`, hors de la
        // sortie par `sysretq` ; reprise par `iretq`, sans panique.
        5 if f.vector == SYSCALL_VECTOR && f.rip == silex_uspace::USER_TOP && f.rcx == f.rip => {
            STAGE.store(6, Ordering::SeqCst);
            resume(f)
        }
        5 => failed(12),
        // L'exécution à `USER_TOP` (jamais projetable) : faute de page de
        // l'anneau 3, sur l'instruction elle-même.
        6 if f.vector == u64::from(PAGE_FAULT)
            && hardware
            && f.error_code & PF_USER != 0
            && f.rip == silex_uspace::USER_TOP =>
        {
            f.rip = user_address(&raw const silex_user_probe_spin);
            STAGE.store(SPIN_STAGE, Ordering::SeqCst);
            resume(f)
        }
        6 => failed(13),
        _ => failed(0),
    }
}

/// Premier `syscall` : cadre, copies, SMAP.
fn first_call(f: &mut TrapFrame) -> ! {
    let after = user_address(&raw const silex_user_probe_after_a);
    let frame_ok = f.vector == SYSCALL_VECTOR
        && f.rax == CALL_A
        && [f.rdi, f.rsi, f.rdx, f.r10, f.r8, f.r9]
            == [0x1111, 0x2222, 0x3333, 0x4444, 0x5555, 0x6666]
        && [f.rbx, f.rbp, f.r12, f.r13, f.r14, f.r15]
            == [0x7777, 0x8888, 0x9999, 0xAAAA, 0xBBBB, 0xCCCC]
        && f.rip == after
        && f.rcx == after
        && f.r11 == f.rflags
        && f.rflags & 0x200 != 0
        && f.rsp == STACK_TOP - 8;
    if !frame_ok {
        failed(1);
    }
    if usercopy::read_user_u64(f.rsp) != Ok(STACK_WORD) {
        failed(2);
    }
    if usercopy::read_without_stac(f.rsp).is_some() {
        failed(3);
    }
    if usercopy::copy_to_user(f.rsp, &NEW_WORD.to_le_bytes()).is_err()
        || usercopy::read_user_u64(f.rsp) != Ok(NEW_WORD)
    {
        failed(4);
    }
    if usercopy::copy_to_user(CODE_VA, &[0]) != Err(Error::BadAddress) {
        failed(5);
    }
    if usercopy::read_user_u64(STACK_VA - 4096) != Err(Error::BadAddress) {
        failed(6);
    }
    if usercopy::read_user_u64(PHYS_OFFSET) != Err(Error::BadAddress)
        || usercopy::read_user_u64(silex_uspace::USER_TOP - 4) != Err(Error::BadAddress)
    {
        failed(11);
    }
    f.rax = RESULT_A;
    f.rdi = RESULT_B;
    STAGE.store(1, Ordering::SeqCst);
    resume(f)
}

/// Second `syscall` : valeurs rendues, mot réécrit, registres préservés
/// par `sysretq`.
fn second_call(f: &mut TrapFrame) -> ! {
    let ok = f.vector == SYSCALL_VECTOR
        && f.rax == CALL_B
        && f.r8 == RESULT_A
        && f.r9 == RESULT_B
        && f.r10 == NEW_WORD
        && [f.rsi, f.rdx] == [0x2222, 0x3333]
        && [f.rbx, f.rbp, f.r12, f.r13, f.r14, f.r15]
            == [0x7777, 0x8888, 0x9999, 0xAAAA, 0xBBBB, 0xCCCC]
        && f.rsp == STACK_TOP;
    if !ok {
        failed(7);
    }
    // Une page du noyau, présente dans la moitié haute de chaque espace.
    f.rdi = CONTEXT.0.get() as u64;
    STAGE.store(2, Ordering::SeqCst);
    resume(f)
}
