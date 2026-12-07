//! Arrêt de QEMU par le périphérique `isa-debug-exit`.

use core::arch::asm;

/// Port d'E/S du périphérique `isa-debug-exit` de QEMU.
const EXIT_PORT: u16 = 0xf4;

/// Code d'arrêt écrit sur `EXIT_PORT`.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum ExitCode {
    Success = 0x10,
    Failure = 0x11,
}

/// Demande à QEMU de s'arrêter avec `code`, puis attend indéfiniment si
/// l'écriture n'a pas d'effet (hors QEMU).
pub fn exit_qemu(code: ExitCode) -> ! {
    // SAFETY: écriture 32 bits sur un port d'E/S, sans accès mémoire ni pile ;
    // le noyau tourne en anneau 0.
    unsafe {
        asm!("out dx, eax", in("dx") EXIT_PORT, in("eax") code as u32, options(nomem, nostack, preserves_flags));
    }
    loop {
        // SAFETY: `hlt` suspend le processeur jusqu'à la prochaine
        // interruption ; il ne touche ni à la mémoire ni à la pile.
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}
