//! Instructions privilégiées du processeur employées par le noyau, chacune
//! dans une petite fonction : drapeau d'interruption, `CR2`.

use core::arch::asm;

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

/// Adresse de la dernière faute de page (`CR2`).
pub fn cr2() -> u64 {
    let value: u64;
    // SAFETY: lecture de `CR2`, sans effet de bord, en anneau 0.
    unsafe { asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}
