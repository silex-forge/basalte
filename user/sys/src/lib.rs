//! Bibliothèque minimale des programmes de Silex (jalon 1.5) : point
//! d'entrée `_start`, enveloppes des appels système en `asm!`, panique
//! terminée par `process_exit(EXIT_PANIC)`.
//!
//! Convention d'appel (conception, 4.4) : numéro dans `rax`, arguments
//! dans `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9` ; `syscall` détruit `rcx`
//! et `r11` ; retour dans `rax` (0 ou code d'erreur), résultats dans
//! `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9` (un seul pour l'instant : `rdi`).
//!
//! Un programme définit `silex_main(arg: u64) -> !`, appelé par `_start`
//! avec le mot `rdi` reçu du noyau.
#![no_std]

use core::arch::{asm, global_asm};

pub use silex_abi::{EXIT_PANIC, Error, Syscall};

global_asm!(
    ".pushsection .text._start,\"ax\",@progbits",
    ".globl _start",
    "_start:",
    // Pile alignée sur 16 octets par le noyau ; `call` en pousse 8, comme
    // l'attend l'ABI System V à l'entrée d'une fonction.
    "xor ebp, ebp",
    "call silex_main",
    "ud2",
    ".popsection",
);

/// Résultat brut d'un appel : `rax`, `rdi`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raw {
    pub rax: u64,
    pub rdi: u64,
}

impl Raw {
    /// `Ok(rdi)` si `rax` vaut 0, l'erreur sinon (code inconnu :
    /// `InvalidArgument`).
    pub fn result(self) -> Result<u64, Error> {
        if self.rax == silex_abi::SUCCESS {
            Ok(self.rdi)
        } else {
            Err(Error::from_code(self.rax).unwrap_or(Error::InvalidArgument))
        }
    }
}

/// Appel système `call` avec six arguments (les absents à zéro).
#[inline]
pub fn syscall(call: Syscall, args: [u64; 6]) -> Raw {
    let (rax, rdi): (u64, u64);
    // SAFETY: `syscall` entre dans le noyau, qui ne touche que les
    // registres de la convention (`rcx`, `r11` détruits, `rax` et les
    // registres des résultats rendus) et la mémoire que les arguments
    // désignent selon l'appel ; la pile n'est pas utilisée par
    // l'instruction.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") call.number() => rax,
            inlateout("rdi") args[0] => rdi,
            inlateout("rsi") args[1] => _,
            inlateout("rdx") args[2] => _,
            inlateout("r10") args[3] => _,
            inlateout("r8") args[4] => _,
            inlateout("r9") args[5] => _,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    Raw { rax, rdi }
}

/// Termine le processus avec le code `code`.
pub fn process_exit(code: u64) -> ! {
    syscall(Syscall::ProcessExit, [code, 0, 0, 0, 0, 0]);
    // Le noyau ne revient jamais d'un `process_exit` réussi.
    loop {
        core::hint::spin_loop();
    }
}

/// Écrit `bytes` sur la console de débogage du noyau (appel de
/// développement).
pub fn debug_write(bytes: &[u8]) -> Result<(), Error> {
    syscall(
        Syscall::DebugWrite,
        [bytes.as_ptr() as u64, bytes.len() as u64, 0, 0, 0, 0],
    )
    .result()
    .map(|_| ())
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    process_exit(EXIT_PANIC)
}
