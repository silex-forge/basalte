//! Entrée et sortie du noyau (jalon 1.5) : les 256 points d'entrée des
//! vecteurs, le point d'entrée de `syscall` et les deux chemins de sortie
//! vers l'anneau 3 (`sysretq`, `iretq`), seuls dans la section
//! `.entry.text` ; zone d'entrée du cœur (paramètres d'entrée, bloc
//! d'entrée sous `GS`, pile d'entrée désignée par `TSS.RSP0`) ; MSR de
//! `syscall`.
//!
//! **Un seul chemin pour les deux modes.** Une interruption ou une
//! exception venue de l'anneau 3 empile son cadre sur la pile d'entrée
//! (`RSP0`, fixe) ; le point d'entrée commun fait `clac`, `swapgs`,
//! `lfence`, bascule `CR3` vers la vue du noyau si les tables sont isolées,
//! recopie les 8 mots du cadre (vecteur, code d'erreur, cadre matériel, et
//! `rax` qui lui a servi de registre de travail) à la fin de la
//! `TrapFrame` du fil courant (pointeur `FRAME_END` du bloc d'entrée), y
//! pousse les autres registres, applique les protections d'entrée, puis
//! passe sur la pile du cœur. `syscall` fait de même sans recopie : il
//! range directement un cadre synthétique (`rcx` comme `rip`, `r11` comme
//! `rflags`). Venue de l'anneau 0 (repos, autotests, copies vers ou depuis
//! l'espace utilisateur), une trappe reste sur la pile courante comme au
//! jalon 1.3. Les vecteurs à pile de secours (NMI, double faute, erreur
//! machine) ont leur propre chemin, qui n'emploie jamais `GS`.
//!
//! **Sortie** (`silex_exit_to_user`, `rdi` = cadre du fil élu) : par
//! `sysretq` si le cadre vient de `syscall` et que son `rip` est sous
//! `USER_TOP` (donc canonique : `SYSRET` lèverait `#GP` à l'anneau 0, pile
//! utilisateur déjà chargée, SDM vol. 2B), `rflags` assaini ; sinon par
//! `iretq`, cadre recopié sur la pile d'entrée. `verw` (si demandé) est la
//! dernière instruction avant le retour.
//!
//! Registres et MSR : `IA32_STAR` 0xC000_0081, `IA32_LSTAR` 0xC000_0082,
//! `IA32_FMASK` 0xC000_0084, `IA32_GS_BASE` 0xC000_0101,
//! `IA32_KERNEL_GS_BASE` 0xC000_0102, `EFER.SCE` bit 0 (Linux,
//! `msr-index.h` ; SDM vol. 2B, `SYSCALL`, `SYSRET`, `SWAPGS`).

use core::arch::global_asm;

use silex_boot_info::KERNEL_STACK_TOP;
use silex_trap::{
    ERROR_CODE_VECTORS, KERNEL_CODE_SELECTOR, SYSRET_BASE_SELECTOR, TrapFrame, USER_CODE_SELECTOR,
    USER_DATA_SELECTOR,
};
use silex_uspace::USER_TOP;

use crate::layout::{ENTRY_PARAMS, entry_page};
use crate::{cpu, frames, vmm};

/// Numéro de « vecteur » d'un cadre rangé par `syscall` (hors des 256
/// vrais vecteurs) : il décide de la sortie par `sysretq`.
pub const SYSCALL_VECTOR: u64 = 256;

// Bloc d'entrée du cœur, au début de sa page d'entrée, désigné par `GS`
// dans le noyau. Décalages en octets.
/// `rsp` utilisateur sauvé par `syscall`, et rendu par `sysretq`.
const B_USER_RSP: u64 = 0;
/// Fin (exclue) de la `TrapFrame` du fil courant.
const B_FRAME_END: u64 = 8;
/// `CR3` de la vue du noyau à charger à l'entrée (tables isolées).
const B_KERNEL_CR3: u64 = 16;
/// `CR3` de la vue utilisateur à charger à la sortie (tables isolées).
const B_USER_CR3: u64 = 24;
/// Sommet de la pile du cœur.
pub const B_KERNEL_STACK: u64 = 32;
/// Registre de travail de la sortie par `sysretq`.
const B_SCRATCH: u64 = 40;
/// Sommet de la pile d'entrée (`TSS.RSP0`).
const B_ENTRY_TOP: u64 = 48;
/// Taille du bloc ; la pile d'entrée occupe le reste de la page.
const BLOCK_SIZE: u64 = 64;

// Paramètres d'entrée (page `ENTRY_PARAMS`, en lecture seule dans les deux
// vues une fois écrite). Mots de 8 octets.
/// Tables du noyau isolées : bascule de `CR3` à chaque passage.
const P_KPTI: u64 = 0;
/// `verw` avant chaque retour vers l'anneau 3.
const P_VERW: u64 = 8;
/// `SPEC_CTRL` écrit à chaque entrée depuis l'anneau 3 et à chaque sortie
/// (IBRS classique).
const P_IBRS: u64 = 16;
/// IBPB à chaque entrée depuis l'anneau 3.
const P_IBPB_ENTRY: u64 = 24;
/// Purge de l'historique des branches à l'entrée de `syscall`.
const P_BHB: u64 = 32;
/// Valeur de `SPEC_CTRL` à l'entrée, puis à la sortie.
const P_SPEC_ENTRY: u64 = 40;
const P_SPEC_EXIT: u64 = 48;
/// Masque `NOFLUSH` de `CR3` (bit 63 avec PCID, 0 sans).
const P_NOFLUSH: u64 = 56;
/// Mot de sélecteur lu par `verw` (données du noyau).
const P_VERW_SELECTOR: u64 = 64;

/// MSR `IA32_SPEC_CTRL` et `IA32_PRED_CMD`.
const MSR_SPEC_CTRL: u32 = 0x48;
const MSR_PRED_CMD: u32 = 0x49;
const MSR_EFER: u32 = 0xC000_0080;
const MSR_STAR: u32 = 0xC000_0081;
const MSR_LSTAR: u32 = 0xC000_0082;
const MSR_FMASK: u32 = 0xC000_0084;
const MSR_GS_BASE: u32 = 0xC000_0101;
const MSR_KERNEL_GS_BASE: u32 = 0xC000_0102;
/// `EFER.SCE` : `syscall` et `sysret` permis.
const EFER_SCE: u64 = 1 << 0;
/// `RFLAGS` effacés par `syscall` : `TF`, `IF`, `DF`, `NT`, `AC`.
const FMASK: u64 = 0x4_4700;
/// `RFLAGS` gardés au retour : drapeaux arithmétiques, `TF`, `DF`, `AC`,
/// `ID` ; `IF` et le bit 1 toujours levés ; `IOPL`, `NT`, `RF`, `VM` à 0.
pub const RFLAGS_KEPT: u64 = 0x24_0DD5;
pub const RFLAGS_FORCED: u64 = 0x202;

/// `rflags` sûr pour un retour vers l'anneau 3.
pub const fn user_rflags(saved: u64) -> u64 {
    saved & RFLAGS_KEPT | RFLAGS_FORCED
}

const _: () = assert!(size_of::<TrapFrame>() == 176);

// Points d'entrée des 256 vecteurs (16 octets chacun : une page), le
// chemin commun, celui des piles de secours, l'entrée de `syscall` et les
// sorties. Tout est dans `.entry.text`.
global_asm!(
    ".pushsection .entry.text,\"ax\",@progbits",
    ".p2align 12",
    ".macro silex_trap_entry hi, lo",
    ".p2align 4",
    "silex_trap_entry_\\hi\\()_\\lo:",
    ".if ((\\hi*16+\\lo) == {e0}) || ((\\hi*16+\\lo) == {e1}) || ((\\hi*16+\\lo) == {e2}) || ((\\hi*16+\\lo) == {e3}) || ((\\hi*16+\\lo) == {e4}) || ((\\hi*16+\\lo) == {e5}) || ((\\hi*16+\\lo) == {e6}) || ((\\hi*16+\\lo) == {e7}) || ((\\hi*16+\\lo) == {e8}) || ((\\hi*16+\\lo) == {e9})",
    ".else",
    "push 0",
    ".endif",
    "push (\\hi*16+\\lo)",
    ".if ((\\hi*16+\\lo) == 2) || ((\\hi*16+\\lo) == 8) || ((\\hi*16+\\lo) == 18)",
    "jmp silex_trap_ist",
    ".else",
    "jmp silex_trap_common",
    ".endif",
    ".endm",
    ".irp hi, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
    ".irp lo, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
    "silex_trap_entry \\hi, \\lo",
    ".endr",
    ".endr",
    // Chemin commun. Pile : vecteur, code d'erreur, puis le cadre du
    // processeur (`rip`, `cs`, `rflags`, `rsp`, `ss`) ; `cs` à `rsp + 24`.
    ".p2align 4",
    "silex_trap_common:",
    // `AC` effacé dans les deux cas : venue de l'anneau 3, l'utilisateur a
    // pu le lever (SMAP serait coupé dans le noyau) ; venue de l'anneau 0,
    // une copie vers l'espace utilisateur a pu être interrompue (`iretq`
    // rétablit `AC` avec `rflags`).
    "clac",
    // Le sélecteur exact, pas ses deux bits bas : si un périphérique
    // envoyait une interruption sur un vecteur d'exception à code
    // d'erreur, `rsp + 24` serait `rflags`, dont le bit 5 est toujours
    // nul, jamais 0x23 ; le chemin de l'anneau 0 panique alors en le
    // nommant.
    "cmp word ptr [rsp + 24], {user_cs}",
    "je 2f",
    // Venue de l'anneau 0 : pile courante, comme au jalon 1.3. `lfence` :
    // aucune lecture sous `GS` ne part en avance sur une prédiction
    // fausse du test ci-dessus (variante « swapgs » de Spectre v1).
    "lfence",
    "push rax",
    "push rbx",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push rbp",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov rdi, rsp",
    "cld",
    "call {kernel_trap}",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    "pop rax",
    "add rsp, 16",
    "iretq",
    // Venue de l'anneau 3 : pile d'entrée.
    "2:",
    "swapgs",
    "lfence",
    "push rax",
    "cmp qword ptr [{params} + {p_kpti}], 0",
    "je 3f",
    "mov rax, qword ptr gs:[{b_kernel_cr3}]",
    "mov cr3, rax",
    "3:",
    // `rax` désigne `rax` sauvé : au-dessus, vecteur, code d'erreur, `rip`,
    // `cs`, `rflags`, `rsp`, `ss`.
    "mov rax, rsp",
    "mov rsp, qword ptr gs:[{b_frame_end}]",
    "push qword ptr [rax + 56]",
    "push qword ptr [rax + 48]",
    "push qword ptr [rax + 40]",
    "push qword ptr [rax + 32]",
    "push qword ptr [rax + 24]",
    "push qword ptr [rax + 16]",
    "push qword ptr [rax + 8]",
    "push qword ptr [rax]",
    "push rbx",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push rbp",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "jmp silex_user_entered",
    // Entrée de `syscall` : `rcx` = `rip` de retour, `r11` = `rflags`,
    // interruptions masquées et `AC` effacé par `IA32_FMASK`. Entre
    // `syscall` et la bascule, seules des pages de la zone d'entrée sont
    // touchées : aucune faute possible.
    ".p2align 4",
    ".globl silex_syscall_entry",
    "silex_syscall_entry:",
    "swapgs",
    "mov qword ptr gs:[{b_user_rsp}], rsp",
    "cmp qword ptr [{params} + {p_kpti}], 0",
    "je 4f",
    "mov rsp, qword ptr gs:[{b_kernel_cr3}]",
    "mov cr3, rsp",
    "4:",
    "mov rsp, qword ptr gs:[{b_frame_end}]",
    "push {user_ss}",
    "push qword ptr gs:[{b_user_rsp}]",
    "push r11",
    "push {user_cs}",
    "push rcx",
    "push 0",
    "push {syscall_vector}",
    "push rax",
    "push rbx",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push rbp",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov rdi, rsp",
    "mov rsp, qword ptr gs:[{b_kernel_stack}]",
    // Purge de l'historique des branches (Intel, « Branch History
    // Injection » ; séquence `clear_bhb_loop` de Linux,
    // `arch/x86/entry/entry_64.S`), avant tout branchement indirect.
    "cmp qword ptr [{params} + {p_bhb}], 0",
    "je 5f",
    "mov ecx, 5",
    "call 7f",
    "jmp 9f",
    ".p2align 6",
    "7:",
    "call 8f",
    "ret",
    ".p2align 6",
    "8:",
    "mov eax, 5",
    "6:",
    "jmp 10f",
    "nop",
    "10:",
    "sub eax, 1",
    "jnz 6b",
    "sub ecx, 1",
    "jnz 7b",
    "ret",
    "9:",
    "lfence",
    "5:",
    "jmp silex_user_frame_saved",
    // Suite commune : cadre complet, `rsp` à son début.
    ".p2align 4",
    "silex_user_entered:",
    "mov rdi, rsp",
    "mov rsp, qword ptr gs:[{b_kernel_stack}]",
    "silex_user_frame_saved:",
    // IBRS classique, puis IBPB à chaque entrée (Retbleed, SRSO d'AMD),
    // avant le premier branchement indirect du noyau.
    "cmp qword ptr [{params} + {p_ibrs}], 0",
    "je 11f",
    "mov ecx, {msr_spec_ctrl}",
    "mov eax, dword ptr [{params} + {p_spec_entry}]",
    "xor edx, edx",
    "wrmsr",
    "11:",
    "cmp qword ptr [{params} + {p_ibpb_entry}], 0",
    "je 12f",
    "mov ecx, {msr_pred_cmd}",
    "mov eax, 1",
    "xor edx, edx",
    "wrmsr",
    "12:",
    "cld",
    "call {user_trap}",
    "ud2",
    // Sortie vers l'anneau 3 : `rdi` = début de la `TrapFrame` du fil.
    ".p2align 4",
    ".globl silex_exit_to_user",
    "silex_exit_to_user:",
    "cmp qword ptr [{params} + {p_ibrs}], 0",
    "je 13f",
    "mov ecx, {msr_spec_ctrl}",
    "mov eax, dword ptr [{params} + {p_spec_exit}]",
    "xor edx, edx",
    "wrmsr",
    "13:",
    "mov rsp, rdi",
    "cmp qword ptr [rsp + 120], {syscall_vector}",
    "jne 14f",
    "mov rcx, qword ptr [rsp + 136]",
    "mov r11, {user_top}",
    "cmp rcx, r11",
    "jae 14f",
    // `sysretq` : tout sauf `rcx`, `r11` et `rax` rétabli depuis le cadre.
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "add rsp, 8",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "add rsp, 8",
    "pop rbx",
    // `rsp` désigne `rax` ; `rip` à +24, `rflags` à +40, `rsp` à +48.
    "mov rcx, qword ptr [rsp + 24]",
    "mov r11, qword ptr [rsp + 40]",
    "and r11, {rflags_kept}",
    "or r11, {rflags_forced}",
    "mov rax, qword ptr [rsp + 48]",
    "mov qword ptr gs:[{b_user_rsp}], rax",
    "mov rax, qword ptr [rsp]",
    "mov qword ptr gs:[{b_scratch}], rax",
    "cmp qword ptr [{params} + {p_kpti}], 0",
    "je 15f",
    "mov rax, qword ptr gs:[{b_user_cr3}]",
    "mov cr3, rax",
    "15:",
    "mov rax, qword ptr gs:[{b_scratch}]",
    "mov rsp, qword ptr gs:[{b_user_rsp}]",
    "swapgs",
    "cmp qword ptr [{params} + {p_verw}], 0",
    "je 16f",
    "verw word ptr [{params} + {p_verw_selector}]",
    "16:",
    "sysretq",
    // `iretq` : registres rétablis, puis le cadre matériel et `rax`
    // recopiés sur la pile d'entrée, seule pile de la vue utilisateur.
    "14:",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    // `cs` et `ss` toujours ceux de l'anneau 3, `rflags` assaini : un
    // cadre écrit par le noyau ne peut ni reprendre à l'anneau 0 ni lever
    // `IOPL`.
    "mov rax, rsp",
    "mov rsp, qword ptr gs:[{b_entry_top}]",
    "push {user_ss}",
    "push qword ptr [rax + 48]",
    "mov rcx, qword ptr [rax + 40]",
    "and rcx, {rflags_kept}",
    "or rcx, {rflags_forced}",
    "push rcx",
    "push {user_cs}",
    "push qword ptr [rax + 24]",
    "mov rcx, qword ptr [rax - 16]",
    "push qword ptr [rax]",
    "cmp qword ptr [{params} + {p_kpti}], 0",
    "je 17f",
    "mov rax, qword ptr gs:[{b_user_cr3}]",
    "mov cr3, rax",
    "17:",
    "pop rax",
    "swapgs",
    "cmp qword ptr [{params} + {p_verw}], 0",
    "je 18f",
    "verw word ptr [{params} + {p_verw_selector}]",
    "18:",
    "iretq",
    // Piles de secours (NMI, double faute, erreur machine) : jamais `GS` ;
    // `CR3` lu et gardé, bascule vers la vue du noyau si le bit 12 est
    // levé (vue utilisateur = vue du noyau + 0x1000), rétabli à la sortie.
    ".p2align 4",
    "silex_trap_ist:",
    "push rax",
    "push rbx",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push rbp",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov rax, cr3",
    "push rax",
    "sub rsp, 8",
    "cmp qword ptr [{params} + {p_kpti}], 0",
    "je 19f",
    "test rax, 0x1000",
    "jz 19f",
    "and rax, {view_clear}",
    "or rax, qword ptr [{params} + {p_noflush}]",
    "mov cr3, rax",
    "19:",
    "lea rdi, [rsp + 16]",
    "cld",
    "call {ist_trap}",
    "add rsp, 8",
    "pop rax",
    "cmp qword ptr [{params} + {p_kpti}], 0",
    "je 20f",
    "test rax, 0x1000",
    "jz 20f",
    "or rax, qword ptr [{params} + {p_noflush}]",
    "mov cr3, rax",
    "20:",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    "pop rax",
    "add rsp, 16",
    "test byte ptr [rsp + 8], 3",
    "jz 21f",
    "cmp qword ptr [{params} + {p_verw}], 0",
    "je 21f",
    "verw word ptr [{params} + {p_verw_selector}]",
    "21:",
    "iretq",
    ".popsection",
    ".pushsection .rodata.silex_trap,\"a\",@progbits",
    ".p2align 3",
    ".globl silex_trap_entries",
    ".hidden silex_trap_entries",
    "silex_trap_entries:",
    ".irp hi, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
    ".irp lo, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
    ".quad silex_trap_entry_\\hi\\()_\\lo",
    ".endr",
    ".endr",
    ".popsection",
    e0 = const ERROR_CODE_VECTORS[0],
    e1 = const ERROR_CODE_VECTORS[1],
    e2 = const ERROR_CODE_VECTORS[2],
    e3 = const ERROR_CODE_VECTORS[3],
    e4 = const ERROR_CODE_VECTORS[4],
    e5 = const ERROR_CODE_VECTORS[5],
    e6 = const ERROR_CODE_VECTORS[6],
    e7 = const ERROR_CODE_VECTORS[7],
    e8 = const ERROR_CODE_VECTORS[8],
    e9 = const ERROR_CODE_VECTORS[9],
    kernel_trap = sym crate::trap::kernel_trap,
    user_trap = sym user_trap,
    ist_trap = sym crate::trap::ist_trap,
    params = const ENTRY_PARAMS as i64,
    p_kpti = const P_KPTI,
    p_verw = const P_VERW,
    p_ibrs = const P_IBRS,
    p_ibpb_entry = const P_IBPB_ENTRY,
    p_bhb = const P_BHB,
    p_spec_entry = const P_SPEC_ENTRY,
    p_spec_exit = const P_SPEC_EXIT,
    p_noflush = const P_NOFLUSH,
    p_verw_selector = const P_VERW_SELECTOR,
    b_user_rsp = const B_USER_RSP,
    b_frame_end = const B_FRAME_END,
    b_kernel_cr3 = const B_KERNEL_CR3,
    b_user_cr3 = const B_USER_CR3,
    b_kernel_stack = const B_KERNEL_STACK,
    b_scratch = const B_SCRATCH,
    b_entry_top = const B_ENTRY_TOP,
    user_ss = const USER_DATA_SELECTOR | 3,
    user_cs = const USER_CODE_SELECTOR | 3,
    syscall_vector = const SYSCALL_VECTOR,
    user_top = const USER_TOP,
    rflags_kept = const RFLAGS_KEPT,
    rflags_forced = const RFLAGS_FORCED,
    view_clear = const !0x1800i64,
    msr_spec_ctrl = const MSR_SPEC_CTRL,
    msr_pred_cmd = const MSR_PRED_CMD,
);
const _: () = assert!(ERROR_CODE_VECTORS.len() == 10);

unsafe extern "C" {
    /// Adresses des points d'entrée, par vecteur (`.rodata`).
    static silex_trap_entries: [u64; 256];
    fn silex_syscall_entry();
    fn silex_exit_to_user(frame: *mut TrapFrame) -> !;
}

/// Adresse du point d'entrée du vecteur `vector`.
pub fn vector_entry(vector: usize) -> u64 {
    // SAFETY: `silex_trap_entries` est une table de 256 mots en lecture
    // seule, écrite par l'assembleur ci-dessus et jamais modifiée ;
    // l'indexation est bornée (panique au-delà de 255).
    unsafe { silex_trap_entries[vector] }
}

/// Fonction Rust d'une entrée depuis l'anneau 3 : `frame` est la
/// `TrapFrame` du fil courant, complète ; pile du cœur. Ne revient
/// jamais : le chemin finit par [`exit_to_user`].
extern "sysv64" fn user_trap(frame: *mut TrapFrame) -> ! {
    crate::dispatch::user_entry(frame)
}

/// Reprend en mode utilisateur le fil dont la `TrapFrame` commence à
/// `frame`, après avoir fait de cette `TrapFrame` celle que la prochaine
/// entrée remplira.
///
/// # Safety
///
/// `frame` désigne une `TrapFrame` vivante, dans la projection physique
/// ou dans les données du noyau, dont `cs` et `ss` sont les sélecteurs
/// utilisateur (niveau 3) et `rip` une adresse utilisateur ; l'espace
/// d'adressage du fil est chargé (vue du noyau) et `CR3` de sa vue
/// utilisateur est écrit dans le bloc d'entrée (tables isolées) ;
/// interruptions masquées.
pub unsafe fn exit_to_user(frame: *mut TrapFrame) -> ! {
    // SAFETY: contrat de la fonction : `frame` désigne une `TrapFrame`
    // vivante.
    let rip = unsafe { (*frame).rip };
    // `iretq` vers un `rip` non canonique lèverait `#GP` à l'anneau 0,
    // `GS` et `CR3` déjà ceux de l'utilisateur : refusé avant.
    if rip >= USER_TOP {
        panic!("entry: return to {rip:#x}, outside the user space");
    }
    set_frame(frame);
    // SAFETY: contrat ci-dessus ; le chemin de sortie ne lit que le
    // cadre, le bloc d'entrée et les paramètres d'entrée.
    unsafe { silex_exit_to_user(frame) }
}

/// Fait de `frame` la `TrapFrame` que remplira la prochaine entrée.
pub fn set_frame(frame: *mut TrapFrame) {
    block_write(B_FRAME_END, frame as u64 + size_of::<TrapFrame>() as u64);
}

/// Sommet de la pile du cœur sur lequel passe chaque entrée ; rendu
/// l'ancien.
pub fn set_kernel_stack(top: u64) -> u64 {
    let old = block_read(B_KERNEL_STACK);
    block_write(B_KERNEL_STACK, top);
    old
}

/// Sommet de la pile du cœur sur lequel passe chaque entrée.
pub fn kernel_stack() -> u64 {
    block_read(B_KERNEL_STACK)
}

fn block_write(offset: u64, value: u64) {
    // SAFETY: la page d'entrée du cœur 0 est projetée inscriptible dès
    // `init` (appelé avant toute entrée), et ce mot du bloc n'est lu que
    // par les chemins d'entrée et de sortie, qui ne s'exécutent pas pendant
    // l'écriture (un seul cœur, interruptions masquées dans le noyau).
    unsafe { core::ptr::write_volatile((entry_page(0) + offset) as *mut u64, value) }
}

fn block_read(offset: u64) -> u64 {
    // SAFETY: comme `block_write`, en lecture.
    unsafe { core::ptr::read_volatile((entry_page(0) + offset) as *const u64) }
}

/// Valeurs de la page des paramètres d'entrée.
#[derive(Clone, Copy, Default)]
pub struct Params {
    pub kpti: bool,
    pub verw: bool,
    pub ibrs: bool,
    pub ibpb_entry: bool,
    pub bhb: bool,
    pub spec_entry: u64,
    pub spec_exit: u64,
    pub noflush: u64,
}

/// Prépare la zone d'entrée du cœur 0 et `syscall` : page des paramètres
/// d'entrée (écrite par `params`, puis en lecture seule), page d'entrée
/// (bloc sous `GS`, pile d'entrée), `TSS.RSP0`, `GS`, MSR de `syscall`.
/// Après l'allocateur de trames et les piles de secours ; un cœur,
/// interruptions masquées.
pub fn init(params: &Params) {
    let params_frame = frames::alloc_zeroed(0).unwrap_or_else(|| panic!("entry: no frame"));
    let alias = silex_boot_info::PHYS_OFFSET + params_frame.as_u64();
    let words = [
        (P_KPTI, u64::from(params.kpti)),
        (P_VERW, u64::from(params.verw)),
        (P_IBRS, u64::from(params.ibrs)),
        (P_IBPB_ENTRY, u64::from(params.ibpb_entry)),
        (P_BHB, u64::from(params.bhb)),
        (P_SPEC_ENTRY, params.spec_entry),
        (P_SPEC_EXIT, params.spec_exit),
        (P_NOFLUSH, params.noflush),
        (P_VERW_SELECTOR, u64::from(silex_trap::KERNEL_DATA_SELECTOR)),
    ];
    for (offset, value) in words {
        // SAFETY: trame prise ci-dessus, projetée inscriptible à `alias`
        // (projection physique de la mémoire vive), à personne d'autre.
        unsafe { core::ptr::write_volatile((alias + offset) as *mut u64, value) };
    }
    map(ENTRY_PARAMS, params_frame.as_u64(), false);
    let page = frames::alloc_zeroed(0).unwrap_or_else(|| panic!("entry: no frame"));
    let base = entry_page(0);
    map(base, page.as_u64(), true);
    let top = base + silex_arch::PAGE_SIZE;
    block_write(B_ENTRY_TOP, top);
    block_write(B_KERNEL_STACK, KERNEL_STACK_TOP);
    const _: () = assert!(BLOCK_SIZE <= 128);
    crate::trap::set_rsp0(top);
    let star = u64::from(KERNEL_CODE_SELECTOR) << 32 | u64::from(SYSRET_BASE_SELECTOR) << 48;
    // SAFETY: MSR architecturaux de tout processeur 64 bits (SDM vol. 4,
    // tableau 2-2) ; `LSTAR` désigne le point d'entrée de `syscall`, dans
    // le texte du noyau ; `STAR` les sélecteurs de la GDT chargée (code
    // du noyau 0x08, données 0x10 ; `SYSRET` : données 0x18|3, code
    // 0x20|3) ; `GS_BASE` la page d'entrée projetée ci-dessus ;
    // `KERNEL_GS_BASE` 0, le `GS` utilisateur. Interruptions masquées.
    unsafe {
        cpu::wrmsr(MSR_STAR, star);
        cpu::wrmsr(MSR_LSTAR, silex_syscall_entry as *const () as u64);
        cpu::wrmsr(MSR_FMASK, FMASK);
        cpu::wrmsr(MSR_GS_BASE, base);
        cpu::wrmsr(MSR_KERNEL_GS_BASE, 0);
        cpu::wrmsr(MSR_EFER, cpu::rdmsr(MSR_EFER) | EFER_SCE);
    }
}

/// Projette la page `virt` du noyau sur `frame`, non exécutable.
fn map(virt: u64, frame: u64, writable: bool) {
    let flags = silex_paging::PageFlags {
        writable,
        ..vmm::KERNEL_DATA
    };
    let virt = silex_paging::VirtAddr::new(virt).unwrap_or_else(|_| panic!("entry: bad address"));
    vmm::map(virt, silex_paging::PhysAddr::new(frame), flags)
        .unwrap_or_else(|e| panic!("entry: cannot map {:#x}: {e}", virt.as_u64()));
}
