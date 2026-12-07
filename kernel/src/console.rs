//! Console série : l'UART de COM1, partagée derrière un verrou tournant.

use core::cell::UnsafeCell;
use core::fmt::{self, Write};
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

use silex_uart16550::{COM1, Uart};

use crate::port::X86Ports;

/// Verrou tournant minimal : un drapeau atomique protège la valeur.
pub struct SpinLock<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: l'accès à `value` ne passe que par `SpinLockGuard`, dont une seule
// instance peut exister à la fois (garantie par `locked`) ; partager le verrou
// entre fils revient donc à transférer `T`, d'où la borne `T: Send`.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(value: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    /// Attend que le verrou soit libre puis le prend.
    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        SpinLockGuard { lock: self }
    }
}

/// Accès exclusif à la valeur ; libère le verrou quand il est détruit.
pub struct SpinLockGuard<'a, T> {
    lock: &'a SpinLock<T>,
}

impl<T> Deref for SpinLockGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: le garde existe, donc le verrou est pris : aucune autre
        // référence à la valeur n'existe.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: le garde existe et est emprunté de façon exclusive : cette
        // référence est la seule vers la valeur.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinLockGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}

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
