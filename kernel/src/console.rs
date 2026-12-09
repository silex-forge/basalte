//! Console série : l'UART de COM1, partagée derrière un verrou tournant.

use core::fmt::{self, Write};

use basalte_uart16550::{COM1, Uart};

use crate::port::X86Ports;
use crate::sync::SpinLock;

/// UART de COM1, initialisée au premier affichage.
static CONSOLE: SpinLock<Option<Uart<X86Ports>>> = SpinLock::new(None);

/// Écrit `args` sur la console série.
pub fn print(args: fmt::Arguments) {
    let mut console = CONSOLE.lock();
    let uart = console.get_or_insert_with(|| Uart::new(X86Ports, COM1));
    // L'UART n'échoue jamais : `write_str` renvoie toujours `Ok`.
    let _ = uart.write_fmt(args);
}

/// Affiche une ligne terminée par `\n` sur la console série.
#[macro_export]
macro_rules! println {
    ($($arg:tt)*) => {
        $crate::console::print(format_args!("{}\n", format_args!($($arg)*)))
    };
}
