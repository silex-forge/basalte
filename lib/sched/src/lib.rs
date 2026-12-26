//! Ordonnanceur de Basalte, sans matériel (jalon 1.5, plan « Ordonnanceur
//! (`basalte-sched`) ») : files d'exécution par bande, tourniquet d'un
//! battement et préemption, roue des échéances, temps.
//!
//! Un fil est désigné par un mot non nul (l'adresse de son enregistrement
//! dans le noyau) ; ses liens sont des mots de cet enregistrement, lus et
//! écrits par [`Links`] : aucune file n'a de capacité propre, insertion et
//! retrait sont en O(1). Une structure par cœur (files, roue) : le jalon
//! 1.8 en fait une par cœur sans rien changer ici.
#![no_std]
#![forbid(unsafe_code)]

mod fine;

pub use fine::{
    EVENT_FLOOR_NS, EVENT_REST_MAX_NS, FINE_AHEAD, FINE_NS, FINE_PER_TICK, FINE_SLOTS, Fine,
    FineLinks, covers, event_rest, fine_advance, fine_insert, fine_remove, held, next_tick,
    unit_at_or_after, unserved,
};

/// Nombre de bandes de priorité (N16) : 0 `kernel`, 1 `services`,
/// 2 `session`, 3 `applications` ; un numéro plus petit gagne.
pub const BANDS: usize = 4;
/// Durée d'un battement, et d'une tranche du tourniquet : 10 ms.
pub const TICK_NS: u64 = 10_000_000;
/// Cases de la roue des échéances : une par battement.
pub const WHEEL_SLOTS: u64 = 256;
/// Battements d'une période : une case de l'étage lointain de la roue.
/// Deux périodes tiennent dans l'étage proche.
const PERIOD: u64 = WHEEL_SLOTS / 2;
/// Cases de l'étage lointain, une par période (163 s en tout).
const FAR_SLOTS: u64 = 128;
/// Échéances lointaines lues au plus par battement (0.36.0, constat C3 de
/// l'audit).
pub const FAR_STEP: u64 = 128;

/// Bande d'un fil, `0..BANDS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Band(u8);

impl Band {
    /// La bande la moins prioritaire (`applications`).
    pub const LAST: Self = Self(BANDS as u8 - 1);

    /// La bande `n`, si elle existe.
    pub const fn new(n: u64) -> Option<Self> {
        if n < BANDS as u64 {
            Some(Self(n as u8))
        } else {
            None
        }
    }

    /// Numéro de la bande.
    pub const fn number(self) -> u64 {
        self.0 as u64
    }
}

/// Mots de liaison d'un fil, rangés par le noyau dans son enregistrement.
/// File d'exécution et roue ne se recouvrent pas : un fil prêt n'attend
/// pas d'échéance.
pub trait Links: WheelLinks {
    /// Suivant dans la file d'exécution (0 : dernier).
    fn next(&self, t: u64) -> u64;
    fn set_next(&mut self, t: u64, next: u64);
    /// Précédent dans la file d'exécution (0 : premier) : un fil se retire
    /// de sa file en temps constant ([`RunQueues::remove`]).
    fn prev(&self, t: u64) -> u64;
    fn set_prev(&mut self, t: u64, prev: u64);
}

/// Mots de liaison d'une entrée de la roue des échéances (un fil, ou un
/// groupe de budget qui attend sa période suivante).
pub trait WheelLinks {
    /// Voisins dans la case de la roue (0 : aucun).
    fn wheel_prev(&self, t: u64) -> u64;
    fn set_wheel_prev(&mut self, t: u64, prev: u64);
    fn wheel_next(&self, t: u64) -> u64;
    fn set_wheel_next(&mut self, t: u64, next: u64);
    /// Échéance, en battements.
    fn deadline(&self, t: u64) -> u64;
    fn set_deadline(&mut self, t: u64, tick: u64);
}

/// Files d'exécution d'un cœur : une file par bande, premier arrivé
/// premier servi.
#[derive(Clone, Debug, Default)]
pub struct RunQueues {
    head: [u64; BANDS],
    tail: [u64; BANDS],
}

impl RunQueues {
    pub const fn new() -> Self {
        Self {
            head: [0; BANDS],
            tail: [0; BANDS],
        }
    }

    /// Met le fil `t` (non nul, dans aucune file) au bout de la file de sa
    /// bande.
    pub fn push(&mut self, l: &mut impl Links, t: u64, band: Band) {
        let b = band.0 as usize;
        l.set_next(t, 0);
        l.set_prev(t, self.tail[b]);
        if self.tail[b] == 0 {
            self.head[b] = t;
        } else {
            l.set_next(self.tail[b], t);
        }
        self.tail[b] = t;
    }

    /// Premier fil de la file de la bande `band` (0 : vide).
    pub fn head(&self, band: Band) -> u64 {
        self.head[band.0 as usize]
    }

    /// Bande la plus prioritaire dont la file n'est pas vide.
    pub fn best(&self) -> Option<Band> {
        (0..BANDS)
            .find(|&b| self.head[b] != 0)
            .map(|b| Band(b as u8))
    }

    /// Retire et rend le premier fil de la bande la plus prioritaire.
    pub fn pop(&mut self, l: &mut impl Links) -> Option<(u64, Band)> {
        let band = self.best()?;
        let b = band.0 as usize;
        let t = self.head[b];
        self.remove(l, t, band);
        Some((t, band))
    }

    /// Retire le fil `t` de la file de la bande `band`, où il est.
    pub fn remove(&mut self, l: &mut impl Links, t: u64, band: Band) {
        let b = band.0 as usize;
        let (prev, next) = (l.prev(t), l.next(t));
        if prev == 0 {
            self.head[b] = next;
        } else {
            l.set_next(prev, next);
        }
        if next == 0 {
            self.tail[b] = prev;
        } else {
            l.set_prev(next, prev);
        }
        l.set_next(t, 0);
        l.set_prev(t, 0);
    }

    /// Têtes et queues des listes, une par bande, pour les ranger hors de
    /// la structure (enregistrement d'un groupe de budget).
    pub const fn parts(&self) -> ([u64; BANDS], [u64; BANDS]) {
        (self.head, self.tail)
    }

    /// Listes rangées par [`RunQueues::parts`].
    pub const fn from_parts(head: [u64; BANDS], tail: [u64; BANDS]) -> Self {
        Self { head, tail }
    }

    /// Au battement, le fil courant de bande `current` (aucun : le cœur
    /// est au repos) cède-t-il ? Oui si un fil prêt est d'une bande au
    /// moins aussi prioritaire : tourniquet d'un battement à bande égale,
    /// la plus prioritaire gagne.
    pub fn preempt_at_tick(&self, current: Option<Band>) -> bool {
        match (self.best(), current) {
            (Some(ready), Some(current)) => ready <= current,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }
}

/// Un réveil d'un fil de bande `woken` lève-t-il `need_resched` contre le
/// fil courant de bande `current` ? Seulement s'il est strictement plus
/// prioritaire (à bande égale, le tourniquet attend le battement).
pub fn preempt_on_wake(woken: Band, current: Option<Band>) -> bool {
    current.is_none_or(|c| woken < c)
}

/// Roue des échéances, à deux étages (0.36.0, constat C3 de l'audit : la
/// roue d'un seul étage relisait à chaque tour toutes les échéances
/// lointaines de sa case, sans borne). Étage proche : `WHEEL_SLOTS` cases
/// d'un battement, qui ne portent que des échéances à moins d'un tour,
/// donc échues quand leur case est servie. Étage lointain : `FAR_SLOTS`
/// cases d'une période ; une case se vide dans l'étage proche une période
/// d'avance, au plus [`FAR_STEP`] lectures par battement. Au-delà de
/// `FAR_STEP * PERIOD` (16 384) échéances d'une même case, celles qui
/// restent sont en retard, avec les lointaines qui les suivent ; jamais
/// celles déjà dans l'étage proche. Fils chaînés dans les deux sens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wheel {
    near: [u64; WHEEL_SLOTS as usize],
    far: [u64; FAR_SLOTS as usize],
    /// Dernier battement servi.
    now: u64,
    /// Dernière période dont la case lointaine est vidée.
    emptied: u64,
    /// Prochain fil à lire dans la case de la période suivante, commencée
    /// (0 : pas commencée).
    cursor: u64,
}

impl Default for Wheel {
    fn default() -> Self {
        Self::new()
    }
}

/// Case proche d'une échéance.
const fn near_slot(tick: u64) -> usize {
    (tick % WHEEL_SLOTS) as usize
}

/// Case lointaine d'une période.
const fn far_slot(period: u64) -> usize {
    (period % FAR_SLOTS) as usize
}

/// Inscrit `t` en tête de la liste `head`.
fn chain(head: &mut u64, l: &mut impl WheelLinks, t: u64) {
    l.set_wheel_prev(t, 0);
    l.set_wheel_next(t, *head);
    if *head != 0 {
        l.set_wheel_prev(*head, t);
    }
    *head = t;
}

impl Wheel {
    pub const fn new() -> Self {
        Self::served_to(0)
    }

    /// Roue vide, servie jusqu'au battement `now` (moins d'une période).
    pub const fn served_to(now: u64) -> Self {
        Self {
            near: [0; WHEEL_SLOTS as usize],
            far: [0; FAR_SLOTS as usize],
            now,
            emptied: 0,
            cursor: 0,
        }
    }

    /// Dernier battement servi.
    pub const fn now(&self) -> u64 {
        self.now
    }

    /// Premier fil de chaque case, proches puis lointaines, 0 si vide :
    /// pour parcourir la roue (tests d'invariants).
    pub fn heads(&self) -> impl Iterator<Item = u64> {
        self.near.iter().chain(&self.far).copied()
    }

    /// Vrai si aucun fil n'est inscrit : une tête lue par case.
    pub fn is_empty(&self) -> bool {
        self.heads().all(|head| head == 0)
    }

    /// Inscrit le fil `t` (dans aucune case) pour le battement `tick`. Un
    /// battement déjà servi le sera au prochain [`Wheel::advance`].
    pub fn insert(&mut self, l: &mut impl WheelLinks, t: u64, tick: u64) {
        let tick = tick.max(self.now + 1);
        l.set_deadline(t, tick);
        // Période déjà vidée dans l'étage proche, ou en train de l'être (la
        // borne d'un service a arrêté `now` derrière elle) : proche aussi.
        let period = tick / PERIOD;
        let passed = period <= self.emptied + u64::from(self.cursor != 0);
        let head = if tick - self.now < WHEEL_SLOTS || passed {
            &mut self.near[near_slot(tick)]
        } else {
            &mut self.far[far_slot(period)]
        };
        chain(head, l, t);
    }

    /// Retire le fil `t`, inscrit par [`Wheel::insert`].
    pub fn remove(&mut self, l: &mut impl WheelLinks, t: u64) {
        let (prev, next) = (l.wheel_prev(t), l.wheel_next(t));
        if t == self.cursor {
            // Dernier de sa case : elle est lue jusqu'au bout, sa période
            // est vidée. La relire depuis sa tête laisserait qui réarme ses
            // échéances retenir la roue sans fin ; ce qui s'est inscrit en
            // tête depuis le début de la lecture est dû un tour plus tard.
            self.cursor = next;
            self.emptied += u64::from(next == 0);
        }
        if prev == 0 {
            let near = &mut self.near[near_slot(l.deadline(t))];
            if *near == t {
                *near = next;
            } else {
                self.far[far_slot(l.deadline(t) / PERIOD)] = next;
            }
        } else {
            l.set_wheel_next(prev, next);
        }
        if next != 0 {
            l.set_wheel_prev(next, prev);
        }
        l.set_wheel_prev(t, 0);
        l.set_wheel_next(t, 0);
    }

    /// Vide dans l'étage proche les cases lointaines des périodes jusqu'à
    /// celle qui suit le battement `tick`, au plus `budget` lectures. Vrai
    /// si une période déjà commencée à `tick` n'est pas vidée : des échues
    /// peuvent y rester.
    fn bring_near<L: WheelLinks>(&mut self, l: &mut L, tick: u64, mut budget: u64) -> bool {
        let last = tick / PERIOD + 1;
        // Après un trou de plus d'un tour lointain, une lecture de chaque
        // case suffit.
        if last - self.emptied.min(last) > FAR_SLOTS {
            self.emptied = last - FAR_SLOTS;
            self.cursor = 0;
        }
        while self.emptied < last {
            let period = self.emptied + 1;
            let mut t = match self.cursor {
                0 => self.far[far_slot(period)],
                t => t,
            };
            while t != 0 {
                if budget == 0 {
                    self.cursor = t;
                    return period <= tick / PERIOD;
                }
                budget -= 1;
                let next = l.wheel_next(t);
                let deadline = l.deadline(t);
                if deadline / PERIOD <= period {
                    self.cursor = 0;
                    self.remove(l, t);
                    // Celle d'une case lue en retard passe au battement
                    // suivant.
                    let at = deadline.max(self.now + 1);
                    l.set_deadline(t, at);
                    chain(&mut self.near[near_slot(at)], l, t);
                }
                t = next;
            }
            self.cursor = 0;
            self.emptied = period;
        }
        false
    }

    /// Sert les battements jusqu'à `tick` compris : chaque fil dont
    /// l'échéance est atteinte est retiré et passé à `expired`, au plus
    /// `limit` par appel. Borne atteinte, la roue s'arrête au battement
    /// en cours (`now` juste avant lui) : l'appel suivant reprend sa case,
    /// rien n'est perdu ; un échu attend au plus `n / limit` appels de plus
    /// pour `n` échus devant lui. Vrai si une borne a arrêté le service. Au
    /// plus `WHEEL_SLOTS` cases proches et `FAR_SLOTS` lointaines
    /// parcourues, quel que soit l'écart, et `limit` puis [`FAR_STEP`] fils
    /// lus (`limit` s'il est plus grand). `expired`
    /// reçoit aussi les liens : il peut réemployer ceux de la roue du fil
    /// qu'on lui passe (déjà sorti).
    pub fn advance<L: WheelLinks>(
        &mut self,
        l: &mut L,
        tick: u64,
        limit: u64,
        mut expired: impl FnMut(&mut L, u64),
    ) -> bool {
        if tick <= self.now {
            return false;
        }
        let behind = self.bring_near(l, tick, limit.max(FAR_STEP));
        let steps = (tick - self.now).min(WHEEL_SLOTS);
        let mut served = 0;
        for i in 0..steps {
            let at = tick - steps + 1 + i;
            let mut t = self.near[near_slot(at)];
            while t != 0 {
                let next = l.wheel_next(t);
                if l.deadline(t) <= tick {
                    if served == limit {
                        self.now = at - 1;
                        return true;
                    }
                    self.remove(l, t);
                    expired(l, t);
                    served += 1;
                }
                t = next;
            }
        }
        self.now = tick;
        behind
    }
}

/// Plus courte période d'un budget de processeur : 100 ms.
pub const BUDGET_PERIOD_MIN_NS: u64 = 100_000_000;
/// Plus longue période d'un budget : 10 s.
pub const BUDGET_PERIOD_MAX_NS: u64 = 10_000_000_000;
/// Plus petit temps par période : 10 ms (un battement).
pub const BUDGET_TIME_MIN_NS: u64 = 10_000_000;
/// Plus grand temps par période, en périodes (somme sur les cœurs).
pub const BUDGET_TIME_MAX_PERIODS: u64 = 64;

/// Budget de processeur d'un groupe (N13) : au plus `time_ns` de temps de
/// processeur (somme de ses fils, sur tous les cœurs) par période de
/// `period_ticks` battements. Précision : un battement (10 ms), la période
/// est arrondie au battement inférieur. Le noyau en range les champs dans
/// l'enregistrement du processus qui porte le groupe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub time_ns: u64,
    pub period_ticks: u64,
    /// Temps consommé dans la période courante (dette de la précédente
    /// comprise).
    pub used_ns: u64,
    /// Battement où finit la période courante.
    pub end_tick: u64,
}

impl Budget {
    /// Budget de `time_ns` par `period_ns`, première période commencée au
    /// battement `now_tick` ; `None` hors des bornes (période de 100 ms à
    /// 10 s, temps de 10 ms à 64 périodes).
    pub fn new(time_ns: u64, period_ns: u64, now_tick: u64) -> Option<Self> {
        if !(BUDGET_PERIOD_MIN_NS..=BUDGET_PERIOD_MAX_NS).contains(&period_ns)
            || time_ns < BUDGET_TIME_MIN_NS
            || time_ns > period_ns * BUDGET_TIME_MAX_PERIODS
        {
            return None;
        }
        let period_ticks = period_ns / TICK_NS;
        Some(Self {
            time_ns,
            period_ticks,
            used_ns: 0,
            end_tick: now_tick.saturating_add(period_ticks),
        })
    }

    /// Ajoute `ns` au temps consommé (saturé).
    pub fn charge(&mut self, ns: u64) {
        self.used_ns = self.used_ns.saturating_add(ns);
    }

    /// Passe aux périodes finies avant le battement `now_tick` compris :
    /// chacune rend `time_ns` ; un dépassement reste dû à la période
    /// suivante, jamais plus d'une période entière (des battements perdus
    /// n'affament pas le groupe). Temps constant.
    pub fn roll(&mut self, now_tick: u64) {
        if now_tick < self.end_tick {
            return;
        }
        let missed = (now_tick - self.end_tick) / self.period_ticks + 1;
        let refill = self.time_ns.saturating_mul(missed);
        self.used_ns = self.used_ns.saturating_sub(refill).min(self.time_ns);
        self.end_tick = self
            .end_tick
            .saturating_add(missed.saturating_mul(self.period_ticks));
    }

    /// La période courante est-elle épuisée ?
    pub const fn exhausted(&self) -> bool {
        self.used_ns >= self.time_ns
    }
}

/// Nanosecondes écoulées de `tsc0` à `tsc` à `tsc_hz` (calcul sur 128 bits,
/// arrondi à l'inférieur ; saturé à `u64::MAX`, 0 si `tsc < tsc0`).
pub fn elapsed_ns(tsc0: u64, tsc: u64, tsc_hz: u64) -> u64 {
    if tsc_hz == 0 {
        return 0;
    }
    let ns = u128::from(tsc.saturating_sub(tsc0)) * 1_000_000_000 / u128::from(tsc_hz);
    u64::try_from(ns).unwrap_or(u64::MAX)
}

/// Conversion des cycles du TSC en nanosecondes sans division à l'usage
/// (partie C du jalon 1.6), dans `basalte-abi` depuis 0.15.0 : la page de
/// l'horloge (A24) la publie, et chaque processus la refait à l'identique.
pub use basalte_abi::TscScale;

/// Heure UTC en nanosecondes depuis 1970 : `utc_ns` lue au TSC `utc_tsc`
/// (chargeur), plus l'écoulé jusqu'à `tsc` ; saturée.
pub fn utc_ns(utc_ns: u64, utc_tsc: u64, tsc: u64, tsc_hz: u64) -> u64 {
    utc_ns.saturating_add(elapsed_ns(utc_tsc, tsc, tsc_hz))
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
