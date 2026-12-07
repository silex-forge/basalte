//! Verrou tournant du noyau, partagé par la console, l'allocateur de
//! trames, les tables du noyau et le tas.
//!
//! Un seul cœur tourne jusqu'au jalon 1.8 et les interruptions restent
//! masquées jusqu'au jalon 1.3 : le verrou n'est jamais disputé, il ne
//! garantit encore que l'exclusivité des emprunts. Ordre de prise, pour
//! qu'aucun chemin ne s'attende lui-même : tas, puis tables du noyau
//! (`vmm`), puis trames ; la console n'est jamais prise en tenant l'un
//! d'eux.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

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
