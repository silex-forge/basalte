//! Notifications (jalon 1.5) : un mot de 64 bits ; `notify` (`SEND`) y
//! ajoute des bits, `wait` (`RECEIVE`) rend et efface tous les bits, ou
//! bloque le fil jusqu'à un `notify` ou son échéance. Les fils en attente
//! sont servis dans l'ordre d'arrivée, chacun recevant tous les bits
//! présents à son réveil. Un fil en attente tient sa notification (une
//! référence) et la liste d'attente tient le fil (sa référence de fil
//! courant y passe) ; inscrit dans la roue des échéances de son cœur s'il a
//! une échéance. La liaison à une `Endpoint` arrive au jalon 1.6.

use basalte_abi::{Error, NOTIFY_ORPHANED, ObjectType, Rights, SUCCESS};
use basalte_sched::{FINE_AHEAD, FINE_NS, FINE_PER_TICK};

use crate::layout::*;
use crate::{Kernel, Machine, ProcessRef, ThreadRef};

/// Échéance « pas d'échéance » de `wait`.
pub const NO_DEADLINE: u64 = u64::MAX;

/// Fils de processus mourants sautés au plus par signal d'une
/// notification (même borne que les autres pas du noyau).
pub const SIGNAL_SKIP: u64 = 64;

/// Fils échus réveillés, et échéances passées à l'étage fin, au plus par
/// service ([`Kernel::serve_deadlines`]) : borne le travail d'une
/// interruption ; le reste au service suivant (`n` échus en même temps : le
/// dernier attend au plus `n / 64` services de plus, à
/// `basalte_sched::event_rest` l'un de l'autre sur un cœur occupé).
pub const WAKE_STEP: u64 = 64;

/// Bits qu'un appel donne à signaler (`notify`, fin d'un processus ou d'un
/// fil, vecteur lié) : [`NOTIFY_ORPHANED`] est réservé au noyau
/// (`InvalidArgument`, 0.35.0).
pub(crate) fn signal_bits(bits: u64) -> Result<(), Error> {
    if bits & NOTIFY_ORPHANED != 0 {
        return Err(Error::InvalidArgument);
    }
    Ok(())
}

/// Ce que `wait` décide sans bloquer, ou la mise en attente à faire.
#[derive(Debug, PartialEq, Eq)]
pub enum Waited {
    /// Bits rendus (et effacés) tout de suite.
    Bits(u64),
    /// Rien à rendre : le fil doit attendre ([`Kernel::block_current`]).
    Block(Blocker),
}

/// Attente décidée par [`Kernel::sys_wait`] (notification) ou
/// [`Kernel::sys_futex_wait`] (adresse, son seau et la clé de tête qui
/// l'attend déjà, 0 : clé neuve insérée après `after`), et battement d'échéance (0 : aucune).
/// Messages (jalon 1.6) : attente dans une file de l'`Endpoint`
/// `endpoint` (appelant d'étiquette `label` si `calling`), ou de la
/// réponse du fil `server`.
#[derive(Debug, PartialEq, Eq)]
pub struct Blocker {
    notification: u64,
    futex: u64,
    bucket: u64,
    key: u64,
    after: u64,
    endpoint: u64,
    calling: bool,
    label: u64,
    rights: Rights,
    server: u64,
    reply_ep: u64,
    due: u64,
}

impl Blocker {
    const NONE: Self = Self {
        notification: 0,
        futex: 0,
        bucket: 0,
        key: 0,
        after: 0,
        endpoint: 0,
        calling: false,
        label: 0,
        rights: Rights::NONE,
        server: 0,
        reply_ep: 0,
        due: 0,
    };

    /// Appelant en file de l'`Endpoint` `ep`, par une poignée de droits
    /// `rights` et d'étiquette `label`, jusqu'à l'unité `due` (0 :
    /// aucune échéance ; 0.30.0).
    pub(crate) const fn call(ep: u64, label: u64, rights: Rights, due: u64) -> Self {
        Self {
            endpoint: ep,
            calling: true,
            label,
            rights,
            due,
            ..Self::NONE
        }
    }

    /// Receveur en file de l'`Endpoint` `ep` jusqu'à l'échéance `deadline`
    /// (non nulle).
    pub(crate) fn receive(ep: u64, deadline: u64) -> Self {
        Self {
            endpoint: ep,
            due: deadline_unit(deadline),
            ..Self::NONE
        }
    }

    /// Appelant livré sur l'`Endpoint` `ep` par une poignée de droits
    /// `rights` et d'étiquette `label`, qui attend la réponse du fil
    /// `server`. **Porte une référence à `ep`**, prise par l'appelant
    /// avant la livraison et cédée à la liste des réponses en attente par
    /// [`Kernel::block_current`] : une attente de ce genre doit toujours
    /// être consommée.
    /// Échéance à l'unité `due` (0 : aucune ; 0.30.0).
    pub(crate) const fn reply(server: u64, ep: u64, label: u64, rights: Rights, due: u64) -> Self {
        Self {
            server,
            reply_ep: ep,
            label,
            rights,
            due,
            ..Self::NONE
        }
    }

    /// Attente de l'adresse `addr` dans le seau `bucket`, derrière la clé
    /// de tête `key` (0 : neuve, insérée après la clé `after`), jusqu'à
    /// l'échéance `deadline` (non nulle).
    pub(crate) fn futex(addr: u64, bucket: u64, key: u64, after: u64, deadline: u64) -> Self {
        Self {
            futex: addr,
            bucket,
            key,
            after,
            due: deadline_unit(deadline),
            ..Self::NONE
        }
    }
}

/// Unité (10 µs) d'une échéance absolue non nulle en ns monotones : la
/// première qui ne la précède pas ; 0 pour [`NO_DEADLINE`].
pub(crate) fn deadline_unit(deadline: u64) -> u64 {
    if deadline == NO_DEADLINE {
        0
    } else {
        basalte_sched::unit_at_or_after(deadline).max(1)
    }
}

impl<M: Machine> Kernel<M> {
    /// `notification_create()` (50) → poignée, tous les droits d'une
    /// `Notification`, objet payé par l'appelant.
    pub fn sys_notification_create(&mut self, caller: &ProcessRef) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let obj = self.new_object(caller, N_SIZE, ObjectType::Notification, 0)?;
        self.handle_for(caller, obj, ObjectType::Notification)
    }

    /// `notify(notif, bits)` (52), `SEND` : ajoute `bits` ; s'il y a un fil
    /// en attente, le premier arrivé reçoit tous les bits (effacés) et
    /// passe dans la file d'exécution du cœur `cpu`.
    pub fn sys_notify(
        &mut self,
        caller: &ProcessRef,
        cpu: usize,
        h: u64,
        bits: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let n = self
            .find_as(caller, h, ObjectType::Notification, Rights::SEND)?
            .object;
        signal_bits(bits)?;
        self.signal(cpu, n, bits);
        Ok(())
    }

    /// `n` est-elle orpheline (0.35.0, P1) ?
    pub(crate) fn orphaned(&self, n: u64) -> bool {
        self.flags(n) & FLAG_ORPHANED != 0
    }

    /// Un de plus peut signaler `n` : une poignée avec `SEND`, ou une
    /// tenue du noyau qui la signalera (fin d'un processus ou d'un fil,
    /// vecteur lié). Jamais pour une orpheline : `SEND` ne naît que d'une
    /// poignée qui l'a, et le noyau ne prend une tenue que par une telle
    /// poignée.
    pub(crate) fn sender_gained(&mut self, n: u64) {
        debug_assert!(!self.orphaned(n), "une orpheline ne reprend pas d'émetteur");
        self.w(n + N_SENDERS, self.r(n + N_SENDERS) + 1);
    }

    /// Un de moins peut signaler `n`. Au dernier, elle est orpheline pour
    /// toujours : tout `wait` rend aussitôt [`NOTIFY_ORPHANED`], et ses
    /// fils en attente (ou le receveur de son `Endpoint` liée, une fois)
    /// le reçoivent par pas de la liste de travail
    /// ([`Kernel::orphan_step`]), qui la tient jusqu'au dernier.
    pub(crate) fn sender_lost(&mut self, n: u64) {
        let left = self.r(n + N_SENDERS) - 1;
        self.w(n + N_SENDERS, left);
        if left != 0 {
            return;
        }
        self.set_flag(n, FLAG_ORPHANED, true);
        if self.r(n + N_HEAD) == 0 && self.r(n + N_BOUND) == 0 {
            return;
        }
        self.hold(n);
        self.w(n + N_ORPHAN_NEXT, 0);
        let tail = self.orphaning_tail;
        if tail == 0 {
            self.orphaning = n;
        } else {
            self.w(tail + N_ORPHAN_NEXT, n);
        }
        self.orphaning_tail = n;
    }

    /// Un pas des orphelines du cœur `cpu` : le premier fil en attente de
    /// la première de la liste est réveillé avec [`NOTIFY_ORPHANED`] et les
    /// bits présents ([`Kernel::signal`] l'ajoute) ; liée, le receveur de
    /// son `Endpoint` le reçoit une fois (gardé pour le prochain `receive`
    /// s'il n'y en a pas), et elle quitte la liste. Sans fil de plus en
    /// attente, elle quitte la liste, relâchée.
    pub(crate) fn orphan_step(&mut self, cpu: usize) {
        let n = self.orphaning;
        let bound = self.r(n + N_BOUND) != 0;
        if bound || self.r(n + N_HEAD) != 0 {
            self.signal(cpu, n, 0);
        }
        if bound || self.r(n + N_HEAD) == 0 {
            let next = self.r(n + N_ORPHAN_NEXT);
            self.orphaning = next;
            if next == 0 {
                self.orphaning_tail = 0;
            }
            self.w(n + N_ORPHAN_NEXT, 0);
            self.release(n);
        }
    }

    /// Ajoute `bits` à la notification `n` et réveille son premier fil en
    /// attente d'un processus vivant, s'il y en a un et si des bits sont
    /// présents : d'abord le premier receveur en file de l'`Endpoint` liée
    /// (il reçoit `NOTIFICATION` et les bits, jalon 1.6), sinon le premier
    /// fil en `wait`. Un fil en tête d'un processus qui meurt (pas encore atteint
    /// par son démontage) ne reçoit rien : il sort de l'attente sans bits et
    /// sera fini à l'élection. Au plus [`SIGNAL_SKIP`] sautés par appel ;
    /// au-delà, les bits restent dans la notification, et chaque fil qui
    /// sort ensuite de l'attente, par quelque chemin que ce soit (démontage,
    /// échéance, fin), les repasse au suivant ([`Kernel::unwait`]) : aucun
    /// bit ni réveil perdu.
    pub(crate) fn signal(&mut self, cpu: usize, n: u64, bits: u64) {
        // Orpheline : chaque réveil porte `NOTIFY_ORPHANED` (0.35.0, P1).
        let orphan = if self.orphaned(n) { NOTIFY_ORPHANED } else { 0 };
        let all = self.r(n + N_BITS) | bits | orphan;
        // Bits tenus ici pendant les sauts : `unwait` ne les repasse pas
        // (pas de récursion), ils sont rendus à la notification au retour.
        self.w(n + N_BITS, 0);
        let mut skipped = 0;
        loop {
            let ep = self.r(n + N_BOUND);
            let r = if ep == 0 {
                0
            } else {
                self.queues_of(ep).receivers.head
            };
            let t = if r != 0 { r } else { self.r(n + N_HEAD) };
            if t == 0 || all == 0 {
                self.w(n + N_BITS, all);
                return;
            }
            let live = self.state(self.r(t + T_PROCESS)) < basalte_abi::PROCESS_DYING;
            if live || skipped == SIGNAL_SKIP {
                if live && r != 0 {
                    self.notify_receiver(cpu, r, all);
                } else if live {
                    self.end_wait(cpu, t, SUCCESS, all);
                } else {
                    self.w(n + N_BITS, all);
                }
                return;
            }
            skipped += 1;
            // Sa notification est tenue par l'appelant de `signal` (poignée,
            // ou processus qui signale sa fin) : la sortie ne la rend pas.
            // Un receveur sort de la file de l'`Endpoint` sans repasser les
            // bits (ils sont tenus ici).
            if r != 0 {
                self.leave_endpoint(r);
                self.wake_with(cpu, r, SUCCESS, 0);
            } else {
                self.end_wait(cpu, t, SUCCESS, 0);
            }
        }
    }

    /// `wait(notif, échéance)` (53), `RECEIVE` : bits présents rendus et
    /// effacés ; sinon `WouldBlock` si l'échéance est 0, ou l'attente à
    /// faire (échéance absolue en ns monotones, arrondie au-dessus à 10 µs
    /// depuis 0.39.0 ; [`NO_DEADLINE`] : aucune).
    pub fn sys_wait(
        &mut self,
        caller: &ProcessRef,
        h: u64,
        deadline: u64,
    ) -> Result<Waited, Error> {
        let caller = self.live(caller)?;
        let n = self
            .find_as(caller, h, ObjectType::Notification, Rights::RECEIVE)?
            .object;
        // Liée, elle ne se reçoit que par `receive` sur son `Endpoint`.
        if self.r(n + N_BOUND) != 0 {
            return Err(Error::BadState);
        }
        // Orpheline : aussitôt, échéance 0 comprise, avec les bits présents
        // (0.35.0, P1).
        let orphan = if self.orphaned(n) { NOTIFY_ORPHANED } else { 0 };
        let bits = self.r(n + N_BITS) | orphan;
        if bits != 0 {
            self.w(n + N_BITS, 0);
            return Ok(Waited::Bits(bits));
        }
        if deadline == 0 {
            return Err(Error::WouldBlock);
        }
        Ok(Waited::Block(Blocker {
            notification: n,
            due: deadline_unit(deadline),
            ..Blocker::NONE
        }))
    }

    /// Fin d'un appel système qui bloque, **dans l'ordre exact du
    /// répartiteur** : la référence `caller` du processus appelant est
    /// rendue (ce qui finit tout objet que l'appel a laissé sans poignée
    /// ni référence), puis le fil courant `t` du cœur `cpu` attend selon
    /// `b` (sa référence passe à la liste d'attente). Seule entrée
    /// publique : le noyau et les tests de l'hôte partagent cette
    /// séquence, pour qu'une attente qui nomme un objet libéré par
    /// l'appel soit vue par les tests (relecture de 0.6.2 à 0.6.9, C1).
    pub fn block_current(&mut self, caller: ProcessRef, t: ThreadRef, b: Blocker) {
        self.put(caller);
        self.enter_wait(t, b);
    }

    /// Met le fil `t` en attente selon `b`. Tout objet que nomme `b` doit
    /// être tenu à travers le `put` qui précède : par une poignée de
    /// l'appelant que l'appel n'a pas pu fermer (`Endpoint` d'un appel en
    /// file ou d'une réception, `Notification`), ou par la référence que
    /// porte l'attente (`Blocker::reply`).
    fn enter_wait(&mut self, t: ThreadRef, b: Blocker) {
        let (t, n) = (t.0, b.notification);
        self.w(t + T_STATE, TS_WAITING);
        if b.futex != 0 {
            self.futex_enqueue(t, b.futex, b.bucket, b.key, b.after);
        } else if b.endpoint != 0 {
            self.enqueue(t, b.endpoint, b.calling, b.label, b.rights);
        } else if b.server != 0 {
            // Sa référence passe à l'emplacement de réponse du serveur ; il
            // entre dans la liste des réponses en attente de l'`Endpoint`.
            self.w(t + T_SERVER, b.server);
            self.w(t + T_LABEL, b.label);
            self.w(t + T_CALL_RIGHTS, u64::from(b.rights.bits()));
            self.enter_reply_list_held(t, b.reply_ep);
        } else {
            self.hold(n);
            self.w(t + T_WAIT_ON, n);
            let tail = self.r(n + N_TAIL);
            self.w(t + T_WAIT_PREV, tail);
            self.w(t + T_NEXT, 0);
            if tail == 0 {
                self.w(n + N_HEAD, t);
            } else {
                self.w(tail + T_NEXT, t);
            }
            self.w(n + N_TAIL, t);
        }
        self.enter_wheel(t, b.due);
        self.fresh = t;
    }

    /// Inscrit l'échéance `due` (en unités de 10 µs ; 0 : aucune) du fil
    /// `t` qui attend : dans l'étage fin si son battement est déjà passé
    /// par la roue, dans la roue sinon.
    pub(crate) fn enter_wheel(&mut self, t: u64, due: u64) {
        if due == 0 {
            return;
        }
        let tick = due / FINE_PER_TICK;
        if tick <= self.wheel.now() {
            basalte_sched::fine_insert(self, t, due);
        } else {
            self.w(t + T_DUE, due);
            let mut wheel = core::mem::take(&mut self.wheel);
            wheel.insert(self, t, tick);
            self.wheel = wheel;
        }
    }

    /// Sert les échéances passées à l'instant `ns` (monotone), sur le cœur
    /// `cpu` : chaque fil échu reprend avec `TimedOut`, au plus
    /// [`WAKE_STEP`] par appel (le reste à l'appel suivant, les plus
    /// anciennes d'abord) ; la roue passe à l'étage fin celles des
    /// [`FINE_AHEAD`] battements suivants ; puis les recharges des budgets. Le battement de `ns`
    /// devient l'horloge des budgets. Vrai si une borne a arrêté le
    /// service : du travail échu attend encore.
    ///
    /// La roue n'avance que l'étage fin servi jusqu'à `ns` : celui-ci ne
    /// porte jamais plus que ses cases ([`basalte_sched::Fine`]).
    pub fn serve_deadlines(&mut self, cpu: usize, ns: u64) -> bool {
        let unit = ns / FINE_NS;
        let tick = unit / FINE_PER_TICK;
        self.ticks = self.ticks.max(tick);
        // Fils échus chaînés par leur lien de roue, libre une fois sortis
        // (échéance effacée : `leave_wheel` ne les retire plus).
        let (mut expired, mut count) = (0u64, 0u64);
        // Le plus grand retard de ce service ; après une foule arrêtée à la
        // borne, il n'est que le sien.
        let crowd = self.crowd;
        let mut overdue = 0;
        // Demandée déjà passée (son fil retenu entre le calcul de l'heure et
        // l'appel) et servie par ce même appel : en retard pour personne.
        let fresh = core::mem::take(&mut self.fresh);
        let mut stopped = basalte_sched::fine_advance(self, unit, WAKE_STEP, |k, t| {
            if t != fresh {
                overdue = overdue.max(unit - k.r(t + T_DUE));
            }
            k.expire(t, &mut expired);
            count += 1;
        });
        if !stopped && self.wheel.now() < tick + FINE_AHEAD {
            let mut wheel = core::mem::take(&mut self.wheel);
            stopped = wheel.advance(self, tick + FINE_AHEAD, WAKE_STEP - count, |k, t| {
                let due = k.r(t + T_DUE);
                k.w(t + T_DEADLINE, 0);
                if due <= unit {
                    if t != fresh {
                        overdue = overdue.max(unit - due);
                    }
                    k.expire(t, &mut expired);
                } else {
                    basalte_sched::fine_insert(k, t, due);
                }
            });
            self.wheel = wheel;
        }
        self.crowd = stopped;
        self.overdue = if crowd { 0 } else { overdue * FINE_NS };
        while expired != 0 {
            let t = expired;
            expired = self.r(t + T_WHEEL_NEXT);
            self.w(t + T_WHEEL_NEXT, 0);
            // Un échu peut avoir été réveillé par les bits qu'un échu
            // précédent a repassés en sortant ([`Kernel::unwait`]).
            if self.r(t + T_STATE) == TS_WAITING {
                self.end_wait(cpu, t, Error::TimedOut.code(), 0);
            }
        }
        let refills_left = self.refill_groups(cpu, tick);
        stopped || refills_left
    }

    /// Retard (ns) de la plus ancienne échéance qu'a servie le dernier
    /// [`Kernel::serve_deadlines`], 0 s'il suivait une foule arrêtée à sa
    /// borne. Le noyau y reconnaît une échéance que personne n'attendait.
    pub fn overdue(&self) -> u64 {
        self.overdue
    }

    /// Le fil `t`, sorti de la roue et de l'étage fin, en tête des échus.
    fn expire(&mut self, t: u64, expired: &mut u64) {
        self.w(t + T_WHEEL_NEXT, *expired);
        self.w(t + T_DUE, 0);
        *expired = t;
    }

    /// Instant (ns monotones) où armer la minuterie : la prochaine échéance
    /// des battements que porte l'étage fin, ou 0 si des échéances passées restent à
    /// servir. `None` : rien avant le prochain battement d'un cœur, qui
    /// sert la roue. Temps constant. L'appelant arme : l'échéance qui vient
    /// d'être inscrite lui est confiée ([`Kernel::overdue`] la compte).
    pub fn next_event(&mut self) -> Option<u64> {
        self.fresh = 0;
        if self.wheel.now() < self.ticks + FINE_AHEAD {
            return Some(0);
        }
        self.fine.first().map(|unit| unit * FINE_NS)
    }

    /// Battement du cœur `cpu` (minuterie ou décision de l'ordonnanceur) :
    /// échéances et recharges dues à l'instant `ns`
    /// ([`Kernel::serve_deadlines`]),
    /// puis, **une fois par battement**, un pas borné du démontage
    /// ([`REAP_STEP`] unités). Appelé à
    /// chaque battement, même quand le fil courant reprend sans élection
    /// (un fil qui calcule sans appel n'arrête pas le démontage), et à
    /// chaque élection, où il ne fait rien si le battement est déjà
    /// servi : le démontage prend au plus un pas par battement sur le
    /// temps des fils qui tournent, quoi que mette dans la liste un
    /// processus (relecture de 0.6.2 à 0.6.9, I-1 ; avant 0.6.12, un pas à
    /// chaque élection, et une liste non vide coupait le chemin rapide du
    /// cœur). Le reste du travail est pris sur le temps de qui le donne :
    /// le cœur sans fil à élire ([`Kernel::serve_idle`]) et le fil qui
    /// cède ([`Kernel::reap`], par le répartiteur). Vrai s'il reste du
    /// travail échu (démontage, échéances ou recharges arrêtées à leur
    /// borne) : le cœur ne doit pas se reposer.
    ///
    /// [`REAP_STEP`]: crate::REAP_STEP
    pub fn serve_tick(&mut self, cpu: usize, ns: u64) -> bool {
        let ticks_left = self.serve_deadlines(cpu, ns);
        let tick = ns / basalte_sched::TICK_NS;
        if self.reap_tick < tick {
            self.reap_tick = tick;
            self.reap(cpu, crate::REAP_STEP);
        }
        ticks_left || self.reap_pending()
    }

    /// Tour du cœur `cpu` qui n'a aucun fil à élire : le battement, puis
    /// un pas du démontage sans condition — le cœur donne son temps libre
    /// à la liste de travail. Vrai s'il reste du travail échu.
    pub fn serve_idle(&mut self, cpu: usize, ns: u64) -> bool {
        let ticks_left = self.serve_deadlines(cpu, ns);
        self.reap_tick = self.reap_tick.max(ns / basalte_sched::TICK_NS);
        let reap_left = self.reap(cpu, crate::REAP_STEP);
        ticks_left || reap_left
    }

    /// Fin de l'attente du fil `t` : sorti de la liste d'attente et de la
    /// roue, notification relâchée, résultat noté, fil mis en file.
    pub(crate) fn end_wait(&mut self, cpu: usize, t: u64, code: u64, value: u64) {
        self.unwait(cpu, t);
        self.w(t + T_RESULT, code + 1);
        self.w(t + T_VALUE, value);
        self.thread_ready(cpu, ThreadRef(t));
    }

    /// Le fil `t` sort de la liste d'attente de sa notification (relâchée)
    /// ou de sa clé, et de la roue du cœur `cpu` ; sa référence revient à
    /// l'appelant. Seul chemin de sortie d'une attente (signal, échéance,
    /// démontage, fin) : si des bits gardés attendent (borne
    /// [`SIGNAL_SKIP`] atteinte) et qu'un autre fil attend encore, ils lui
    /// sont repassés (un signal borné, sans récursion : `signal` tient les
    /// bits hors de la notification pendant ses sauts).
    pub(crate) fn unwait(&mut self, cpu: usize, t: u64) {
        let ep = self.r(t + T_EP_WAIT);
        if ep != 0 {
            // Un receveur qui sort (échéance, démontage, fin) repasse au
            // suivant les bits gardés de la notification liée, comme un fil
            // en `wait`.
            let receiving = self.r(t + T_EP_CALLING) == 0;
            self.hold(ep);
            self.leave_endpoint(t);
            let n = self.r(ep + E_NOTIF);
            if receiving && n != 0 && self.r(n + N_BITS) != 0 {
                self.signal(cpu, n, 0);
            }
            self.release(ep);
            return;
        }
        if self.r(t + T_SERVER) != 0 {
            self.leave_reply_wait(t);
            return;
        }
        if self.r(t + T_FUTEX) != 0 {
            self.futex_unlink(t);
            self.leave_wheel(t);
            return;
        }
        let n = self.r(t + T_WAIT_ON);
        let (prev, next) = (self.r(t + T_WAIT_PREV), self.r(t + T_NEXT));
        if prev == 0 {
            self.w(n + N_HEAD, next);
        } else {
            self.w(prev + T_NEXT, next);
        }
        if next == 0 {
            self.w(n + N_TAIL, prev);
        } else {
            self.w(next + T_WAIT_PREV, prev);
        }
        self.w(t + T_NEXT, 0);
        self.w(t + T_WAIT_PREV, 0);
        self.w(t + T_WAIT_ON, 0);
        self.leave_wheel(t);
        // Un autre fil attend encore : il tient `n`, vivante après `release`.
        if self.r(n + N_BITS) != 0 && self.r(n + N_HEAD) != 0 {
            self.signal(cpu, n, 0);
        }
        self.release(n);
    }

    /// Le fil `t`, sorti de son attente, quitte la roue du cœur `cpu` et
    /// redevient courant.
    pub(crate) fn leave_wheel(&mut self, t: u64) {
        if self.r(t + T_DEADLINE) != 0 {
            let mut wheel = core::mem::take(&mut self.wheel);
            wheel.remove(self, t);
            self.wheel = wheel;
            self.w(t + T_DEADLINE, 0);
        } else if self.r(t + T_DUE) != 0 {
            basalte_sched::fine_remove(self, t);
        }
        self.w(t + T_DUE, 0);
        self.w(t + T_STATE, TS_RUNNING);
    }

    /// Résultat d'une attente finie du fil `t`, retiré : (`rax`, `rdi`).
    pub fn thread_take_result(&mut self, t: &ThreadRef) -> Option<(u64, u64)> {
        let code = self.r(t.0 + T_RESULT);
        if code == 0 {
            return None;
        }
        self.w(t.0 + T_RESULT, 0);
        Some((code - 1, self.r(t.0 + T_VALUE)))
    }
}
