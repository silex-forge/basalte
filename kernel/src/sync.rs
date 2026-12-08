//! Verrou tournant du noyau, qui masque les interruptions tant qu'il est
//! tenu. Chaque structure partagée a le sien : la console, l'allocateur de
//! trames, les tables du noyau et le tas.
//!
//! Un seul cœur tourne jusqu'au jalon 1.8 et les interruptions restent
//! masquées jusqu'au jalon 1.3 : le verrou n'est encore jamais disputé.
//! Règle, pour quand elles seront permises : prendre un verrou enregistre
//! le drapeau d'interruption (`RFLAGS.IF`) puis masque les interruptions ;
//! le rendre libère le verrou puis remet le drapeau tel qu'il était. Un
//! gestionnaire d'interruption ne peut donc jamais interrompre, sur le même
//! cœur, un code qui tient un verrou ; il pourrait donc allouer sans
//! interblocage, mais la règle des gestionnaires (module `trap`) le lui
//! interdit, comme de prendre un verrou ou de bloquer. Sur un chemin déjà entré
//! interruptions masquées, prendre et rendre un verrou les laisse
//! masquées. Les gardes se rendent dans l'ordre inverse de leur prise (ce
//! que fait la portée des variables en Rust) : le premier pris remet le
//! drapeau en dernier.
//!
//! Ordre de prise, pour qu'aucun chemin ne s'attende lui-même : tas, puis
//! tables du noyau (`vmm`), puis trames ; la console n'est jamais prise en
//! tenant l'un d'eux.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::cpu::{disable_interrupts, enable_interrupts, interrupts_enabled};

/// Verrou tournant minimal : un drapeau atomique protège la valeur ; les
/// interruptions sont masquées tant que le garde existe.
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

    /// Enregistre le drapeau d'interruption, masque les interruptions,
    /// puis attend que le verrou soit libre et le prend.
    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        let interrupts_were_enabled = interrupts_enabled();
        disable_interrupts();
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        SpinLockGuard {
            lock: self,
            interrupts_were_enabled,
        }
    }
}

/// Accès exclusif à la valeur ; libère le verrou quand il est détruit, puis
/// remet le drapeau d'interruption tel qu'il était à la prise.
pub struct SpinLockGuard<'a, T> {
    lock: &'a SpinLock<T>,
    interrupts_were_enabled: bool,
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
        if self.interrupts_were_enabled {
            enable_interrupts();
        }
    }
}

/// Contrôle de démarrage du verrou, silencieux s'il réussit, sur le chemin
/// entré interruptions masquées (le seul jusqu'au jalon 1.3) : elles le
/// sont encore après les verrous déjà pris et rendus (console, pour la
/// bannière), pendant qu'un verrou est tenu, et après qu'il est rendu.
/// Panique en nommant l'écart.
pub fn check_interrupt_masking() {
    if interrupts_enabled() {
        panic!("sync: interrupts enabled before milestone 1.3");
    }
    let lock = SpinLock::new(());
    {
        let _guard = lock.lock();
        if interrupts_enabled() {
            panic!("sync: interrupts enabled while a lock is held");
        }
    }
    if interrupts_enabled() {
        panic!("sync: interrupts enabled after unlock");
    }
}
