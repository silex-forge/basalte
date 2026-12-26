//! Cycle de vie des processus (jalon 1.5) : états `Created` → `Running`
//! (`process_start`) → `Dying` (sortie, mort tuée, faute : plus aucun fil
//! élu) → `Dead` (démontage fini, quota revenu au parent, notification de
//! fin signalée). Arbre des processus (`process_kill` et la mort d'un
//! superviseur tuent le sous-arbre, les autres enfants passent au
//! grand-parent), `process_grant`,
//! `process_status`.
//!
//! **Démontage incrémental.** Le noyau n'est pas préemptible : un
//! processus mourant entre dans la liste de travail de son cœur, servie
//! par pas d'au plus [`REAP_STEP`] unités ([`Kernel::reap`], à chaque
//! décision de l'ordonnanceur et au repos). Une unité : un fil sorti de sa
//! file ou de son attente et fini, une case de la table de poignées
//! examinée, une page de la table rendue, une projection retirée, une
//! entrée d'une table de pages examinée (et sa table rendue), un enfant
//! rattaché (et tué, pour un superviseur ou un `process_kill`), un morceau
//! d'une mémoire révocable repris (0.38.0). Étapes, dans l'ordre : enfants,
//! fils, mémoires révocables, poignées, pages de la table, projections,
//! tables de pages. Les enfants d'abord : la descente de `process_kill`
//! dans le sous-arbre se fait ainsi au rythme du démontage, sans attendre
//! la fin de celui du parent.

use basalte_abi::{
    BUFFER_DATA, CAUSE_EXITED, CAUSE_FAULT, CAUSE_KILLED, EXIT_KILLED, PROCESS_CREATED,
    PROCESS_DEAD, PROCESS_DYING, PROCESS_RUNNING, STATS_CPU, STATS_CPU_WORDS, STATS_KERNEL,
    STATS_KERNEL_WORDS, STATS_MEMORY, STATS_MEMORY_WORDS, STATS_NEXT, STATS_PROCESS_BYTES,
    STATS_PROCESSES, STATS_PROCESSES_PER_READ, STATS_REWIND, STATS_VERSION,
};
use basalte_memobj::frame_of;

use crate::layout::*;
use crate::{Cap, Error, Kernel, Machine, ObjectType, ProcessRef, Rights, ThreadRef};

/// Unités de démontage servies par pas (plan du jalon 1.5).
pub const REAP_STEP: u64 = 64;

/// Trames du noyau au moment d'une lecture de `stats_read`, en pages.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameCounts {
    /// Mémoire vive de la machine.
    pub ram: u64,
    /// Trames que le noyau distribue, et libres parmi elles.
    pub total: u64,
    pub free: u64,
    /// Trames prises pour des processus (objets, tables, pages touchées).
    pub held: u64,
    /// Arène DMA, hors de `total`.
    pub arena: u64,
}

/// Profondeur maximale de l'arbre des processus sous la racine (0.36.0) :
/// la descente du tourniquet de démontage ([`Kernel::reap`]) suit un
/// chemin d'au plus autant de nœuds ; `process_create` refuse un niveau
/// de plus (`QuotaExceeded`).
pub const MAX_TREE_DEPTH: u64 = 16;

/// Nœuds d'un chemin de la racine à un nœud de profondeur maximale.
const PATH: usize = MAX_TREE_DEPTH as usize + 1;

/// Poignées vidées par appel d'`object_destroy` ; le reste est révoqué par
/// la liste de travail du démontage (constat de la clôture du jalon 1.5 :
/// travail proportionnel au nombre de poignées de l'objet).
pub const DESTROY_STEP: u64 = 64;

/// Fils garés rendus prêts par appel de `process_start`.
pub const START_STEP: u64 = 64;

/// Fin d'un processus vue du fil qui la provoque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// `process_exit(code)`.
    Exited(u64),
    /// Exception venue de l'anneau 3 : vecteur, code d'erreur (son octet
    /// bas est rendu par `process_status`), adresse de la faute, adresse
    /// de l'instruction fautive.
    Fault {
        vector: u64,
        error: u64,
        address: u64,
        rip: u64,
    },
}

/// Ce qu'une unité a laissé du travail propre d'un processus.
enum Unit {
    /// Rien fait : le démontage attend un fil d'un autre cœur.
    Waits,
    /// Le démontage a avancé et n'est pas fini.
    Continues,
    /// Le démontage vient de finir.
    TornDown,
    /// Un autre travail a avancé ; il en reste ou non.
    Served,
}

// Étapes du démontage (`P_REAP_PHASE`).
const PHASE_CHILDREN: u64 = 0;
pub(crate) const PHASE_THREADS: u64 = 1;
const PHASE_REVOCABLE: u64 = 2;
const PHASE_HANDLES: u64 = 3;
const PHASE_DIR: u64 = 4;
const PHASE_MAPS: u64 = 5;
const PHASE_TABLES: u64 = 6;
pub(crate) const PHASE_DONE: u64 = 7;

/// Entrées par table de pages.
const ENTRIES: u64 = 512;

impl<M: Machine> Kernel<M> {
    pub(crate) fn state(&self, p: u64) -> u64 {
        self.r(p + P_STATE) & 0xFF
    }

    /// `p` passe à l'état `state`, son identifiant gardé.
    pub(crate) fn set_state(&mut self, p: u64, state: u64) {
        self.w(p + P_STATE, self.r(p + P_STATE) & !0xFF | state);
    }

    /// Identifiant du processus `p` (0.12.0).
    pub(crate) fn process_id(&self, p: u64) -> u64 {
        self.r(p + P_STATE) >> 8
    }

    /// `p` devient l'enfant `c` de l'arbre (en tête de ses enfants).
    pub(crate) fn link_child(&mut self, p: u64, c: u64) {
        let first = self.r(p + P_CHILD);
        self.w(c + P_PARENT, p);
        self.w(c + P_SIB_PREV, 0);
        self.w(c + P_SIB_NEXT, first);
        if first != 0 {
            self.w(first + P_SIB_PREV, c);
        }
        self.w(p + P_CHILD, c);
    }

    /// Sort `c` de la liste des enfants de son parent.
    fn unlink_child(&mut self, c: u64) {
        let parent = self.r(c + P_PARENT);
        if parent == 0 {
            return;
        }
        let (prev, next) = (self.r(c + P_SIB_PREV), self.r(c + P_SIB_NEXT));
        if prev == 0 {
            self.w(parent + P_CHILD, next);
        } else {
            self.w(prev + P_SIB_NEXT, next);
        }
        if next != 0 {
            self.w(next + P_SIB_PREV, prev);
        }
        for field in [P_PARENT, P_SIB_PREV, P_SIB_NEXT] {
            self.w(c + field, 0);
        }
    }

    /// `p` meurt avec la cause `cause` (vecteur en bits 8 à 15) et le code
    /// `code` : plus aucun de ses fils n'est élu, plus aucun appel en son
    /// nom n'est servi, son espace est retiré de tout cache de traduction
    /// avant qu'une de ses trames ne revienne, et son démontage entre dans
    /// la liste de travail du cœur 0 (un seul cœur jusqu'au jalon 1.8),
    /// en queue : servi après les morts plus anciennes, le démontage en
    /// cours (qui peut tuer) reste en tête. La racine ne meurt jamais : sa
    /// fin arrête le système.
    pub(crate) fn start_dying(&mut self, p: u64, cause: u64, code: u64) {
        if self.mark_dying(p, cause, code) {
            self.enlist(p);
        }
    }

    /// `p` passe à `Dying` (cause, code), son démontage prêt à commencer,
    /// hors de toute liste ; faux s'il était déjà mourant ou si c'est la
    /// racine. La part de sa limite qu'il ne tient pas revient aussitôt au
    /// compte qui l'a créé ([`Kernel::shed`], 0.35.0) : un mourant ne prend
    /// plus rien (aucun appel en son nom, son démontage ne fait que
    /// rendre), et un chargeur qui relance aussitôt trouve ce quota sans
    /// attendre le démontage, servi par la liste de travail (constat de
    /// Pyrite : un processus créé puis fermé sans démarrer). Le reste
    /// revient à sa mort.
    pub(crate) fn mark_dying(&mut self, p: u64, cause: u64, code: u64) -> bool {
        if self.kind(p) == KIND_ROOT || self.state(p) >= PROCESS_DYING {
            return false;
        }
        self.set_state(p, PROCESS_DYING);
        let owner = self.r(p + OWNER);
        self.w(owner + P_ENDING, self.r(owner + P_ENDING) + 1);
        self.w(p + P_CAUSE, cause);
        self.w(p + P_CODE, code);
        self.w(p + P_REAP_PHASE, PHASE_CHILDREN);
        self.w(p + P_REAP_CURSOR, 0);
        self.shed(p);
        true
    }

    /// `p`, mourant, entre dans le tourniquet de démontage : son démontage
    /// est son travail propre ([`Kernel::activate`]).
    fn enlist(&mut self, p: u64) {
        self.activate(p);
    }

    /// Travail propre de `p` : son démontage (mourant, pas fini, rangé par
    /// [`Kernel::enlist`]) ou ses mémoires mortes en libération.
    fn own_work(&self, p: u64) -> bool {
        self.tearing_down(p) || self.r(p + P_MEM_DYING) != 0 || self.r(p + P_KILL_CURSOR) != 0
    }

    /// `p` a un démontage en cours (rangé dans le tourniquet).
    fn tearing_down(&self, p: u64) -> bool {
        self.state(p) == PROCESS_DYING && self.r(p + P_REAP_PHASE) != PHASE_DONE
    }

    /// Actif : du travail propre ou un enfant actif dans sa file.
    fn reap_active(&self, p: u64) -> bool {
        self.own_work(p) || self.r(p + P_RQ_HEAD) != 0
    }

    /// `p` vient d'avoir du travail : il entre dans la file du compte qui
    /// l'a créé s'il n'y est pas, et ainsi de suite jusqu'à la racine (au
    /// plus [`MAX_TREE_DEPTH`] nœuds, aucune allocation : champs fixes).
    ///
    /// L'arbre du tourniquet est celui des créateurs (`OWNER`), qui ne
    /// change jamais, et non celui des parents : à la mort d'un parent, ses
    /// enfants sont rattachés au grand-parent, et un arbre tué d'un coup
    /// s'aplatirait sous la racine (2 000 clients au lieu d'un). Un
    /// créateur ne meurt pas avant la fin de ce qu'il a payé (`P_ENDING`)
    /// et son enregistrement reste tant que son compte tient quelque
    /// chose : le nœud est toujours là.
    pub(crate) fn activate(&mut self, p: u64) {
        let mut p = p;
        for _ in 0..PATH {
            if self.kind(p) == KIND_ROOT || self.r(p + P_RQ_QUEUED) != 0 {
                return;
            }
            let owner = self.r(p + OWNER);
            self.rq_push(owner, p);
            p = owner;
        }
        debug_assert!(false, "arbre plus profond que MAX_TREE_DEPTH");
    }

    /// `p` vient de perdre du travail hors d'une unité du tourniquet : sans
    /// autre, il quitte la file de son créateur, et ainsi de suite.
    fn deactivate(&mut self, p: u64) {
        let mut p = p;
        while self.r(p + P_RQ_QUEUED) != 0 && !self.reap_active(p) {
            self.rq_remove(p);
            p = self.r(p + OWNER);
        }
    }

    /// `c` en queue de la file de `parent`.
    fn rq_push(&mut self, parent: u64, c: u64) {
        let tail = self.r(parent + P_RQ_TAIL);
        self.w(c + P_REAP_PREV, tail);
        self.w(c + P_REAP_NEXT, 0);
        if tail == 0 {
            self.w(parent + P_RQ_HEAD, c);
        } else {
            self.w(tail + P_REAP_NEXT, c);
        }
        self.w(parent + P_RQ_TAIL, c);
        self.w(parent + P_RQ_ACTIVE, self.r(parent + P_RQ_ACTIVE) + 1);
        self.w(c + P_RQ_QUEUED, 1);
    }

    /// `c` hors de la file de son créateur, où qu'il y soit.
    fn rq_remove(&mut self, c: u64) {
        let parent = self.r(c + OWNER);
        let (prev, next) = (self.r(c + P_REAP_PREV), self.r(c + P_REAP_NEXT));
        if prev == 0 {
            self.w(parent + P_RQ_HEAD, next);
        } else {
            self.w(prev + P_REAP_NEXT, next);
        }
        if next == 0 {
            self.w(parent + P_RQ_TAIL, prev);
        } else {
            self.w(next + P_REAP_PREV, prev);
        }
        self.w(parent + P_RQ_ACTIVE, self.r(parent + P_RQ_ACTIVE) - 1);
        for field in [P_REAP_PREV, P_REAP_NEXT, P_RQ_QUEUED] {
            self.w(c + field, 0);
        }
    }

    /// Une unité du tourniquet de démontage, pour le processus dont c'est
    /// le tour (`turn_of`) ; sans tour en cours, [`Kernel::next_turn`] en
    /// choisit un. Le tour finit avec le travail propre du processus, ou
    /// s'il attend un fil d'un autre cœur ; [`Kernel::reap`] le borne. Le
    /// chemin depuis la racine est donc payé une fois par tour, et non par
    /// unité (à la profondeur 16, il coûtait soixante fois l'unité). Vrai
    /// si l'unité a avancé.
    fn tree_step(&mut self, turn_of: &mut u64) -> bool {
        if *turn_of == 0 {
            *turn_of = self.next_turn();
        }
        let n = *turn_of;
        if n == 0 {
            return false;
        }
        match self.own_step(n) {
            Unit::Continues => return true,
            Unit::Waits => {
                *turn_of = 0;
                return false;
            }
            Unit::Served if self.own_work(n) => {}
            Unit::Served => {
                *turn_of = 0;
                self.deactivate(n);
            }
            Unit::TornDown => {
                *turn_of = 0;
                self.deactivate(n);
                self.maybe_done(n);
            }
        }
        true
    }

    /// Le processus suivant du tourniquet, chaque nœud de son chemin passé
    /// en queue de la file de son créateur (0 : aucun). Descente depuis la
    /// racine : à chaque nœud, lui-même s'il a du travail propre et que sa
    /// file est vide ou que tous ses enfants actifs ont eu leur tour depuis
    /// le sien, sinon la tête de sa file. Un nœud à `m` clients actifs
    /// (enfants actifs et travail propre) donne à chacun au moins un tour
    /// en `m` passages (note de conception
    /// `2026-12-24-demontage-equitable.md`).
    fn next_turn(&mut self) -> u64 {
        let mut n = self.root;
        for depth in 1..=PATH {
            let head = self.r(n + P_RQ_HEAD);
            let since = self.r(n + P_RQ_SINCE);
            if self.own_work(n) && (head == 0 || since >= self.r(n + P_RQ_ACTIVE) || depth == PATH)
            {
                self.w(n + P_RQ_SINCE, 0);
                return n;
            }
            if head == 0 {
                break;
            }
            self.w(n + P_RQ_SINCE, since + 1);
            if self.r(n + P_RQ_TAIL) != head {
                self.rq_remove(head);
                self.rq_push(n, head);
            }
            n = head;
        }
        // Ni travail propre ni enfant : impossible pour un nœud atteint par
        // la descente ; au-delà de la profondeur maximale, impossible aussi
        // (création bornée).
        debug_assert!(false, "descente sans travail");
        0
    }

    /// Une unité du travail propre de `n` : son démontage d'abord, une de
    /// ses mémoires mortes si le démontage attend un autre cœur ou est
    /// fini.
    fn own_step(&mut self, n: u64) -> Unit {
        if self.tearing_down(n) {
            if self.teardown(n, 1) != 0 {
                return match self.r(n + P_REAP_PHASE) {
                    PHASE_DONE => Unit::TornDown,
                    _ => Unit::Continues,
                };
            }
            if self.r(n + P_MEM_DYING) == 0 && self.r(n + P_KILL_CURSOR) == 0 {
                return Unit::Waits;
            }
        }
        // Tué après sa mort : un de ceux qu'il a créés à la fois.
        let c = self.r(n + P_KILL_CURSOR);
        if c != 0 {
            self.w(n + P_KILL_CURSOR, self.r(c + P_CREATED_NEXT));
            self.kill_tree(c);
            return Unit::Served;
        }
        let mem = self.r(n + P_MEM_DYING);
        // Suivant lu avant le pas, qui rend l'enregistrement à la fin ; un
        // pas ne fait mourir aucune autre mémoire.
        let next = self.r(mem + M_DYING_NEXT);
        if self.memory_death_step(mem) {
            self.w(n + P_MEM_DYING, next);
            if next == 0 {
                debug_assert_eq!(self.r(n + P_MEM_DYING_TAIL), mem);
                self.w(n + P_MEM_DYING_TAIL, 0);
            }
        }
        Unit::Served
    }

    /// `p` et, par son démontage, tout son sous-arbre meurent tués (déjà
    /// mourant, il tue encore ses enfants s'il ne les a pas rattachés).
    /// Déjà mourant ou mort (0.36.0, constat B3 de l'audit) : ceux qu'il a
    /// créés et qui lui survivent, rattachés à son parent, meurent aussi,
    /// un par unité de son travail propre.
    fn kill_tree(&mut self, p: u64) {
        if self.kind(p) == KIND_ROOT {
            return;
        }
        if self.state(p) >= PROCESS_DYING && self.r(p + P_KILL_CURSOR) == 0 {
            let first = self.r(p + P_CREATED);
            if first != 0 {
                self.w(p + P_KILL_CURSOR, first);
                self.activate(p);
            }
        }
        self.w(p + P_KILL_TREE, 1);
        self.start_dying(p, CAUSE_KILLED, EXIT_KILLED);
    }

    /// Démontage complet et immédiat de `p`, mourant mais hors de la liste
    /// de travail ([`Kernel::mark_dying`]) : construction ratée d'un
    /// enfant, qui n'a ni enfant, ni fil, ni projection, ni plus de quatre
    /// pages.
    pub(crate) fn reap_now(&mut self, p: u64) {
        self.teardown(p, u64::MAX);
        self.maybe_done(p);
    }

    /// Sert au plus `budget` unités de la liste de travail du cœur `cpu`,
    /// une unité à la fois, tour à tour entre mémoires mortes (un pas de
    /// leur libération), processus mourants (un pas de leur démontage),
    /// objets détruits (une poignée révoquée) et `Endpoint` sans détenteur
    /// de `RECEIVE` (un appelant congédié), chacune servie dans l'ordre
    /// d'arrivée ; vrai s'il en reste qu'un cœur peut avancer. Le processus
    /// choisi garde son tour jusqu'à la fin de l'appel ou de son travail :
    /// au plus `budget` unités ([`REAP_STEP`] pour le noyau).
    ///
    /// Faux si tout ce qui reste attend un fil qui tourne sur un autre cœur
    /// (0.17.3) : le cœur sans fil peut se reposer, son cœur fini le fil
    /// et reprend le démontage, et chaque battement le retente. Avant,
    /// chaque cœur inactif reprenait le verrou sans fin et réveillait ce
    /// cœur à chaque tour : sous un hôte chargé, celui-ci ne prenait plus
    /// le verrou et le démontage traînait des dizaines de secondes.
    pub fn reap(&mut self, cpu: usize, budget: u64) -> bool {
        let mut left = budget;
        let mut progressed = false;
        // Processus dont c'est le tour (0 : aucun). Le tour ne passe pas
        // d'un appel à l'autre : entre deux, le processus peut disparaître.
        let mut turn_of = 0;
        while left > 0 {
            let obj = self.revoking;
            let present = [
                turn_of != 0 || self.reap_active(self.root),
                obj != 0,
                self.closing != 0,
                self.orphaning != 0,
            ];
            let turn = usize::from(self.reap_turn);
            let Some(kind) = (0..4).map(|i| (turn + i) % 4).find(|&k| present[k]) else {
                break;
            };
            self.reap_turn = ((kind + 1) % 4) as u8;
            left -= 1;
            if kind == 0 {
                // Tout pas avance, sauf le démontage qui attend un autre
                // cœur.
                progressed |= self.tree_step(&mut turn_of);
                continue;
            }
            progressed = true;
            if kind == 3 {
                self.orphan_step(cpu);
                continue;
            }
            if kind == 2 {
                self.close_step(cpu);
                continue;
            }
            // Suivant lu avant le pas : la fin de la révocation remet le
            // lien à zéro (et peut le reprendre pour la liste d'attente).
            let next = self.r(obj + PENDING);
            if self.revoke_step(obj, 1) {
                self.revoking = next;
                if next == 0 {
                    debug_assert_eq!(self.revoking_tail, obj);
                    self.revoking_tail = 0;
                }
            }
        }
        if left < budget {
            self.reap_steps += 1;
        }
        self.drain();
        progressed && self.reap_pending()
    }

    /// Vrai si la liste de travail (une pour tous les cœurs depuis 0.16.0)
    /// n'est pas vide : mémoires mortes, processus mourants, objets
    /// détruits, `Endpoint` à congédier ou orphelines à annoncer.
    pub(crate) fn reap_pending(&self) -> bool {
        self.reap_active(self.root)
            || self.revoking != 0
            || self.closing != 0
            || self.orphaning != 0
    }

    /// Pas de la liste de travail servis, tous cœurs confondus (au moins
    /// une unité chacun) : preuve, sous QEMU, qu'un démontage est découpé.
    pub fn reap_steps(&self) -> u64 {
        self.reap_steps
    }

    /// Le fil `t` (0 : aucun) tourne-t-il sur un autre cœur que celui-ci
    /// (0.16.0) ? Il est peut-être dans l'anneau 3, dans l'espace de son
    /// processus : le démontage l'attend avant d'aller plus loin, sinon
    /// ses pages et ses tables seraient rendues sous lui. Son cœur est
    /// réveillé (interruption de replanification) : à son entrée dans le
    /// noyau, il voit son processus mourir et finit le fil
    /// ([`Kernel::thread_must_end`]), puis le démontage reprend au
    /// suivant. Le fil courant de ce cœur-ci, lui, est dans le noyau (il
    /// sert cet appel) et n'en ressortira pas vers l'anneau 3 : il ne
    /// retient rien, comme sur un seul cœur.
    fn running_elsewhere(&mut self, t: u64) -> bool {
        if t == 0 || self.r(t + T_STATE) != TS_RUNNING {
            return false;
        }
        let cpu = (self.r(t + T_CPU) as usize).saturating_sub(1);
        if cpu == self.machine.current_cpu() {
            return false;
        }
        self.machine.kick(cpu, 0);
        true
    }

    /// Démonte `p` d'au plus `budget` unités ; rend les unités servies,
    /// moins si un de ses fils tourne sur un autre cœur (il est attendu).
    fn teardown(&mut self, p: u64, budget: u64) -> u64 {
        let mut used = 0;
        while used < budget {
            let cursor = self.r(p + P_REAP_CURSOR);
            if self.r(p + P_REAP_PHASE) == PHASE_THREADS && self.running_elsewhere(cursor) {
                return used;
            }
            let (phase, next) = match self.r(p + P_REAP_PHASE) {
                PHASE_CHILDREN => self.reap_child(p),
                PHASE_THREADS => self.reap_thread(p, cursor),
                PHASE_REVOCABLE if self.reap_revocable(p) => (PHASE_HANDLES, 1),
                PHASE_REVOCABLE => (PHASE_REVOCABLE, 0),
                PHASE_HANDLES => self.reap_handle(p, cursor),
                PHASE_DIR => self.reap_dir(p, cursor),
                PHASE_MAPS => self.reap_mapping(p),
                PHASE_TABLES => self.reap_tables(p, cursor),
                _ => return used,
            };
            self.w(p + P_REAP_PHASE, phase);
            self.w(p + P_REAP_CURSOR, next);
            used += 1;
        }
        used
    }

    /// Le fil `t` (0 : plus aucun) : ses poignées fermées partout, sorti
    /// de sa file ou de son attente, fini. Un fil courant d'un cœur
    /// (`TS_RUNNING`) est attendu : fini par son cœur, qui voit son processus mourir.
    /// Après le dernier, la page des seaux de `p` (plus aucun fil n'y
    /// attend, et un mourant n'en attend plus) est rendue.
    fn reap_thread(&mut self, p: u64, t: u64) -> (u64, u64) {
        if t == 0 {
            // Plus aucun fil n'y tourne, sur aucun cœur : l'espace est
            // retiré (aucune traduction en cache nulle part) avant que la
            // moindre de ses trames ne revienne. Pas avant (0.16.0) : un fil
            // d'un autre cœur, attendu ci-dessus, y tournait encore.
            let space = self.r(p + P_ASPACE);
            if space != 0 {
                self.machine.retire_space(space);
            }
            self.futex_release(p);
            return (PHASE_REVOCABLE, 0);
        }
        let next = self.r(t + T_PROC_NEXT);
        // Les poignées d'abord : le fil reste tenu par sa file, son attente
        // ou son processus jusqu'à sa fin ci-dessous. Une seule au plus (la
        // poignée d'un fil ne porte que `READ`, jamais copiée) : travail
        // borné.
        self.close_all(t);
        match self.r(t + T_STATE) {
            TS_QUEUED => {
                let band = self.band_of(t);
                let cpu = (self.r(t + T_CPU) as usize).saturating_sub(1);
                let mut q = core::mem::take(&mut self.queues[cpu]);
                q.remove(self, t, band);
                self.queues[cpu] = q;
                self.thread_finished(ThreadRef(t));
            }
            TS_WAITING => {
                self.unwait(0, t);
                self.thread_finished(ThreadRef(t));
            }
            TS_PARKED => {
                self.thread_finished(ThreadRef(t));
            }
            TS_THROTTLED => {
                self.unthrottle(t);
                self.thread_finished(ThreadRef(t));
            }
            _ => {}
        }
        (PHASE_THREADS, next)
    }

    /// Case d'indice `index` de la table de `p`, vidée.
    fn reap_handle(&mut self, p: u64, index: u64) -> (u64, u64) {
        let dir = self.r(p + P_DIR);
        if dir == 0 || index >= self.r(p + P_NEXT_INDEX) {
            return (PHASE_DIR, 0);
        }
        let page = self.r(dir + 8 * (index / SLOTS_PER_PAGE));
        let slot = page + SLOT * (index % SLOTS_PER_PAGE);
        if page != 0 && self.r(slot + S_OBJECT) != 0 {
            self.remove_slot(slot);
        }
        (PHASE_HANDLES, index + 1)
    }

    /// Page `i` de la table de `p` rendue ; le répertoire à la fin.
    fn reap_dir(&mut self, p: u64, i: u64) -> (u64, u64) {
        let dir = self.r(p + P_DIR);
        if dir == 0 {
            return (PHASE_MAPS, 0);
        }
        if i == ENTRIES {
            self.w(p + P_DIR, 0);
            self.w(p + P_FREE_SLOT, 0);
            self.w(p + P_NEXT_INDEX, 0);
            self.give_frame(p, dir);
            return (PHASE_MAPS, 0);
        }
        let page = self.r(dir + 8 * i);
        if page != 0 {
            self.w(dir + 8 * i, 0);
            self.give_frame(p, page);
        }
        (PHASE_DIR, i + 1)
    }

    /// Dernière projection de `p` retirée (ses entrées partent avec les
    /// tables, que l'espace retiré ne sert plus).
    fn reap_mapping(&mut self, p: u64) -> (u64, u64) {
        let n = self.map_count(p);
        if n == 0 {
            return (PHASE_TABLES, 0);
        }
        let rec = self.map_at(p, n - 1);
        self.map_remove(p, n - 1, n);
        self.drop_mapping(rec);
        (PHASE_MAPS, 0)
    }

    /// Une entrée de la moitié basse de l'espace de `p`, au curseur
    /// (`i4` << 20 | `i3` << 10 | `i2`, chacun jusqu'à 512 compris : 512
    /// rend la table parcourue) ; la racine à la fin.
    fn reap_tables(&mut self, p: u64, c: u64) -> (u64, u64) {
        let root = self.r(p + P_ASPACE);
        if root == 0 {
            return (PHASE_DONE, 0);
        }
        let (i4, i3, i2) = (c >> 20, (c >> 10) & 0x3FF, c & 0x3FF);
        if i4 == ENTRIES / 2 {
            self.w(p + P_ASPACE, 0);
            self.give_root(p, root);
            return (PHASE_DONE, 0);
        }
        let next_i4 = (i4 + 1) << 20;
        let e4 = self.r(root + 8 * i4);
        if e4 & 1 == 0 {
            return (PHASE_TABLES, next_i4);
        }
        let t3 = frame_of(e4);
        if i3 == ENTRIES {
            self.give_frame(p, t3);
            return (PHASE_TABLES, next_i4);
        }
        let next_i3 = (i4 << 20) | ((i3 + 1) << 10);
        let e3 = self.r(t3 + 8 * i3);
        if e3 & 1 == 0 {
            return (PHASE_TABLES, next_i3);
        }
        let t2 = frame_of(e3);
        if i2 == ENTRIES {
            self.give_frame(p, t2);
            return (PHASE_TABLES, next_i3);
        }
        let e2 = self.r(t2 + 8 * i2);
        if e2 & 1 != 0 {
            self.give_frame(p, frame_of(e2));
        }
        (PHASE_TABLES, c + 1)
    }

    /// Premier enfant de `p` rattaché au parent de `p`. Si `p` supervise
    /// ou a été tué par `process_kill`, il transmet la mort et la règle
    /// de descente avant ce rattachement. Un mourant n'a plus d'enfant neuf : une
    /// fois la liste vide, elle le reste.
    fn reap_child(&mut self, p: u64) -> (u64, u64) {
        let c = self.r(p + P_CHILD);
        if c == 0 {
            return (PHASE_THREADS, self.r(p + P_THREAD_HEAD));
        }
        if self.r(p + P_KILL_TREE) != 0 {
            self.kill_tree(c);
        }
        // Le tourniquet de démontage suit les créateurs, pas les parents :
        // `c` reste dans la file de `p` (0.36.0).
        self.unlink_child(c);
        let parent = self.r(p + P_PARENT);
        if parent != 0 {
            self.link_child(parent, c);
        }
        (PHASE_CHILDREN, 0)
    }

    /// Compte de `p` vidé, ou libération finie d'une de ses mémoires :
    /// mourant et démonté, sa fin est due (liste d'attente) ; mort, ce que
    /// rien ne tient plus de sa limite revient aussitôt ([`Kernel::shed`]),
    /// et son enregistrement, compte vide, peut être rendu.
    pub(crate) fn maybe_done(&mut self, p: u64) {
        match self.state(p) {
            PROCESS_DYING if self.torn_down(p) => self.schedule(p),
            PROCESS_DEAD => {
                self.shed(p);
                if self.emptied(p) {
                    self.schedule(p);
                }
            }
            _ => {}
        }
    }

    /// `p` mourant, démontage fini (sorti de la liste de travail), aucune
    /// fin en cours de ce qu'il a payé (mémoire en libération, enfant
    /// mourant) : il peut mourir. Son compte
    /// n'est pas forcément vide : ce qu'un autre tient encore (une mémoire
    /// prêtée, l'enregistrement d'un enfant vivant) lui reste débité
    /// (0.10.2 ; avant, sa fin attendait le compte vide, et la mort d'un
    /// prêteur dont la mémoire était tenue n'était jamais signalée).
    fn torn_down(&self, p: u64) -> bool {
        self.state(p) == PROCESS_DYING
            && self.r(p + P_REAP_PHASE) == PHASE_DONE
            && self.r(p + P_ENDING) == 0
    }

    /// Plus rien n'est débité ni réservé au compte de `p`.
    fn emptied(&self, p: u64) -> bool {
        let a = self.account_of(p);
        a.used == 0 && a.reserved == 0
    }

    /// Fin due d'un processus (liste d'attente) : vivant et sans poignée ni
    /// référence, ou pas encore démarré et sans poignée, il meurt tué ;
    /// démonté, il passe à `Dead` ; mort, plus tenu et compte vide, son
    /// enregistrement est rendu (les objets qu'il a payés vivent dans son
    /// slab).
    pub(crate) fn end_process(&mut self, p: u64, unreachable: bool) {
        if self.kind(p) == KIND_ROOT {
            return;
        }
        let state = self.state(p);
        if (unreachable || self.orphan_created(p)) && state < PROCESS_DYING {
            self.start_dying(p, CAUSE_KILLED, EXIT_KILLED);
            return;
        }
        if self.torn_down(p) {
            self.become_dead(p);
        }
        if unreachable && self.state(p) == PROCESS_DEAD && self.emptied(p) {
            self.unlink_child(p);
            self.unlink_all(p);
            self.free_record(p);
        }
    }

    /// `Dead` : la part de la limite de `p` que rien ne tient revient au
    /// compte qui l'a réservée (toute, s'il ne reste rien), puis sa
    /// notification de fin est signalée (un superviseur qui relance
    /// aussitôt trouve son quota).
    fn become_dead(&mut self, p: u64) {
        self.set_state(p, PROCESS_DEAD);
        self.shed(p);
        let n = self.r(p + P_END_NOTIF);
        if n != 0 {
            self.w(p + P_END_NOTIF, 0);
            // Le fil réveillé entre dans la file du cœur 0 (un seul cœur).
            self.signal(0, n, self.r(p + P_END_BITS));
            // Le noyau ne la signalera plus (0.35.0, P1).
            self.sender_lost(n);
            self.release(n);
        }
        // Une fin de moins en cours chez son créateur, qui peut mourir à
        // son tour.
        let owner = self.r(p + OWNER);
        self.w(owner + P_ENDING, self.r(owner + P_ENDING) - 1);
        self.maybe_done(owner);
    }

    /// `p` mourant ou mort : sa limite est réduite à ce qu'il tient encore (débité et
    /// réservé), le surplus rendu à la réserve du compte qui l'a créé ; si
    /// ce compte est mort lui aussi, son propre surplus remonte de même,
    /// jusqu'au premier vivant (boucle, jamais de récursion). Un ancêtre
    /// mort dont le compte se vide est mis en attente : son enregistrement
    /// sera rendu s'il n'est plus tenu. `p` lui-même n'y est pas mis : son
    /// appelant en décide.
    fn shed(&mut self, p: u64) {
        let mut p = p;
        loop {
            let a = self.account_of(p);
            let held = a.used + a.reserved;
            let surplus = a.limit - held;
            if surplus == 0 {
                return;
            }
            self.w(p + P_LIMIT, held);
            let owner = self.r(p + OWNER);
            let mut o = self.account_of(owner);
            o.release_child(surplus);
            self.set_reserved(owner, o.reserved);
            if self.state(owner) != PROCESS_DEAD {
                return;
            }
            if self.emptied(owner) {
                self.schedule(owner);
            }
            p = owner;
        }
    }

    /// Le processus du fil `t` se termine par `end` (sortie ou faute) ;
    /// la racine n'est jamais marquée.
    pub fn thread_process_ends(&mut self, t: &ThreadRef, end: End) {
        let p = self.r(t.0 + T_PROCESS);
        match end {
            End::Exited(code) => self.start_dying(p, CAUSE_EXITED, code),
            End::Fault {
                vector,
                error,
                address,
                rip,
            } => {
                let cause = CAUSE_FAULT | (vector & 0xFF) << 8 | (error & 0xFF) << 16;
                // Première faute seulement : un processus déjà mourant
                // garde la cause de sa fin.
                if self.kind(p) != KIND_ROOT && self.state(p) < PROCESS_DYING {
                    self.w(p + P_FAULT_RIP, rip);
                }
                self.start_dying(p, cause, address);
            }
        }
    }

    /// Le processus du fil `t` meurt-il (le fil ne doit plus reprendre) ?
    pub fn thread_must_end(&self, t: &ThreadRef) -> bool {
        self.state(self.r(t.0 + T_PROCESS)) >= PROCESS_DYING
    }

    /// Ajoute `cycles` (TSC) au temps de processeur du processus de `t`,
    /// et `ns` (les mêmes, en nanosecondes) à son groupe de budget, dont
    /// les périodes finies au dernier battement servi du cœur `cpu` sont
    /// passées d'abord.
    pub fn thread_charge(&mut self, t: &ThreadRef, cycles: u64, ns: u64) {
        let p = self.r(t.0 + T_PROCESS);
        self.w(p + P_CPU, self.r(p + P_CPU).saturating_add(cycles));
        self.group_charge(t.0, ns);
    }

    /// `process_start(proc)` (22) : `MANAGE`, état `Created`, ou `Running`
    /// avec des fils garés restants (`BadState` sinon). Le processus passe
    /// à `Running` dès le premier appel (un fil créé ensuite est prêt
    /// aussitôt) ; au plus [`START_STEP`] fils garés entrent dans la file
    /// du cœur `cpu` par appel, `WouldBlock` tant qu'il en reste
    /// (l'appelant recommence). Le curseur (`P_REAP_CURSOR`) ne désigne
    /// qu'un fil garé, qui ne finit qu'à la mort du processus, laquelle
    /// remplace le curseur.
    pub fn sys_process_start(
        &mut self,
        caller: &ProcessRef,
        cpu: usize,
        proc: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let p = self.target(caller, proc, Rights::MANAGE)?;
        let mut t = match self.state(p) {
            PROCESS_CREATED => self.r(p + P_THREAD_HEAD),
            PROCESS_RUNNING if self.r(p + P_REAP_CURSOR) != 0 => self.r(p + P_REAP_CURSOR),
            _ => return Err(Error::BadState),
        };
        self.set_state(p, PROCESS_RUNNING);
        let mut left = START_STEP;
        while t != 0 && left > 0 {
            let next = self.r(t + T_PROC_NEXT);
            if self.r(t + T_STATE) == TS_PARKED {
                self.thread_ready(cpu, ThreadRef(t));
            }
            t = next;
            left -= 1;
        }
        self.w(p + P_REAP_CURSOR, t);
        if t != 0 {
            return Err(Error::WouldBlock);
        }
        Ok(())
    }

    /// `process_grant(proc, h, droits)` (21) : `MANAGE` sur `proc` à l'état
    /// `Created` (`BadState` sinon), `DUPLICATE` sur `h`, droits inclus
    /// dans ceux de `h` ; l'étiquette est gardée. `h` ne désigne pas un
    /// autre processus encore `Created` (`BadState`). Rend l'indice chez
    /// l'enfant.
    pub fn sys_process_grant(
        &mut self,
        caller: &ProcessRef,
        proc: u64,
        h: u64,
        rights: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let p = self.target(caller, proc, Rights::MANAGE)?;
        if self.state(p) != PROCESS_CREATED {
            return Err(Error::BadState);
        }
        let cap: Cap = self.usable(self.find(caller, h)?)?;
        let rights = crate::checked_rights(cap, rights)?;
        // Un `Created` ne tient jamais un autre `Created` : deux tels
        // processus qui se tiendraient l'un l'autre ne seraient jamais
        // orphelins ni démarrés, réserve du créateur perdue (relecture du
        // jalon 1.5, processus, M6). Seuls les appels de `grant` remplissent
        // la table d'un `Created`, et un processus ne revient jamais à
        // `Created` : aucun cycle ne se forme.
        if cap.otype == ObjectType::Process
            && cap.object != p
            && self.state(cap.object) == PROCESS_CREATED
        {
            return Err(Error::BadState);
        }
        let handle = self.insert(p, cap.object, cap.otype, rights, cap.tag)?;
        Ok(u64::from(handle.raw()))
    }

    /// `process_kill(proc)` (24) : `MANAGE` ; `proc` meurt (cause
    /// `Killed`) et son démontage tue ses enfants, dont chaque démontage
    /// tue les leurs : travail constant par appel, la descente dans le
    /// sous-arbre se fait par la liste de travail, une unité par enfant.
    /// Un appelant qui se tue lui-même ne reprend pas ; un descendant de
    /// `proc` meurt quand le démontage l'atteint. `proc` déjà mort
    /// (0.36.0) : la descendance qui lui a survécu meurt, et la réserve
    /// qu'elle tenait revient à son créateur.
    pub fn sys_process_kill(&mut self, caller: &ProcessRef, proc: u64) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let top = self
            .find_as(caller, proc, ObjectType::Process, Rights::MANAGE)?
            .object;
        self.kill_tree(top);
        Ok(())
    }

    /// `process_status(proc)` (25), `READ` : état, cause et vecteur, code
    /// (ou adresse de la faute), compte, temps de processeur en cycles du
    /// TSC (le noyau le convertit). Lisible à tout état.
    pub fn sys_process_status(
        &mut self,
        caller: &ProcessRef,
        proc: u64,
    ) -> Result<crate::Status, Error> {
        let caller = self.live(caller)?;
        let p = self
            .find_as(caller, proc, ObjectType::Process, Rights::READ)?
            .object;
        let a = self.account_of(p);
        Ok(crate::Status {
            state: self.state(p) | self.r(p + P_CAUSE) << 8,
            code: self.r(p + P_CODE),
            used: a.used,
            limit: a.limit,
            reserved: a.reserved,
            cpu_cycles: self.r(p + P_CPU),
            budget_waits: self.r(p + P_BUDGET_WAITS),
            fault_rip: self.r(p + P_FAULT_RIP),
            id: self.process_id(p),
        })
    }
}

/// Statistiques du système (0.32.0).
impl<M: Machine> Kernel<M> {
    /// Retire `p` de la liste de tous les processus.
    fn unlink_all(&mut self, p: u64) {
        let (prev, next) = (self.r(p + P_ALL_PREV), self.r(p + P_ALL_NEXT));
        if prev == 0 {
            self.all_head = next;
        } else {
            self.w(prev + P_ALL_NEXT, next);
        }
        if next == 0 {
            self.all_tail = prev;
        } else {
            self.w(next + P_ALL_PREV, prev);
        }
        self.w(p + P_ALL_PREV, 0);
        self.w(p + P_ALL_NEXT, 0);
        self.process_count -= 1;
        self.unlink_created(p);
    }

    /// `p`, neuf, entre dans la liste de ceux que son créateur a créés.
    pub(crate) fn link_created(&mut self, p: u64) {
        let owner = self.r(p + OWNER);
        let first = self.r(owner + P_CREATED);
        self.w(p + P_CREATED_NEXT, first);
        if first != 0 {
            self.w(first + P_CREATED_PREV, p);
        }
        self.w(owner + P_CREATED, p);
    }

    /// `p`, dont l'enregistrement est rendu, en sort ; le parcours d'un
    /// `process_kill` tardif passe au suivant.
    fn unlink_created(&mut self, p: u64) {
        let owner = self.r(p + OWNER);
        let (prev, next) = (self.r(p + P_CREATED_PREV), self.r(p + P_CREATED_NEXT));
        if self.r(owner + P_KILL_CURSOR) == p {
            self.w(owner + P_KILL_CURSOR, next);
            if next == 0 {
                self.deactivate(owner);
            }
        }
        if prev == 0 {
            self.w(owner + P_CREATED, next);
        } else {
            self.w(prev + P_CREATED_NEXT, next);
        }
        if next != 0 {
            self.w(next + P_CREATED_PREV, prev);
        }
    }

    /// Premier processus de la liste (tests).
    pub fn all_processes_head(&self) -> u64 {
        self.all_head
    }

    /// Processus de la liste (tests, page de la mémoire).
    pub fn process_count(&self) -> u64 {
        self.process_count
    }

    /// Sommes des pages débitées et réservées de tous les comptes.
    pub fn accounts_total(&self) -> (u64, u64) {
        (self.total_used, self.total_reserved)
    }

    /// Poignées de la table de `p`, poignée de soi comprise.
    pub fn handle_count(&self, p: &ProcessRef) -> u64 {
        self.r(p.0 + P_HANDLES)
    }

    /// Pose la capacité des statistiques à l'indice de départ
    /// `INIT_STATS`, avec `READ` (la lecture) et `DUPLICATE` (le don par
    /// `init`).
    pub fn install_stats(&mut self) -> Result<(), Error> {
        let obj = self.new_object(self.root, PW_SIZE, ObjectType::Stats, 0)?;
        self.hold(obj);
        let placed = self.insert_at(
            self.root,
            u64::from(basalte_abi::INIT_STATS),
            obj,
            ObjectType::Stats,
            Rights::READ | Rights::DUPLICATE,
        );
        self.unless_placed(obj, placed)
    }

    /// `process_name(proc, nom)` (81, 0.32.0) : `MANAGE` sur `proc` ; un
    /// nom de service (minuscules, chiffres, tirets, 15 octets au plus,
    /// comme un journal), que lit `stats_read`. Rien n'est débité.
    pub fn sys_process_name(
        &mut self,
        caller: &ProcessRef,
        proc: u64,
        name: &[u8],
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let p = self.target(caller, proc, Rights::MANAGE)?;
        self.set_name(p, name)
    }

    /// Nomme le processus racine (`init`, que personne ne gère) : le
    /// noyau, au démarrage.
    pub fn name_root(&mut self, name: &[u8]) -> Result<(), Error> {
        self.set_name(self.root, name)
    }

    fn set_name(&mut self, p: u64, name: &[u8]) -> Result<(), Error> {
        if !crate::log::valid_name(name) {
            return Err(Error::InvalidArgument);
        }
        let mut bytes = [0u8; 16];
        bytes[0] = name.len() as u8;
        bytes[1..=name.len()].copy_from_slice(name);
        for (i, w) in bytes.chunks_exact(8).enumerate() {
            let mut word = [0u8; 8];
            word.copy_from_slice(w);
            self.w(p + P_NAME + 8 * i as u64, u64::from_le_bytes(word));
        }
        Ok(())
    }

    /// `stats_read(h, page, argument)` (80, 0.32.0) : `READ` sur l'objet
    /// des statistiques, tampon de messages déclaré (`BadState`). La page
    /// est écrite au début du tampon ; rend (mots ou fiches écrits, s'il
    /// en reste). Travail borné : une page, ou trois fiches.
    ///
    /// - [`STATS_CPU`] : le cœur `argument`, en service (`InvalidArgument`
    ///   sinon) ; `hardware(cœur)` donne ce que tient le noyau (battements
    ///   au repos, dans un processus, dans le noyau, nanosecondes d'un
    ///   battement, interruptions).
    /// - [`STATS_KERNEL`] (0.37.0) : `frames`, et la part du noyau.
    /// - [`STATS_MEMORY`] : `frames` (libres, total) du noyau, sommes des
    ///   comptes, processus.
    /// - [`STATS_PROCESSES`] : [`STATS_NEXT`] ou [`STATS_REWIND`] ; le
    ///   curseur est tenu par le fil (`T_STATS`, une référence sur le
    ///   prochain processus : un mort reste lu, puis rendu) ; `ns` convertit
    ///   les cycles en nanosecondes.
    #[allow(clippy::too_many_arguments)]
    pub fn sys_stats_read(
        &mut self,
        caller: &ProcessRef,
        t: &ThreadRef,
        h: u64,
        page: u64,
        arg: u64,
        hardware: impl FnOnce(usize) -> [u64; 8],
        frames: FrameCounts,
        ns: impl Fn(u64) -> u64,
    ) -> Result<(u64, bool), Error> {
        let caller = self.live(caller)?;
        self.find_as(caller, h, ObjectType::Stats, Rights::READ)?;
        let frame = match self.r(t.0 + T_MSG_FRAME) {
            0 => return Err(Error::BadState),
            frame => frame + BUFFER_DATA,
        };
        match page {
            STATS_CPU => {
                let cpu = usize::try_from(arg).map_err(|_| Error::InvalidArgument)?;
                if cpu >= crate::CPUS || self.cpus_serving() & (1 << cpu) == 0 {
                    return Err(Error::InvalidArgument);
                }
                let [idle, user, kernel, tick_ns, interrupts, events, lost, fine] = hardware(cpu);
                let words = [
                    STATS_VERSION,
                    cpu as u64,
                    u64::from(self.cpus_serving().count_ones()),
                    idle,
                    user,
                    kernel,
                    tick_ns,
                    interrupts,
                    self.calls[cpu],
                    self.direct_switches[cpu],
                    events,
                    lost,
                    fine,
                ];
                self.write_words(frame, &words);
                Ok((STATS_CPU_WORDS, false))
            }
            STATS_MEMORY if arg == 0 => {
                let words = [
                    STATS_VERSION,
                    frames.total,
                    frames.free,
                    self.total_used,
                    self.total_reserved,
                    self.process_count,
                ];
                self.write_words(frame, &words);
                Ok((STATS_MEMORY_WORDS, false))
            }
            STATS_KERNEL if arg == 0 => {
                let FrameCounts {
                    ram,
                    total,
                    free,
                    held,
                    arena,
                } = frames;
                // Jamais négatif : `held` compte des trames prises.
                let kernel = total.saturating_sub(free).saturating_sub(held);
                self.write_words(
                    frame,
                    &[STATS_VERSION, ram, total, free, held, kernel, arena],
                );
                Ok((STATS_KERNEL_WORDS, false))
            }
            STATS_PROCESSES if arg == STATS_NEXT || arg == STATS_REWIND => {
                let held = self.r(t.0 + T_STATS);
                let mut p = if arg == STATS_REWIND || held == 0 {
                    self.all_head
                } else {
                    held
                };
                let mut n = 0;
                while p != 0 && n < STATS_PROCESSES_PER_READ {
                    let entry = self.process_entry(p, &ns);
                    self.write_words(frame + n * STATS_PROCESS_BYTES, &entry);
                    n += 1;
                    p = self.r(p + P_ALL_NEXT);
                }
                // Le suivant est tenu avant que l'ancien ne soit rendu : le
                // rendre peut libérer un mort, jamais celui qu'on tient.
                if p != 0 {
                    self.hold(p);
                }
                self.w(t.0 + T_STATS, p);
                if held != 0 {
                    self.release(held);
                }
                self.drain();
                Ok((n, p != 0))
            }
            _ => Err(Error::InvalidArgument),
        }
    }

    /// Fiche de `p` (`STATS_PROCESS_BYTES` octets, en mots).
    fn process_entry(&self, p: u64, ns: &impl Fn(u64) -> u64) -> [u64; 9] {
        let parent = self.r(p + P_PARENT);
        let a = self.account_of(p);
        [
            self.process_id(p),
            if parent == 0 {
                0
            } else {
                self.process_id(parent)
            },
            self.state(p) | self.r(p + P_CAUSE) << 8,
            ns(self.r(p + P_CPU)),
            a.used,
            a.limit,
            self.r(p + P_HANDLES),
            self.r(p + P_NAME),
            self.r(p + P_NAME + 8),
        ]
    }

    fn write_words(&mut self, at: u64, words: &[u64]) {
        for (i, &w) in words.iter().enumerate() {
            self.w(at + 8 * i as u64, w);
        }
    }

    /// Le curseur de `stats_read` d'un fil qui finit est rendu.
    pub(crate) fn drop_stats_cursor(&mut self, t: u64) {
        let held = self.r(t + T_STATS);
        if held != 0 {
            self.w(t + T_STATS, 0);
            self.release(held);
        }
    }
}
