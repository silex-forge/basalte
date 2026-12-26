//! Fils (jalon 1.5) : l'objet `Thread`, payé par le compte de son
//! processus, qui tient ce processus et porte la `TrapFrame` que chaque
//! entrée depuis l'anneau 3 remplit, la base de `FS` et l'adresse de sa
//! zone XSAVE. La zone est une case de slab à part, payée par le même
//! compte, où rien du noyau n'est rangé (`XSAVE` l'écrit entière) : elle est
//! rendue au compte noté dans le fil. Le noyau désigne le fil courant de
//! chaque cœur par une [`ThreadRef`].

use basalte_abi::{
    CAUSE_EXITED, INIT_SELF, PROCESS_CREATED, PROCESS_DYING, PROCESS_RUNNING, Rights,
    THREAD_SPEC_VERSION, ThreadSpec,
};
use basalte_memobj::Kind;
use basalte_sched::{Band, Fine, FineLinks, Links, WheelLinks};

use crate::CPUS;
use crate::layout::*;
use crate::{Error, Kernel, Machine, ObjectType, ProcessRef};

/// Fin de la moitié basse canonique : toute base de `FS` doit être
/// au-dessous (`wrmsr` d'une base non canonique faute dans le noyau).
const CANONICAL_USER_END: u64 = 0x0000_8000_0000_0000;

/// Fils mis de côté rendus aux files à chaque battement, au plus (le
/// reste au battement suivant) : borne le travail d'un battement.
pub const REFILL_STEP: u64 = 64;

/// Fils sautés par un appel de [`Kernel::thread_pick`], au plus (fils d'un
/// processus mourant finis, fils d'un groupe épuisé mis de côté) : chaque
/// saut est en temps constant, et 64 borne un appel au travail d'une
/// recharge ([`REFILL_STEP`]), la plus grosse unité déjà servie par
/// battement. Une décision du répartiteur peut enchaîner plusieurs appels
/// (N fils sautés : N / 64 appels, chaque fil n'est mis de côté qu'une
/// fois par période) ; entre deux appels, le noyau rend son verrou et
/// ouvre une fenêtre d'interruption (`run_next`) : la latence d'une
/// interruption reste bornée par un appel, pas par la décision.
pub const PICK_STEP: u64 = 64;

/// Taille de la `TrapFrame` d'un fil (`basalte-trap`, 22 mots).
pub const THREAD_FRAME_BYTES: u64 = 176;

/// Un fil tel que le noyau le tient (le fil courant d'un cœur). Comme
/// [`ProcessRef`] : seule `basalte-cap` en fabrique, elle tient son objet
/// (une référence interne), n'est ni copiable ni clonable et se rend par
/// [`Kernel::put_thread`].
#[derive(Debug, PartialEq, Eq)]
#[must_use = "une référence de fil se rend par Kernel::put_thread"]
pub struct ThreadRef(pub(crate) u64);

/// Sort du fil courant au retour d'un appel système
/// ([`Kernel::thread_after_call`]). Le répartiteur la traite par un
/// `match` exhaustif : aucune issue ne peut y être oubliée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterCall {
    /// Il reprend dans l'anneau 3.
    Resume,
    /// Il passe en bout de file, un fil plus urgent est élu.
    Yield,
    /// Son processus meurt : il est fini sans reprendre (son espace est
    /// retiré, rien de lui ne doit plus s'exécuter).
    End,
}

impl<M: Machine> Kernel<M> {
    /// Fil neuf du processus vivant `p`, payé par son compte, avec une zone
    /// XSAVE de `xsave_bytes` octets (1 à 2048, alignée sur 64 octets, mise
    /// à zéro : le noyau y copie son gabarit) ; cadre et base de `FS` à zéro
    /// (le noyau écrit `rip`, `rsp`, les sélecteurs et `rflags` avant la
    /// première sortie). Rend une référence tenue.
    pub fn thread_new(&mut self, p: &ProcessRef, xsave_bytes: u64) -> Result<ThreadRef, Error> {
        let p = self.live(p)?;
        self.new_thread(p, xsave_bytes).map(ThreadRef)
    }

    /// Fil neuf du processus vivant `p` (voir [`Kernel::thread_new`]),
    /// compté parmi ses fils vivants ; rend son adresse, tenue.
    fn new_thread(&mut self, p: u64, xsave_bytes: u64) -> Result<u64, Error> {
        if xsave_bytes == 0 || xsave_bytes > 2048 {
            return Err(Error::InvalidArgument);
        }
        let mut a = self.account_of(p);
        let area = basalte_slab::alloc(&mut self.machine, p + P_SLAB, &mut a, xsave_bytes);
        self.set_account(p, a);
        let area = area?;
        let t = match self.new_object(p, T_SIZE, ObjectType::Thread, 0) {
            Ok(t) => t,
            Err(e) => {
                self.free_paid(p, area);
                return Err(e);
            }
        };
        self.w(t + T_XSAVE, area);
        self.w(t + T_PROCESS, p);
        self.w(p + P_THREADS, self.r(p + P_THREADS) + 1);
        let first = self.r(p + P_THREAD_HEAD);
        self.w(t + T_PROC_NEXT, first);
        if first != 0 {
            self.w(first + T_PROC_PREV, t);
        }
        self.w(p + P_THREAD_HEAD, t);
        self.hold(p);
        self.hold(t);
        self.outstanding += 1;
        Ok(t)
    }

    /// `thread_create(proc, spec)` (28) : `spec` déjà copiée de l'appelant.
    /// `MAP` sur `proc` s'il est l'appelant lui-même, `MANAGE` sinon ;
    /// version 1 ; `entry` dans l'espace utilisateur ; `stack` alignée sur
    /// 16 octets, ses 16 octets du dessous dans l'espace utilisateur ;
    /// `fs_base` dans la moitié basse canonique ; tampon de messages : 0,
    /// ou une `Memory` anonyme (ou fenêtre) avec `READ`, `WRITE`, `MAP`,
    /// gardée avec la trame de sa page `message_page`, prise aussitôt ;
    /// notification de fin : 0 (et `end_bits` nul), ou une `Notification`
    /// avec `SEND` et des bits non nuls, tenue par le fil et signalée à sa
    /// fin ([`Kernel::thread_finished`]). Fil et zone
    /// XSAVE (`xsave_bytes`) au compte de `proc`. Rend la poignée du fil
    /// chez l'appelant et une référence tenue, que le noyau remplit
    /// (cadre, zone XSAVE) puis met en file.
    pub fn sys_thread_create(
        &mut self,
        caller: &ProcessRef,
        proc: u64,
        spec: &ThreadSpec,
        xsave_bytes: u64,
    ) -> Result<(u64, ThreadRef), Error> {
        let caller = self.live(caller)?;
        let pc = self.find_as(caller, proc, ObjectType::Process, Rights::NONE)?;
        let needed = if pc.object == caller && proc == u64::from(INIT_SELF) {
            Rights::MAP
        } else {
            Rights::MANAGE
        };
        if !pc.rights.contains(needed) {
            return Err(Error::AccessDenied);
        }
        let p = self.alive(pc.object)?;
        if spec.version != THREAD_SPEC_VERSION
            || basalte_uspace::user_range(spec.entry, 1).is_none()
            || !spec.stack.is_multiple_of(16)
            || spec.stack < 16
            || basalte_uspace::user_range(spec.stack - 16, 16).is_none()
            || spec.fs_base >= CANONICAL_USER_END
        {
            return Err(Error::InvalidArgument);
        }
        let end = spec.handles >> 32;
        if (end == 0) != (spec.end_bits == 0) {
            return Err(Error::InvalidArgument);
        }
        crate::notify::signal_bits(spec.end_bits)?;
        let end = if end == 0 {
            0
        } else {
            self.find_as(caller, end, ObjectType::Notification, Rights::SEND)?
                .object
        };
        // Tampon de messages désigné, vérifié et soutenu avant la page des
        // futex : poignée, puis indice et trame de sa page (`back_frame`) ;
        // l'ordre des erreurs reste celui de 0.33 (relecture de 0.34.0,
        // m4, de f7c47dc, m-b, puis de 54f2558, m4). Une page soutenue
        // reste à sa mémoire si la création échoue ensuite, comme toute
        // page soutenue.
        let messages = spec.handles & 0xFFFF_FFFF;
        let (msg_mem, msg_frame) = if messages == 0 {
            (0, 0)
        } else {
            let mem = self.message_memory(caller, messages)?;
            (mem, self.back_frame(mem, spec.message_page)?)
        };
        // Page des seaux de futex prise avec le deuxième fil (0.34.0) :
        // un fil d'un processus à plusieurs fils n'a jamais de sommeil
        // refusé faute de compte. Rendue si la création échoue ensuite.
        let futex_page = self.r(p + P_THREADS) >= 1 && self.r(p + P_FUTEX) == 0;
        if futex_page {
            let page = self.take_frame(p)?;
            self.w(p + P_FUTEX, page);
        }
        let made = self.thread_made(caller, p, xsave_bytes);
        if made.is_err() && futex_page {
            self.futex_release(p);
        }
        let (h, t) = made?;
        self.w(t + T_FS_BASE, spec.fs_base);
        if end != 0 {
            self.hold(end);
            // Sa fin la signalera : un émetteur de plus (0.35.0, P1).
            self.sender_gained(end);
            self.w(t + T_END_NOTIF, end);
            self.w(t + T_END_BITS, spec.end_bits);
        }
        if msg_mem != 0 {
            self.attach_messages(t, msg_mem, msg_frame);
        }
        Ok((h, ThreadRef(t)))
    }

    /// Suite de `thread_create` après les contrôles : fil, poignée ; rien
    /// ne reste si elle échoue.
    fn thread_made(&mut self, caller: u64, p: u64, xsave_bytes: u64) -> Result<(u64, u64), Error> {
        let t = self.new_thread(p, xsave_bytes)?;
        match self.insert(caller, t, ObjectType::Thread, Rights::READ, 0) {
            Ok(h) => Ok((u64::from(h.raw()), t)),
            Err(e) => {
                self.thread_unmade(ThreadRef(t));
                Err(e)
            }
        }
    }

    /// Tampon de messages désigné par la poignée `h` de `caller` : une
    /// `Memory` anonyme (ou fenêtre) inscriptible avec `READ`, `WRITE`,
    /// `MAP` (`InvalidArgument` sinon) ; rend l'objet, sans rien prendre.
    /// L'indice de sa page est contrôlé par `back_frame`.
    fn message_memory(&mut self, caller: u64, h: u64) -> Result<u64, Error> {
        let wanted = Rights::READ | Rights::WRITE | Rights::MAP;
        let mem = self.find_as(caller, h, ObjectType::Memory, wanted)?.object;
        if self.tracked(mem) {
            // Le noyau y écrirait après la révocation (0.38.0).
            return Err(Error::AccessDenied);
        }
        if !matches!(self.mem_kind(mem), Kind::Anonymous | Kind::Window) || !self.writable(mem) {
            return Err(Error::InvalidArgument);
        }
        Ok(mem)
    }

    /// Le fil `t` tient `mem` et la trame `frame` de son tampon.
    fn attach_messages(&mut self, t: u64, mem: u64, frame: u64) {
        self.hold(mem);
        // Le noyau écrira cette trame : sa source ne sera pas scellée tant
        // que le fil la tient (`M_BUFFERS`).
        let source = self.source_of(mem);
        self.w(source + M_BUFFERS, self.r(source + M_BUFFERS) + 1);
        self.w(t + T_MSG_MEM, mem);
        self.w(t + T_MSG_FRAME, frame);
    }

    /// Donne au fil neuf `t` de `caller` (le fil initial d'`init`, que le
    /// noyau fabrique sans `thread_create`) le tampon de messages de la
    /// poignée `h`, page `page` : mêmes règles que `thread_create`.
    /// `BadState` si `t` en a déjà un.
    pub fn thread_set_messages(
        &mut self,
        caller: &ProcessRef,
        t: &ThreadRef,
        h: u64,
        page: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        if self.r(t.0 + T_MSG_MEM) != 0 {
            return Err(Error::BadState);
        }
        let mem = self.message_memory(caller, h)?;
        let frame = self.back_frame(mem, page)?;
        self.attach_messages(t.0, mem, frame);
        Ok(())
    }

    /// `thread_set_tls(base)` (29) pour le fil `t` : base de `FS` dans la
    /// moitié basse canonique (`InvalidArgument` sinon), posée au prochain
    /// passage à ce fil.
    pub fn thread_set_tls(&mut self, t: &ThreadRef, base: u64) -> Result<(), Error> {
        if base >= CANONICAL_USER_END {
            return Err(Error::InvalidArgument);
        }
        self.w(t.0 + T_FS_BASE, base);
        Ok(())
    }

    /// `thread_set_fault_handler(entrée, pile)` (0.12.0, A19) sur le fil
    /// courant `t` : à sa prochaine exception venue de l'anneau 3, le fil
    /// reprend une fois à `entry`, pile `stack`, au lieu que son
    /// processus meure (voir [`Kernel::thread_take_fault_handler`]).
    /// `entry` nul retire le relais. Entrée ou haut de pile hors des
    /// bornes de `thread_create` (de `USER_START` à `USER_END` ; la moitié
    /// basse canonique seule jusqu'à 0.27.0, audit C3) : `InvalidArgument`,
    /// rien n'est posé.
    pub fn thread_set_fault_handler(
        &mut self,
        t: &ThreadRef,
        entry: u64,
        stack: u64,
    ) -> Result<(), Error> {
        // Les 16 octets sous le haut de la pile, et l'entrée, dans
        // l'espace utilisateur.
        let user = |at: u64, len: u64| basalte_uspace::user_range(at, len).is_some();
        if entry != 0 && (!user(entry, 1) || stack < 16 || !user(stack - 16, 16)) {
            return Err(Error::InvalidArgument);
        }
        let stack = if entry == 0 { 0 } else { stack };
        self.w(t.0 + T_FAULT_ENTRY, entry);
        self.w(t.0 + T_FAULT_STACK, stack);
        Ok(())
    }

    /// Relais de faute du fil `t` (entrée, pile), retiré : il ne sert
    /// qu'une fois, une faute dans le relais tue le processus comme avant.
    pub fn thread_take_fault_handler(&mut self, t: &ThreadRef) -> Option<(u64, u64)> {
        let entry = self.r(t.0 + T_FAULT_ENTRY);
        // Processus mourant (tué par un autre cœur entre la faute et le
        // relais, audit 0.28.0, C1) : le fil n'est plus jamais repris.
        if entry == 0 || self.thread_must_end(t) {
            return None;
        }
        let stack = self.r(t.0 + T_FAULT_STACK);
        self.w(t.0 + T_FAULT_ENTRY, 0);
        self.w(t.0 + T_FAULT_STACK, 0);
        Some((entry, stack))
    }

    /// Bande du fil `t` : celle de son processus.
    pub(crate) fn band_of(&self, t: u64) -> Band {
        let band = self.r(self.r(t + T_PROCESS) + P_BAND);
        // `process_create` n'accepte qu'une bande existante.
        Band::new(band).unwrap_or(Band::LAST)
    }

    /// Met le fil `t` en file du cœur `cpu` (la référence passe à la file) ;
    /// dans un processus pas encore démarré, il attend `process_start` (la
    /// référence passe à sa liste de fils) ; d'un groupe de budget épuisé,
    /// il est mis de côté jusqu'à la période suivante (la référence passe
    /// au groupe).
    pub fn thread_ready(&mut self, cpu: usize, t: ThreadRef) {
        if self.state(self.r(t.0 + T_PROCESS)) == PROCESS_CREATED {
            self.w(t.0 + T_STATE, TS_PARKED);
            return;
        }
        if self.thread_exhausted(t.0) {
            self.throttle(t.0);
            return;
        }
        let band = self.band_of(t.0);
        let target = self.place(cpu, t.0);
        self.run_enqueue(target, t.0, band);
        // Le cœur qui exécute l'appel élit de lui-même ; tout autre est
        // réveillé (0.16.0).
        if target != self.machine.current_cpu() {
            self.machine.kick(target, band.number() as u8);
        }
    }

    /// Le fil courant `t` du cœur `cpu` cède (`thread_yield`, battement,
    /// réveil d'un plus prioritaire) : sans autre fil en file ici, il y
    /// reste (0.16.0) ; sinon comme [`Kernel::thread_ready`]. Le déplacer
    /// vers un cœur au repos coûtait une interruption et un réveil à
    /// chaque cession (vu : 1,7 µs par changement de fil au lieu de 0,4
    /// sur quatre cœurs) ; un cœur au repos vole s'il y a mieux à faire.
    pub fn thread_cede(&mut self, cpu: usize, t: ThreadRef) {
        let stays = self.queues[cpu].best().is_none()
            && self.state(self.r(t.0 + T_PROCESS)) == PROCESS_RUNNING
            && !self.thread_exhausted(t.0)
            && (cpu == 0 || self.r(t.0 + T_PROCESS) != self.root);
        if stays {
            let band = self.band_of(t.0);
            self.run_enqueue(cpu, t.0, band);
        } else {
            self.thread_ready(cpu, t);
        }
    }

    /// Met `t` (prêt, dans aucune file) au bout de la file de sa bande sur
    /// le cœur `cpu`, qui devient le sien.
    pub(crate) fn run_enqueue(&mut self, cpu: usize, t: u64, band: Band) {
        self.w(t + T_STATE, TS_QUEUED);
        self.w(t + T_CPU, cpu as u64 + 1);
        let mut q = core::mem::take(&mut self.queues[cpu]);
        q.push(self, t, band);
        self.queues[cpu] = q;
    }

    /// Cœurs qui servent des fils (0.16.0) : ceux que le noyau dit en
    /// service, bornés à [`CPUS`] ; le cœur 0 toujours.
    pub fn cpus_serving(&self) -> u64 {
        let all = if CPUS >= 64 {
            u64::MAX
        } else {
            (1 << CPUS) - 1
        };
        (self.machine.cpus_online() & all) | 1
    }

    /// Cœur où mettre en file le fil `t`, rendu prêt par un appel servi sur
    /// le cœur `cpu` (0.16.0) :
    ///
    /// - un fil de la racine (`init`) reste sur le cœur 0, où le noyau l'a
    ///   lancé et où sa fin lui rend la main ;
    /// - sinon, son dernier cœur s'il est au repos (caches chauds), puis
    ///   tout cœur au repos (le travail se répartit), puis son dernier
    ///   cœur, puis un cœur sans fil en file, puis `cpu`.
    ///
    /// Aucun équilibrage de plus : un cœur qui se met au repos vole
    /// ([`Kernel::thread_pick`]).
    pub(crate) fn place(&self, cpu: usize, t: u64) -> usize {
        let serving = self.cpus_serving();
        if serving == 1 || self.r(t + T_PROCESS) == self.root {
            return 0;
        }
        let idle = self.machine.cpus_idle() & serving;
        let last = match self.r(t + T_CPU) {
            0 => None,
            c => Some(c as usize - 1).filter(|&c| serving & (1 << c) != 0),
        };
        if let Some(l) = last.filter(|&l| idle & (1 << l) != 0) {
            return l;
        }
        if idle != 0 {
            return idle.trailing_zeros() as usize;
        }
        if let Some(l) = last {
            return l;
        }
        (0..CPUS)
            .find(|&c| serving & (1 << c) != 0 && self.queues[c].best().is_none())
            .unwrap_or(if serving & (1 << cpu) != 0 { cpu } else { 0 })
    }

    /// Permet ou interdit le chemin rapide (4.3, 6.3) : passage direct d'un
    /// fil à celui qu'il réveille quand il va attendre ([`Kernel::thread_direct`]).
    /// Interdit à la création ; le noyau le permet, les tests de l'hôte
    /// jouent les deux.
    pub fn set_fast_path(&mut self, on: bool) {
        self.fast_path = on;
    }

    /// Instant présent du cœur `cpu` (ns monotones), posé à
    /// l'entrée de `call` et de `reply_receive`, avant leur service ; rend
    /// le noyau pour enchaîner l'appel.
    pub fn set_present(&mut self, cpu: usize, ns: u64) -> &mut Self {
        self.present[cpu] = ns;
        self
    }

    /// `serve_tick(cpu, present)` ne ferait rien : aucune échéance passée
    /// dans l'étage fin (0.39.0), roue et recharges servies pour le
    /// battement présent (arrêtées à leur borne, elles sont restées en
    /// deçà), et pas du démontage de ce battement
    /// servi. C'est la condition pour que le passage direct soit
    /// l'élection même de `run_next`, qui sert ce battement avant d'élire
    /// (relecture du jalon 1.6, M1). Que la liste de travail du démontage
    /// soit vide ou non n'y entre pas : son pas est dû une fois par
    /// battement ([`Kernel::serve_tick`]), jamais à chaque élection
    /// (relecture de 0.6.2 à 0.6.9, I-1). L'horloge des budgets n'a
    /// pas à être lue : `serve_deadlines` la pose avant d'avancer les roues,
    /// elle n'est jamais en deçà d'elles.
    pub(crate) fn tick_quiet(&self, cpu: usize) -> bool {
        let unit = self.present[cpu] / basalte_sched::FINE_NS;
        let now = unit / basalte_sched::FINE_PER_TICK;
        debug_assert!(self.ticks + basalte_sched::FINE_AHEAD >= self.wheel.now());
        self.wheel.now() >= now + basalte_sched::FINE_AHEAD
            && self.group_wheel.now() >= now
            && self.reap_tick >= now
            && self.fine.first().is_none_or(|due| due > unit)
    }

    /// Le fil `t`, sorti de son attente par un échange du fil courant du
    /// cœur `cpu` qui va attendre à son tour, reprend avec `rax` = `code` et
    /// `rdi` = `value` : désigné pour le passage direct si l'élection qui
    /// suivrait l'élirait de toute façon, sans contrôle sauté, sinon en file
    /// comme par [`Kernel::wake_with`]. Désigné : son groupe de budget
    /// n'est pas épuisé (l'élection le mettrait de côté), et sa
    /// bande est strictement plus prioritaire que celle de tout fil prêt du
    /// cœur (à bande égale, l'élection prendrait le plus ancien de la file :
    /// le chemin rapide ne double personne), et le battement présent est
    /// entièrement servi ([`Kernel::tick_quiet`] : sinon `run_next`
    /// servirait d'abord ce battement, qui peut rendre prêt un fil plus
    /// prioritaire), et son processus tourne. Doit être le dernier réveil
    /// de l'appel : la file ne change plus avant l'attente du fil courant.
    ///
    /// Jamais un fil d'un processus mourant (basculer vers lui ferait
    /// paniquer `switch_thread`) : c'est le contrôle de l'état qui le
    /// garantit, et lui seul. La coupure est celle du seul processus
    /// concerné. Jusqu'à 0.6.11, c'était une liste de travail non vide
    /// qui refusait tout passage direct, pour tous les fils du cœur, et un
    /// processus sans privilège qui la nourrissait (une notification, 131
    /// poignées, `object_destroy`) tenait le chemin rapide coupé sans
    /// borne (relecture de 0.6.2 à 0.6.9, I-1). La liste est servie d'un
    /// pas par battement : elle ne décide plus d'aucune élection entre
    /// deux battements, ni par `run_next`, ni ici. Un fil qui attend un
    /// échange a tourné, son processus est donc démarré : `Running` ou
    /// mourant, jamais `Created`.
    pub(crate) fn wake_direct(&mut self, cpu: usize, t: u64, code: u64, value: u64) {
        // Un fil de la racine ne tourne que sur le cœur 0 (0.16.0).
        let eligible = self.fast_path
            && (cpu == 0 || self.r(t + T_PROCESS) != self.root)
            && self.tick_quiet(cpu)
            && self.state(self.r(t + T_PROCESS)) == PROCESS_RUNNING
            && !self.thread_exhausted(t)
            && basalte_sched::preempt_on_wake(self.band_of(t), self.queues[cpu].best());
        if !eligible {
            self.wake_with(cpu, t, code, value);
            return;
        }
        debug_assert_eq!(self.direct[cpu], 0, "sched: two direct switches");
        self.leave_wheel(t);
        self.w(t + T_RESULT, code + 1);
        self.w(t + T_VALUE, value);
        self.w(t + T_CPU, cpu as u64 + 1);
        self.direct[cpu] = t;
    }

    /// Fil désigné pour le passage direct par l'appel qui vient d'être
    /// servi sur le cœur `cpu`, retiré (sa référence passe à l'appelant) :
    /// le répartiteur, après avoir mis le fil courant en attente, bascule
    /// vers lui sans élection, comme vers un fil élu (résultat d'attente,
    /// espace, état étendu, base de `FS`, protections à la sortie).
    pub fn thread_direct(&mut self, cpu: usize) -> Option<ThreadRef> {
        match core::mem::take(&mut self.direct[cpu]) {
            0 => None,
            t => {
                self.direct_switches[cpu] += 1;
                Some(ThreadRef(t))
            }
        }
    }

    /// Passages directs faits par le cœur `cpu` depuis le démarrage.
    pub fn thread_direct_switches(&self, cpu: usize) -> u64 {
        self.direct_switches[cpu]
    }

    /// Prochain fil à élire sur le cœur `cpu`, retiré de sa file ; un fil
    /// d'un processus qui meurt est fini au passage, jamais élu ; un fil
    /// d'un groupe de budget épuisé est mis de côté au passage.
    /// Au plus [`PICK_STEP`] fils sautés : `None` alors que la file n'est
    /// pas vide ([`Kernel::thread_queued`]), l'élection reprend à l'appel
    /// suivant. Chaque mise de côté à l'élection est comptée
    /// ([`Kernel::thread_late_set_asides`]).
    pub fn thread_pick(&mut self, cpu: usize) -> Option<ThreadRef> {
        for _ in 0..PICK_STEP {
            let mut q = core::mem::take(&mut self.queues[cpu]);
            let next = q.pop(self);
            self.queues[cpu] = q;
            let (t, _) = match next {
                Some(next) => next,
                None => self.steal(cpu)?,
            };
            self.w(t + T_STATE, TS_RUNNING);
            self.w(t + T_CPU, cpu as u64 + 1);
            if self.state(self.r(t + T_PROCESS)) >= PROCESS_DYING {
                self.thread_finished(ThreadRef(t));
                continue;
            }
            if self.thread_exhausted(t) {
                self.late_set_asides[cpu] += 1;
                self.throttle(t);
                continue;
            }
            return Some(ThreadRef(t));
        }
        None
    }

    /// Vol (0.16.0) : la file du cœur `cpu` est vide ; le premier fil de la
    /// meilleure bande d'un autre cœur en service, pris au cœur qui en a la
    /// plus prioritaire (à égalité, le premier). Jamais un fil de la racine
    /// (épinglée au cœur 0). Rien à prendre : `None`.
    fn steal(&mut self, cpu: usize) -> Option<(u64, Band)> {
        let serving = self.cpus_serving();
        let mut from = None;
        for c in (0..CPUS).filter(|&c| c != cpu && serving & (1 << c) != 0) {
            let Some(band) = self.queues[c].best() else {
                continue;
            };
            let head = self.queues[c].head(band);
            if self.r(head + T_PROCESS) == self.root {
                continue;
            }
            if from.is_none_or(|(_, b)| band < b) {
                from = Some((c, band));
            }
        }
        let (c, band) = from?;
        let t = self.queues[c].head(band);
        let mut q = core::mem::take(&mut self.queues[c]);
        q.remove(self, t, band);
        self.queues[c] = q;
        self.steals[cpu] += 1;
        Some((t, band))
    }

    /// Fils volés par le cœur `cpu` depuis le démarrage.
    pub fn thread_steals(&self, cpu: usize) -> u64 {
        self.steals[cpu]
    }

    /// Un fil attend-il dans une file du cœur `cpu` ?
    pub fn thread_queued(&self, cpu: usize) -> bool {
        self.queues[cpu].best().is_some()
    }

    /// Une échéance est-elle inscrite (attente bornée ou
    /// recharge d'un groupe épuisé) ? Sans fil prêt ni échéance, seule une
    /// interruption de périphérique peut encore réveiller un fil : le cœur
    /// se repose pour de bon (ligne `kernel: idle` de l'archive `dist`).
    pub fn deadlines_armed(&self) -> bool {
        !self.fine.is_empty() || !self.wheel.is_empty() || !self.group_wheel.is_empty()
    }

    /// Fils mis de côté à leur élection sur le cœur `cpu` (groupe épuisé
    /// alors qu'ils étaient déjà en file) : borne haute des préemptions sans
    /// effet, chacune ayant élu au moins un de ces fils avant de rendre le
    /// fil qui venait de céder.
    pub fn thread_late_set_asides(&self, cpu: usize) -> u64 {
        self.late_set_asides[cpu]
    }

    /// Fins de fil refusées ([`Kernel::thread_finished`] sur un fil déjà
    /// fini) : nul sans défaut du noyau.
    pub fn finish_refusals(&self) -> u64 {
        self.finish_refusals
    }

    /// Au battement, le fil courant `current` du cœur `cpu` cède-t-il ?
    /// Oui si son processus meurt (le démontage d'un ancêtre l'a atteint :
    /// il sera fini à l'élection, même seul prêt), si son groupe de budget
    /// est épuisé (il sera mis de côté par [`Kernel::thread_ready`]), ou
    /// pour le tourniquet.
    pub fn thread_preempt_at_tick(&self, cpu: usize, current: &ThreadRef) -> bool {
        self.thread_must_end(current)
            || self.thread_exhausted(current.0)
            || self.queues[cpu].preempt_at_tick(Some(self.band_of(current.0)))
    }

    /// Un fil prêt du cœur `cpu` est-il d'une bande plus prioritaire que
    /// celle du fil courant `current` (réveil : `need_resched`, servi au
    /// retour vers l'anneau 3) ?
    pub fn thread_should_yield(&self, cpu: usize, current: &ThreadRef) -> bool {
        self.queues[cpu]
            .best()
            .is_some_and(|b| basalte_sched::preempt_on_wake(b, Some(self.band_of(current.0))))
    }

    /// Ce que devient le fil courant `current` du cœur `cpu` au retour d'un
    /// appel servi en son nom : il finit si son processus meurt (l'appel
    /// l'a tué, `process_kill` ou fermeture de la dernière poignée de
    /// lui-même), même si un fil plus urgent attend ; sinon il cède si son
    /// groupe de budget est épuisé (il sera mis de côté) ou à un fil plus
    /// urgent (`need_resched`) ; sinon il reprend.
    pub fn thread_after_call(&self, cpu: usize, current: &ThreadRef) -> AfterCall {
        if self.thread_must_end(current) {
            AfterCall::End
        } else if self.thread_exhausted(current.0) || self.thread_should_yield(cpu, current) {
            AfterCall::Yield
        } else {
            AfterCall::Resume
        }
    }

    /// Fils vivants du processus du fil `t` (lui compris).
    pub fn thread_live_count(&self, t: &ThreadRef) -> u64 {
        self.r(self.r(t.0 + T_PROCESS) + P_THREADS)
    }

    /// Le processus du fil `t` est-il la racine (`init`) ?
    pub fn thread_in_root(&self, t: &ThreadRef) -> bool {
        self.r(t.0 + T_PROCESS) == self.root
    }

    /// Le fil `t` a fini (`thread_exit`, sa mort ou celle de son
    /// processus) : il quitte le compte des fils vivants de son processus,
    /// sa notification de fin est signalée (il ne touche plus sa pile) et
    /// sa référence est rendue. Vrai s'il était le dernier : un processus
    /// démarré finit alors (`Exited(0)`).
    ///
    /// Un fil ne finit qu'une fois (relecture du jalon 1.5, processus, M7) :
    /// un second appel (fil déjà `TS_DONE`, ou processus sans fil vivant)
    /// est refusé dans tous les profils, sans rien décompter ni rendre, et
    /// compté ([`Kernel::finish_refusals`], nul dans tout test) : jamais de
    /// panique, jamais de compte de fils ou de référence faussé.
    pub fn thread_finished(&mut self, t: ThreadRef) -> bool {
        let p = self.r(t.0 + T_PROCESS);
        if self.r(t.0 + T_STATE) == TS_DONE || self.r(p + P_THREADS) == 0 {
            self.finish_refusals += 1;
            return false;
        }
        self.w(t.0 + T_STATE, TS_DONE);
        // L'appel qu'il tenait n'aura jamais de réponse : son appelant
        // reprend avec `PeerClosed`, dans la file du cœur 0 (un seul cœur).
        self.release_call(0, t.0);
        let end = self.r(t.0 + T_END_NOTIF);
        if end != 0 {
            self.w(t.0 + T_END_NOTIF, 0);
            // Le fil réveillé entre dans la file du cœur 0 (un seul cœur ;
            // au jalon 1.8, celle de son propre cœur).
            self.signal(0, end, self.r(t.0 + T_END_BITS));
            // Le noyau ne la signalera plus (0.35.0, P1).
            self.sender_lost(end);
            self.release(end);
        }
        let left = self.r(p + P_THREADS) - 1;
        self.w(p + P_THREADS, left);
        if left == 0 && self.state(p) == PROCESS_RUNNING {
            self.start_dying(p, CAUSE_EXITED, 0);
        }
        self.put_thread(t);
        left == 0
    }

    /// Fil `t` tout juste créé, défait parce que l'appelant n'a pas pu en
    /// recevoir la poignée : il n'a jamais tourné, il n'a ni notification de
    /// fin ni tampon. Il sort du compte de fils de son processus **sans**
    /// la règle de fin : un échec de l'appelant ne tue jamais la cible
    /// (relecture du jalon 1.5, processus, M3).
    fn thread_unmade(&mut self, t: ThreadRef) {
        self.w(t.0 + T_STATE, TS_DONE);
        let p = self.r(t.0 + T_PROCESS);
        self.w(p + P_THREADS, self.r(p + P_THREADS) - 1);
        self.put_thread(t);
    }

    /// Rend chaque fil en file du cœur `cpu` (arrêt du système).
    pub fn thread_drain(&mut self, cpu: usize) {
        loop {
            let mut q = core::mem::take(&mut self.queues[cpu]);
            let next = q.pop(self);
            self.queues[cpu] = q;
            match next {
                Some((t, _)) => {
                    self.thread_finished(ThreadRef(t));
                }
                None => return,
            }
        }
    }

    /// Adresse physique de la `TrapFrame` du fil `t`, dans son
    /// enregistrement (aligné sur 8 octets).
    pub fn thread_frame(&self, t: &ThreadRef) -> u64 {
        t.0 + T_FRAME
    }

    /// Adresse physique de la zone XSAVE du fil `t` (alignée sur 64
    /// octets).
    pub fn thread_xsave(&self, t: &ThreadRef) -> u64 {
        self.r(t.0 + T_XSAVE)
    }

    /// Base de `FS` du fil `t`, posée à chaque passage à ce fil.
    pub fn thread_fs_base(&self, t: &ThreadRef) -> u64 {
        self.r(t.0 + T_FS_BASE)
    }

    /// Processus du fil `t` (une référence tenue, à rendre par
    /// [`Kernel::put`]) : l'appelant d'un appel système.
    pub fn thread_process(&mut self, t: &ThreadRef) -> ProcessRef {
        self.reference(self.r(t.0 + T_PROCESS))
    }

    /// Rend la référence `t` ; un fil qui n'est plus tenu par rien finit
    /// ici : son enregistrement est rendu au compte de son processus, puis
    /// le processus est relâché.
    pub fn put_thread(&mut self, t: ThreadRef) {
        self.outstanding -= 1;
        self.release(t.0);
        self.drain();
    }

    /// Fin d'un fil : zone XSAVE et enregistrement rendus au compte qui
    /// les a payés (son processus, noté à `T_PROCESS` et `OWNER`), processus
    /// relâché.
    pub(crate) fn end_thread(&mut self, t: u64) {
        let p = self.r(t + T_PROCESS);
        debug_assert_eq!(self.r(t + OWNER), p);
        let (prev, next) = (self.r(t + T_PROC_PREV), self.r(t + T_PROC_NEXT));
        if prev == 0 {
            self.w(p + P_THREAD_HEAD, next);
        } else {
            self.w(prev + T_PROC_NEXT, next);
        }
        if next != 0 {
            self.w(next + T_PROC_PREV, prev);
        }
        // Le démontage de `p` en est peut-être à ce fil : il passe au
        // suivant (dans l'étape des fils seulement : ailleurs le curseur est
        // un indice, qui pourrait valoir l'adresse du fil).
        if self.state(p) >= PROCESS_DYING
            && self.r(p + P_REAP_PHASE) == crate::process::PHASE_THREADS
            && self.r(p + P_REAP_CURSOR) == t
        {
            self.w(p + P_REAP_CURSOR, next);
        }
        let messages = self.r(t + T_MSG_MEM);
        if messages != 0 {
            let source = self.source_of(messages);
            self.w(source + M_BUFFERS, self.r(source + M_BUFFERS) - 1);
            self.release(messages);
        }
        // L'état chargé d'un cœur peut encore désigner cette zone (fil sorti
        // sans finir, puis fini par le démontage ou l'élection) : oublié
        // avant que la case ne revienne au slab.
        self.drop_stats_cursor(t);
        let area = self.r(t + T_XSAVE);
        self.machine.forget_thread_state(area);
        self.free_paid(p, area);
        self.free_record(t);
        self.release(p);
    }
}

/// Liens des fils dans leur enregistrement.
impl<M: Machine> Links for Kernel<M> {
    fn next(&self, t: u64) -> u64 {
        self.r(t + T_NEXT)
    }
    fn set_next(&mut self, t: u64, next: u64) {
        self.w(t + T_NEXT, next);
    }
    // File d'exécution et liste d'attente ne se recouvrent pas : le même mot
    // sert de précédent aux deux.
    fn prev(&self, t: u64) -> u64 {
        self.r(t + T_WAIT_PREV)
    }
    fn set_prev(&mut self, t: u64, prev: u64) {
        self.w(t + T_WAIT_PREV, prev);
    }
}

/// Liens des fils dans la roue des échéances.
impl<M: Machine> WheelLinks for Kernel<M> {
    fn wheel_prev(&self, t: u64) -> u64 {
        self.r(t + T_WHEEL_PREV)
    }
    fn set_wheel_prev(&mut self, t: u64, prev: u64) {
        self.w(t + T_WHEEL_PREV, prev);
    }
    fn wheel_next(&self, t: u64) -> u64 {
        self.r(t + T_WHEEL_NEXT)
    }
    fn set_wheel_next(&mut self, t: u64, next: u64) {
        self.w(t + T_WHEEL_NEXT, next);
    }
    fn deadline(&self, t: u64) -> u64 {
        self.r(t + T_DEADLINE)
    }
    fn set_deadline(&mut self, t: u64, tick: u64) {
        self.w(t + T_DEADLINE, tick);
    }
}

/// Mots de l'étage fin : les liens de la roue, l'échéance en unités.
impl<M: Machine> FineLinks for Kernel<M> {
    fn due(&self, t: u64) -> u64 {
        self.r(t + T_DUE)
    }
    fn set_due(&mut self, t: u64, unit: u64) {
        self.w(t + T_DUE, unit);
    }
    fn fine(&mut self) -> &mut Fine {
        &mut self.fine
    }
}
