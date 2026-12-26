//! Verrou tournant du noyau, qui masque les interruptions tant qu'il est
//! tenu. Chaque structure partagée a le sien : la console, l'allocateur de
//! trames, les tables du noyau et le tas.
//!
//! Verrou sans file depuis 0.17.3 (`basalte_smp::SpinFlag`) : rendu, il
//! revient au premier cœur qui le voit libre, jamais à un suivant désigné
//! qu'un hyperviseur peut avoir suspendu. Pendant l'attente de KERNEL,
//! chaque cœur traite les demandes de son détenteur (en particulier
//! les invalidations de la TLB, servies par `smp::poll` sans
//! interruption : la boucle d'attente tourne interruptions masquées,
//! comme le reste du verrou ; texte corrigé par l'audit 0.28.0, qui
//! disait l'inverse). Règle : prendre un verrou enregistre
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
//! Ordre de prise, pour qu'aucun chemin ne s'attende lui-même : KERNEL, tas, puis
//! tables du noyau (`vmm`), puis trames ; la console n'est jamais prise en
//! tenant l'un d'eux.

use basalte_smp::SpinFlag;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
#[cfg(all(feature = "debug-syscalls", not(feature = "bench")))]
use core::sync::atomic::{AtomicBool, Ordering};

use basalte_trap::TIMER_VECTOR;
use basalte_tsc::tsc_cycles;

use crate::cpu::{self, disable_interrupts, enable_interrupts, interrupts_enabled};
use crate::{apic, timer};

/// Verrou tournant, interruptions masquées tant que le garde existe.
pub struct SpinLock<T> {
    flag: SpinFlag,
    kernel: bool,
    value: UnsafeCell<T>,
}

// SAFETY: l'accès à `value` ne passe que par `SpinLockGuard`, dont une seule
// instance peut exister à la fois (garantie par `flag`) ; partager le verrou
// entre fils revient donc à transférer `T`, d'où la borne `T: Send`.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(value: T) -> Self {
        Self {
            flag: SpinFlag::new(),
            kernel: false,
            value: UnsafeCell::new(value),
        }
    }

    /// Le verrou du noyau : son attente est mesurée (`smp: lock wait`), et
    /// sa garde envoie, avant de le rendre, les demandes d'invalidation
    /// notées pendant sa tenue (0.16.0). Toute attente de tout verrou sert
    /// la boîte aux lettres du cœur.
    pub const fn kernel(value: T) -> Self {
        Self {
            flag: SpinFlag::new(),
            kernel: true,
            value: UnsafeCell::new(value),
        }
    }

    /// Enregistre le drapeau d'interruption, masque les interruptions,
    /// puis attend que le verrou soit libre et le prend.
    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        let interrupts_were_enabled = interrupts_enabled();
        disable_interrupts();
        let measured = self.kernel && crate::smp::active();
        let start = if measured { cpu::rdtsc_unordered() } else { 0 };
        while !(self.flag.is_free() && self.flag.try_take()) {
            // Tout verrou, pas seulement celui du noyau (0.16.0) : le
            // détenteur du verrou du noyau qui attend un acquittement
            // d'invalidation peut tenir aussi celui-ci.
            crate::smp::poll();
            core::hint::spin_loop();
        }
        #[cfg(all(feature = "debug-syscalls", not(feature = "bench")))]
        if self.kernel {
            KERNEL_HELD[crate::entry::current_cpu()].store(true, Ordering::Relaxed);
        }
        if measured {
            crate::smp::waited(cpu::rdtsc_unordered().wrapping_sub(start));
        }
        SpinLockGuard {
            lock: self,
            local: core::marker::PhantomData,
            interrupts_were_enabled,
        }
    }

    /// [`SpinLock::lock`] sans attendre : `None` si le verrou est tenu. Pas
    /// pour le verrou du noyau, dont la prise est suivie.
    pub fn try_lock(&self) -> Option<SpinLockGuard<'_, T>> {
        debug_assert!(!self.kernel);
        let interrupts_were_enabled = interrupts_enabled();
        disable_interrupts();
        if self.flag.try_take() {
            return Some(SpinLockGuard {
                lock: self,
                local: core::marker::PhantomData,
                interrupts_were_enabled,
            });
        }
        if interrupts_were_enabled {
            enable_interrupts();
        }
        None
    }

    /// La valeur, que le verrou soit tenu ou non, sans le prendre ni le
    /// rendre : pour le seul gestionnaire de panique, qui ne doit pas se
    /// bloquer sur un verrou tenu par le code qu'il a interrompu.
    ///
    /// # Safety
    ///
    /// Plus rien d'autre ne doit pouvoir toucher la valeur : interruptions
    /// masquées, un seul cœur, et l'appelant ne rend jamais la main au
    /// code interrompu (qui tient peut-être un garde).
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn force(&self) -> &mut T {
        // SAFETY: exclusivité garantie par l'appelant (voir ci-dessus).
        unsafe { &mut *self.value.get() }
    }
}

/// Cœurs qui tiennent le verrou du noyau, dans les noyaux de développement
/// (hors bancs) seulement.
#[cfg(all(feature = "debug-syscalls", not(feature = "bench")))]
static KERNEL_HELD: [AtomicBool; basalte_smp::MAX_CPUS] =
    [const { AtomicBool::new(false) }; basalte_smp::MAX_CPUS];

/// Contrôle d'un travail long : panique si ce cœur tient le verrou du noyau.
#[cfg(all(feature = "debug-syscalls", not(feature = "bench")))]
pub fn check_kernel_lock_free(what: &str) {
    if KERNEL_HELD[crate::entry::current_cpu()].load(Ordering::Relaxed) {
        panic!("sync: {what} under the kernel lock");
    }
}

/// Accès exclusif à la valeur ; libère le verrou quand il est détruit, puis
/// remet le drapeau d'interruption tel qu'il était à la prise.
pub struct SpinLockGuard<'a, T> {
    lock: &'a SpinLock<T>,
    // Le drapeau IF doit être rétabli sur le même processeur.
    local: core::marker::PhantomData<*mut ()>,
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
        // Verrou du noyau : les autres cœurs ont perdu toute traduction
        // retirée ou réduite pendant sa tenue avant qu'il ne soit rendu
        // (0.16.0).
        if self.lock.kernel {
            crate::smp::tlb_complete();
            #[cfg(all(feature = "debug-syscalls", not(feature = "bench")))]
            KERNEL_HELD[crate::entry::current_cpu()].store(false, Ordering::Relaxed);
        }
        self.lock.flag.release();
        if self.interrupts_were_enabled {
            enable_interrupts();
        }
    }
}

/// Contrôle de démarrage du verrou, silencieux s'il réussit, sur le chemin
/// entré interruptions masquées (le seul avant la minuterie) : elles le
/// sont encore après les verrous déjà pris et rendus (console, pour la
/// bannière), pendant qu'un verrou est tenu, et après qu'il est rendu.
/// Panique en nommant l'écart.
pub fn check_interrupt_masking() {
    if interrupts_enabled() {
        panic!("sync: interrupts enabled after the banner's unlock");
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

/// Attente au plus longue d'un battement de la minuterie pendant
/// [`check_interrupts_with_timer`] : 1 s, cent fois la période.
const TICK_WAIT_US: u64 = 1_000_000;

/// Contrôle de démarrage du verrou interruptions permises, silencieux s'il
/// réussit, la minuterie battant (`timer::check` passé) et interruptions
/// masquées à l'appel :
/// - entré interruptions permises, un verrou les masque pendant sa tenue
///   et les permet de nouveau à son rendu ;
/// - deux verrous imbriqués, rendus dans l'ordre inverse : masquées tant
///   que l'un est tenu, permises après le rendu du premier pris ;
/// - un battement arrivé pendant la tenue (bit de l'IRR levé, attendu au
///   plus `TICK_WAIT_US` au TSC) n'est pas servi avant le rendu, et l'est
///   dès le rendu (servi au plus tard à la fin de l'instruction qui suit
///   `sti`).
///
/// Panique en nommant l'écart. Interruptions masquées au retour.
pub fn check_interrupts_with_timer(tsc_hz: u64) {
    if interrupts_enabled() {
        panic!("sync: interrupts enabled before the lock check");
    }
    let outer = SpinLock::new(());
    let inner = SpinLock::new(());
    enable_interrupts();
    {
        let _guard = outer.lock();
        if interrupts_enabled() {
            panic!("sync: interrupts enabled while a lock is held");
        }
    }
    if !interrupts_enabled() {
        panic!("sync: interrupts not enabled again after unlock");
    }
    {
        let _outer = outer.lock();
        {
            let _inner = inner.lock();
        }
        if interrupts_enabled() {
            panic!("sync: interrupts enabled after the inner unlock");
        }
    }
    if !interrupts_enabled() {
        panic!("sync: interrupts not enabled again after the outer unlock");
    }
    let served = {
        let _guard = outer.lock();
        let before = timer::ticks();
        let deadline = cpu::rdtsc().saturating_add(tsc_cycles(tsc_hz, TICK_WAIT_US));
        while !apic::pending(TIMER_VECTOR) {
            if cpu::rdtsc() > deadline {
                panic!("sync: no timer tick pending within 1 s");
            }
            core::hint::spin_loop();
        }
        if timer::ticks() != before {
            panic!("sync: timer tick served while a lock is held");
        }
        before
    };
    // Le rendu a exécuté `sti` : le battement en attente est servi à la
    // fin de l'instruction qui le suit, au plus tard ce `nop`.
    cpu::instruction_boundary();
    if timer::ticks() == served {
        panic!("sync: pending timer tick not served after unlock");
    }
    disable_interrupts();
}
