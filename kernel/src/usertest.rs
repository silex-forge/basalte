//! Autotest de l'anneau 3 (jalon 1.5, `entry: ok`) : un court programme
//! sans dépendance, copié dans une page en lecture seule et exécutable d'un
//! processus de test, passe par toutes les entrées et sorties :
//!
//! 1. `syscall` (registres connus, un mot poussé sur sa pile) : le cadre
//!    rangé est vérifié ; le noyau lit la pile par `usercopy` (SMAP levé
//!    le temps de la copie), vérifie qu'une lecture sans `stac` faute, que
//!    la lecture d'une page absente ou hors de l'espace utilisateur rend
//!    `BadAddress`, rend deux valeurs ; sortie par `sysretq` ;
//! 2. `syscall` : les valeurs rendues, le mot dépilé et les registres
//!    préservés sont vérifiés ; le noyau rend l'adresse d'une page du
//!    noyau ;
//! 3. lecture de cette adresse : faute de page venue de l'anneau 3 (code
//!    d'erreur « présente, utilisateur ») ; reprise par `iretq` plus loin ;
//! 4. `hlt` : instruction privilégiée, `#GP` venu de l'anneau 3 ;
//!    puis `sysenter`, fermé (0.36.0) : `#GP` aussi, ou `#UD` sur un
//!    processeur qui ne le connaît pas en 64 bits ; reprise par `iretq` sur
//!    une seconde lecture de la page du noyau, qui doit fauter de même ;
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
use core::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};

use basalte_abi::{ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, Error, Rights};
use basalte_boot_info::PHYS_OFFSET;
use basalte_paging::PhysAddr;
use basalte_trap::{
    GENERAL_PROTECTION, PAGE_FAULT, TIMER_VECTOR, TrapFrame, USER_CODE_SELECTOR, USER_DATA_SELECTOR,
};

use crate::entry::{self, SYSCALL_VECTOR};
use crate::{context, frames, objects, takeover, usercopy, vmm};

/// Page de code et page de pile du programme de test.
const CODE_VA: u64 = 0x40_0000;
const STACK_VA: u64 = 0x80_0000;
const STACK_TOP: u64 = STACK_VA + 4096;
/// Dernière page projetable : un `syscall` dans ses deux derniers octets.
const TOP_VA: u64 = basalte_uspace::USER_TOP - 4096;
const TOP_SYSCALL: u64 = basalte_uspace::USER_TOP - 2;
/// `#UD`.
const INVALID_OPCODE: u8 = 6;
/// Étape de la boucle finale.
const SPIN_STAGE: u8 = 8;
/// Page projetée puis retirée, seule dans l'entrée 3 de la racine.
const LONE_VA: u64 = 3 << 39;

/// Numéros d'appel du programme (hors de la table des appels système :
/// seul l'autotest les voit).
const CALL_A: u64 = 0x5113_0001;
const CALL_B: u64 = 0x5113_0002;
/// Mot poussé par le programme, lu par le noyau, puis dépilé et renvoyé.
const STACK_WORD: u64 = 0x1234_5678;
/// Valeur laissée dans `xmm0` par le programme : le fil suivant ne doit
/// jamais la voir (`context::switch_to`).
pub const XMM_MARKER: u64 = 0x5EC2_E7A5_0000_0001;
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
    ".pushsection .rodata.basalte_user_probe,\"a\",@progbits",
    ".p2align 4",
    ".globl basalte_user_probe",
    ".hidden basalte_user_probe",
    "basalte_user_probe:",
    "mov rax, {xmm_marker}",
    "movq xmm0, rax",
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
    ".globl basalte_user_probe_after_a",
    ".hidden basalte_user_probe_after_a",
    "basalte_user_probe_after_a:",
    "mov r8, rax",
    "mov r9, rdi",
    "pop r10",
    "mov eax, {call_b}",
    "syscall",
    ".globl basalte_user_probe_read_kernel",
    ".hidden basalte_user_probe_read_kernel",
    "basalte_user_probe_read_kernel:",
    "mov rax, qword ptr [rdi]",
    ".globl basalte_user_probe_privileged",
    ".hidden basalte_user_probe_privileged",
    "basalte_user_probe_privileged:",
    "hlt",
    ".globl basalte_user_probe_sysenter",
    ".hidden basalte_user_probe_sysenter",
    "basalte_user_probe_sysenter:",
    "sysenter",
    ".globl basalte_user_probe_read_kernel_again",
    ".hidden basalte_user_probe_read_kernel_again",
    "basalte_user_probe_read_kernel_again:",
    "mov rax, qword ptr [rdi]",
    ".globl basalte_user_probe_spin",
    ".hidden basalte_user_probe_spin",
    "basalte_user_probe_spin:",
    "pause",
    "jmp basalte_user_probe_spin",
    ".globl basalte_user_probe_end",
    ".hidden basalte_user_probe_end",
    "basalte_user_probe_end:",
    ".popsection",
    xmm_marker = const XMM_MARKER,
    stack_word = const STACK_WORD,
    call_a = const CALL_A,
    call_b = const CALL_B,
);

unsafe extern "C" {
    static basalte_user_probe: u8;
    static basalte_user_probe_after_a: u8;
    static basalte_user_probe_read_kernel: u8;
    static basalte_user_probe_privileged: u8;
    static basalte_user_probe_sysenter: u8;
    static basalte_user_probe_read_kernel_again: u8;
    static basalte_user_probe_spin: u8;
    static basalte_user_probe_end: u8;
}

/// Adresse dans la page de code du programme de l'octet `label` de sa copie
/// dans le noyau.
fn user_address(label: *const u8) -> u64 {
    CODE_VA + (label as u64 - (&raw const basalte_user_probe) as u64)
}

/// Donnée du seul fil de l'autotest, partagée avec l'assembleur.
#[repr(C, align(16))]
struct Shared<T>(UnsafeCell<T>);

// SAFETY: un seul cœur ; le cadre n'est touché que par `run` et par les
// entrées du fil de l'autotest, qui s'excluent (le fil ne tourne que
// pendant `entry::run_user`, interruptions du noyau masquées).
unsafe impl<T> Sync for Shared<T> {}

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
/// Dernière entrée inattendue servie (vecteur, code d'erreur, `rip`, `cs`,
/// `ss`), décrite par la panique d'un échec : sur une machine où l'autotest
/// échoue sans qu'on puisse l'y déboguer, le message dit ce qui est arrivé.
static SEEN: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Interruptions servies pendant que le programme tournait.
static INTERRUPTS: AtomicUsize = AtomicUsize::new(0);

/// Écarts possibles, rendus par `entry::return_to_kernel` (indice + 1).
const FAILURES: [&str; 13] = [
    "unexpected entry",
    "first syscall frame",
    "usercopy read of the user stack",
    "kernel read without stac did not fault (SMAP)",
    "usercopy read of an unmapped page",
    "second syscall frame",
    "user read of kernel memory did not fault",
    "privileged instruction did not fault",
    "timer interrupt frame",
    "usercopy outside the user range",
    "syscall below USER_TOP",
    "fetch at USER_TOP did not fault in ring 3",
    "sysenter did not fault",
];

/// Lance le programme de test et vérifie chacune de ses entrées ; panique
/// `entry: ring-3 self-test failed: <écart>` sinon. Après `objects::init`
/// et `entry::init`.
pub fn run() {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let root = k.root();
    let start = (k.account(&root), frames::counts().0 + vmm::split_tables());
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
    let probe = (&raw const basalte_user_probe) as usize;
    let len = (&raw const basalte_user_probe_end) as usize - probe;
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
    // Exécutables par le programme : plus d'alias inscriptible.
    vmm::seal_kernel_frame(code);
    vmm::seal_kernel_frame(top);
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
        // Pile paresseuse : prise ici, l'autotest de l'anneau 3 n'a pas de
        // fil pour servir sa faute.
        || k.user_fault(&cp, STACK_VA, ACCESS_READ | ACCESS_WRITE).is_err()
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
        || k.user_fault(&cp, LONE_VA, ACCESS_READ).is_err()
        || k.sys_memory_unmap(&root, child, LONE_VA, 1).is_err()
    {
        fail("lone mapping");
    }
    if !k.user_view_ok(&cp) {
        fail("user view after unmapping a lone mapping");
    }
    let space = k.space_root(&cp).unwrap_or_else(|_| fail("space_root"));
    drop(guard);
    if vmm::check_exec_aliases(PhysAddr::new(space)) != 2 {
        fail("executable pages of the test process");
    }
    let kernel = takeover::active_root();
    takeover::load_space(PhysAddr::new(space));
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
    context::switch_to(0, 0);
    // SAFETY: le cadre désigne le début du programme, sélecteurs de
    // l'anneau 3, pile utilisateur projetée ; l'espace du processus de test
    // est chargé (moitié haute du noyau comprise). Les entrées passent
    // sous la pile courante et finissent par `entry::return_to_kernel`.
    let outcome = unsafe { entry::run_user(frame) };
    // Le noyau, sans SSE, n'a pas touché `xmm0` : la valeur du programme y
    // est encore (témoin du contrôle de `userinit`).
    if outcome == 0 && context::xmm0_low() != XMM_MARKER {
        fail("xmm0 not left by the program");
    }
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
    objects::settle(k);
    vmm::unseal_kernel_frame(code);
    vmm::unseal_kernel_frame(top);
    frames::free(code, 0);
    frames::free(top, 0);
    if (k.account(&root), frames::counts().0 + vmm::split_tables()) != start {
        fail("account or free frames not restored");
    }
    k.put(root);
    drop(guard);
    if outcome != 0 {
        let [vector, error, rip, cs, ss] = SEEN.each_ref().map(|v| v.load(Ordering::Relaxed));
        panic!(
            "entry: ring-3 self-test failed: {} (stage {}, last entry: vector {vector}, \
             error {error:#x}, rip {rip:#x}, cs {cs:#x}, ss {ss:#x})",
            FAILURES[outcome - 1],
            STAGE.load(Ordering::Relaxed),
        );
    }
}

/// Termine l'autotest : reprend `run` avec `outcome` (0 : réussi).
fn finish(outcome: usize) -> ! {
    entry::return_to_kernel(outcome)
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
            let spin = user_address(&raw const basalte_user_probe_spin);
            let end = user_address(&raw const basalte_user_probe_end);
            if !hardware || !(spin..end).contains(&f.rip) || f.rsp != STACK_TOP {
                failed(8);
            }
            finish(0);
        }
        // Le programme est arrivé à la boucle sans l'entrée attendue : la
        // lecture du noyau ou l'instruction privilégiée n'a pas fauté.
        let spin = user_address(&raw const basalte_user_probe_spin);
        if stage < SPIN_STAGE
            && (spin..user_address(&raw const basalte_user_probe_end)).contains(&f.rip)
        {
            failed(if stage == 3 { 9 } else { 8 });
        }
        resume(f);
    }
    for (slot, value) in SEEN.iter().zip([f.vector, f.error_code, f.rip, f.cs, f.ss]) {
        slot.store(value, Ordering::Relaxed);
    }
    match stage {
        0 => first_call(f),
        1 => second_call(f),
        2 if f.vector == u64::from(PAGE_FAULT)
            && hardware
            && f.error_code & (PF_PRESENT | PF_USER) == kernel_read_code()
            && f.rip == user_address(&raw const basalte_user_probe_read_kernel) =>
        {
            f.rip = user_address(&raw const basalte_user_probe_privileged);
            STAGE.store(3, Ordering::SeqCst);
            resume(f)
        }
        2 => failed(6),
        3 if f.vector == u64::from(GENERAL_PROTECTION)
            && hardware
            && f.rip == user_address(&raw const basalte_user_probe_privileged) =>
        {
            f.rip = user_address(&raw const basalte_user_probe_sysenter);
            STAGE.store(4, Ordering::SeqCst);
            resume(f)
        }
        3 => failed(7),
        4 if [GENERAL_PROTECTION, INVALID_OPCODE]
            .map(u64::from)
            .contains(&f.vector)
            && hardware
            && f.rip == user_address(&raw const basalte_user_probe_sysenter) =>
        {
            f.rip = user_address(&raw const basalte_user_probe_read_kernel_again);
            STAGE.store(5, Ordering::SeqCst);
            resume(f)
        }
        4 => failed(12),
        // Même lecture après une sortie par `iretq` (la première suivait
        // `sysretq`) : les deux sorties chargent la vue utilisateur.
        5 if f.vector == u64::from(PAGE_FAULT)
            && hardware
            && f.error_code & (PF_PRESENT | PF_USER) == kernel_read_code()
            && f.rip == user_address(&raw const basalte_user_probe_read_kernel_again) =>
        {
            f.rip = TOP_SYSCALL;
            STAGE.store(6, Ordering::SeqCst);
            resume(f)
        }
        5 => failed(6),
        // `syscall` à `USER_TOP - 2` : `rip` rendu = `USER_TOP`, hors de la
        // sortie par `sysretq` ; reprise par `iretq`, sans panique.
        6 if f.vector == SYSCALL_VECTOR && f.rip == basalte_uspace::USER_TOP && f.rcx == f.rip => {
            STAGE.store(7, Ordering::SeqCst);
            resume(f)
        }
        6 => failed(10),
        // L'exécution à `USER_TOP` (jamais projetable) : faute de page de
        // l'anneau 3, sur l'instruction elle-même.
        7 if f.vector == u64::from(PAGE_FAULT)
            && hardware
            && f.error_code & PF_USER != 0
            && f.rip == basalte_uspace::USER_TOP =>
        {
            f.rip = user_address(&raw const basalte_user_probe_spin);
            STAGE.store(SPIN_STAGE, Ordering::SeqCst);
            resume(f)
        }
        7 => failed(11),
        _ => failed(0),
    }
}

/// Premier `syscall` : cadre, copies, SMAP.
fn first_call(f: &mut TrapFrame) -> ! {
    let after = user_address(&raw const basalte_user_probe_after_a);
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
    if usercopy::read_user_u64(f.rsp, &mut usercopy::no_pager) != Ok(STACK_WORD) {
        failed(2);
    }
    if usercopy::read_without_stac(f.rsp).is_some() {
        failed(3);
    }
    if usercopy::read_user_u64(STACK_VA - 4096, &mut usercopy::no_pager) != Err(Error::BadAddress) {
        failed(4);
    }
    if usercopy::read_user_u64(PHYS_OFFSET, &mut usercopy::no_pager) != Err(Error::BadAddress)
        || usercopy::read_user_u64(basalte_uspace::USER_TOP - 4, &mut usercopy::no_pager)
            != Err(Error::BadAddress)
    {
        failed(9);
    }
    f.rax = RESULT_A;
    f.rdi = RESULT_B;
    STAGE.store(1, Ordering::SeqCst);
    resume(f)
}

/// Second `syscall` : valeurs rendues, mot dépilé, registres préservés
/// par `sysretq`.
fn second_call(f: &mut TrapFrame) -> ! {
    let ok = f.vector == SYSCALL_VECTOR
        && f.rax == CALL_B
        && f.r8 == RESULT_A
        && f.r9 == RESULT_B
        && f.r10 == STACK_WORD
        && [f.rsi, f.rdx] == [0x2222, 0x3333]
        && [f.rbx, f.rbp, f.r12, f.r13, f.r14, f.r15]
            == [0x7777, 0x8888, 0x9999, 0xAAAA, 0xBBBB, 0xCCCC]
        && f.rsp == STACK_TOP;
    if !ok {
        failed(5);
    }
    // Une page du noyau, présente dans la moitié haute de chaque espace.
    f.rdi = FRAME.0.get() as u64;
    STAGE.store(2, Ordering::SeqCst);
    resume(f)
}
