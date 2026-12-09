//! Groupes de budget de processeur (jalon 1.5, N13) : chaque processus
//! appartient à un groupe, hérité de son créateur ; le groupe racine est
//! illimité. `process_set_budget` fait d'un processus pas encore démarré le
//! porteur d'un groupe neuf (lui et ses futurs descendants) : au plus
//! `temps` de processeur par `période`, sommé sur ses fils. Les champs du
//! groupe sont dans l'enregistrement de son porteur, qui survit à tout
//! membre (voir `P_GROUP`).
//!
//! Le temps est compté à chaque changement de fil et à chaque battement
//! ([`Kernel::thread_charge`]). Un fil d'un groupe épuisé n'est plus mis
//! en file : il est mis de côté dans le groupe (`TS_THROTTLED`), au moment
//! où il cède (battement, retour d'appel, réveil) ou, déjà en file, à son
//! élection ; chaque mise de côté est comptée à son processus. Un groupe
//! qui a des fils mis de côté attend la fin de sa période dans la roue des
//! groupes de son cœur ; servie au battement, elle rend ses fils aux files,
//! au plus [`REFILL_STEP`] par battement. Précision : un battement (10 ms).

use basalte_abi::PROCESS_CREATED;
use basalte_sched::{BANDS, Budget, RunQueues, WheelLinks};

use crate::layout::*;
use crate::thread::REFILL_STEP;
use crate::{Error, Kernel, Machine, ProcessRef, Rights};

/// Liens d'un groupe dans la roue des groupes : mots de l'enregistrement
/// de son porteur.
pub(crate) struct GroupLinks<'a, M: Machine>(pub(crate) &'a mut Kernel<M>);

impl<M: Machine> WheelLinks for GroupLinks<'_, M> {
    fn wheel_prev(&self, g: u64) -> u64 {
        self.0.r(g + P_GROUP_WHEEL_PREV)
    }
    fn set_wheel_prev(&mut self, g: u64, prev: u64) {
        self.0.w(g + P_GROUP_WHEEL_PREV, prev);
    }
    fn wheel_next(&self, g: u64) -> u64 {
        self.0.r(g + P_GROUP_WHEEL_NEXT)
    }
    fn set_wheel_next(&mut self, g: u64, next: u64) {
        self.0.w(g + P_GROUP_WHEEL_NEXT, next);
    }
    fn deadline(&self, g: u64) -> u64 {
        self.0.r(g + P_GROUP_DEADLINE)
    }
    fn set_deadline(&mut self, g: u64, tick: u64) {
        self.0.w(g + P_GROUP_DEADLINE, tick);
    }
}

impl<M: Machine> Kernel<M> {
    /// `process_set_budget(proc, temps_ns, période_ns)` (26) : l'appelant
    /// doit être dans le groupe racine (`AccessDenied` sinon : un groupe
    /// limité n'en crée pas d'autre), `proc` hors de tout groupe limité
    /// qu'il ne porte pas lui-même (`AccessDenied`), `MANAGE` sur `proc` à l'état
    /// `Created` (`BadState` sinon), période de 100 ms à 10 s et temps de
    /// 10 ms à 64 périodes (`InvalidArgument`). `proc` porte désormais un
    /// groupe neuf, dont la première période commence au dernier battement
    /// servi du cœur `cpu` ; un nouvel appel avant le démarrage le
    /// remplace.
    pub fn sys_process_set_budget(
        &mut self,
        caller: &ProcessRef,
        cpu: usize,
        proc: u64,
        time_ns: u64,
        period_ns: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        if self.r(caller + P_GROUP) != 0 {
            return Err(Error::AccessDenied);
        }
        let p = self.target(caller, proc, Rights::MANAGE)?;
        // Membre d'un groupe limité (le sien, qu'il porte, se remplace) :
        // il n'en sort jamais, même par une poignée passée au groupe
        // racine (relecture du jalon 1.5, processus, M4).
        let group = self.r(p + P_GROUP);
        if group != 0 && group != p {
            return Err(Error::AccessDenied);
        }
        let b = Budget::new(time_ns, period_ns, self.ticks[cpu]).ok_or(Error::InvalidArgument)?;
        if self.state(p) != PROCESS_CREATED {
            return Err(Error::BadState);
        }
        self.w(p + P_GROUP, p);
        self.set_budget(p, b);
        Ok(())
    }

    /// Budget rangé du groupe porté par `g`.
    fn budget(&self, g: u64) -> Budget {
        Budget {
            time_ns: self.r(g + P_BUDGET_TIME),
            period_ticks: self.r(g + P_BUDGET_PERIOD),
            used_ns: self.r(g + P_BUDGET_USED),
            end_tick: self.r(g + P_BUDGET_END),
        }
    }

    fn set_budget(&mut self, g: u64, b: Budget) {
        self.w(g + P_BUDGET_TIME, b.time_ns);
        self.w(g + P_BUDGET_PERIOD, b.period_ticks);
        self.w(g + P_BUDGET_USED, b.used_ns);
        self.w(g + P_BUDGET_END, b.end_tick);
    }

    /// Groupe limité du fil `t` (0 : groupe racine).
    pub(crate) fn group_of(&self, t: u64) -> u64 {
        self.r(self.r(t + T_PROCESS) + P_GROUP)
    }

    /// Le groupe limité du fil `t` est-il épuisé au dernier battement servi
    /// du cœur `cpu` ? Faux dans le groupe racine.
    pub(crate) fn thread_exhausted(&self, cpu: usize, t: u64) -> bool {
        let g = self.group_of(t);
        g != 0 && {
            let mut b = self.budget(g);
            b.roll(self.ticks[cpu]);
            b.exhausted()
        }
    }

    /// Compte `ns` au groupe limité du fil `t`, ses périodes finies au
    /// dernier battement servi du cœur `cpu` passées d'abord.
    pub(crate) fn group_charge(&mut self, cpu: usize, t: u64, ns: u64) {
        let g = self.group_of(t);
        if g != 0 {
            let mut b = self.budget(g);
            b.roll(self.ticks[cpu]);
            b.charge(ns);
            self.set_budget(g, b);
        }
    }

    fn throttled(&self, g: u64) -> RunQueues {
        let mut head = [0; BANDS];
        let mut tail = [0; BANDS];
        for b in 0..BANDS {
            head[b] = self.r(g + P_THROTTLED_HEAD + 8 * b as u64);
            tail[b] = self.r(g + P_THROTTLED_TAIL + 8 * b as u64);
        }
        RunQueues::from_parts(head, tail)
    }

    fn set_throttled(&mut self, g: u64, q: &RunQueues) {
        let (head, tail) = q.parts();
        for b in 0..BANDS {
            self.w(g + P_THROTTLED_HEAD + 8 * b as u64, head[b]);
            self.w(g + P_THROTTLED_TAIL + 8 * b as u64, tail[b]);
        }
    }

    /// Met de côté le fil `t` (sa référence passe à son groupe, épuisé) ;
    /// le groupe attend sa période suivante dans la roue du cœur `cpu`.
    pub(crate) fn throttle(&mut self, cpu: usize, t: u64) {
        let g = self.group_of(t);
        self.w(t + T_STATE, TS_THROTTLED);
        let p = self.r(t + T_PROCESS);
        self.w(
            p + P_BUDGET_WAITS,
            self.r(p + P_BUDGET_WAITS).saturating_add(1),
        );
        let band = self.band_of(t);
        let mut q = self.throttled(g);
        q.push(self, t, band);
        self.set_throttled(g, &q);
        if self.r(g + P_GROUP_DEADLINE) == 0 {
            let mut b = self.budget(g);
            b.roll(self.ticks[cpu]);
            self.group_wheel_insert(cpu, g, b.end_tick);
        }
    }

    fn group_wheel_insert(&mut self, cpu: usize, g: u64, tick: u64) {
        let mut wheel = core::mem::take(&mut self.group_wheels[cpu]);
        wheel.insert(&mut GroupLinks(self), g, tick);
        self.group_wheels[cpu] = wheel;
    }

    /// Le fil mis de côté `t` quitte la liste de son groupe (sa référence
    /// revient à l'appelant) ; un groupe qui n'a plus de fil mis de côté
    /// sort de la roue du cœur `cpu`.
    pub(crate) fn unthrottle(&mut self, cpu: usize, t: u64) {
        let g = self.group_of(t);
        let band = self.band_of(t);
        let mut q = self.throttled(g);
        q.remove(self, t, band);
        self.set_throttled(g, &q);
        self.w(t + T_STATE, TS_RUNNING);
        if q.best().is_none() && self.r(g + P_GROUP_DEADLINE) != 0 {
            let mut wheel = core::mem::take(&mut self.group_wheels[cpu]);
            wheel.remove(&mut GroupLinks(self), g);
            self.group_wheels[cpu] = wheel;
            self.w(g + P_GROUP_DEADLINE, 0);
        }
    }

    /// Sert les périodes des groupes du cœur `cpu` finies au battement
    /// `tick` : un groupe rechargé rend ses fils mis de côté à la file du
    /// cœur, au plus [`REFILL_STEP`] fils et [`REFILL_STEP`] groupes échus
    /// pour tout ce battement (le reste au battement suivant) ; un groupe encore épuisé (dette d'un
    /// dépassement) attend la fin de sa nouvelle période. Vrai si la roue
    /// s'est arrêtée à sa borne : des groupes échus attendent encore.
    pub(crate) fn refill_groups(&mut self, cpu: usize, tick: u64) -> bool {
        let mut wheel = core::mem::take(&mut self.group_wheels[cpu]);
        // Groupes échus chaînés par leur lien de roue, libre une fois sortis.
        let mut due = 0u64;
        let stopped = wheel.advance(&mut GroupLinks(self), tick, REFILL_STEP, |l, g| {
            l.0.w(g + P_GROUP_WHEEL_NEXT, due);
            due = g;
        });
        self.group_wheels[cpu] = wheel;
        let mut left = REFILL_STEP;
        // Groupes servis à réinscrire au battement suivant, chaînés dans
        // l'ordre, réinscrits après ceux qui n'ont rien reçu : ces derniers
        // passent en tête au battement suivant (l'ordre de service suit
        // l'ordre d'inscription), sans ordre fixe entre groupes (relecture
        // du jalon 1.5, processus, M5).
        let (mut served, mut served_tail) = (0u64, 0u64);
        while due != 0 {
            let g = due;
            due = self.r(g + P_GROUP_WHEEL_NEXT);
            self.w(g + P_GROUP_WHEEL_NEXT, 0);
            self.w(g + P_GROUP_DEADLINE, 0);
            let mut b = self.budget(g);
            b.roll(tick);
            self.set_budget(g, b);
            let mut q = self.throttled(g);
            let starved = left == 0;
            if !b.exhausted() {
                while left > 0 {
                    let Some((t, band)) = q.pop(self) else { break };
                    self.w(t + T_STATE, TS_QUEUED);
                    let mut run = core::mem::take(&mut self.queues[cpu]);
                    run.push(self, t, band);
                    self.queues[cpu] = run;
                    left -= 1;
                }
                self.set_throttled(g, &q);
            }
            if q.best().is_none() {
                continue;
            }
            if b.exhausted() {
                self.group_wheel_insert(cpu, g, b.end_tick);
            } else if starved {
                self.group_wheel_insert(cpu, g, tick + 1);
            } else {
                if served_tail == 0 {
                    served = g;
                } else {
                    self.w(served_tail + P_GROUP_WHEEL_NEXT, g);
                }
                served_tail = g;
            }
        }
        while served != 0 {
            let g = served;
            served = self.r(g + P_GROUP_WHEEL_NEXT);
            self.w(g + P_GROUP_WHEEL_NEXT, 0);
            self.group_wheel_insert(cpu, g, tick + 1);
        }
        stopped
    }
}
