//! Répartition des entrées depuis l'anneau 3 (jalon 1.5) : chaque entrée
//! (`syscall`, exception, interruption) arrive ici avec la `TrapFrame`
//! complète du fil courant, sur la pile du cœur, interruptions masquées,
//! et finit par une sortie vers l'anneau 3 (`entry::exit_to_user`) ou
//! vers le code du noyau qui a lancé le fil (`entry::return_to_kernel`).
//!
//! Une interruption est servie comme depuis l'anneau 0, puis le fil
//! reprend. Sans fil courant, l'entrée est celle de l'autotest de l'anneau
//! 3 ([`usertest`]). Avec un fil : un appel système est servi au nom de
//! son processus (la `ProcessRef` est prise à l'entrée et rendue avant la
//! sortie) ; une exception le termine (cause `Fault`).
//!
//! Numéro d'appel (Spectre v1) : masqué contre la taille de la table
//! (`SYSCALL_SLOTS`) par `usercopy::Clamp` avant tout aiguillage.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_abi::{
    ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, Error, INFO_NOTIFICATION as NOTIFICATION_INFO,
    IndexClamp, SUCCESS, Syscall, ThreadSpec,
};
use basalte_boot_info::PHYS_OFFSET;
use basalte_cap::{
    AfterCall, Blocker, End, Kernel, Message, ProcessRef, Received, ThreadRef, Waited,
};
use basalte_paging::PhysAddr;
use basalte_trap::{
    SHOOTDOWN_VECTOR, TIMER_VECTOR, TrapFrame, USER_CODE_SELECTOR, USER_DATA_SELECTOR,
};

use crate::entry::{self, SYSCALL_VECTOR};
use crate::objects::KernelMachine;
use crate::sync::{SpinLock, SpinLockGuard};
use crate::{
    context, cpu, features, frames, objects, println, takeover, timer, trap, usercopy, usertest,
    wallclock,
};

/// Taille de la table des appels : tout numéro venu de `rax` est ramené
/// dans `[0, SYSCALL_SLOTS)` avant l'aiguillage.
pub const SYSCALL_SLOTS: usize = 82;
/// Vrai si les appels de développement (`debug_write`, `debug_exit`,
/// `interrupt_trigger`…) sont compilés dans ce noyau : la condition même
/// des bras de [`dispatch`]. Le noyau le dit au démarrage (`kernel:
/// development` ou `kernel: shipped`).
pub const DEVELOPMENT: bool = cfg!(feature = "debug-syscalls");
const _: () = assert!((Syscall::ALL[Syscall::ALL.len() - 1] as usize) < SYSCALL_SLOTS);

/// Vecteur de la faute de page.
const PAGE_FAULT: u64 = 14;

/// Cœurs dont `basalte-cap` tient les files (0.16.0) ; un cœur d'indice
/// plus grand reste au repos.
const CPUS: usize = basalte_cap::CPUS;

/// Cœur qui exécute ce code : ses files sont celles de cet indice de
/// `basalte-cap` (lu dans le bloc par cœur, sous `GS`).
fn cpu() -> usize {
    entry::current_cpu()
}

/// Fil courant de chaque cœur ; `None` hors d'un fil (repos, ou
/// l'autotest de l'anneau 3, qui n'a pas d'objet `Thread`).
static CURRENT: [SpinLock<Option<ThreadRef>>; CPUS] = [const { SpinLock::new(None) }; CPUS];

/// Fil courant de ce cœur.
fn here() -> &'static SpinLock<Option<ThreadRef>> {
    &CURRENT[cpu()]
}

/// TSC du dernier point où le temps du fil courant de chaque cœur a été
/// compté (son élection, puis chaque entrée depuis l'anneau 3).
static RUN_TSC: [AtomicU64; CPUS] = [const { AtomicU64::new(0) }; CPUS];

/// Cœurs qui servent des fils (0.16.0) : le cœur 0, puis chaque autre cœur
/// en service à son entrée dans le répartiteur, une fois `init` lancé
/// ([`open`]).
static JOINED: AtomicU64 = AtomicU64::new(1);
/// `init` est lancé : les autres cœurs peuvent entrer dans le répartiteur.
static OPEN: AtomicBool = AtomicBool::new(false);
/// Cœurs au repos, sans fil courant (bit levé sous le verrou du noyau,
/// avant le `hlt`, baissé au réveil).
static IDLE: AtomicU64 = AtomicU64::new(0);

/// Cœurs qui servent des fils (`Machine::cpus_online`, `cpu_count`).
pub fn serving() -> u64 {
    JOINED.load(Ordering::Acquire)
}

/// Cœurs au repos (`Machine::cpus_idle`).
pub fn idle_cpus() -> u64 {
    IDLE.load(Ordering::Acquire)
}

/// Un fil vient d'entrer dans la file du cœur `target`, ou un fil qui y
/// tourne doit finir : interruption de replanification, sauf vers ce cœur
/// lui-même (il élit à la sortie de l'appel).
///
/// Le cœur réveillé n'est plus compté au repos dès maintenant : le fil
/// suivant rendu prêt avant qu'il ne se réveille ira ailleurs (vu : deux
/// fils de calcul mis sur le même cœur réveillé, l'autre cœur laissé
/// libre, accélération sous 1 sur deux processeurs).
pub fn kick(target: usize) {
    if target != cpu() && serving() & (1 << target) != 0 {
        IDLE.fetch_and(!(1 << target), Ordering::AcqRel);
        crate::smp::reschedule(target);
    }
}

/// `init` va partir : les autres cœurs entrent dans le répartiteur.
pub fn open() {
    OPEN.store(true, Ordering::Release);
    for target in 1..CPUS {
        if crate::smp::online() & (1 << target) != 0 {
            crate::smp::reschedule(target);
        }
    }
}

/// Boucle d'un autre cœur que le cœur 0, après son démarrage : attend
/// [`open`], puis sert des fils comme le cœur 0, sans jamais rendre.
pub fn serve_secondary() -> ! {
    let me = cpu();
    while !OPEN.load(Ordering::Acquire) || me >= CPUS {
        cpu::wait_for_interrupt();
    }
    let guard = objects::KERNEL.lock();
    JOINED.fetch_or(1 << me, Ordering::AcqRel);
    run_next(guard)
}

/// Compte au processus du fil courant `t` (et à son groupe de budget) le
/// temps écoulé depuis le dernier point (anneau 3 et noyau à son service).
fn charge(k: &mut Kernel<KernelMachine>, t: &ThreadRef) {
    let now = cpu::rdtsc();
    let cycles = now.wrapping_sub(RUN_TSC[cpu()].swap(now, Ordering::Relaxed));
    let ns = wallclock::scale().ns(cycles);
    k.thread_charge(t, cycles, ns);
}

/// Le premier fil lancé par `entry::run_user` part : son temps est compté
/// depuis maintenant (sinon depuis la mise sous tension, ou depuis la fin
/// du fil précédent, avec le travail du noyau entre les deux).
pub fn start_clock() {
    RUN_TSC[cpu()].store(cpu::rdtsc(), Ordering::Relaxed);
}

/// Fin du processus racine, rendue au code qui a lancé son premier fil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// `process_exit(code)`, ou fin du dernier fil (code 0).
    Code(u64),
    /// Exception venue de l'anneau 3 : vecteur, code d'erreur, adresse
    /// (`CR2` d'une faute de page, `rip` sinon), instruction fautive.
    Fault {
        vector: u64,
        error: u64,
        address: u64,
        rip: u64,
    },
}

static EXIT: SpinLock<Option<Exit>> = SpinLock::new(None);

type Guard = SpinLockGuard<'static, Option<Kernel<KernelMachine>>>;

/// Fait de `t` le fil courant ; rend l'ancien.
pub fn set_current(t: Option<ThreadRef>) -> Option<ThreadRef> {
    core::mem::replace(&mut *here().lock(), t)
}

/// Fin notée du dernier fil terminé, retirée.
pub fn take_exit() -> Option<Exit> {
    EXIT.lock().take()
}

/// Entrée depuis l'anneau 3 : `frame` est la `TrapFrame` du fil courant.
pub fn user_entry(frame: *mut TrapFrame) -> ! {
    // SAFETY: `frame` est la `TrapFrame` que `entry::set_frame` a désignée
    // avant la sortie vers l'anneau 3, vivante tant que le fil l'est ;
    // le chemin d'entrée vient de la remplir, et rien d'autre ne la
    // désigne pendant cette entrée (un cœur, interruptions masquées).
    let f = unsafe { &mut *frame };
    #[cfg(feature = "bench-trace")]
    crate::bench::trace::begin(f.vector == SYSCALL_VECTOR, f.rax);
    let interrupted =
        f.vector < 256 && trap::interrupt(f.vector as u8, trap::kind_of(f.vector as u8), true);
    if here().lock().is_none() {
        usertest::entered(f, interrupted)
    }
    if interrupted {
        if f.vector == u64::from(TIMER_VECTOR) {
            if timer::ticked() {
                tick(f)
            }
            deadline(f)
        }
        // Invalidation demandée par un autre cœur, déjà servie : le fil
        // reprend sans prendre le verrou du noyau (le demandeur le tient).
        if f.vector == u64::from(SHOOTDOWN_VECTOR) {
            resume(f)
        }
        // Replanification (un fil mis dans la file de ce cœur, ou le
        // processus du fil courant tué ailleurs) : comme un réveil.
        device(f)
    }
    ensure_alive();
    if f.vector == SYSCALL_VECTOR {
        trace_mark!(Entry);
        syscall(f)
    }
    if f.vector < 32 {
        let address = if f.vector == PAGE_FAULT {
            cpu::cr2()
        } else {
            f.rip
        };
        if f.vector == PAGE_FAULT && page_taken(address, f.error_code) {
            resume(f)
        }
        if let Some((entry, stack)) = fault_handler() {
            relay_fault(f, address, entry, stack)
        }
        process_ends(Exit::Fault {
            vector: f.vector,
            error: f.error_code,
            address,
            rip: f.rip,
        })
    }
    // Seul le matériel envoie un vecteur d'interruption depuis l'anneau 3
    // (`int n` d'un vecteur du noyau faute en `#GP`, portes de niveau 0) :
    // un vecteur que personne ne sert est un défaut du noyau.
    panic!("entry: unexpected vector {} from ring 3", f.vector);
}

/// Relais de faute du fil courant (0.12.0, A19), retiré : il ne sert
/// qu'une fois.
fn fault_handler() -> Option<(u64, u64)> {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let current = here().lock();
    let t = current.as_ref().expect("entry: no current thread");
    k.thread_take_fault_handler(t)
}

/// Le fil courant reprend à `entry` sur la pile `stack` (alignée comme à
/// l'entrée d'une fonction appelée), avec la faute en arguments : `rdi`
/// l'adresse, `rsi` l'instruction fautive, `rdx` le vecteur, `rcx` le code
/// d'erreur. Ses autres registres restent ceux de la faute ; `DF` et `TF`
/// sont effacés (convention d'appel, aucun pas à pas hérité).
fn relay_fault(f: &mut TrapFrame, address: u64, entry: u64, stack: u64) -> ! {
    const TF: u64 = 1 << 8;
    const DF: u64 = 1 << 10;
    (f.rdi, f.rsi, f.rdx, f.rcx) = (address, f.rip, f.vector, f.error_code);
    f.rip = entry;
    f.rsp = (stack & !15).wrapping_sub(8);
    f.rflags &= !(TF | DF);
    resume(f)
}

/// Bits du code d'erreur d'une faute de page (SDM vol. 3A, 4.7) :
/// écriture, lecture d'instruction.
const PF_WRITE: u64 = 1 << 1;
const PF_FETCH: u64 = 1 << 4;

/// Accès `ACCESS_*` que tentait une faute de page de code d'erreur
/// `error`.
fn fault_access(error: u64) -> u64 {
    let mut access = ACCESS_READ;
    if error & PF_WRITE != 0 {
        access |= ACCESS_WRITE;
    }
    if error & PF_FETCH != 0 {
        access |= ACCESS_EXECUTE;
    }
    access
}

/// Faute de page de l'anneau 3 à `address` : vrai si la page manquante
/// d'une projection paresseuse vient d'être prise (le fil reprend son
/// instruction), faux si le processus doit mourir.
fn page_taken(address: u64, error: u64) -> bool {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let current = here().lock();
    let t = current.as_ref().expect("entry: no current thread");
    let p = k.thread_process(t);
    let taken = k.user_fault(&p, address, fault_access(error)).is_ok();
    k.put(p);
    taken
}

/// Pager des copies d'un appel système au nom de `caller` : prend la page
/// `va` pour l'accès `access`, vrai si elle l'est désormais.
fn pager<'a>(
    k: &'a mut Kernel<KernelMachine>,
    caller: &'a ProcessRef,
) -> impl FnMut(u64, u64) -> bool + 'a {
    move |va, access| k.user_fault(caller, va, access).is_ok()
}

/// Périphérique simulé qui lève le vecteur `v` (appels de débogage) :
/// sur le cœur 0, une interruption envoyée à soi-même, reçue à la sortie
/// de l'appel ; sur un autre (0.16.0), servie sur place et livrée aussitôt,
/// sous le verrou (les périphériques ne sont servis que par le cœur 0).
#[cfg(feature = "debug-syscalls")]
fn trigger_now(k: &mut Kernel<KernelMachine>, v: u8) {
    if cpu() == 0 {
        crate::apic::write(basalte_apic::reg::ICR, basalte_apic::self_interrupt(v));
    } else {
        trap::simulate(v);
        serve_interrupts(k);
    }
}

/// Reprend le fil courant avec le cadre `f`.
fn resume(f: &mut TrapFrame) -> ! {
    // SAFETY: `f` est le cadre du fil courant, rempli par l'entrée (`rip`,
    // sélecteurs venus du processeur) ou modifié par l'appel système dans
    // ses seuls registres de retour ; son espace est actif.
    unsafe { entry::exit_to_user(f) }
}

/// Rend la main au code qui a lancé le premier fil, avec `exit`.
fn finish(exit: Exit) -> ! {
    *EXIT.lock() = Some(exit);
    entry::return_to_kernel(0)
}

/// Réveil différé (jalon 1.6) : les vecteurs que le gestionnaire a marqués
/// servis sont livrés à leur notification, sous le verrou du noyau (le
/// gestionnaire n'en prend aucun). Appelé à la sortie d'une interruption
/// de périphérique venue de l'anneau 3 et à chaque tour de l'élection
/// (interruption reçue pendant le repos du cœur ou dans la fenêtre entre
/// deux tours).
fn serve_interrupts(k: &mut Kernel<KernelMachine>) {
    for (word, mut bits) in trap::SERVED.take(&trap::GATES).into_iter().enumerate() {
        while bits != 0 {
            let v = (word * 64) as u32 + bits.trailing_zeros();
            bits &= bits - 1;
            k.interrupt_fired(cpu(), v as u8);
        }
    }
}

/// Interruption de périphérique (ou parasite) venue de l'anneau 3 : réveil
/// différé, puis le fil courant reprend, ou cède à un fil réveillé plus
/// urgent.
fn device(f: &mut TrapFrame) -> ! {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    serve_interrupts(k);
    continue_current(guard, f)
}

/// Le fil courant, servi, reprend avec `f` ; ou finit si son processus
/// meurt ; ou cède si un réveil a rendu prêt un fil plus urgent ou si son
/// groupe est épuisé.
fn continue_current(mut guard: Guard, f: &mut TrapFrame) -> ! {
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let after = {
        let current = here().lock();
        k.thread_after_call(cpu(), current.as_ref().expect("entry: no current thread"))
    };
    match after {
        // Le processus de l'appelant meurt (`process_kill` ou
        // `object_destroy` de lui-même) : le fil courant ne reprend pas (son
        // espace est retiré). Un ancêtre tué ne tue l'appelant qu'au fil de
        // son démontage (`thread_pick` ne l'élit plus).
        AfterCall::End => {
            let t = here().lock().take().expect("entry: no current thread");
            context::forget();
            k.thread_finished(t);
            run_next(guard)
        }
        // Un réveil a rendu prêt un fil plus prioritaire (`need_resched`) :
        // le fil courant cède, son résultat déjà dans son cadre.
        AfterCall::Yield => {
            let t = here().lock().take().expect("entry: no current thread");
            k.thread_cede(cpu(), t);
            run_next(guard)
        }
        AfterCall::Resume => {
            drop(guard);
            trace_mark!(After);
            resume(f)
        }
    }
}

/// Battement venu de l'anneau 3 : échéances et un pas du démontage
/// servis ; le fil courant cède s'il est dû (tourniquet, budget épuisé,
/// processus mourant), sinon reprend. (Aucun vecteur servi n'attend ici :
/// le noyau ne prend d'interruption que dans l'anneau 3, servie à sa
/// sortie, et au repos ou dans la fenêtre de l'élection, servie par son
/// tour suivant.)
fn tick(f: &mut TrapFrame) -> ! {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    // Un pas du démontage à chaque battement, même si le fil courant
    // reprend : un fil qui calcule sans appel ne l'arrête pas.
    let now = cpu::rdtsc();
    k.serve_tick(cpu(), wallclock::ns_at(now));
    watch_lost(k, now);
    crate::smp::revive();
    let t = here().lock().take().expect("entry: no current thread");
    charge(k, &t);
    if !k.thread_preempt_at_tick(cpu(), &t) {
        *here().lock() = Some(t);
        arm_next(k, true);
        drop(guard);
        resume(f)
    }
    k.thread_cede(cpu(), t);
    run_next(guard)
}

/// TSC avant lequel aucune interruption d'échéance ne prend la main au fil
/// de chaque cœur ([`basalte_sched::event_rest`]).
static REST_UNTIL: [AtomicU64; CPUS] = [const { AtomicU64::new(0) }; CPUS];

/// Interruption d'échéance venue de l'anneau 3 (0.39.0) : pas un
/// battement, donc ni tourniquet ni démontage. Les fils échus reprennent ;
/// le fil courant ne cède qu'à plus urgent que lui, ou s'il doit finir.
///
/// Il n'a rien demandé : le temps du service n'est compté ni à lui ni au
/// budget de son groupe, et il garde ensuite le processeur un temps borné
/// ([`basalte_sched::event_rest`]). Une interruption partie trop tôt n'a
/// rien servi : pas de repos, l'échéance est réarmée telle quelle.
fn deadline(f: &mut TrapFrame) -> ! {
    let start = cpu::rdtsc();
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    charge(k, here().lock().as_ref().expect("entry: no current thread"));
    let now = cpu::rdtsc();
    k.serve_deadlines(cpu(), wallclock::ns_at(now));
    watch_lost(k, now);
    let now = cpu::rdtsc();
    RUN_TSC[cpu()].store(now, Ordering::Relaxed);
    if !timer::early() {
        let took = basalte_sched::elapsed_ns(start, now, wallclock::tsc_hz());
        REST_UNTIL[cpu()].store(
            now + cycles(basalte_sched::event_rest(took)),
            Ordering::Relaxed,
        );
    }
    arm_next(k, true);
    continue_current(guard, f)
}

/// Cycles du TSC en `ns` (au plus quelques battements), arrondis au-dessus.
fn cycles(ns: u64) -> u64 {
    (ns * wallclock::tsc_hz()).div_ceil(1_000_000_000)
}

/// Écart admis entre deux calculs de la même échéance, lus à deux instants :
/// moins d'une case de l'étage fin.
const SAME_EVENT_NS: u64 = basalte_sched::FINE_NS / 2;
/// Retard au-delà duquel un cœur n'est plus tenu pour prêt à servir.
const HELD_NS: u64 = 50_000;

/// Confie la prochaine échéance à la minuterie de ce cœur, sauf si un autre
/// a déjà une interruption armée pour elle ou avant, et la prend à l'heure
/// ([`basalte_sched::covers`]) : il servira tout ce qui est dû, puis
/// repassera ici. Le battement d'un autre ne compte pas (0.39.0,
/// relecture) : un cœur que l'hôte retient n'emporte ainsi que ce qu'il
/// avait armé. Sous le verrou du noyau, avant de rendre la main à un fil
/// (`running`) ou de se reposer, après tout service d'échéances et toute
/// nouvelle attente : sans échéance proche, rien n'est armé.
///
/// Filet : le battement de chaque cœur, fin ou non, sert toute échéance
/// passée, quel que soit le cœur qui s'en chargeait (`serve_tick`).
fn arm_next(k: &mut Kernel<KernelMachine>, running: bool) {
    if !timer::fine(cpu()) {
        return;
    }
    let Some(event) = k.next_event() else {
        return;
    };
    // Un seul instant pour l'horloge et le TSC : lu deux fois, un cœur
    // retenu entre les deux s'armerait en retard d'autant.
    let now = cpu::rdtsc();
    let clock = wallclock::ns_at(now);
    #[cfg(feature = "selftest-held-arming")]
    timer::held_by_host(0);
    // Passée depuis le service qui vient d'avoir lieu (cœur suspendu entre
    // les deux) : armée à son heure à elle, donc tout de suite, et reconnue
    // en retard par les autres cœurs et par [`watch_lost`]. 0 : reste d'une
    // foule, à servir maintenant.
    let mut at = match event.checked_sub(clock) {
        Some(left) => now + cycles(left),
        None if event == 0 => now,
        None => now - cycles((clock - event).min(1_000_000_000)),
    };
    if running {
        at = at.max(REST_UNTIL[cpu()].load(Ordering::Relaxed));
    }
    let (slack, stale) = (cycles(SAME_EVENT_NS), cycles(HELD_NS));
    let others = serving() & !(1 << cpu());
    if !(0..CPUS).any(|c| {
        others & (1 << c) != 0 && basalte_sched::covers(timer::event_of(c), at, now, slack, stale)
    }) {
        timer::arm_event(at);
    }
}

/// Échéances trouvées passées de plus de [`LOST_NS`] sans qu'aucun retard
/// d'interruption l'explique, par cœur qui les a trouvées (`stats_read`) :
/// un défaut du noyau, que l'horloge seule ne distinguerait pas d'un hôte
/// chargé.
static LOST: [AtomicU64; CPUS] = [const { AtomicU64::new(0) }; CPUS];
const LOST_NS: u64 = 1_000_000;

/// Juge le service rendu à l'instant `now` par ce cœur :
/// une échéance en retard s'explique si un cœur en service a été retenu
/// pendant qu'elle lui revenait ([`basalte_sched::held`]). Sans objet si un
/// cœur s'en tient au battement. Sous le verrou du noyau.
fn watch_lost(k: &Kernel<KernelMachine>, now: u64) {
    // Une seconde suffit à juger, et tient dans la conversion.
    let late = k.overdue().min(1_000_000_000);
    if late > LOST_NS {
        let (due, margin) = (now.saturating_sub(cycles(late)), cycles(LOST_NS / 2));
        let serving = serving();
        let explained = (0..CPUS).filter(|c| serving & (1 << c) != 0).any(|c| {
            !timer::fine(c)
                || basalte_sched::held(
                    timer::taken(c),
                    timer::served(c),
                    timer::pending(c),
                    due,
                    margin,
                )
        });
        if !explained {
            LOST[cpu()].fetch_add(1, Ordering::Relaxed);
        }
    }
    // Après le jugement : ce cœur a pu être retenu avant de servir.
    timer::set_served(now);
}

/// Temps de repos de chaque cœur, en cycles du TSC.
static IDLE_TSC: [AtomicU64; CPUS] = [const { AtomicU64::new(0) }; CPUS];

/// Temps de repos du cœur `cpu` en nanosecondes (`system_stats`).
pub fn idle_ns(cpu: usize) -> u64 {
    basalte_sched::elapsed_ns(
        0,
        IDLE_TSC[cpu].load(Ordering::Relaxed),
        wallclock::tsc_hz(),
    )
}

/// Ce que tient le noyau pour `stats_read` sur le cœur `c` : battements
/// au repos, dans un processus, dans le noyau (chacun compté par
/// `timer::tick`), nanosecondes
/// d'un battement, interruptions de périphérique reçues, interruptions
/// d'échéance, échéances perdues, échéances fines servies ou non.
fn cpu_counts(c: usize) -> [u64; 8] {
    let [idle, user, kernel] = crate::timer::class_ticks_of(c);
    [
        idle,
        user,
        kernel,
        basalte_sched::TICK_NS,
        trap::device_interrupts_of(c),
        timer::events_of(c),
        LOST[c].load(Ordering::Relaxed) + timer::armed_late_of(c),
        u64::from(timer::fine(c)),
    ]
}

/// Repos de chaque cœur finis par un battement de la minuterie reçu dans
/// l'anneau 0 pendant le `hlt` (`system_stats`).
static IDLE_TIMER_WAKES: [AtomicU64; CPUS] = [const { AtomicU64::new(0) }; CPUS];

/// Repos du cœur : l'état étendu chargé est rangé (le fil qui le tient
/// peut finir pendant le repos), puis `hlt` interruptions permises
/// jusqu'à la prochaine interruption (battement compris). Aucun verrou
/// tenu. Un battement servi pendant l'attente est compté.
fn idle() {
    context::park();
    // `interrupt_trigger(irq, 1)` : l'interruption part maintenant, prise
    // par `wait_for_interrupt` dans l'anneau 0.
    // Le cœur 0 seulement : les interruptions de périphérique ne sont
    // servies que là (0.16.0 ; ailleurs, comptées et perdues).
    #[cfg(feature = "debug-syscalls")]
    if cpu() == 0 {
        let armed = AT_REST.swap(0, Ordering::Relaxed);
        if armed & REST_ARMED != 0 {
            crate::apic::write(
                basalte_apic::reg::ICR,
                basalte_apic::self_interrupt(armed as u8),
            );
        }
    }
    let start = cpu::rdtsc();
    let ticks = timer::ticks();
    timer::set_idle(true);
    cpu::wait_for_interrupt();
    timer::set_idle(false);
    IDLE_TSC[cpu()].fetch_add(cpu::rdtsc().wrapping_sub(start), Ordering::Relaxed);
    if timer::ticks() != ticks {
        IDLE_TIMER_WAKES[cpu()].fetch_add(1, Ordering::Relaxed);
    }
}

/// Vecteur à déclencher au prochain repos du cœur (`interrupt_trigger`,
/// `rsi` = 1), marqué par [`REST_ARMED`] ; 0 : aucun.
#[cfg(feature = "debug-syscalls")]
static AT_REST: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "debug-syscalls")]
const REST_ARMED: u64 = 1 << 8;

/// Le cœur s'est déjà reposé sans fil prêt ni échéance.
static RESTED: AtomicBool = AtomicBool::new(false);

/// Ligne du premier repos sans fil prêt ni échéance inscrite : tous les
/// fils attendent sans échéance, seule une interruption de périphérique
/// peut encore en réveiller un. C'est l'état final sain de l'archive
/// `dist`, dont l'`init` attend ainsi après ses vérifications (scénario
/// `dist-boot`). Une fois par démarrage.
fn report_rest() {
    if !RESTED.swap(true, Ordering::Relaxed) {
        println!("kernel: idle, every thread waiting without deadline");
        crate::console::rested();
        crate::diagnostic::rested();
    }
}

/// Élit le fil suivant du cœur et sort vers lui ([`switch_thread`]). La
/// décision sert le battement présent s'il reste à servir (échéances,
/// recharges et un pas du démontage : une fois par battement, jamais à
/// chaque élection) ; sans fil prêt, le cœur donne son temps au démontage,
/// par pas, puis se repose et sert les échéances à chaque interruption.
fn run_next(mut guard: Guard) -> ! {
    #[cfg(feature = "bench-trace")]
    crate::bench::trace::slow();
    // Le fil qui vient de quitter ce cœur (en file, en attente, ou rendu
    // prêt sur un autre cœur) : son état étendu est rangé avant que le
    // verrou ne soit rendu, même un instant, ici ou au repos (0.16.0) ; un
    // autre cœur peut l'élire dès lors.
    context::park();
    let mut resting = false;
    let next = loop {
        let k = guard.as_mut().expect("entry: kernel not initialised");
        serve_interrupts(k);
        let more = if resting {
            let now = cpu::rdtsc();
            let more = k.serve_idle(cpu(), wallclock::ns_at(now));
            watch_lost(k, now);
            more
        } else {
            let now = cpu::rdtsc();
            let more = k.serve_tick(cpu(), wallclock::ns_at(now));
            watch_lost(k, now);
            more
        };
        if let Some(next) = k.thread_pick(cpu()) {
            break next;
        }
        resting = true;
        // Démontage pas fini, ou élection bornée qui a laissé des fils en
        // file : pas de repos, mais le verrou rendu et une fenêtre
        // d'interruption entre deux tours (chaque tour est borné, la
        // décision ne l'est qu'en moyenne : relecture du jalon 1.5,
        // processus, M1).
        if more || k.thread_queued(cpu()) {
            // Le verrou n'est jamais rendu sans que la prochaine échéance
            // soit tenue : l'hôte peut suspendre ce cœur ici.
            arm_next(k, false);
            drop(guard);
            cpu::serve_pending_interrupts();
            guard = objects::KERNEL.lock();
            continue;
        }
        let forever = !k.deadlines_armed();
        arm_next(k, false);
        // Au repos dès maintenant, sous le verrou : un fil rendu prêt par un
        // autre cœur vient ici, qui est réveillé ([`kick`]).
        let at_rest = IDLE.fetch_or(1 << cpu(), Ordering::AcqRel) | 1 << cpu();
        drop(guard);
        // Tous les cœurs au repos, aucune échéance : tous les fils attendent.
        if forever && at_rest & serving() == serving() {
            report_rest();
        }
        // Accès DMA refusés par l'IOMMU (0.18.0), au journal avant le
        // repos du cœur 0, aucun verrou tenu.
        if cpu() == 0 {
            crate::iommu::report();
            trap::report_nmis();
        }
        idle();
        crate::smp::revive();
        guard = objects::KERNEL.lock();
        IDLE.fetch_and(!(1 << cpu()), Ordering::AcqRel);
    };
    trace_mark!(Elect);
    switch_thread(guard, next)
}

/// Sort vers `next` (élu, ou désigné pour le passage direct : sa référence
/// est passée, il n'est dans aucune file) : le résultat d'une attente finie
/// rendu dans son cadre, son espace chargé s'il change (PCID et `NOFLUSH`
/// selon le cache, `load_space`), son état étendu et sa base de `FS` posés
/// (`context::switch_to`, sélecteurs de données remis à zéro), son temps
/// compté à partir d'ici ; la sortie (`exit_to_user`) fait IBPB et le
/// remplissage du RSB si l'espace change, `verw` et la vue utilisateur de
/// `CR3` selon le mode. Seul chemin vers un autre fil : le chemin rapide
/// ne saute aucune de ces étapes.
fn switch_thread(mut guard: Guard, next: ThreadRef) -> ! {
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let frame = (PHYS_OFFSET + k.thread_frame(&next)) as *mut TrapFrame;
    if let Some((rax, rdi)) = k.thread_take_result(&next) {
        // SAFETY: cadre du fil élu, que sa référence tient vivant ; il ne
        // tourne pas (il attendait) : personne d'autre ne le lit.
        unsafe {
            (*frame).rax = rax;
            (*frame).rdi = rdi;
        }
    }
    let (area, fs_base) = (k.thread_xsave(&next), k.thread_fs_base(&next));
    let p = k.thread_process(&next);
    let space = k
        .space_root(&p)
        .unwrap_or_else(|e| panic!("sched: space of an elected thread ({e:?})"));
    k.put(p);
    if here().lock().replace(next).is_some() {
        panic!("sched: a current thread was replaced");
    }
    RUN_TSC[cpu()].store(cpu::rdtsc(), Ordering::Relaxed);
    arm_next(k, true);
    // L'état étendu du fil qui quitte ce cœur est rangé avant que le verrou
    // ne soit rendu : un autre cœur peut l'élire dès lors (0.16.0).
    context::park();
    drop(guard);
    trace_mark!(Switch);
    if takeover::active_root().as_u64() != space {
        takeover::load_space(PhysAddr::new(space));
        #[cfg(not(feature = "test-kpti-on"))]
        entry::forget_residue();
        #[cfg(feature = "test-kpti-on")]
        entry::forget_and_check_residue();
        #[cfg(feature = "bench-regression")]
        crate::bench::injected_regression(crate::bench::SWITCH_REGRESSION_STEPS);
    }
    trace_mark!(Cr3);
    context::switch_to(area, fs_base);
    // SAFETY: le cadre est dans l'enregistrement du fil élu, que sa
    // référence (celle du fil courant) tient vivant ; rempli par sa
    // dernière entrée ou par `thread_create` (`rip` dans l'espace
    // utilisateur, sélecteurs de l'anneau 3) ; son espace est chargé.
    unsafe { entry::exit_to_user(frame) }
}

/// Le processus du fil courant se termine par `exit` : la racine rend la
/// main ; un autre meurt (ses fils ne sont plus élus), le fil courant est
/// fini, le cœur passe au suivant.
fn process_ends(exit: Exit) -> ! {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let t = here().lock().take().expect("entry: no current thread");
    charge(k, &t);
    if k.thread_in_root(&t) {
        *here().lock() = Some(t);
        drop(guard);
        finish(exit)
    }
    let end = match exit {
        Exit::Code(code) => End::Exited(code),
        Exit::Fault {
            vector,
            error,
            address,
            rip,
        } => End::Fault {
            vector,
            error,
            address,
            rip,
        },
    };
    k.thread_process_ends(&t, end);
    // L'état étendu chargé est celui de ce fil : rangé nulle part.
    context::forget();
    k.thread_finished(t);
    run_next(guard)
}

/// `thread_exit` (30) : le fil courant est fini. Le dernier fil de la
/// racine rend la main (code 0) ; celui d'un autre processus le termine.
fn thread_exit(mut guard: Guard) -> ! {
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let t = here().lock().take().expect("entry: no current thread");
    if k.thread_in_root(&t) && k.thread_live_count(&t) == 1 {
        *here().lock() = Some(t);
        drop(guard);
        finish(Exit::Code(0))
    }
    context::forget();
    k.thread_finished(t);
    run_next(guard)
}

/// `thread_yield` (31) : le fil courant passe en bout de file (résultat
/// déjà posé dans son cadre), le suivant est élu. Le fil qui cède donne
/// un pas au démontage, sur son temps : une élection n'en sert plus
/// (0.6.12, relecture I-1), et une boucle qui attend en cédant la fin
/// d'un processus doit la voir venir sans attendre les battements.
fn thread_yield(f: &mut TrapFrame, mut guard: Guard) -> ! {
    (f.rax, f.rdi) = (SUCCESS, 0);
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let t = here().lock().take().expect("entry: no current thread");
    k.thread_cede(cpu(), t);
    k.reap(cpu(), basalte_cap::REAP_STEP);
    run_next(guard)
}

/// Message porté par les registres d'un appel `call` ou `reply_receive`.
fn message_in(f: &TrapFrame) -> Message {
    Message {
        info: f.rsi,
        words: [f.rdx, f.r10, f.r8, f.r9],
    }
}

/// Le fil courant attend selon `b` (sa référence passe à l'attente) ; le
/// suivant est celui que l'appel a désigné pour le passage direct (chemin
/// rapide de `call` et de `reply_receive` : l'élection l'aurait élu), sinon
/// l'élu.
fn block(mut guard: Guard, caller: ProcessRef, b: Blocker) -> ! {
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let t = here().lock().take().expect("entry: no current thread");
    k.block_current(caller, t, b);
    let direct = k.thread_direct(cpu());
    trace_mark!(Block);
    match direct {
        Some(next) => switch_thread(guard, next),
        None => run_next(guard),
    }
}

/// Sert l'appel système de `f` au nom du processus du fil courant.
fn syscall(f: &mut TrapFrame) -> ! {
    let number = usercopy::Clamp.clamp(f.rax as usize, SYSCALL_SLOTS);
    let call = number.and_then(|n| Syscall::from_number(n as u64));
    let mut guard = alive(objects::KERNEL.lock());
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let current = here().lock();
    let t = current.as_ref().expect("entry: no current thread");
    charge(k, t);
    let caller = k.thread_process(t);
    let mut again = false;
    let mut said = None;
    trace_mark!(Lock);
    let result = match call {
        Some(Syscall::ProcessExit) => {
            k.put(caller);
            drop(current);
            drop(guard);
            process_ends(Exit::Code(f.rdi))
        }
        Some(Syscall::ThreadExit) => {
            k.put(caller);
            drop(current);
            thread_exit(guard)
        }
        Some(Syscall::ThreadYield) => {
            k.put(caller);
            drop(current);
            thread_yield(f, guard)
        }
        Some(Syscall::ThreadSetTls) => k.thread_set_tls(t, f.rdi).map(|()| {
            // Le fil courant reprend : sa base prend effet maintenant.
            context::set_fs_base(f.rdi);
            0
        }),
        Some(Syscall::ThreadSetFaultHandler) => {
            k.thread_set_fault_handler(t, f.rdi, f.rsi).map(|()| 0)
        }
        Some(Syscall::ThreadCreate) => thread_create(k, &caller, f.rdi, f.rsi),
        Some(Syscall::MemoryCreate) => k.sys_memory_create(&caller, f.rdi, f.rsi, f.rdx),
        Some(Syscall::MemoryUnmap) => k.sys_memory_unmap(&caller, f.rdi, f.rsi, f.rdx),
        Some(Syscall::MemoryProtect) => k.sys_memory_protect(&caller, f.rdi, f.rsi, f.rdx, f.r10),
        Some(Syscall::ProcessCreate) => k.sys_process_create(&caller, f.rdi, f.rsi, f.rdx, f.r10),
        Some(Syscall::ProcessGrant) => k.sys_process_grant(&caller, f.rdi, f.rsi, f.rdx),
        Some(Syscall::ProcessStart) => k.sys_process_start(&caller, cpu(), f.rdi).map(|()| 0),
        Some(Syscall::HandleClose) => k.sys_handle_close(&caller, f.rdi).map(|()| 0),
        Some(Syscall::ProcessSetBudget) => k
            .sys_process_set_budget(&caller, f.rdi, f.rsi, f.rdx)
            .map(|()| 0),
        Some(Syscall::ProcessKill) => k.sys_process_kill(&caller, f.rdi).map(|()| 0),
        Some(Syscall::ProcessStatus) => match f.rsi {
            basalte_abi::PROCESS_STATUS_ACCOUNT => k.sys_process_status(&caller, f.rdi).map(|s| {
                let ns = basalte_sched::elapsed_ns(0, s.cpu_cycles, wallclock::tsc_hz());
                (f.rsi, f.rdx, f.r10, f.r8, f.r9) = (s.code, s.used, s.limit, ns, s.budget_waits);
                s.state
            }),
            // Page de la faute (K4) : adresse de la faute, instruction.
            basalte_abi::PROCESS_STATUS_FAULT => k.sys_process_status(&caller, f.rdi).map(|s| {
                (f.rsi, f.rdx, f.r10, f.r8, f.r9) = (s.code, s.fault_rip, 0, 0, 0);
                s.state
            }),
            // Quota : débitées, réservées aux enfants, limite (0.37.0).
            basalte_abi::PROCESS_STATUS_QUOTA => k.sys_process_status(&caller, f.rdi).map(|s| {
                (f.rsi, f.rdx, f.r10, f.r8, f.r9) = (s.used, s.reserved, s.limit, 0, 0);
                s.state
            }),
            // Identifiant du processus (0.12.0).
            basalte_abi::PROCESS_STATUS_ID => k.sys_process_status(&caller, f.rdi).map(|s| {
                (f.rsi, f.rdx, f.r10, f.r8, f.r9) = (s.id, 0, 0, 0, 0);
                s.state
            }),
            _ => Err(Error::InvalidArgument),
        },
        Some(Syscall::MemoryMap) => k
            .sys_memory_map(&caller, f.rdi, f.rsi, f.rdx, f.r10, f.r8, f.r9)
            .map(|()| {
                // Le tampon d'écran vient d'être projeté : il a un
                // propriétaire, le noyau le dit et n'y dessine plus. La
                // ligne est écrite avant le retour de l'appel, donc avant
                // le premier point du service.
                if crate::console::drawing() && crate::objects::is_screen(k, &caller, f.rsi) {
                    crate::console::hand_screen_over(wallclock::tsc_hz());
                }
                0
            }),
        Some(Syscall::ClockNow) => clock_now(f.rdi),
        Some(Syscall::ClockSet) => k
            .sys_clock_set(&caller, f.rdi, f.rsi, wallclock::monotonic_ns())
            .map(|base| {
                wallclock::set_utc_base(base);
                0
            }),
        Some(Syscall::SystemStats) => {
            k.sys_system_stats(&caller, f.rdi, f.rsi, f.rdx).map(|()| {
                // Le cœur `rsi`, en service (contrôlé par `basalte-cap`) :
                // ses comptes à lui (0.16.0, un par cœur).
                let c = f.rsi as usize;
                if f.rdx == basalte_abi::SYSTEM_STATS_SCHED {
                    // Page de l'ordonnanceur : passages directs, puis
                    // interruptions de périphérique et battements reçus,
                    // parasites, vecteurs étrangers et mises en
                    // étranglement (0.6.13).
                    // Interruptions reçues par ce cœur (0.26.0 ; toutes
                    // avant, quand le cœur 0 seul les recevait).
                    (f.rsi, f.rdx) = (trap::device_interrupts_of(c), crate::timer::ticks_of(c));
                    (f.r10, f.r8, f.r9) = (
                        trap::stray_interrupts(),
                        trap::foreign_interrupts(),
                        trap::throttled_interrupts(),
                    );
                    return k.thread_direct_switches(c);
                }
                let (free, total) = frames::counts();
                (f.rsi, f.rdx, f.r10) = (total, idle_ns(c), u64::from(serving().count_ones()));
                (f.r8, f.r9) = (IDLE_TIMER_WAKES[c].load(Ordering::Relaxed), k.reap_steps());
                free
            })
        }
        Some(Syscall::NotificationCreate) => k.sys_notification_create(&caller),
        Some(Syscall::Notify) => k.sys_notify(&caller, cpu(), f.rdi, f.rsi).map(|()| 0),
        Some(Syscall::FutexWake) => k.sys_futex_wake(&caller, cpu(), f.rdi, f.rsi).map(|w| {
            f.rsi = u64::from(w.partial);
            w.woken
        }),
        // `wait` et `futex_wait` : le mot est lu par la copie gardée, sous le
        // verrou du noyau, dans le même appel que la mise en attente.
        Some(call @ (Syscall::Wait | Syscall::FutexWait)) => match if call == Syscall::Wait {
            k.sys_wait(&caller, f.rdi, f.rsi)
        } else {
            let addr = f.rdi;
            k.sys_futex_wait(&caller, addr, f.rsi, f.rdx, |k| {
                usercopy::read_user_u32(addr, &mut pager(k, &caller))
            })
        } {
            Ok(Waited::Bits(bits)) => Ok(bits),
            Ok(Waited::Block(b)) => {
                drop(current);
                block(guard, caller, b)
            }
            Err(e) => Err(e),
        },
        // Messages : le message de l'appelant est dans ses registres
        // (`rsi` le mot `info`, `rdx`, `r10`, `r8`, `r9` ses mots), rangés
        // dans son cadre tant qu'il attend.
        // `call` et `reply_receive` peuvent désigner un fil pour le passage
        // direct : seulement si le battement présent est déjà servi (sinon
        // `run_next` le servirait avant d'élire).
        Some(Syscall::Call) => {
            match k.set_present(cpu(), wallclock::monotonic_ns()).sys_call(
                &caller,
                cpu(),
                t,
                f.rdi,
                message_in(f),
            ) {
                Ok(b) => {
                    trace_mark!(Service);
                    drop(current);
                    block(guard, caller, b)
                }
                Err(e) => Err(e),
            }
        }
        Some(call @ (Syscall::Receive | Syscall::ReplyReceive)) => {
            match if call == Syscall::Receive {
                k.sys_receive(&caller, cpu(), t, f.rdi, f.rsi)
            } else {
                k.set_present(cpu(), wallclock::monotonic_ns());
                k.sys_reply_receive(&caller, cpu(), t, f.rdi, message_in(f))
            } {
                Ok(Received::Message { label, message }) => {
                    let [w0, w1, w2, w3] = message.words;
                    (f.rsi, f.rdx, f.r10, f.r8, f.r9) = (message.info, w0, w1, w2, w3);
                    Ok(label)
                }
                Ok(Received::Block(b)) => {
                    trace_mark!(Service);
                    drop(current);
                    block(guard, caller, b)
                }
                Ok(Received::Again) => {
                    again = true;
                    Ok(0)
                }
                // Réveil par la notification liée : `NOTIFICATION` seul, les
                // bits dans `rdi`.
                Ok(Received::Notification(bits)) => {
                    (f.rsi, f.rdx, f.r10, f.r8, f.r9) = (NOTIFICATION_INFO, 0, 0, 0, 0);
                    Ok(bits)
                }
                Err(e) => Err(e),
            }
        }
        Some(Syscall::Reply) => {
            let m = Message {
                info: f.rdi,
                words: [f.rsi, f.rdx, f.r10, f.r8],
            };
            k.sys_reply(&caller, cpu(), t, m).map(|()| 0)
        }
        #[cfg(feature = "debug-syscalls")]
        Some(Syscall::DebugWrite) => debug_write(k, &caller, f.rdi, f.rsi),
        #[cfg(not(feature = "debug-syscalls"))]
        Some(Syscall::DebugWrite) => Err(Error::UnknownSyscall),
        Some(Syscall::HandleDuplicate) => {
            k.sys_handle_duplicate(&caller, f.rdi, f.rsi, f.rdx, f.r10)
        }
        Some(Syscall::HandleInfo) => k.sys_handle_info(&caller, f.rdi, f.rsi).map(|(w, n, tag)| {
            (f.rsi, f.rdx) = (n, tag);
            w
        }),
        Some(Syscall::ObjectDestroy) => k.sys_object_destroy(&caller, f.rdi).map(|()| 0),
        Some(Syscall::MemoryDerive) => {
            k.sys_memory_derive(&caller, f.rdi, f.rsi, f.rdx, f.r10, f.r8)
        }
        Some(Syscall::MemoryPhysical) => k.sys_memory_physical(&caller, f.rdi),
        Some(Syscall::MemoryAttach) => k.sys_memory_attach(&caller, f.rdi, f.rsi).map(|()| 0),
        Some(Syscall::DmaConfined) => k.sys_dma_confined(&caller, f.rdi),
        Some(Syscall::MemoryCreateDma) => k.sys_memory_create_dma(&caller, f.rdi, f.rsi),
        // Par pas (0.36.0) : l'appel est refait tant qu'il reste des pages,
        // le verrou rendu entre deux.
        Some(Syscall::MemoryPin) => match k.sys_memory_pin(&caller, f.rdi, f.rsi) {
            Err(Error::WouldBlock) => {
                again = true;
                Ok(0)
            }
            done => done,
        },
        // Par pas aussi (0.38.0) : au retour vers le processus, tout est
        // défait et chaque cœur a vidé sa TLB (garde du verrou).
        Some(Syscall::MemoryRevoke) => match k.sys_memory_revoke(&caller, f.rdi) {
            Err(Error::WouldBlock) => {
                again = true;
                Ok(0)
            }
            done => done.map(|()| 0),
        },
        Some(Syscall::MemoryPinPage) => k.sys_memory_pin_page(&caller, f.rdi, f.rsi),
        Some(Syscall::EndpointCreate) => k.sys_endpoint_create(&caller),
        Some(Syscall::IoPortsDerive) => k.sys_ioports_derive(&caller, f.rdi, f.rsi, f.rdx),
        Some(Syscall::LogCreate) => log_create(k, &caller, f.rdi, f.rsi, f.rdx, f.r10),
        Some(Syscall::LogWrite) => log_write(k, &caller, f.rdi, f.rsi, f.rdx).map(|line| {
            said = Some(line);
            0
        }),
        // Relecture du journal du noyau (0.31.0) : octets au début du
        // tampon de messages, `rdi` leur nombre, `rsi` le curseur suivant,
        // `rdx` les octets perdus.
        Some(Syscall::LogRead) => {
            let cursor = f.rsi;
            k.sys_log_read(&caller, t, f.rdi, |out| {
                crate::console::read_journal(cursor, out)
            })
            .map(|(len, next, lost)| {
                (f.rsi, f.rdx) = (next, lost);
                len
            })
        }
        // Statistiques (0.32.0) : page au début du tampon de messages,
        // `rdi` mots ou fiches écrits, `rsi` 1 s'il en reste.
        Some(Syscall::StatsRead) => stats_read(k, &caller, t, f),
        Some(Syscall::ProcessName) => process_name(k, &caller, f.rdi, f.rsi, f.rdx),
        // L'autorisation d'abord (`basalte-cap`) : sans la capacité
        // d'arrêt, rien n'est écrit nulle part.
        // Sans poignée ni processus regardé : des faits figés au démarrage.
        Some(Syscall::SystemInfo) => match f.rdi {
            basalte_abi::SYSTEM_INFO_MEMORY => {
                let (usable, ram) = crate::sysinfo::memory();
                f.rsi = ram;
                Ok(usable)
            }
            // Les cœurs qui servent des fils, comme `system_stats` : ceux
            // que `smp` démarre sans les admettre ne comptent pas.
            basalte_abi::SYSTEM_INFO_CPUS => Ok(u64::from(serving().count_ones())),
            _ => Err(Error::InvalidArgument),
        },
        Some(Syscall::SystemPower) => match k.sys_system_power(&caller, f.rdi, f.rsi) {
            Ok(basalte_cap::PowerRequest::Off) => Err(crate::power::off()),
            Ok(basalte_cap::PowerRequest::Reboot) => crate::power::reboot(),
            Err(e) => Err(e),
        },
        Some(Syscall::IoPortsRead) => k.sys_ioports_read(&caller, f.rdi, f.rsi).map(u64::from),
        Some(Syscall::IoPortsWrite) => k
            .sys_ioports_write(&caller, f.rdi, f.rsi, f.rdx)
            .map(|()| 0),
        Some(Syscall::InterruptCreate) => k.sys_interrupt_create(&caller, f.rdi, f.rsi),
        Some(Syscall::InterruptCreateLine) => k.sys_interrupt_create_line(&caller, f.rdi, f.rsi),
        Some(Syscall::InterruptMsiMessage) => {
            k.sys_interrupt_msi_message(&caller, f.rdi)
                .map(|(address, data)| {
                    f.rsi = data;
                    address
                })
        }
        Some(Syscall::NotificationBind) => {
            k.sys_notification_bind(&caller, f.rdi, f.rsi).map(|()| 0)
        }
        // Liaison d'un vecteur : sa porte remise à neuf, armée (rien de son
        // ancien détenteur ne passe au nouveau).
        Some(Syscall::InterruptBind) => {
            k.sys_interrupt_bind(&caller, f.rdi, f.rsi, f.rdx).map(|v| {
                trap::gate_reset(v);
                0
            })
        }
        // Acquittement : porte réarmée ; une interruption qui attendait est
        // signalée aussitôt, sous le verrou.
        Some(Syscall::InterruptAck) => k.sys_interrupt_ack(&caller, f.rdi).map(|v| {
            if trap::gate_ack(v) {
                k.interrupt_fired(cpu(), v);
            }
            0
        }),
        // Révocation par étiquette, bornée : `rsi` = 1, à reprendre.
        Some(Syscall::EndpointRevoke) => {
            k.sys_endpoint_revoke(&caller, f.rdi, f.rsi, f.rdx)
                .map(|(n, more)| {
                    f.rsi = u64::from(more);
                    n
                })
        }
        // Appel du jalon 1.8 (conception, 4.4) : affinité. Liste fermée : un
        // appel ajouté à `basalte-abi` ne compile pas tant qu'il n'est pas
        // rangé ici ou servi.
        Some(Syscall::ProcessSetCpus) => Err(Error::NotSupported),
        // Interruption envoyée à soi-même sur le vecteur (raccourci « soi »
        // de l'ICR, en xAPIC comme en x2APIC) : `rsi` = 0, aussitôt, reçue à
        // la sortie vers l'anneau 3 ; `rsi` = 1, au prochain repos du cœur,
        // reçue dans l'anneau 0 (seul moyen d'éprouver le réveil différé
        // de l'élection, celui des vrais périphériques qui interrompent le
        // repos).
        // `rsi` = 2 : ligne coincée pendant `rdx` battements (1 à 100) :
        // le vecteur se relève à chaque fin d'interruption
        // (`trap::STORM_VECTOR`, S1).
        #[cfg(feature = "debug-syscalls")]
        Some(Syscall::InterruptTrigger) if f.rsi == 2 => {
            if f.rdx == 0 || f.rdx > 100 {
                Err(Error::InvalidArgument)
            } else {
                k.sys_interrupt_trigger(&caller, f.rdi).map(|v| {
                    // En battements du cœur 0, qui sert la tempête.
                    trap::STORM_END.store(crate::timer::ticks_of(0) + f.rdx, Ordering::Relaxed);
                    trap::STORM_VECTOR.store(u64::from(v), Ordering::Relaxed);
                    // La tempête est celle du cœur 0, qui sert les
                    // périphériques et relance le vecteur (0.16.0).
                    if cpu() == 0 {
                        crate::apic::write(basalte_apic::reg::ICR, basalte_apic::self_interrupt(v));
                    } else {
                        crate::smp::interrupt_first(v);
                    }
                    0
                })
            }
        }
        // `rsi` = 3 : le périphérique simulé vise le vecteur `rdx` (16 à
        // 255) au lieu du sien, comme un pilote qui écrit lui-même la
        // donnée MSI (relecture de 0.6.2 à 0.6.9, s1).
        #[cfg(feature = "debug-syscalls")]
        Some(Syscall::InterruptTrigger) if f.rsi == 3 => {
            if !(16..=255).contains(&f.rdx) {
                Err(Error::InvalidArgument)
            } else {
                k.sys_interrupt_trigger(&caller, f.rdi).map(|_| {
                    trigger_now(k, f.rdx as u8);
                    0
                })
            }
        }
        #[cfg(feature = "debug-syscalls")]
        Some(Syscall::InterruptTrigger) => match f.rsi {
            0 | 1 => k.sys_interrupt_trigger(&caller, f.rdi).map(|v| {
                if f.rsi == 0 {
                    trigger_now(k, v);
                } else {
                    AT_REST.store(REST_ARMED | u64::from(v), Ordering::Relaxed);
                }
                0
            }),
            _ => Err(Error::InvalidArgument),
        },
        #[cfg(not(feature = "debug-syscalls"))]
        Some(Syscall::InterruptTrigger) => Err(Error::UnknownSyscall),
        None => Err(Error::UnknownSyscall),
    };
    trace_mark!(Service);
    k.put(caller);
    if again {
        // Réception à refaire (l'appel le plus ancien n'a pas pu être
        // livré) : le fil reprend sur son instruction `syscall`, registres
        // d'entrée intacts. Une tentative par entrée : le travail reste
        // borné, et le battement peut élire un autre fil entre deux. Le
        // cadre doit être celui d'une entrée par `syscall` (S2) : sinon,
        // reculer de deux octets reprendrait au milieu d'une instruction.
        f.rip = basalte_trap::syscall_restart(f)
            .expect("dispatch: call to redo not entered by syscall");
    } else {
        // Résultat dans `rdi` (conception, 4.4 : les résultats dans `rdi`,
        // `rsi`, `rdx`, `r10`, `r8`, `r9`).
        (f.rax, f.rdi) = match result {
            Ok(value) => (SUCCESS, value),
            Err(e) => (e.code(), 0),
        };
    }
    drop(current);
    // La ligne d'un service sort verrou du noyau rendu (0.36.0, constat B5
    // de l'audit) : un port série réel l'écrit en 12 ms, pendant lesquelles
    // aucun autre cœur n'entrait dans le noyau. Le fil courant n'a pas
    // bougé ; son processus a pu mourir entre-temps.
    if let Some(line) = said {
        drop(guard);
        line.print();
        guard = alive(objects::KERNEL.lock());
    }
    continue_current(guard, f)
}

/// Un fil n'entre depuis l'anneau 3 (appel, exception) que si son
/// processus vit : un fil dont le processus meurt n'est plus jamais élu ni
/// repris ([`AfterCall::End`]). Sur plusieurs cœurs (0.16.0), un autre
/// cœur peut tuer le processus d'un fil qui tourne ici : le fil finit à
/// son entrée (jusqu'à 0.15.0, une panique, impossible sur un cœur).
fn ensure_alive() {
    drop(alive(objects::KERNEL.lock()));
}

/// Comme [`ensure_alive`], sous le verrou `guard`, rendu si le fil vit :
/// un appel le vérifie sous le verrou qui le sert, sans fenêtre où un autre
/// cœur tuerait son processus entre la vérification et le service (0.16.0 :
/// une réception servie aussitôt reprenait l'anneau 3 d'un mourant).
fn alive(mut guard: Guard) -> Guard {
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let ends = k.thread_must_end(here().lock().as_ref().expect("entry: no current thread"));
    if !ends {
        return guard;
    }
    // Son processus est mort pendant qu'il tournait, tué depuis un autre
    // cœur (0.16.0) : le fil finit ici, sans servir son entrée ; le
    // démontage, qui l'attendait, reprend au suivant.
    let t = here().lock().take().expect("entry: no current thread");
    context::forget();
    k.thread_finished(t);
    run_next(guard)
}

/// `thread_create(proc, spec)` (28) : la `ThreadSpec` est copiée de
/// l'appelant, validée par `basalte-cap` ; le cadre du fil reçoit `entry`,
/// `stack`, `arg` dans `rdi` et les sélecteurs de l'anneau 3, sa zone
/// XSAVE l'état initial ; il entre en file. Rend sa poignée.
fn thread_create(
    k: &mut Kernel<KernelMachine>,
    caller: &ProcessRef,
    proc: u64,
    spec: u64,
) -> Result<u64, Error> {
    let mut bytes = [0u8; ThreadSpec::BYTES];
    usercopy::copy_from_user(&mut bytes, spec, &mut pager(k, caller))?;
    let spec = ThreadSpec::from_bytes(&bytes);
    let xsave = u64::from(features::get().xsave_size);
    let (h, t) = k.sys_thread_create(caller, proc, &spec, xsave)?;
    let frame = (PHYS_OFFSET + k.thread_frame(&t)) as *mut TrapFrame;
    // SAFETY: le cadre est dans l'enregistrement du fil neuf, aligné sur 8
    // octets, dans la projection physique, que la référence `t` tient
    // vivant ; le fil n'a jamais tourné : personne d'autre ne le lit.
    // `entry` et `stack` ont été validés dans l'espace utilisateur.
    unsafe {
        frame.write(TrapFrame {
            rip: spec.entry,
            cs: u64::from(USER_CODE_SELECTOR | 3),
            rflags: entry::user_rflags(0),
            rsp: spec.stack,
            ss: u64::from(USER_DATA_SELECTOR | 3),
            rdi: spec.arg,
            ..TrapFrame::default()
        });
    }
    context::init_area(k.thread_xsave(&t));
    k.thread_ready(cpu(), t);
    Ok(h)
}

/// `clock_now(genre)` (70) : 0 `Monotonic` (ns depuis l'entrée du noyau),
/// 1 `Utc` (ns depuis 1970 ; `NotSupported` sans heure transmise).
fn clock_now(kind: u64) -> Result<u64, Error> {
    match kind {
        0 => Ok(wallclock::monotonic_ns()),
        1 => wallclock::utc_ns().ok_or(Error::NotSupported),
        _ => Err(Error::InvalidArgument),
    }
}

/// `log_create(racine, nom, longueur, débit)` (74 ; débit depuis 0.14.0,
/// 0 : le défaut) : le nom est copié, puis validé avec le débit par
/// `basalte-cap`.
fn log_create(
    k: &mut Kernel<KernelMachine>,
    caller: &ProcessRef,
    root: u64,
    src: u64,
    len: u64,
    rate: u64,
) -> Result<u64, Error> {
    if len > basalte_abi::LOG_NAME_MAX {
        return Err(Error::InvalidArgument);
    }
    let mut name = [0u8; basalte_abi::LOG_NAME_MAX as usize];
    let name = &mut name[..len as usize];
    usercopy::copy_from_user(name, src, &mut pager(k, caller))?;
    k.sys_log_create_rate(caller, root, name, rate)
}

/// `stats_read(statistiques, page, argument)` (80, 0.32.0). Hors de la
/// fonction d'aiguillage (`inline(never)`) : ses tableaux n'agrandissent
/// pas le cadre de pile de tous les appels.
#[inline(never)]
fn stats_read(
    k: &mut Kernel<KernelMachine>,
    caller: &ProcessRef,
    t: &ThreadRef,
    f: &mut TrapFrame,
) -> Result<u64, Error> {
    k.sys_stats_read(
        caller,
        t,
        f.rdi,
        f.rsi,
        f.rdx,
        cpu_counts,
        frame_counts(),
        |cycles| wallclock::scale().ns(cycles),
    )
    .map(|(n, more)| {
        f.rsi = u64::from(more);
        n
    })
}

/// Partage des trames pour `stats_read`, verrou du noyau tenu : les trames
/// des processus ne bougent pas pendant la lecture. Un noyau de développement
/// s'arrête si elles dépassent les trames prises, au lieu d'afficher 0 pour le
/// noyau.
fn frame_counts() -> basalte_cap::FrameCounts {
    let (free, total) = frames::counts();
    if cfg!(feature = "debug-syscalls") && frames::held() > total - free {
        panic!("frames: processes hold more than the frames taken");
    }
    basalte_cap::FrameCounts {
        ram: crate::sysinfo::memory().1 / basalte_arch::PAGE_SIZE,
        total,
        free,
        held: frames::held(),
        arena: frames::arena().map_or(0, |range| range.pages),
    }
}

/// `process_name(processus, nom, longueur)` (81, 0.32.0) : le nom est
/// copié, puis `basalte-cap` décide (droit, alphabet).
#[inline(never)]
fn process_name(
    k: &mut Kernel<KernelMachine>,
    caller: &ProcessRef,
    proc: u64,
    src: u64,
    len: u64,
) -> Result<u64, Error> {
    if len > basalte_abi::PROCESS_NAME_MAX {
        return Err(Error::InvalidArgument);
    }
    let mut name = [0u8; basalte_abi::PROCESS_NAME_MAX as usize];
    let name = &mut name[..len as usize];
    usercopy::copy_from_user(name, src, &mut pager(k, caller))?;
    k.sys_process_name(caller, proc, name).map(|()| 0)
}

/// `log_write(journal, texte, longueur)` (75) : une ligne du journal du
/// noyau, `nom: texte`, dans tout noyau. Le texte est copié d'abord ; le
/// journal du service décide ensuite (droit, débit), et rien n'est écrit
/// s'il refuse. Tout octet hors de l'ASCII imprimable devient `?`, fin de
/// ligne comprise (une seule, en fin de texte, est retirée) : un appel
/// écrit une ligne, sous le nom du journal, et ne peut en imiter aucune
/// autre. Si des lignes ont été refusées depuis la précédente, leur nombre
/// est dit avant.
fn log_write(
    k: &mut Kernel<KernelMachine>,
    caller: &ProcessRef,
    h: u64,
    src: u64,
    len: u64,
) -> Result<ServiceLine, Error> {
    if !(1..=basalte_abi::LOG_LINE_MAX).contains(&len) {
        return Err(Error::InvalidArgument);
    }
    let mut text = [0u8; basalte_abi::LOG_LINE_MAX as usize];
    let mut len = len as usize;
    usercopy::copy_from_user(&mut text[..len], src, &mut pager(k, caller))?;
    let line = k.sys_log_write(caller, h, len as u64, wallclock::monotonic_ns())?;
    if text[len - 1] == b'\n' {
        len -= 1;
    }
    for b in &mut text[..len] {
        if !(b.is_ascii_graphic() || *b == b' ') {
            *b = b'?';
        }
    }
    Ok(ServiceLine { line, text, len })
}

/// Ligne acceptée d'un service, à écrire hors du verrou du noyau.
struct ServiceLine {
    line: basalte_cap::LogLine,
    text: [u8; basalte_abi::LOG_LINE_MAX as usize],
    len: usize,
}

impl ServiceLine {
    fn print(&self) {
        #[cfg(all(feature = "debug-syscalls", not(feature = "bench")))]
        crate::sync::check_kernel_lock_free("a service line written");
        // Que de l'ASCII des deux côtés : la conversion ne peut pas échouer.
        let name = core::str::from_utf8(self.line.name()).unwrap_or("?");
        let text = core::str::from_utf8(&self.text[..self.len]).unwrap_or("?");
        let dropped = self.line.dropped;
        if dropped > 0 {
            crate::console::print(format_args!("{name}: {dropped} lines dropped\n"));
        }
        crate::console::print(format_args!("{name}: {text}\n"));
    }
}

/// Plus long texte accepté par un `debug_write` : borne le travail d'un
/// appel.
#[cfg(feature = "debug-syscalls")]
const DEBUG_WRITE_MAX: u64 = 4096;

/// `debug_write(adresse, longueur)` (72, fonctionnalité `debug-syscalls`) :
/// le texte est copié par morceaux et écrit sur la console, chaque octet
/// hors de l'ASCII imprimable (saut de ligne excepté) remplacé par `?`.
#[cfg(feature = "debug-syscalls")]
fn debug_write(
    k: &mut Kernel<KernelMachine>,
    caller: &ProcessRef,
    src: u64,
    len: u64,
) -> Result<u64, Error> {
    if len > DEBUG_WRITE_MAX {
        return Err(Error::InvalidArgument);
    }
    basalte_uspace::user_range(src, len).ok_or(Error::BadAddress)?;
    let mut chunk = [0u8; 128];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(chunk.len() as u64) as usize;
        usercopy::copy_from_user(&mut chunk[..n], src + done, &mut pager(k, caller))?;
        for b in &mut chunk[..n] {
            if !(b.is_ascii_graphic() || *b == b' ' || *b == b'\n') {
                *b = b'?';
            }
        }
        // Que de l'ASCII : la conversion ne peut pas échouer.
        let text = core::str::from_utf8(&chunk[..n]).unwrap_or("?");
        crate::console::print(format_args!("{text}"));
        // Première ligne écrite une fois l'écran pris par un service.
        #[cfg(feature = "selftest-panic-after-init")]
        if crate::console::screen_handed() {
            panic!("selftest after init");
        }
        done += n as u64;
    }
    Ok(0)
}

/// Marque d'un noyau aux appels de développement (`xtask`,
/// `TEST_BUILD_MARKER`) : `dist` refuse tout binaire qui la porte.
#[cfg(feature = "debug-syscalls")]
#[used]
static DEBUG_BUILD: [u8; 34] = *b"BASALTE-TEST-BUILD: debug syscalls";
