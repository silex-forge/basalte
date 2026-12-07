//! Arrêt de QEMU par le périphérique `isa-debug-exit`.

use core::arch::asm;

use silex_boot_info::{QEMU_EXIT_FAILURE, QEMU_EXIT_PORT, QEMU_EXIT_SUCCESS};

/// Code d'arrêt écrit sur `QEMU_EXIT_PORT`.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum ExitCode {
    Success = QEMU_EXIT_SUCCESS,
    Failure = QEMU_EXIT_FAILURE,
}

/// Demande à QEMU de s'arrêter avec `code`, puis attend indéfiniment si
/// l'écriture n'a pas d'effet (hors QEMU).
pub fn exit_qemu(code: ExitCode) -> ! {
    // SAFETY: écriture 32 bits sur un port d'E/S, sans accès mémoire ni pile ;
    // le noyau tourne en anneau 0.
    unsafe {
        asm!("out dx, eax", in("dx") QEMU_EXIT_PORT, in("eax") code as u32, options(nomem, nostack, preserves_flags));
    }
    loop {
        // SAFETY: `hlt` suspend le processeur jusqu'à la prochaine
        // interruption ; il ne touche ni à la mémoire ni à la pile.
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}
