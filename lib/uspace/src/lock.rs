//! Verrou d'espace utilisateur à attente par adresse (0.33.1, refait en
//! 0.33.2) : attente active courte et adaptative, puis sommeil sur le mot
//! du verrou (`futex_wait`), réveil d'un seul dormeur au rendu
//! (`futex_wake`), et seulement s'il y en a un.
//!
//! **Le mot.** Bit 0 ([`HELD`]) : pris. Bit 1 ([`WAKING`]) : un réveil
//! est parti, et le fil réveillé n'est pas encore revenu ; c'est lui qui
//! le baisse, en se désinscrivant (`futex_wait` rendu par un réveil). Un
//! réveil qui ne trouve personne d'endormi (l'inscrit n'a pas encore
//! atteint le noyau) baisse le bit lui-même et refait sa décision après
//! une pause qui double : sans cela, un inscrit qui s'endort juste après
//! ne serait plus réveillé par personne (trouvé par le modèle). Au-dessus : le
//! nombre de dormeurs inscrits, en pas de [`SLEEPER`]. Les trois états de
//! 0.33.1 restent : libre (0), pris sans dormeur (1), pris avec dormeurs
//! (au moins [`CONTENDED`]) ; le dernier dormeur qui sort ramène le mot à
//! « pris » ou « libre » : l'état « disputé » ne survit pas aux dormeurs.
//! Le rendu retire le bit « pris » par une seule opération atomique, qui
//! lui rend aussi le nombre de dormeurs : il appelle `futex_wake` seulement
//! si un dormeur est inscrit, si aucun réveil n'est déjà en route, et si
//! personne n'a repris le verrou entre-temps (le nouveau détenteur
//! réveillera à son tour). Sans le bit « réveil en route », chaque rendu
//! fait pendant qu'un fil réveillé n'a pas encore tourné réveillerait
//! encore : mesuré, des centaines de milliers d'appels pour quelques
//! sommeils.
//!
//! Pourquoi le compte est dans le mot, et pas à côté : un compteur séparé
//! obligerait le dernier dormeur à faire retomber l'état en deux temps
//! (lire le compteur, puis réécrire le mot), et un dormeur arrivé entre
//! les deux dormirait sur un mot que plus aucun rendu ne réveillerait,
//! sauf à relire le compteur à chaque rendu (une seconde ligne de cache
//! par section critique). Dans le mot, une seule opération décide.
//!
//! **Ce que 0.33.1 faisait mal** (mesuré par Pyrite, jamais publié) : le
//! mutex 2 de Drepper marque le mot à 2 dès qu'un fil a dormi, et le fil
//! réveillé le prend à 2 ; tant que la contention dure, chaque rendu
//! appelait `futex_wake`, même sans personne d'endormi, et chaque attente
//! qui durait plus de onze relectures appelait `futex_wait` : deux appels
//! au noyau par section critique, chacun sous le verrou global du noyau.
//!
//! **Attente active.** Avant de s'inscrire, un fil relit le mot au plus
//! `budget` fois (un `spin_loop` entre deux relectures) et prend le verrou
//! dès qu'il est libre. Le budget s'adapte, par verrou : une attente
//! réussie après `n` relectures rapproche l'estimation de `n` (d'un
//! huitième de l'écart), une attente vaine la divise par deux ; le budget
//! vaut deux fois l'estimation plus [`SPIN_MIN`], au plus [`SPIN_MAX`]. Sur
//! un seul cœur (le détenteur ne tourne pas pendant qu'on attend), les
//! attentes échouent et le budget retombe au minimum ; sur plusieurs, il
//! suit la durée des sections critiques. Les bornes sont mesurées (voir le
//! CHANGELOG de 0.33.2).
//!
//! **Garanties.** Aucun réveil perdu : un dormeur s'inscrit par une
//! opération atomique sur le mot avant de dormir, et le noyau ne l'endort
//! que si le mot vaut encore ce qu'il a vu ; tout rendu postérieur à
//! l'inscription la lit. Aucun appel au noyau sans contention, aucun réveil
//! sans dormeur inscrit, un seul réveil en route à la fois. Équité : un fil réveillé n'a pas de place
//! réservée, il peut perdre le verrou au profit d'un fil qui arrive (comme
//! la std de Rust) ; il ne perd que si un autre fil le prend, ce qui fait
//! avancer le programme. Aucune priorité héritée.

use core::sync::atomic::{AtomicU32, Ordering};

/// Bit « pris » du mot.
pub const HELD: u32 = 1;
/// Bit « réveil en route » du mot.
pub const WAKING: u32 = 2;
/// Pas d'un dormeur inscrit dans le mot.
pub const SLEEPER: u32 = 4;
/// Libre, sans dormeur.
pub const UNLOCKED: u32 = 0;
/// Pris, sans dormeur.
pub const LOCKED: u32 = HELD;
/// Pris avec un dormeur, sans réveil en route (le plus petit mot
/// « disputé »).
pub const CONTENDED: u32 = HELD + SLEEPER;

/// Budget minimal de l'attente active, en relectures. Bornes mesurées
/// (0.33.2, tas de 4 fils, 1 et 4 processeurs, avec et sans KVM ; 0/0,
/// 2/8, 4/16, 8/32, 16/64, 4/12 avec pause 256, 4/16 avec pause 4, 16/1024)
/// : 4/16 sans pause est le meilleur ou à 10 % du meilleur dans chaque
/// colonne ; sans attente (0/0), 10 à 40 % plus lent sur 4 processeurs ;
/// plus long (16/64 et au-delà), la ligne du mot disputée coûte plus que
/// le sommeil évité.
pub const SPIN_MIN: u32 = 4;
/// Budget maximal de l'attente active, en relectures.
pub const SPIN_MAX: u32 = 16;
/// Plus longue pause entre deux relectures, en `spin_loop` : la pause
/// double à chaque relecture, de 1 à `PAUSE_MAX`. Mesuré : une pause plus
/// longue (4, 64, 256) ne fait que retarder la prise.
pub const PAUSE_MAX: u32 = 1;

/// Première pause, en `spin_loop`, avant de refaire un réveil qui n'a
/// trouvé personne d'endormi ; elle double jusqu'à
/// [`EMPTY_WAKE_PAUSE_MAX`].
pub const EMPTY_WAKE_PAUSE_MIN: u32 = 64;

/// Réveils vides de suite avant que le rendu cède le processeur
/// ([`Futex::yield_now`]) à chaque nouvel essai (relecture de 0.33.2 : un
/// inscrit préempté entre son inscription et son appel faisait refaire au
/// rendu des réveils vides sans borne).
pub const EMPTY_WAKES_BEFORE_YIELD: u32 = 4;

/// Plus longue pause entre deux réveils sans dormeur.
pub const EMPTY_WAKE_PAUSE_MAX: u32 = 1 << 14;

/// Plus longue attente entre deux demandes de sommeil refusées par le
/// noyau, en `spin_loop` (environ 65 000 : quelques dizaines de
/// microsecondes). Le noyau prend une page au compte du processus au
/// premier sommeil d'un de ses fils ; compte épuisé, il refuse
/// (`QuotaExceeded`, `OutOfMemory`) et refusera encore. Sans ce recul, le
/// fil redemanderait aussitôt. Une fois ce recul atteint, le fil cède
/// aussi le processeur ([`Futex::yield_now`]) après chaque recul.
pub const REFUSED_BACKOFF_MAX: u32 = 1 << 16;

/// Premier recul après un sommeil refusé, en `spin_loop`.
pub const REFUSED_BACKOFF_MIN: u32 = 1024;

/// Comment une attente a fini.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Le fil a dormi et un réveil l'a tiré du sommeil.
    Woken,
    /// Le fil n'a pas dormi (le mot ne valait plus la valeur), ou il est
    /// revenu sans réveil.
    Changed,
    /// Le noyau a refusé d'endormir le fil faute de ressources.
    Refused,
}

/// Ce que le verrou demande au noyau.
pub trait Futex {
    /// Dort tant que `word` vaut `value` (rend aussitôt sinon).
    fn wait(&self, word: &AtomicU32, value: u32) -> Wait;
    /// Réveille au plus un fil qui dort sur `word` ; vrai si un fil a été
    /// réveillé.
    fn wake_one(&self, word: &AtomicU32) -> bool;
    /// Recul après un sommeil refusé : `spins` fois `spin_loop`. Les
    /// essais le remplacent pour relever les reculs.
    fn back_off(&self, spins: u32) {
        for _ in 0..spins {
            core::hint::spin_loop();
        }
    }
    /// Cède le processeur : après [`EMPTY_WAKES_BEFORE_YIELD`] réveils
    /// vides, l'inscrit attendu a sans doute perdu son cœur ; le rendu le
    /// laisse tourner au lieu de refaire des réveils vides jusqu'à ce que
    /// l'ordonnanceur le reprenne. Aussi après chaque sommeil refusé, une
    /// fois le recul au plus long ([`REFUSED_BACKOFF_MAX`]).
    fn yield_now(&self) {}
}

/// Verrou à attente par adresse, sans donnée : à l'appelant de protéger
/// son état entre [`FutexLock::lock`] et [`FutexLock::unlock`].
pub struct FutexLock {
    state: AtomicU32,
    /// Estimation des relectures qu'une attente active réussie demande.
    spins: AtomicU32,
}

impl FutexLock {
    /// Verrou libre.
    pub const fn new() -> Self {
        Self {
            state: AtomicU32::new(UNLOCKED),
            spins: AtomicU32::new(0),
        }
    }

    /// Prend le verrou s'il est libre, sans attendre (même avec des
    /// dormeurs inscrits : ils ne gardent pas de place).
    pub fn try_lock(&self) -> bool {
        let mut w = self.state.load(Ordering::Relaxed);
        while w & HELD == 0 {
            match self.state.compare_exchange_weak(
                w,
                w | HELD,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(now) => w = now,
            }
        }
        false
    }

    /// Prend le verrou : sans contention, un compare-échange et aucun
    /// appel au noyau.
    pub fn lock(&self, futex: &impl Futex) {
        if self
            .state
            .compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            self.lock_contended(futex);
        }
    }

    #[cold]
    fn lock_contended(&self, futex: &impl Futex) {
        let mut refused = 0;
        loop {
            if self.spin() {
                return;
            }
            // Inscrit : tout rendu postérieur verra ce dormeur.
            let mut w = self.state.fetch_add(SLEEPER, Ordering::Relaxed) + SLEEPER;
            let waited = loop {
                if w & HELD != 0 {
                    break futex.wait(&self.state, w);
                }
                // Libre : le prendre et se désinscrire d'un coup.
                match self.state.compare_exchange_weak(
                    w,
                    (w - SLEEPER) | HELD,
                    Ordering::Acquire,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => return,
                    Err(now) => w = now,
                }
            };
            // Désinscrit, puis retente comme un fil qui arrive. Le fil que
            // le réveil a tiré du sommeil baisse aussi « réveil en route »
            // : un seul réveil est en vol à la fois.
            match waited {
                Wait::Woken => self.leave_waking(SLEEPER),
                Wait::Changed | Wait::Refused => {
                    self.state.fetch_sub(SLEEPER, Ordering::Relaxed);
                }
            }
            if waited == Wait::Refused {
                refused = (refused * 2).clamp(REFUSED_BACKOFF_MIN, REFUSED_BACKOFF_MAX);
                futex.back_off(refused);
                // Au recul le plus long, le refus dure (compte épuisé, ou
                // erreur durable de l'appel) : le processeur est cédé après
                // chaque recul, l'attente n'est plus seulement active
                // (relecture de f7c47dc, m-f).
                if refused == REFUSED_BACKOFF_MAX {
                    futex.yield_now();
                }
            } else {
                refused = 0;
            }
        }
    }

    /// Attente active adaptative ; vrai si le verrou a été pris.
    /// L'estimation est lue et écrite sans synchronisation : deux
    /// attendants peuvent s'écraser, l'estimation reste une valeur que
    /// l'un d'eux a calculée.
    fn spin(&self) -> bool {
        let estimate = self.spins.load(Ordering::Relaxed);
        let mut pause = 1;
        for n in 0..budget(estimate) {
            if self.try_lock() {
                self.learn(estimate, Some(n));
                return true;
            }
            for _ in 0..pause {
                core::hint::spin_loop();
            }
            pause = (pause * 2).min(PAUSE_MAX);
        }
        self.learn(estimate, None);
        false
    }

    /// Range l'estimation suivante, sans écrire si elle ne change pas : la
    /// ligne du verrou n'est pas reprise pour rien.
    fn learn(&self, estimate: u32, outcome: Option<u32>) {
        let next = learned(estimate, outcome);
        if next != estimate {
            self.spins.store(next, Ordering::Relaxed);
        }
    }

    /// Budget d'attente active que le verrou donnera au prochain attendant.
    pub fn spin_budget(&self) -> u32 {
        budget(self.spins.load(Ordering::Relaxed))
    }

    /// Rend le verrou, pris par l'appelant ; réveille un dormeur s'il y en
    /// a un d'inscrit et qu'aucun réveil n'est en route.
    pub fn unlock(&self, futex: &impl Futex) {
        let old = self.state.fetch_sub(HELD, Ordering::Release);
        if old >= SLEEPER && old & WAKING == 0 {
            self.wake(futex);
        }
    }

    /// Lève « réveil en route » et réveille un dormeur, sauf si plus aucun
    /// n'est inscrit, si un réveil est déjà en route, ou si le verrou est
    /// repris (son détenteur réveillera en le rendant). Si le réveil n'a
    /// trouvé personne d'endormi (l'inscrit ne dormait pas encore), le bit
    /// est baissé ici et la décision refaite : l'inscrit a pu s'endormir
    /// entre-temps, et aucun rendu ne le réveillerait plus. La boucle finit
    /// : un inscrit qui ne dort pas voit le mot changer, se désinscrit ou
    /// prend le verrou.
    ///
    /// **Sans borne si un inscrit ne revient jamais** (relecture de
    /// 0.34.0, m2) : un fil arrêté pour toujours entre son inscription et
    /// son `futex_wait` ferait tourner ce rendu en réveils vides et en
    /// `thread_yield`. Inatteignable aujourd'hui : Basalte n'a aucun appel
    /// qui termine un fil seul de l'extérieur, ni qui le suspende (un fil
    /// ne finit que par `thread_exit`, qu'il appelle lui-même hors du
    /// verrou, ou avec tout son processus), et le tas interdit à un
    /// gestionnaire de faute de finir le fil seul. Le deviendrait : un
    /// appel qui tue ou suspend un fil seul (prévu pour le contrôle des
    /// tâches de brush, au niveau du processus entier, ce qui laisse la
    /// boucle inatteignable). Un tel appel devra désinscrire le fil, ou
    /// borner cette boucle.
    #[cold]
    fn wake(&self, futex: &impl Futex) {
        let mut w = self.state.load(Ordering::Relaxed);
        let mut pause = EMPTY_WAKE_PAUSE_MIN;
        let mut empty = 0;
        loop {
            if w < SLEEPER || w & (WAKING | HELD) != 0 {
                return;
            }
            match self.state.compare_exchange_weak(
                w,
                w | WAKING,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Err(now) => w = now,
                Ok(_) => {
                    if futex.wake_one(&self.state) {
                        return;
                    }
                    self.leave_waking(0);
                    // L'inscrit n'a pas encore atteint le noyau : lui
                    // laisser le temps avant de réessayer, sans quoi un
                    // inscrit suspendu par l'ordonnanceur ferait tourner ce
                    // rendu en appels vides.
                    empty += 1;
                    if empty >= EMPTY_WAKES_BEFORE_YIELD {
                        futex.yield_now();
                    } else {
                        for _ in 0..pause {
                            core::hint::spin_loop();
                        }
                        pause = (pause * 2).min(EMPTY_WAKE_PAUSE_MAX);
                    }
                    w = self.state.load(Ordering::Relaxed);
                }
            }
        }
    }

    /// Retire `sleeper` (0 ou [`SLEEPER`]) du mot, et « réveil en route »
    /// **s'il est levé** (relecture de 0.34.0, m1). Le mot est privé au
    /// verrou, mais un `futex_wake` venu d'ailleurs (un autre fil du même
    /// processus, par erreur) peut réveiller un dormeur sans que le bit
    /// soit levé : une soustraction aveugle emprunterait alors au compte
    /// des dormeurs, et plus aucun rendu ne réveillerait personne. Ainsi
    /// borné, un tel réveil ne coûte au pire qu'un réveil de plus : le bit
    /// baissé un peu tôt laisse un autre rendu réveiller pendant qu'un
    /// réveil est encore en route.
    fn leave_waking(&self, sleeper: u32) {
        let mut w = self.state.load(Ordering::Relaxed);
        loop {
            let next = (w - sleeper) & !WAKING;
            match self
                .state
                .compare_exchange_weak(w, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return,
                Err(now) => w = now,
            }
        }
    }

    /// Vrai si le verrou est pris.
    pub fn is_locked(&self) -> bool {
        self.state.load(Ordering::Relaxed) & HELD != 0
    }

    /// Dormeurs inscrits.
    pub fn sleepers(&self) -> u32 {
        self.state.load(Ordering::Relaxed) / SLEEPER
    }

    /// Le mot, pour les essais.
    #[cfg(test)]
    pub(crate) fn state_for_tests(&self) -> &AtomicU32 {
        &self.state
    }
}

/// Unité de l'estimation : un seizième de relecture (virgule fixe). En
/// entiers, un huitième d'un écart de moins de 8 relectures valait zéro, et
/// l'estimation ne quittait jamais 0 (relecture de 0.33.2).
pub const ESTIMATE_ONE: u32 = 16;

/// Budget d'attente active pour l'estimation `estimate` (en
/// [`ESTIMATE_ONE`]) : deux fois l'estimation plus [`SPIN_MIN`], au plus
/// [`SPIN_MAX`].
pub const fn budget(estimate: u32) -> u32 {
    let b = (estimate / (ESTIMATE_ONE / 2)).saturating_add(SPIN_MIN);
    if b < SPIN_MAX { b } else { SPIN_MAX }
}

/// Estimation suivante : `Some(n)`, le verrou pris après `n` relectures
/// (l'estimation se rapproche de `n` d'un huitième de l'écart, au moins
/// d'une unité) ; `None`, attente vaine (l'estimation est divisée par
/// deux).
pub const fn learned(estimate: u32, outcome: Option<u32>) -> u32 {
    match outcome {
        Some(n) => {
            let target = n.saturating_mul(ESTIMATE_ONE);
            if target >= estimate {
                estimate + (target - estimate).div_ceil(8)
            } else {
                estimate - (estimate - target).div_ceil(8)
            }
        }
        None => estimate / 2,
    }
}

impl Default for FutexLock {
    fn default() -> Self {
        Self::new()
    }
}
