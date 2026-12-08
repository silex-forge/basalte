//! Instructions privilégiées du processeur employées par le noyau, chacune
//! dans une petite fonction : drapeau d'interruption, MSR, `CPUID`, `CR2`.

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
    // est chargée dès `takeover::take_over` : toute interruption servie
    // ensuite a son point d'entrée. Barrière du compilateur, comme `cli`.
    unsafe { asm!("sti", options(nostack, preserves_flags)) };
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

/// `CPUID` de la feuille `leaf`, sous-feuille 0. Une feuille au-delà de la
/// plus haute annoncée n'est pas une faute mais rend les valeurs d'une
/// autre feuille : l'appelant ne lit que des feuilles annoncées.
pub fn cpuid(leaf: u32) -> CpuidResult {
    __cpuid_count(leaf, 0)
}

/// Adresse de la dernière faute de page (`CR2`).
pub fn cr2() -> u64 {
    let value: u64;
    // SAFETY: lecture de `CR2`, sans effet de bord, en anneau 0.
    unsafe { asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}
