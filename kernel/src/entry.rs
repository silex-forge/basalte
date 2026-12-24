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
//! **Sortie** (`basalte_exit_to_user`, `rdi` = cadre du fil élu) : par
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

use basalte_trap::{ERROR_CODE_VECTORS, TrapFrame, USER_CODE_SELECTOR, USER_DATA_SELECTOR};
use basalte_uspace::USER_TOP;

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_arch::PAGE_SIZE;
use basalte_boot_info::PHYS_OFFSET;
use basalte_paging::{PageFlags, PhysAddr, VirtAddr};
use basalte_uspace::ViewRegion;

use crate::layout::{
    ENTRY_IDT, ENTRY_PARAMS, IST_REGION_BASE, IST_STRIDE, IST_VIEW_PAGES, cpu_entry, entry_page,
    nmi_stack_top,
};
use crate::pcid::NOFLUSH;
use crate::{cpu, features, frames, takeover, trap, vmm};

/// Numéro de « vecteur » d'un cadre rangé par `syscall`
/// ([`basalte_trap::SYSCALL_VECTOR`]).
pub use basalte_trap::SYSCALL_VECTOR;

// Bloc d'entrée du cœur, à la fin de sa page d'entrée, désigné par `GS`
// dans le noyau ; la pile d'entrée descend du bloc vers le début de la
// page, sous lequel la page de la GDT et du TSS est en lecture seule : une
// récursion sur la pile d'entrée faute (puis double faute, pile de
// secours) au lieu d'écraser le bloc (relecture du jalon 1.5, mineur 2).
// Décalages en octets.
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
/// Indice logique du cœur, écrit une seule fois.
const B_CPU: u64 = 56;
/// Taille du bloc ; la pile d'entrée occupe le reste de la page.
const BLOCK_SIZE: u64 = 64;
const _: () = assert!(BLOCK_SIZE.is_multiple_of(16) && B_CPU + 8 <= BLOCK_SIZE);

/// Bloc d'entrée du cœur `cpu` (base de `GS` dans le noyau, sommet de sa
/// pile d'entrée) : les `BLOCK_SIZE` derniers octets de sa page d'entrée.
const fn block_base(cpu: u64) -> u64 {
    entry_page(cpu) + PAGE_SIZE - BLOCK_SIZE
}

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

/// Fin (exclue) de la moitié basse canonique (adresses sur 48 bits, SDM
/// vol. 1, 3.3.7.1).
const CANONICAL_USER_END: u64 = 1 << 47;
const _: () = assert!(USER_TOP < CANONICAL_USER_END);

// Points d'entrée des 256 vecteurs (16 octets chacun : une page), le
// chemin commun, celui des piles de secours, l'entrée de `syscall` et les
// sorties. Tout est dans `.entry.text`.
global_asm!(
    ".pushsection .entry.text,\"ax\",@progbits",
    ".p2align 12",
    // Effacement des registres généraux, `rdi` (le cadre) et `rsp` exceptés :
    // aucune valeur choisie par l'utilisateur ne reste vivante pendant le
    // gestionnaire, où un gadget spéculatif pourrait s'en servir (Linux,
    // `PUSH_AND_CLEAR_REGS`).
    ".macro basalte_scrub",
    "xor eax, eax",
    "xor ebx, ebx",
    "xor ecx, ecx",
    "xor edx, edx",
    "xor esi, esi",
    "xor ebp, ebp",
    "xor r8d, r8d",
    "xor r9d, r9d",
    "xor r10d, r10d",
    "xor r11d, r11d",
    "xor r12d, r12d",
    "xor r13d, r13d",
    "xor r14d, r14d",
    "xor r15d, r15d",
    ".endm",
    // Noyau de développement (`debug-syscalls`) : les mêmes registres sont
    // nuls à l'appel du gestionnaire, et `AC` effacé (SMAP en vigueur),
    // sinon panique.
    ".macro basalte_scrub_check",
    ".if {entry_checks}",
    "or rax, rbx",
    "or rax, rcx",
    "or rax, rdx",
    "or rax, rsi",
    "or rax, rbp",
    "or rax, r8",
    "or rax, r9",
    "or rax, r10",
    "or rax, r11",
    "or rax, r12",
    "or rax, r13",
    "or rax, r14",
    "or rax, r15",
    "jnz basalte_entry_dirty",
    "pushfq",
    "pop rax",
    "test eax, {rflags_ac}",
    "jnz basalte_entry_ac",
    "xor eax, eax",
    ".endif",
    ".endm",
    // Purge de l'historique des branches (Intel, « Branch History
    // Injection » ; séquence `clear_bhb_loop` de Linux,
    // `arch/x86/entry/entry_64.S`, 5 × 5 dans sa version actuelle) ;
    // laisse `eax` et `ecx` nuls. Toute entrée depuis l'anneau 3 : chemin
    // commun et piles de secours (re-relecture du jalon 1.5, N2).
    ".macro basalte_clear_bhb",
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
    ".endm",
    ".macro basalte_trap_entry hi, lo",
    ".p2align 4",
    "basalte_trap_entry_\\hi\\()_\\lo:",
    ".if ((\\hi*16+\\lo) == {e0}) || ((\\hi*16+\\lo) == {e1}) || ((\\hi*16+\\lo) == {e2}) || ((\\hi*16+\\lo) == {e3}) || ((\\hi*16+\\lo) == {e4}) || ((\\hi*16+\\lo) == {e5}) || ((\\hi*16+\\lo) == {e6}) || ((\\hi*16+\\lo) == {e7}) || ((\\hi*16+\\lo) == {e8}) || ((\\hi*16+\\lo) == {e9})",
    // Vecteur d'exception à code d'erreur que l'APIC peut livrer (17, 21,
    // 29, 30) : une interruption matérielle y arrive sans code (vecteur
    // étranger, relecture de 0.6.2 à 0.6.9, s1). Le processeur aligne la
    // pile sur 16 octets avant d'empiler son cadre (SDM vol. 3A,
    // 7.14.2) : 40 octets sans code (`rsp` ≡ 8), 48 avec (`rsp` ≡ 0). Le
    // code manquant est remplacé par 0, le cadre garde sa forme.
    ".if ((\\hi*16+\\lo) >= 16)",
    "test spl, 8",
    "jz 1f",
    "push 0",
    "1:",
    ".endif",
    ".else",
    "push 0",
    ".endif",
    "push (\\hi*16+\\lo)",
    ".if ((\\hi*16+\\lo) == 2) || ((\\hi*16+\\lo) == 8) || ((\\hi*16+\\lo) == 18)",
    "jmp basalte_trap_ist",
    ".else",
    "jmp basalte_trap_common",
    ".endif",
    ".endm",
    ".irp hi, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
    ".irp lo, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
    "basalte_trap_entry \\hi, \\lo",
    ".endr",
    ".endr",
    // Chemin commun. Pile : vecteur, code d'erreur, puis le cadre du
    // processeur (`rip`, `cs`, `rflags`, `rsp`, `ss`) ; `cs` à `rsp + 24`.
    ".p2align 4",
    "basalte_trap_common:",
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
    "basalte_scrub",
    "basalte_scrub_check",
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
    "jmp basalte_user_entered",
    // Entrée de `syscall` : `rcx` = `rip` de retour, `r11` = `rflags`,
    // interruptions masquées et `AC` effacé par `IA32_FMASK`. Entre
    // `syscall` et la bascule, seules des pages de la zone d'entrée sont
    // touchées : aucune faute possible.
    ".p2align 4",
    ".globl basalte_syscall_entry",
    "basalte_syscall_entry:",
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
    "basalte_scrub",
    "mov rsp, qword ptr gs:[{b_kernel_stack}]",
    "jmp basalte_user_frame_saved",
    // Suite commune : cadre complet, `rsp` à son début.
    ".p2align 4",
    "basalte_user_entered:",
    "mov rdi, rsp",
    "basalte_scrub",
    "mov rsp, qword ptr gs:[{b_kernel_stack}]",
    "basalte_user_frame_saved:",
    // IBRS classique, puis IBPB à chaque entrée (Retbleed, SRSO d'AMD),
    // puis purge de l'historique des branches, avant le premier
    // branchement indirect du noyau (ordre de Linux : `IBRS_ENTER`,
    // `UNTRAIN_RET`, `CLEAR_BRANCH_HISTORY`).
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
    // `wrmsr` (IBRS ou IBPB) a pu laisser des valeurs du noyau dans `eax`,
    // `ecx`, `edx` : remises à zéro quel que soit le verdict (re-relecture
    // du jalon 1.5, N1 : IBRS seul les laissait).
    "xor eax, eax",
    "xor ecx, ecx",
    "xor edx, edx",
    // Purge de l'historique des branches, à chaque entrée depuis
    // l'anneau 3.
    "cmp qword ptr [{params} + {p_bhb}], 0",
    "je 5f",
    "basalte_clear_bhb",
    "5:",
    "basalte_scrub_check",
    "cld",
    "call {user_trap}",
    "ud2",
    // Sortie vers l'anneau 3 : `rdi` = début de la `TrapFrame` du fil.
    ".p2align 4",
    ".globl basalte_exit_to_user",
    "basalte_exit_to_user:",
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
    // `clac` d'abord (venue de l'anneau 3 avec `AC` levé, ou d'une copie
    // vers l'espace utilisateur ; `iretq` le rétablit) ; `CR3` lu et
    // gardé, bascule vers la vue du noyau si le bit 12 est levé (vue
    // utilisateur = vue du noyau + 0x1000), rétabli à la sortie. La vue
    // utilisateur de tous les processus ne porte que la page du haut
    // (`IST_VIEW_PAGES`) : le cadre du processeur, puis `rax` et `CR3` le
    // temps de la bascule ; les autres registres et la pile du gestionnaire
    // vont dessous, jamais visibles, et la page du haut ne garde que le
    // cadre, effacé au changement d'espace (relecture de la 0.36.0, M2 :
    // une NMI reprise laissait tout l'interrompu lisible). En IBRS
    // classique, `SPEC_CTRL` lu et gardé dans le mot libre du cadre, valeur
    // d'entrée écrite, rétabli à la sortie (une NMI peut tomber dans la
    // fenêtre de sortie, valeur de sortie déjà écrite) ; si la trappe vient
    // de l'anneau 3, IBPB puis purge de l'historique des branches, selon le
    // verdict, comme le chemin commun.
    ".p2align 4",
    "basalte_trap_ist:",
    "clac",
    "push rax",
    "mov rax, cr3",
    "push rax",
    "cmp qword ptr [{params} + {p_kpti}], 0",
    "je 19f",
    "test rax, 0x1000",
    "jz 19f",
    "and rax, {view_clear}",
    "or rax, qword ptr [{params} + {p_noflush}]",
    "mov cr3, rax",
    "19:",
    // `rax` : le bas de ce qui est sur la page visible (`CR3`, `rax`,
    // vecteur, code d'erreur, cadre). Le `TrapFrame` se refait dessous.
    "mov rax, rsp",
    "sub rsp, {ist_view} - 72",
    ".irp at, 64,56,48,40,32,24,16,8",
    "push qword ptr [rax + \\at]",
    ".endr",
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
    "push qword ptr [rax]",
    "mov qword ptr [rax], 0",
    "mov qword ptr [rax + 8], 0",
    "sub rsp, 8",
    "lea rdi, [rsp + 16]",
    "cmp qword ptr [{params} + {p_ibrs}], 0",
    "je 22f",
    "mov ecx, {msr_spec_ctrl}",
    "rdmsr",
    "mov dword ptr [rsp], eax",
    "mov dword ptr [rsp + 4], edx",
    "mov eax, dword ptr [{params} + {p_spec_entry}]",
    "xor edx, edx",
    "wrmsr",
    "22:",
    "test byte ptr [rdi + {frame_cs}], 3",
    "jz 23f",
    "lfence",
    "cmp qword ptr [{params} + {p_ibpb_entry}], 0",
    "je 25f",
    "mov ecx, {msr_pred_cmd}",
    "mov eax, 1",
    "xor edx, edx",
    "wrmsr",
    "25:",
    "cmp qword ptr [{params} + {p_bhb}], 0",
    "je 23f",
    "basalte_clear_bhb",
    "23:",
    "basalte_scrub",
    "basalte_scrub_check",
    "cld",
    "call {ist_trap}",
    "cmp qword ptr [{params} + {p_ibrs}], 0",
    "je 24f",
    "mov ecx, {msr_spec_ctrl}",
    "mov eax, dword ptr [rsp]",
    "mov edx, dword ptr [rsp + 4]",
    "wrmsr",
    "24:",
    "add rsp, 8",
    // `CR3` de l'interrompu, gardé dans `rax` jusqu'à la bascule.
    "pop rax",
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
    // Le `rax` de l'interrompu repasse par la page visible, seule projetée
    // après la bascule (l'adresse se calcule après le dépilement), et en
    // est effacé aussitôt lu.
    "pop qword ptr [rsp + {ist_view} - 8]",
    "add rsp, {ist_view} - 8",
    "cmp qword ptr [{params} + {p_kpti}], 0",
    "je 20f",
    "test rax, 0x1000",
    "jz 20f",
    "or rax, qword ptr [{params} + {p_noflush}]",
    "mov cr3, rax",
    "20:",
    "pop rax",
    "mov qword ptr [rsp - 8], 0",
    "add rsp, 16",
    "test byte ptr [rsp + 8], 3",
    "jz 21f",
    "cmp qword ptr [{params} + {p_verw}], 0",
    "je 21f",
    "verw word ptr [{params} + {p_verw_selector}]",
    "21:",
    "iretq",
    "basalte_entry_dirty:",
    "call {entry_dirty}",
    "ud2",
    "basalte_entry_ac:",
    "call {entry_ac}",
    "ud2",
    ".popsection",
    ".pushsection .rodata.basalte_trap,\"a\",@progbits",
    ".p2align 3",
    ".globl basalte_trap_entries",
    ".hidden basalte_trap_entries",
    "basalte_trap_entries:",
    ".irp hi, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
    ".irp lo, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
    ".quad basalte_trap_entry_\\hi\\()_\\lo",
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
    ist_view = const IST_VIEW_PAGES * PAGE_SIZE,
    entry_checks = const ENTRY_CHECKS as u8,
    entry_dirty = sym entry_dirty,
    entry_ac = sym entry_ac,
    rflags_ac = const RFLAGS_AC,
    frame_cs = const core::mem::offset_of!(TrapFrame, cs),
);

/// Contrôles de l'entrée dans les noyaux de développement
/// (`debug-syscalls`) : registres effacés, `AC` levé nulle part.
const ENTRY_CHECKS: bool = cfg!(feature = "debug-syscalls");

/// `RFLAGS.AC` (bit 18) : levé, SMAP ne protège plus l'espace utilisateur
/// de l'anneau 0.
const RFLAGS_AC: u64 = 1 << 18;

/// `AC` encore levé à l'appel du gestionnaire (`clac` manquant).
extern "sysv64" fn entry_ac() -> ! {
    panic!("entry: AC set in the handler (SMAP off)")
}

/// Un registre général porte encore une valeur d'avant l'entrée à l'appel
/// du gestionnaire (`basalte_scrub` manquant ou incomplet).
extern "sysv64" fn entry_dirty() -> ! {
    panic!("entry: register not cleared before the handler")
}
const _: () = assert!(ERROR_CODE_VECTORS.len() == 10);

// `basalte_run_user(frame = rdi, context = rsi) -> rax` : garde les registres
// préservés, `rsp` et `rflags` du noyau dans `context`, masque les
// interruptions, fait passer les entrées sous la pile courante, et sort vers
// l'anneau 3 avec `frame`. `basalte_return_to_kernel(context = rdi, value =
// rsi)` reprend là, `rax` = `value`. Hors de `.entry.text` : n'est jamais
// exécuté sous la vue utilisateur.
global_asm!(
    ".pushsection .text.basalte_run_user,\"ax\",@progbits",
    ".p2align 4",
    ".globl basalte_run_user",
    ".hidden basalte_run_user",
    "basalte_run_user:",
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
    "jmp basalte_exit_to_user",
    ".p2align 4",
    ".globl basalte_return_to_kernel",
    ".hidden basalte_return_to_kernel",
    "basalte_return_to_kernel:",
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
    kernel_stack = const B_KERNEL_STACK,
);

unsafe extern "C" {
    /// Adresses des points d'entrée, par vecteur (`.rodata`).
    static basalte_trap_entries: [u64; 256];
    static __entry_text_start: u8;
    static __entry_text_end: u8;
    fn basalte_syscall_entry();
    fn basalte_exit_to_user(frame: *mut TrapFrame) -> !;
    fn basalte_run_user(frame: *mut TrapFrame, context: *mut [u64; 8]) -> usize;
    fn basalte_return_to_kernel(context: *mut [u64; 8], value: usize) -> !;
}

/// Adresse du point d'entrée du vecteur `vector`.
pub fn vector_entry(vector: usize) -> u64 {
    // SAFETY: `basalte_trap_entries` est une table de 256 mots en lecture
    // seule, écrite par l'assembleur ci-dessus et jamais modifiée ;
    // l'indexation est bornée (panique au-delà de 255).
    unsafe { basalte_trap_entries[vector] }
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
/// utilisateur (niveau 3) et `rip` canonique de la moitié basse ; l'espace
/// d'adressage du fil est chargé (vue du noyau) et `CR3` de sa vue
/// utilisateur est écrit dans le bloc d'entrée (tables isolées) ;
/// interruptions masquées.
pub unsafe fn exit_to_user(frame: *mut TrapFrame) -> ! {
    // SAFETY: contrat de la fonction.
    unsafe { prepare_exit(frame) };
    // SAFETY: contrat ci-dessus ; le chemin de sortie ne lit que le
    // cadre, le bloc d'entrée et les paramètres d'entrée.
    unsafe { basalte_exit_to_user(frame) }
}

/// Contrôle du `rip` de `frame`, cadre désigné pour la prochaine entrée,
/// `CR3` des deux vues.
///
/// # Safety
///
/// Comme [`exit_to_user`].
unsafe fn prepare_exit(frame: *mut TrapFrame) {
    // SAFETY: contrat de la fonction : `frame` désigne une `TrapFrame`
    // vivante.
    let rip = unsafe { (*frame).rip };
    // `iretq` vers un `rip` non canonique lèverait `#GP` à l'anneau 0,
    // `GS` et `CR3` déjà ceux de l'utilisateur : refusé avant. Un `rip`
    // venu du processeur est toujours canonique (au pire `USER_TOP`, après
    // un `syscall` dans les deux derniers octets de la dernière page
    // projetable : sortie par `iretq`, la faute arrive à l'anneau 3) ; un
    // `rip` écrit par le noyau est contrôlé par l'appel qui le fournit.
    // Seul un défaut du noyau mène donc ici.
    if rip >= CANONICAL_USER_END {
        panic!("entry: return to non-canonical {rip:#x}");
    }
    set_frame(frame);
    prepare_views();
    trace_mark!(Views);
    barrier_on_space_change();
}

/// Racine (vue du noyau) du dernier espace utilisateur vers lequel chaque
/// cœur est sorti ; 0 : aucun, ou cet espace est mort (sa racine peut
/// resservir).
static LAST_SPACE: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(0) }; basalte_smp::MAX_CPUS];
/// Changements d'espace vus à la sortie (contrôle du démarrage).
static SPACE_CHANGES: AtomicU64 = AtomicU64::new(0);
/// `IA32_PRED_CMD.IBPB` existe (`spec: … ibpb on`).
static IBPB_ON: AtomicBool = AtomicBool::new(false);

/// Sortie vers un espace utilisateur autre que le dernier (Spectre v2
/// entre processus) : IBPB s'il existe (`IA32_PRED_CMD`, MSR 0x49, bit 0),
/// puis remplissage du RSB, qu'IBPB ne garantit pas de vider (Linux,
/// `__FILL_RETURN_BUFFER`). Le repos ne compte pas : seule une sortie vers
/// l'anneau 3 passe ici.
fn barrier_on_space_change() {
    let root = takeover::active_root().as_u64();
    if LAST_SPACE[current_cpu()].swap(root, Ordering::Relaxed) == root {
        #[cfg(feature = "bench-trace")]
        crate::bench::trace::end(crate::bench::trace::Seg::Ibpb);
        return;
    }
    SPACE_CHANGES.fetch_add(1, Ordering::Relaxed);
    if IBPB_ON.load(Ordering::Relaxed) {
        // SAFETY: `IA32_PRED_CMD` annoncé (`spec.ibpb`) ; écrire le bit 0
        // ne change aucun état visible du noyau.
        unsafe { cpu::wrmsr(MSR_PRED_CMD, 1) };
    }
    trace_mark!(Ibpb);
    fill_return_buffer();
    #[cfg(feature = "bench-trace")]
    crate::bench::trace::end(crate::bench::trace::Seg::Rsb);
}

/// Remplit les 32 entrées du RSB d'adresses de retour qui mènent à `int3`
/// (règle de Linux : deux `call` par tour, seize tours, `lfence`).
fn fill_return_buffer() {
    // SAFETY: chaque `call` pousse 8 octets sous `rsp`, retirés par le
    // `add` du même tour : la pile revient à son état (pas de zone rouge
    // dans le noyau) ; les `int3` ne sont atteints que spéculativement.
    unsafe {
        core::arch::asm!(
            "mov {n:e}, 16",
            "2:",
            "call 3f",
            "int3",
            "3:",
            "call 4f",
            "int3",
            "4:",
            "add rsp, 16",
            "dec {n:e}",
            "jnz 2b",
            "lfence",
            n = out(reg) _,
        );
    }
}

/// L'espace de racine `root` meurt : une sortie vers une racine égale
/// sera un changement d'espace, sur tout cœur.
pub fn forget_space(root: u64) {
    for last in &LAST_SPACE {
        let _ = last.compare_exchange(root, 0, Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// Changements d'espace vus à la sortie depuis le démarrage.
pub fn space_changes() -> u64 {
    SPACE_CHANGES.load(Ordering::Relaxed)
}

/// Contexte du noyau gardé par [`run_user`] pendant qu'un fil
/// utilisateur tourne (registres préservés, `rsp`, `rflags`). Un seul : le
/// cœur 0 (les autres cœurs : jalon 1.8).
#[repr(C, align(16))]
struct RunContext(core::cell::UnsafeCell<[u64; 8]>);

// SAFETY: un seul cœur ; le contexte n'est écrit que par `basalte_run_user`
// et lu par `basalte_return_to_kernel`, qui s'excluent (interruptions
// masquées entre les deux, aucun `run_user` imbriqué : voir `RUNNING`).
unsafe impl Sync for RunContext {}

static RUN_CONTEXT: RunContext = RunContext(core::cell::UnsafeCell::new([0; 8]));
/// Un fil lancé par [`run_user`] tourne : [`return_to_kernel`] est permis.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Lance en mode utilisateur le fil dont la `TrapFrame` est `frame`, et
/// rend la valeur passée à [`return_to_kernel`] par une de ses entrées.
/// Les entrées passent sous la pile courante ; la pile d'entrée d'avant
/// est rétablie au retour.
///
/// # Safety
///
/// Comme [`exit_to_user`], sauf les interruptions (masquées ici) ; aucun
/// autre `run_user` en cours.
pub unsafe fn run_user(frame: *mut TrapFrame) -> usize {
    if RUNNING.swap(true, Ordering::SeqCst) {
        panic!("entry: nested run_user");
    }
    let old_stack = kernel_stack();
    // SAFETY: contrat de la fonction.
    unsafe { prepare_exit(frame) };
    // SAFETY: contrat ci-dessus ; `RUN_CONTEXT` n'est pas utilisé (pas de
    // `run_user` en cours) ; le retour passe par `return_to_kernel`, qui
    // rétablit registres préservés, `rsp` et `rflags`.
    let value = unsafe { basalte_run_user(frame, RUN_CONTEXT.0.get()) };
    set_kernel_stack(old_stack);
    value
}

/// Termine le fil lancé par [`run_user`] : `run_user` rend `value`. Depuis
/// une entrée de ce fil seulement.
pub fn return_to_kernel(value: usize) -> ! {
    if !RUNNING.swap(false, Ordering::SeqCst) {
        panic!("entry: return_to_kernel without run_user");
    }
    // SAFETY: `RUNNING` : le contexte a été rempli par `basalte_run_user`,
    // dont la pile est intacte (les entrées tournent en dessous) ;
    // interruptions masquées jusqu'au `popfq`.
    unsafe { basalte_return_to_kernel(RUN_CONTEXT.0.get(), value) }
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

/// Avant l'installation de GS, le BSP est seul. Chaque AP pose sa base
/// avant d'employer le moindre service qui lit l'indice du cœur.
static GS_READY: AtomicBool = AtomicBool::new(false);

#[inline]
pub fn current_cpu() -> usize {
    if !GS_READY.load(Ordering::Relaxed) {
        return 0;
    }
    let slot: usize;
    // SAFETY: dans le noyau, après SWAPGS en provenance de l'anneau 3,
    // GS désigne la page d'entrée de ce cœur. Le chemin NMI n'en dépend pas.
    unsafe {
        core::arch::asm!("mov {}, qword ptr gs:[{}]", out(reg) slot, const B_CPU,
        options(readonly, nostack, preserves_flags))
    };
    slot
}

fn block_write(offset: u64, value: u64) {
    // SAFETY: la page d'entrée du cœur est projetée inscriptible dès
    // `init` (appelé avant toute entrée), et ce mot du bloc n'est lu que
    // par les chemins d'entrée et de sortie, qui ne s'exécutent pas pendant
    // l'écriture (interruptions masquées, page propre au cœur).
    unsafe {
        core::ptr::write_volatile(
            (block_base(current_cpu() as u64) + offset) as *mut u64,
            value,
        )
    }
}

fn block_read(offset: u64) -> u64 {
    // SAFETY: comme `block_write`, en lecture.
    unsafe { core::ptr::read_volatile((block_base(current_cpu() as u64) + offset) as *const u64) }
}

/// Entrée 511 de la vue utilisateur de chaque espace (arbre commun), 0
/// si les tables ne sont pas isolées.
static USER_VIEW_TOP: AtomicU64 = AtomicU64::new(0);
/// Pages du noyau dans la vue utilisateur (contrôle du démarrage).
static USER_VIEW_PAGES: AtomicU64 = AtomicU64::new(0);
/// `CR3` : vue utilisateur = vue du noyau + 0x1000 ; PCID utilisateur =
/// PCID de l'espace | 0x800 ; `NOFLUSH` (bit 63) — règle de Linux
/// (`PTI_USER_PGTABLE_BIT`, `X86_CR3_PTI_PCID_USER_BIT`,
/// `X86_CR3_PCID_NOFLUSH`).
const USER_VIEW_BIT: u64 = 1 << 12;
const USER_PCID: u64 = 0x800;

/// Entrée 511 de la vue utilisateur, si les tables sont isolées.
pub fn user_view_top() -> Option<u64> {
    match USER_VIEW_TOP.load(Ordering::Relaxed) {
        0 => None,
        top => Some(top),
    }
}

/// Pages du noyau trouvées dans la vue utilisateur au démarrage.
pub fn user_view_pages() -> u64 {
    USER_VIEW_PAGES.load(Ordering::Relaxed)
}

/// Retire la page `va` de l'espace actif du PCID utilisateur (tables
/// isolées, PCID actif) : `INVPCID` de type 0 s'il existe, sinon vidage à
/// la prochaine sortie. Le PCID du noyau est l'affaire de `invlpg`.
pub fn invalidate_user_page(va: u64) {
    if user_view_top().is_none() || !features::pcid_on() {
        return;
    }
    let root = takeover::active_root().as_u64();
    if !features::invpcid() {
        crate::pcid::flush_user_view(root);
        return;
    }
    let descriptor: [u64; 2] = [crate::pcid::of(root) | USER_PCID, va];
    // SAFETY: `INVPCID` annoncé (`CPUID.(7,0):EBX` bit 10), `CR4.PCIDE`
    // levé ; type 0 (une adresse d'un PCID), descripteur de 16 octets sur
    // la pile, PCID sur 12 bits, adresse canonique (page utilisateur).
    unsafe {
        core::arch::asm!(
            "invpcid {t}, [{d}]",
            t = in(reg) 0u64,
            d = in(reg) &raw const descriptor,
            options(readonly, nostack, preserves_flags),
        );
    }
}

/// `CR3` des deux vues pour la sortie qui vient, d'après la racine active.
/// Fait par [`exit_to_user`] ; à faire avant toute autre sortie.
pub fn prepare_views() {
    if user_view_top().is_none() {
        return;
    }
    let root = takeover::active_root().as_u64();
    if !features::pcid_on() {
        block_write(B_KERNEL_CR3, root);
        block_write(B_USER_CR3, root | USER_VIEW_BIT);
        return;
    }
    // Espace chargé par `takeover::load_space` : il a une case, que rien
    // n'évince tant qu'il est actif. Hors du cache (défaut du noyau) : PCID
    // 0 pour la vue du noyau, et les deux vues vidées.
    let (pcid, fresh) = crate::pcid::user_view(root);
    let kernel = if pcid == 0 {
        root
    } else {
        root | pcid | NOFLUSH
    };
    block_write(B_KERNEL_CR3, kernel);
    let mut user = root | USER_VIEW_BIT | pcid | USER_PCID;
    if !fresh {
        user |= NOFLUSH;
    }
    crate::pcid::note_user_load(user);
    block_write(B_USER_CR3, user);
}

/// Prépare la zone d'entrée du cœur 0 et `syscall` d'après le verdict de
/// `features` : page des paramètres d'entrée (en lecture seule, alias de la
/// projection physique compris une fois écrite), page
/// d'entrée (bloc sous `GS`, pile d'entrée), `TSS.RSP0`, GDT et TSS dans
/// une page en lecture seule, IDT dans la sienne, MSR de `syscall` ; tables
/// isolées : racine du noyau en paire alignée, pages du noyau non globales
/// hors du texte d'entrée, arbre commun de la vue utilisateur construit et
/// contrôlé. Après l'allocateur de trames et les piles de secours ; un
/// cœur, interruptions masquées.
pub fn init(cpus: usize) {
    let cpu = features::get();
    let kpti = cpu.kpti.on;
    let spec = cpu.spec;
    IBPB_ON.store(spec.ibpb, Ordering::Relaxed);
    let noflush = if kpti && features::pcid_on() {
        NOFLUSH
    } else {
        0
    };
    // `P_KPTI` reste nul jusqu'au chargement de la paire (`isolate`) : une
    // NMI prise avant calculerait la vue du noyau d'après une racine qui
    // n'en est pas une (relecture du jalon 1.5, mineur 3).
    let params = [
        (P_KPTI, 0),
        (P_VERW, u64::from(spec.verw())),
        (P_IBRS, u64::from(spec.ibrs_entry())),
        (P_IBPB_ENTRY, u64::from(spec.ibpb_entry())),
        (P_BHB, u64::from(spec.bhb_loop())),
        (P_SPEC_ENTRY, spec.spec_ctrl_entry() | crate::smp::stibp()),
        (P_SPEC_EXIT, spec.spec_ctrl_exit() | crate::smp::stibp()),
        (P_NOFLUSH, noflush),
        (
            P_VERW_SELECTOR,
            u64::from(basalte_trap::KERNEL_DATA_SELECTOR),
        ),
    ];
    let params_frame = page();
    for (offset, value) in params {
        // SAFETY: trame prise ci-dessus, projetée inscriptible à son alias
        // (projection physique de la mémoire vive), à personne d'autre.
        unsafe { core::ptr::write_volatile((alias(params_frame) + offset) as *mut u64, value) };
    }
    map(ENTRY_PARAMS, params_frame, false);
    let idt = page();
    map(ENTRY_IDT, idt, false);
    for slot in 0..cpus as u64 {
        let gdt = page();
        map(cpu_entry(slot), gdt, false);
        map(entry_page(slot), page(), true);
        let top = block_base(slot);
        let stack = if slot == 0 {
            crate::layout::BSP_STACK_TOP
        } else {
            let top = crate::layout::stack_top(slot);
            for p in 1..=crate::layout::CPU_STACK_PAGES {
                map(top - p * PAGE_SIZE, page(), true);
            }
            crate::bootstack::prepare_cpu_stack(slot);
            top
        };
        for (offset, value) in [(B_CPU, slot), (B_ENTRY_TOP, top), (B_KERNEL_STACK, stack)] {
            // SAFETY: chaque page d'entrée est neuve, inscriptible et
            // encore privée du BSP. Le bloc tient dans ses 64 derniers octets.
            unsafe { ((top + offset) as *mut u64).write_volatile(value) };
        }
        if slot == 0 {
            trap::set_rsp0(top);
            trap::relocate(cpu_entry(0), alias(gdt), ENTRY_IDT, alias(idt));
            activate(0);
            GS_READY.store(true, Ordering::Release);
        } else {
            trap::prepare_secondary(slot, alias(gdt), top);
        }
    }
    if kpti {
        isolate(cpus, idt, params_frame);
    }
    // Plus aucune écriture : l'alias de la page des paramètres passe en
    // lecture seule, comme une page scellée ; un défaut d'écriture du
    // noyau ne peut plus couper les protections (re-relecture du jalon
    // 1.5, remarque). Contrôlé sur les tables actives.
    vmm::seal_kernel_frame(PhysAddr::new(params_frame));
    if crate::physmap::is_writable(takeover::active_root(), alias(params_frame), 8) {
        panic!("entry: parameters alias still writable");
    }
}

/// MSR privés du cœur. La GDT et le TSS ont déjà été chargés.
pub fn activate(slot: usize) {
    let base = block_base(slot as u64);
    let star = basalte_trap::star();
    // SAFETY: MSR architecturaux de tout processeur 64 bits (SDM vol. 4,
    // tableau 2-2) ; `LSTAR` désigne le point d'entrée de `syscall`, dans
    // le texte du noyau ; `STAR` les sélecteurs de la GDT chargée (code
    // du noyau 0x08, données 0x10 ; `SYSRET` : données 0x18|3, code
    // 0x20|3) ; `GS_BASE` la page d'entrée projetée ci-dessus ;
    // `KERNEL_GS_BASE` 0, le `GS` utilisateur. Interruptions masquées.
    unsafe {
        cpu::wrmsr(MSR_STAR, star);
        cpu::wrmsr(MSR_LSTAR, basalte_syscall_entry as *const () as u64);
        cpu::wrmsr(MSR_FMASK, FMASK);
        cpu::wrmsr(MSR_GS_BASE, base);
        cpu::wrmsr(MSR_KERNEL_GS_BASE, 0);
        cpu::wrmsr(MSR_EFER, cpu::rdmsr(MSR_EFER) | EFER_SCE);
    }
    if cpu::cpuid(0x8000_0000).eax >= 0x8000_0001 && cpu::cpuid(0x8000_0001).edx & (1 << 27) != 0 {
        // SAFETY: RDTSCP annoncé. Seuls les 32 bits bas de TSC_AUX
        // sont écrits et le noyau ne les modifie plus.
        unsafe { cpu::wrmsr(0xC000_0103, slot as u64) };
    }
    close_sysenter();
    let ldt: u16;
    // SAFETY: lecture du sélecteur de table locale, rien d'autre.
    unsafe {
        core::arch::asm!("sldt {0:x}", out(reg) ldt, options(nomem, nostack, preserves_flags))
    };
    if ldt != 0 {
        panic!("entry: LDTR keeps {ldt:#x}");
    }
}

/// `IA32_SYSENTER_CS`, `_ESP` et `_EIP`.
const MSR_SYSENTER: [u32; 3] = [0x174, 0x175, 0x176];

/// `sysenter` fermé (0.36.0, constat A-2 de l'audit) : `CS` nul, il lève
/// `#GP` à l'anneau 3. Un micrologiciel ou un hyperviseur qui aurait laissé
/// ces MSR ouvrirait une entrée à l'anneau 0 que le noyau ne connaît pas.
fn close_sysenter() {
    if cpu::cpuid(1).edx & (1 << 11) == 0 {
        return;
    }
    for msr in MSR_SYSENTER {
        // SAFETY: `SEP` annoncé, donc ces trois MSR existent ; le noyau
        // n'emploie pas `sysenter`.
        let left = unsafe {
            cpu::wrmsr(msr, 0);
            cpu::rdmsr(msr)
        };
        if left != 0 {
            panic!("entry: MSR {msr:#x} keeps {left:#x}");
        }
    }
}

/// Mots que l'entrée et la sortie laissent sur la pile d'entrée : le cadre
/// du processeur (cinq), le code d'erreur, le vecteur, `rax`.
const ENTRY_WORDS: u64 = 8;

/// Adresses de ce que le dernier passage a laissé dans la page d'entrée du
/// cœur : sommet de la pile d'entrée, `rsp` et `rax` de la sortie par
/// `sysretq` ; et du cadre de la dernière NMI reprise, au sommet de sa pile
/// de secours.
fn residue() -> impl Iterator<Item = u64> {
    let cpu = crate::entry::current_cpu() as u64;
    let (base, nmi) = (block_base(cpu), nmi_stack_top(cpu));
    (1..=ENTRY_WORDS)
        .map(move |i| base - 8 * i)
        .chain([base + B_USER_RSP, base + B_SCRATCH])
        .chain((1..=ENTRY_WORDS).map(move |i| nmi - 8 * i))
}

/// Efface de la page d'entrée du cœur les registres du processus qui le
/// quitte (0.36.0, constat A-1 de l'audit) : elle est projetée dans la vue
/// utilisateur de tous, où un processeur touché par Meltdown la laisse
/// lire. Au changement d'espace seulement : la sortie par `iretq` y laisse
/// aussi un cadre, que l'entrée suivante n'écrase pas toujours. Le cadre du
/// fil est déjà recopié.
pub fn forget_residue() {
    if user_view_top().is_none() {
        return;
    }
    for at in residue() {
        // SAFETY: page d'entrée du cœur, inscriptible dans la vue du noyau,
        // dont rien ne sert entre deux passages ; interruptions masquées.
        // Le sommet de la pile des NMI ne sert que pendant une NMI, qui
        // rend la main ici entière : jamais une NMI n'est à demi servie.
        unsafe { (at as *mut u64).write_volatile(0) };
    }
}

/// [`forget_residue`], puis contrôle des noyaux d'essai à isolation forcée :
/// rien d'un autre processus dans la page d'entrée à la sortie vers un
/// nouvel espace. Une NMI reçue entre l'effacement et la fin de la lecture
/// laisse un cadre qui n'est pas une fuite : tout est alors refait, au lieu
/// d'arrêter le noyau à tort (relecture de la 0.36.0).
#[cfg(feature = "test-kpti-on")]
pub fn forget_and_check_residue() {
    loop {
        let nmis = crate::trap::nmis_taken();
        forget_residue();
        let Some((at, what)) = find_residue() else {
            return;
        };
        if crate::trap::nmis_taken() == nmis {
            panic!("entry: {what} at {at:#x}");
        }
    }
}

/// Premier mot non nul que la vue utilisateur montre après
/// [`forget_residue`], et ce qu'il dénonce.
#[cfg(feature = "test-kpti-on")]
fn find_residue() -> Option<(u64, &'static str)> {
    user_view_top()?;
    // SAFETY: comme [`forget_residue`], en lecture.
    let left = |at: &u64| unsafe { (*at as *const u64).read_volatile() } != 0;
    if let Some(at) = residue().find(left) {
        return Some((at, "a word of another process left"));
    }
    // Tout ce que la vue utilisateur montre de la pile des NMI (relecture
    // de la 0.36.0, M2). Pas dans les bancs : la lecture y serait mesurée.
    #[cfg(not(feature = "bench"))]
    {
        let top = nmi_stack_top(crate::entry::current_cpu() as u64);
        let mut view = (top - IST_VIEW_PAGES * PAGE_SIZE..top).step_by(8);
        // Pile de secours de ce cœur, projetée ; une NMI qui survient pendant
        // la lecture change le compte de [`crate::trap::nmis_taken`].
        if let Some(at) = view.find(left) {
            return Some((at, "an NMI left a register in the user view"));
        }
    }
    None
}

/// Tables isolées : racine du noyau déplacée dans une paire alignée sur
/// 8 Kio (le bit 12 de `CR3` distingue les vues, même au repos), pages du
/// noyau rendues non globales hors du texte d'entrée, arbre commun de la
/// vue utilisateur construit puis contrôlé.
fn isolate(cpus: usize, idt: u64, params: u64) {
    let (text_start, text_end) = entry_text();
    let pair = frames::alloc_zeroed(1).unwrap_or_else(|| panic!("kpti: no frame"));
    let old = takeover::active_root();
    // SAFETY: deux pages prises ci-dessus, à personne d'autre ; la racine
    // active est lue entière par la projection physique (mémoire vive) et
    // copiée dans la première : mêmes tables, même espace.
    unsafe {
        core::ptr::copy_nonoverlapping(
            alias(old.as_u64()) as *const u8,
            alias(pair.as_u64()) as *mut u8,
            PAGE_SIZE as usize,
        );
    }
    // SAFETY: comme l'écriture ci-dessous, en lecture.
    if unsafe { core::ptr::read_volatile((alias(params) + P_KPTI) as *const u64) } != 0 {
        panic!("kpti: P_KPTI set before the pair is loaded");
    }
    takeover::load_root(pair);
    // La paire est chargée : le chemin des piles de secours peut désormais
    // déduire la vue du noyau de `CR3`. Écrit par l'alias inscriptible de
    // la page des paramètres (en lecture seule à `ENTRY_PARAMS`).
    // SAFETY: trame des paramètres prise par `init`, projetée inscriptible
    // à son alias ; un mot aligné, lu par l'assembleur d'entrée seulement.
    unsafe { core::ptr::write_volatile((alias(params) + P_KPTI) as *mut u64, 1) };
    // L'ancienne racine (page `LOADER_DATA` du chargeur, hors de
    // l'allocateur de trames, comme toute la mémoire du chargeur) n'est pas
    // rendue : une page (relecture du jalon 1.5, mineur 15).
    vmm::clear_globals(text_start..text_end);
    if let Some(va) = vmm::global_outside(text_start..text_end) {
        panic!("kpti: global kernel page at {va:#x}");
    }
    let scratch = page();
    let tree = PhysAddr::new(scratch);
    let put = |va: u64, frame: u64, writable: bool, executable: bool| {
        let flags = PageFlags {
            writable,
            executable,
            user: false,
            global: executable,
            uncached: false,
        };
        let virt = VirtAddr::new(va).unwrap_or_else(|_| panic!("kpti: bad address"));
        vmm::map_into(tree, virt, PhysAddr::new(frame), flags)
            .unwrap_or_else(|e| panic!("kpti: cannot map {va:#x} in the user view: {e}"));
    };
    let mut va = text_start;
    while va < text_end {
        let frame = vmm::physical(va).unwrap_or_else(|| panic!("kpti: entry text unmapped"));
        put(va, frame, false, true);
        va += PAGE_SIZE;
    }
    put(ENTRY_PARAMS, params, false, false);
    put(ENTRY_IDT, idt, false, false);
    let mut regions = alloc::vec![
        ViewRegion {
            start: text_start,
            end: text_end,
            writable: false,
            executable: true
        },
        ViewRegion {
            start: ENTRY_PARAMS,
            end: ENTRY_IDT + PAGE_SIZE,
            writable: false,
            executable: false
        },
    ];
    let mut add = |start, pages, writable| {
        let end = start + pages * PAGE_SIZE;
        for va in (start..end).step_by(PAGE_SIZE as usize) {
            let frame = vmm::physical(va).expect("kpti: private entry page unmapped");
            put(va, frame, writable, false);
        }
        regions.push(ViewRegion {
            start,
            end,
            writable,
            executable: false,
        });
    };
    for slot in 0..cpus as u64 {
        add(cpu_entry(slot), 1, false);
        add(entry_page(slot), 1, true);
        for i in 0..basalte_trap::IST_STACKS as u64 {
            let guard = IST_REGION_BASE + (slot * basalte_trap::IST_STACKS as u64 + i) * IST_STRIDE;
            let bottom = guard + IST_STRIDE - IST_VIEW_PAGES * PAGE_SIZE;
            add(bottom, IST_VIEW_PAGES, true);
        }
    }
    let count = vmm::check_view(tree, &regions);
    let top = vmm::root_entry(tree, 511);
    USER_VIEW_PAGES.store(count, Ordering::Relaxed);
    USER_VIEW_TOP.store(top, Ordering::Relaxed);
    // La racine de travail ne sert qu'à porter l'arbre ; ses tables restent.
    frames::free(tree, 0);
}

/// Bornes `[début, fin)` de la section `.entry.text`.
fn entry_text() -> (u64, u64) {
    (
        &raw const __entry_text_start as u64,
        &raw const __entry_text_end as u64,
    )
}

/// Une trame mise à zéro, ou panique.
fn page() -> u64 {
    frames::alloc_zeroed(0)
        .unwrap_or_else(|| panic!("entry: no frame"))
        .as_u64()
}

/// Alias inscriptible de la trame `frame` dans la projection physique.
fn alias(frame: u64) -> u64 {
    PHYS_OFFSET + frame
}

/// Projette la page `virt` du noyau sur `frame`, non exécutable.
fn map(virt: u64, frame: u64, writable: bool) {
    let flags = PageFlags {
        writable,
        ..vmm::KERNEL_DATA
    };
    let virt = VirtAddr::new(virt).unwrap_or_else(|_| panic!("entry: bad address"));
    vmm::map(virt, PhysAddr::new(frame), flags)
        .unwrap_or_else(|e| panic!("entry: cannot map {:#x}: {e}", virt.as_u64()));
}
