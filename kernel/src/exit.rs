//! Arrêt de QEMU par le périphérique `isa-debug-exit`.

use core::arch::asm;

use basalte_arch::qemu;

/// Code d'arrêt écrit sur `qemu::EXIT_PORT`.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum ExitCode {
    Success = qemu::EXIT_SUCCESS,
    Failure = qemu::EXIT_FAILURE,
}

/// Arrête le cœur pour toujours.
pub fn halt() -> ! {
    loop {
        // SAFETY: `hlt` suspend le processeur jusqu'à la prochaine
        // interruption ; il ne touche ni à la mémoire ni à la pile.
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

/// Demande à QEMU de s'arrêter avec `code`, puis attend indéfiniment si
/// l'écriture n'a pas d'effet (hors QEMU).
pub fn exit_qemu(code: ExitCode) -> ! {
    // Construction d'essai : sur une vraie machine, s'arrêter ici la
    // perdrait jusqu'à un appui long.
    if crate::diagnostic::TRIAL {
        crate::diagnostic::trial_reboot("the kernel has nothing left to run");
    }
    // SAFETY: écriture 32 bits sur un port d'E/S, sans accès mémoire ni pile ;
    // le noyau tourne en anneau 0.
    unsafe {
        asm!("out dx, eax", in("dx") qemu::EXIT_PORT, in("eax") code as u32, options(nomem, nostack, preserves_flags));
    }
    loop {
        // SAFETY: `hlt` suspend le processeur jusqu'à la prochaine
        // interruption ; il ne touche ni à la mémoire ni à la pile.
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}
