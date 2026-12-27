//! Instructions privilégiées du processeur employées par le noyau, chacune
//! dans une petite fonction : drapeau d'interruption, attente, MSR, TSC,
//! `CPUID`, `CR2`.

use core::arch::asm;
use core::arch::x86_64::{__cpuid_count, CpuidResult};

/// Bit `IF` de `RFLAGS` : interruptions masquables permises.
const RFLAGS_IF: u64 = 1 << 9;

/// Valeur de `RFLAGS`.
fn rflags() -> u64 {
    let flags: u64;
    // SAFETY: `pushfq` empile `RFLAGS` (8 octets sur la pile du noyau, qui
    // a la place : l'asm n'est pas `nostack`), `pop` le reprend aussitôt
    // dans un registre ; la pile revient à son état et aucun drapeau
    // n'est modifié.
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    flags
}

/// Vrai si les interruptions masquables sont permises (`RFLAGS.IF`).
pub fn interrupts_enabled() -> bool {
    rflags() & RFLAGS_IF != 0
}

/// Masque les interruptions masquables (`cli`).
pub fn disable_interrupts() {
    // SAFETY: `cli` ne touche que `RFLAGS.IF` (le noyau tourne en anneau
    // 0, l'instruction est permise) ; sans `nomem`, l'asm est aussi une
    // barrière du compilateur : aucun accès mémoire n'est déplacé avant.
    unsafe { asm!("cli", options(nostack, preserves_flags)) };
}

/// Permet les interruptions masquables (`sti`).
pub fn enable_interrupts() {
    // SAFETY: `sti` ne touche que `RFLAGS.IF` (anneau 0). L'IDT du noyau
    // est chargée dès `trap::load`, en tête de `_start` : toute interruption servie
    // ensuite a son point d'entrée. Barrière du compilateur, comme `cli`.
    unsafe { asm!("sti", options(nostack, preserves_flags)) };
}

/// Attend la prochaine interruption, interruptions permises le temps de
/// l'attente seulement : `sti` puis `hlt`, puis `cli` au retour. `sti`
/// ne prend effet qu'après l'instruction qui le suit : aucune interruption
/// ne peut être servie entre `sti` et `hlt`, donc aucune n'est manquée
/// (sinon `hlt` attendrait la suivante). À n'appeler qu'interruptions
/// masquées, sans verrou tenu.
pub fn wait_for_interrupt() {
    // SAFETY: `sti; hlt; cli` en anneau 0 ; le gestionnaire servi pendant
    // l'attente préserve tous les registres (chemin commun des points
    // d'entrée) ; barrière du compilateur (pas de `nomem`) : les compteurs
    // écrits par le gestionnaire sont relus après.
    unsafe { asm!("sti", "hlt", "cli", options(nostack, preserves_flags)) };
}

/// Sert les interruptions déjà en attente, puis les masque de nouveau :
/// `sti`, une instruction (`sti` ne prend effet qu'après celle qui le
/// suit), `cli`. À n'appeler qu'interruptions masquées, sans verrou tenu.
pub fn serve_pending_interrupts() {
    // SAFETY: comme `wait_for_interrupt`, sans `hlt` : `nop` ouvre la
    // fenêtre où une interruption en attente est servie.
    unsafe { asm!("sti", "nop", "cli", options(nostack, preserves_flags)) };
}

/// Une instruction sans effet (`nop`), barrière du compilateur : les
/// accès qui la suivent dans le programme restent après elle. Après un
/// `sti`, une interruption en attente est servie au plus tard à la fin de
/// l'instruction qui suit `sti` (SDM vol. 3A, 7.8.1) : elle l'est donc
/// avant tout ce qui suit cette fonction.
pub fn instruction_boundary() {
    // SAFETY: `nop` ne fait rien ; sans `nomem`, l'asm ordonne les accès
    // mémoire du compilateur autour de lui.
    unsafe { asm!("nop", options(nostack, preserves_flags)) };
}

/// Lit le MSR `msr`.
///
/// # Safety
///
/// `msr` doit exister sur ce processeur (sinon `#GP`) et sa lecture ne doit
/// pas avoir d'effet de bord sur un état que le noyau suppose.
pub unsafe fn rdmsr(msr: u32) -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: anneau 0 ; l'existence du MSR est garantie par l'appelant.
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags));
    }
    (u64::from(high) << 32) | u64::from(low)
}

/// Écrit `value` dans le MSR `msr`.
///
/// # Safety
///
/// `msr` doit exister, `value` y être permise (sinon `#GP`), et l'effet de
/// l'écriture ne doit violer aucun invariant du noyau.
pub unsafe fn wrmsr(msr: u32, value: u64) {
    // Découpage de `value` en deux moitiés de 32 bits : troncatures voulues.
    let (low, high) = (value as u32, (value >> 32) as u32);
    // SAFETY: anneau 0 ; MSR et valeur garantis par l'appelant. Sans
    // `nomem` : l'écriture d'un registre de l'APIC est ordonnée avec les
    // accès mémoire qui l'entourent, pour le compilateur.
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") low, in("edx") high, options(nostack, preserves_flags));
    }
}

/// TSC lu sans `lfence` : la lecture peut passer avant des instructions
/// précédentes encore en vol (comptes de temps, où quelques cycles
/// d'imprécision ne changent rien).
pub fn rdtsc_unordered() -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: `rdtsc` ne lit ni n'écrit la mémoire ; permis en anneau 0
    // quel que soit `CR4.TSD`.
    unsafe {
        asm!("rdtsc", out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags));
    }
    (u64::from(high) << 32) | u64::from(low)
}

/// Compteur d'horodatage (TSC). `lfence` avant `rdtsc` : la lecture n'est
/// pas avancée avant les instructions qui la précèdent (SDM vol. 2B,
/// `RDTSC`), ce que demandent les mesures encadrées de l'étalonnage.
pub fn rdtsc() -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: `lfence` et `rdtsc` ne lisent ni n'écrivent la mémoire ;
    // `rdtsc` est permis en anneau 0 quel que soit `CR4.TSD`.
    unsafe {
        asm!("lfence", "rdtsc", out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags));
    }
    (u64::from(high) << 32) | u64::from(low)
}

/// Vide les tampons d'écriture combinée du cœur (`sfence`) : ce qui y est
/// écrit atteint la mémoire avant toute écriture suivante.
pub fn store_fence() {
    // SAFETY: `sfence` n'a d'effet que sur l'ordre des écritures.
    unsafe { asm!("sfence", options(nostack, preserves_flags)) };
}

/// Écrit en mémoire puis invalide toutes les lignes des caches du cœur
/// (`wbinvd`). Lent (le temps de vider les caches) : réservé au démarrage.
pub fn write_back_and_invalidate_caches() {
    // SAFETY: `wbinvd` en anneau 0 : les lignes modifiées sont écrites en
    // mémoire avant d'être invalidées, aucune donnée n'est perdue ; sans
    // effet sur la pile ni sur les drapeaux.
    unsafe { asm!("wbinvd", options(nostack, preserves_flags)) };
}

/// `CPUID` de la feuille `leaf`, sous-feuille 0. Une feuille au-delà de la
/// plus haute annoncée n'est pas une faute mais rend les valeurs d'une
/// autre feuille : l'appelant ne lit que des feuilles annoncées.
pub fn cpuid(leaf: u32) -> CpuidResult {
    __cpuid_count(leaf, 0)
}

/// `CPUID` de la feuille `leaf`, sous-feuille `sub`.
pub fn cpuid_sub(leaf: u32, sub: u32) -> CpuidResult {
    __cpuid_count(leaf, sub)
}

/// Valeur de `CR0`.
pub fn cr0() -> u64 {
    let value: u64;
    // SAFETY: lecture de `CR0`, sans effet de bord, en anneau 0.
    unsafe { asm!("mov {}, cr0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Écrit `CR0`.
///
/// # Safety
///
/// `value` doit garder la pagination et la protection actives (`PG`, `PE`,
/// `WP`) et ne lever aucun bit réservé.
pub unsafe fn write_cr0(value: u64) {
    // SAFETY: anneau 0 ; valeur garantie par l'appelant. Sans `nomem` :
    // barrière du compilateur.
    unsafe { asm!("mov cr0, {}", in(reg) value, options(nostack, preserves_flags)) };
}

/// Valeur de `CR3`.
pub fn cr3() -> u64 {
    let value: u64;
    // SAFETY: lecture de `CR3`, sans effet de bord, en anneau 0.
    unsafe { asm!("mov {}, cr3", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Valeur de `CR4`.
pub fn cr4() -> u64 {
    let value: u64;
    // SAFETY: lecture de `CR4`, sans effet de bord, en anneau 0.
    unsafe { asm!("mov {}, cr4", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Écrit `CR4`.
///
/// # Safety
///
/// Chaque bit levé doit être annoncé par `CPUID` (sinon `#GP`) et son
/// effet compatible avec l'état du noyau.
pub unsafe fn write_cr4(value: u64) {
    // SAFETY: anneau 0 ; valeur garantie par l'appelant. Sans `nomem` :
    // barrière du compilateur.
    unsafe { asm!("mov cr4, {}", in(reg) value, options(nostack, preserves_flags)) };
}

/// Écrit `XCR0` (`xsetbv`, `ECX` = 0).
///
/// # Safety
///
/// `CR4.OSXSAVE` levé ; `value` a le bit 0 et ne lève que des composants
/// annoncés par `CPUID.(0DH,0)` (sinon `#GP`).
pub unsafe fn write_xcr0(value: u64) {
    let (low, high) = (value as u32, (value >> 32) as u32);
    // SAFETY: anneau 0, conditions garanties par l'appelant.
    unsafe {
        asm!("xsetbv", in("ecx") 0u32, in("eax") low, in("edx") high, options(nomem, nostack, preserves_flags));
    }
}

/// Adresse de la dernière faute de page (`CR2`).
pub fn cr2() -> u64 {
    let value: u64;
    // SAFETY: lecture de `CR2`, sans effet de bord, en anneau 0.
    unsafe { asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}
