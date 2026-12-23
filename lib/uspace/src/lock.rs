//! Verrou d'espace utilisateur à attente par adresse (0.33.1) : attente
//! active bornée, puis sommeil sur le mot du verrou (`futex_wait`), réveil
//! d'un seul attendant au rendu (`futex_wake`). Le protocole est celui du
//! mutex 2 de Drepper (« Futexes are tricky ») et du `Mutex` de la std de
//! Rust sur futex : 0 libre, 1 pris, 2 pris avec des attendants possibles.
//!
//! Il remplace l'attente du tas de processus de `basalte-sys`, qui
//! bouclait sur `thread_yield` : chaque tour était un appel au noyau, qui
//! prenait son verrou global ; sur plusieurs cœurs, les fils en attente
//! le disputaient au détenteur et aux battements de tous les cœurs.
//!
//! Garanties : aucun réveil perdu (un fil qui dort a mis le mot à 2
//! avant de dormir, et le noyau ne l'endort que si le mot vaut encore 2 ;
//! le rendu qui voit 2 réveille un fil), et aucun appel au noyau sans
//! contention. Équité : le noyau réveille les dormeurs dans l'ordre
//! d'arrivée et chaque rendu contesté en réveille un, mais le fil réveillé
//! n'a pas de place réservée : il peut perdre le verrou au profit d'un fil
//! qui arrive (comme la std de Rust, et pour la même raison : un passage
//! de main forcé coûterait un changement de fil à chaque rendu). Rien ne
//! borne donc en théorie le nombre de fois qu'il perd ; il ne perd que si
//! un autre fil prend le verrou, ce qui fait avancer le programme (pas de
//! blocage), et les essais de concurrence mesurent la plus longue attente.
//! Priorités : un détenteur préempté n'est plus disputé en boucle (les
//! attendants dorment et lui laissent le cœur), mais aucune priorité
//! n'est héritée.

use core::sync::atomic::{AtomicU32, Ordering};

/// Libre.
pub const UNLOCKED: u32 = 0;
/// Pris, aucun attendant.
pub const LOCKED: u32 = 1;
/// Pris, des attendants peut-être endormis.
pub const CONTENDED: u32 = 2;

/// Relectures du mot avant de dormir. Entre deux relectures, l'attente
/// double (1, 2, 4… `spin_loop`, [`BACKOFF_MAX`] au plus) : les attendants
/// laissent la ligne du mot (et l'état qu'il protège) au cœur du
/// détenteur, qui peut reprendre le verrou chaud aussitôt après l'avoir
/// rendu ; ils ne le relisent pas à chaque cycle. Somme : environ deux
/// mille `spin_loop`, quelques microsecondes. Sur un seul cœur, le
/// détenteur ne tourne pas pendant ce temps : perdus, mais bornés.
pub const SPINS: u32 = 11;

/// Plus longue attente entre deux relectures, en `spin_loop`.
pub const BACKOFF_MAX: u32 = 1024;

/// Plus longue attente entre deux demandes de sommeil refusées par le
/// noyau, en `spin_loop` (environ 65 000 : quelques dizaines de
/// microsecondes). Le noyau prend une page au compte du processus au
/// premier sommeil d'un de ses fils ; compte épuisé, il refuse
/// (`QuotaExceeded`, `OutOfMemory`) et refusera encore. Sans ce recul, le
/// fil redemanderait aussitôt, une fois par tour : la boucle d'appels que
/// ce verrou supprime.
pub const REFUSED_BACKOFF_MAX: u32 = 1 << 16;

/// Ce que le verrou demande au noyau.
pub trait Futex {
    /// Dort tant que `word` vaut `value` (rend aussitôt sinon) ; un retour
    /// sans réveil est permis. Faux si le noyau a refusé d'endormir le fil
    /// faute de ressources (il n'a pas dormi, et le mot peut valoir encore
    /// `value`).
    fn wait(&self, word: &AtomicU32, value: u32) -> bool;
    /// Réveille au plus un fil qui dort sur `word`.
    fn wake_one(&self, word: &AtomicU32);
    /// Recul après un sommeil refusé : `spins` fois `spin_loop`. Les
    /// essais le remplacent pour relever les reculs.
    fn back_off(&self, spins: u32) {
        for _ in 0..spins {
            core::hint::spin_loop();
        }
    }
}

/// Verrou à attente par adresse, sans donnée : à l'appelant de protéger
/// son état entre [`FutexLock::lock`] et [`FutexLock::unlock`].
pub struct FutexLock {
    state: AtomicU32,
}

impl FutexLock {
    /// Verrou libre.
    pub const fn new() -> Self {
        Self {
            state: AtomicU32::new(UNLOCKED),
        }
    }

    /// Prend le verrou s'il est libre, sans attendre.
    pub fn try_lock(&self) -> bool {
        self.state
            .compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    }

    /// Prend le verrou : sans contention, un compare-échange et aucun
    /// appel au noyau.
    pub fn lock(&self, futex: &impl Futex) {
        if !self.try_lock() {
            self.lock_contended(futex);
        }
    }

    #[cold]
    fn lock_contended(&self, futex: &impl Futex) {
        let mut state = self.spin();
        if state == UNLOCKED && self.try_lock() {
            return;
        }
        // Recul après un sommeil refusé : il double à chaque refus de
        // suite, jusqu'à `REFUSED_BACKOFF_MAX`, et revient à zéro après un
        // vrai sommeil.
        let mut refused = 0;
        loop {
            // Le mot passe à 2 avant de dormir : le rendu saura qu'il doit
            // réveiller. Un 0 trouvé par l'échange : le verrou est à nous
            // (marqué 2, peut-être sans attendant : un réveil de trop au
            // rendu, jamais un de moins).
            if state != CONTENDED && self.state.swap(CONTENDED, Ordering::Acquire) == UNLOCKED {
                return;
            }
            if futex.wait(&self.state, CONTENDED) {
                refused = 0;
            } else {
                refused = (refused * 2).clamp(BACKOFF_MAX, REFUSED_BACKOFF_MAX);
                futex.back_off(refused);
            }
            state = self.spin();
        }
    }

    /// Attente active bornée tant que le verrou est pris sans attendant ;
    /// rend le dernier état vu.
    fn spin(&self) -> u32 {
        let (mut left, mut pause) = (SPINS, 1);
        loop {
            let state = self.state.load(Ordering::Relaxed);
            if state != LOCKED || left == 0 {
                return state;
            }
            for _ in 0..pause {
                core::hint::spin_loop();
            }
            pause = (pause * 2).min(BACKOFF_MAX);
            left -= 1;
        }
    }

    /// Rend le verrou, pris par l'appelant ; réveille un attendant s'il y
    /// en avait peut-être un.
    pub fn unlock(&self, futex: &impl Futex) {
        if self.state.swap(UNLOCKED, Ordering::Release) == CONTENDED {
            futex.wake_one(&self.state);
        }
    }

    /// Vrai si le verrou est pris.
    pub fn is_locked(&self) -> bool {
        self.state.load(Ordering::Relaxed) != UNLOCKED
    }

    /// Le mot, pour les essais.
    #[cfg(test)]
    pub(crate) fn state_for_tests(&self) -> &AtomicU32 {
        &self.state
    }
}

impl Default for FutexLock {
    fn default() -> Self {
        Self::new()
    }
}
