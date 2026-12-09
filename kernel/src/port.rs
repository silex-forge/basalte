//! Accès réel aux ports d'entrée/sortie x86.

use core::arch::asm;

use basalte_uart16550::PortIo;

/// Ports d'E/S du processeur, par les instructions `in` et `out`.
pub struct X86Ports;

impl PortIo for X86Ports {
    fn read(&mut self, port: u16) -> u8 {
        let value: u8;
        // SAFETY: `in` ne lit qu'un port d'E/S, sans toucher à la mémoire ni
        // à la pile ; le noyau tourne en anneau 0, l'instruction est permise.
        unsafe {
            asm!("in al, dx", out("al") value, in("dx") port, options(nomem, nostack, preserves_flags));
        }
        value
    }

    fn write(&mut self, port: u16, value: u8) {
        // SAFETY: `out` n'écrit que sur un port d'E/S, sans toucher à la
        // mémoire ni à la pile ; le noyau tourne en anneau 0.
        unsafe {
            asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
        }
    }
}
