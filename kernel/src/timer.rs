//! Minuterie de l'APIC local : étalonnage par le TSC, contrôle de démarrage
//! de ses battements, puis, en service (0.39.0), mode « une fois » armé au
//! plus tôt du prochain battement du cœur (`TICK_HZ`) et de la prochaine
//! échéance que le répartiteur lui confie ([`arm_event`]).
//!
//! Le gestionnaire ([`tick`]) respecte la règle des gestionnaires : il ne
//! touche que des atomiques et le registre de fin d'interruption de l'APIC
//! (`apic::end_of_interrupt`, sans verrou : le mode est un atomique fixé
//! avant le premier battement) ; il n'alloue rien, ne prend aucun verrou
//! et n'attend rien.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use basalte_apic::{
    CALIBRATION_SAMPLES, CALIBRATION_US, CHECK_HZ, CHECKED_TICKS, CalibrationSample, DIVIDE_BY_16,
    MAX_CHECKED_US, MIN_CHECKED_US, Reading, TICK_CHECK_ATTEMPTS, TICK_HZ, TickTimer, TickVerdict,
    TickWait, arm_one_shot, check_ticks, initial_count, lvt_timer_one_shot,
    lvt_timer_one_shot_masked, lvt_timer_periodic, reg, timer_hz,
};
use basalte_boot_info::BootInfo;
use basalte_trap::TIMER_VECTOR;
use basalte_tsc::{TscFrequency, choose_tsc_hz, tsc_cycles};

use crate::println;
use crate::{apic, cpu};

/// Battements servis depuis le dernier armement.
static TICKS: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(0) }; basalte_smp::MAX_CPUS];
/// Numéro du battement dont le TSC est relevé (0 : aucun).
static WATCHED_TICK: AtomicU64 = AtomicU64::new(0);
/// TSC lu par le gestionnaire au battement [`WATCHED_TICK`].
static WATCHED_TSC: AtomicU64 = AtomicU64::new(0);

/// Battements de chaque cœur selon ce qu'ils ont interrompu : repos,
/// processus, noyau (0.35.0, `stats_read`). Chacun est compté pour
/// lui-même : déduire celui du noyau du total lu ailleurs (0.32.0 à
/// 0.34.0) le faisait reculer d'un battement quand la lecture tombait
/// entre le total et le compteur du processus.
static CLASS_TICKS: [[AtomicU64; 3]; basalte_smp::MAX_CPUS] =
    [const { [const { AtomicU64::new(0) }; 3] }; basalte_smp::MAX_CPUS];
/// Le cœur est au repos (`hlt` de la boucle de service) : écrit et lu par
/// lui seul.
static IDLING: [AtomicBool; basalte_smp::MAX_CPUS] =
    [const { AtomicBool::new(false) }; basalte_smp::MAX_CPUS];

/// Marque le repos du cœur courant, avant et après son `hlt`.
pub fn set_idle(idle: bool) {
    IDLING[crate::entry::current_cpu()].store(idle, Ordering::Relaxed);
}

/// Battements du cœur `slot` reçus au repos, dans un processus, dans le
/// noyau : chacun croissant.
pub fn class_ticks_of(slot: usize) -> [u64; 3] {
    CLASS_TICKS[slot]
        .each_ref()
        .map(|c| c.load(Ordering::Relaxed))
}

/// Un battement en cycles du TSC et en décomptes de la minuterie, posés par
/// [`arm`].
static TICK_CYCLES: AtomicU64 = AtomicU64::new(0);
static TICK_COUNT: AtomicU32 = AtomicU32::new(0);
/// Mode de la minuterie de chaque cœur, choisi une fois par [`start`] :
/// [`FINE`], ou périodique (contrôle de démarrage, repli).
static MODE: [AtomicU32; basalte_smp::MAX_CPUS] =
    [const { AtomicU32::new(CHECKING) }; basalte_smp::MAX_CPUS];
const CHECKING: u32 = 0;
/// Échéances fines : « une fois », réarmée à chaque interruption.
const FINE: u32 = 1;
/// Au battement seul, périodique comme jusqu'en 0.38.1 : la minuterie peut
/// s'arrêter dans un repos profond (pas d'ARAT), le TSC peut changer
/// d'allure, ou la minuterie « une fois » a manqué son essai.
const NO_ARAT: u32 = 2;
const NO_INVARIANT_TSC: u32 = 3;
const NOT_PROVED: u32 = 4;
/// TSC du prochain battement de chaque cœur, écrit par lui seul.
static NEXT_TICK: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(u64::MAX) }; basalte_smp::MAX_CPUS];
/// TSC de l'interruption d'échéance armée par chaque cœur, `u64::MAX` sans :
/// écrit par lui seul, lu par les autres ([`event_of`]).
static EVENT: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(u64::MAX) }; basalte_smp::MAX_CPUS];
/// Interruptions de la minuterie servies par chaque cœur, et celles qui
/// n'étaient qu'une échéance.
static INTERRUPTS: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(0) }; basalte_smp::MAX_CPUS];
static EVENTS: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(0) }; basalte_smp::MAX_CPUS];
/// Dernière interruption de la minuterie de chaque cœur : l'instant où elle
/// devait partir ([`FIRES`]), et celui où elle a été prise. L'écart est ce
/// que l'hôte, le micrologiciel ou une section masquée lui ont fait perdre.
///
/// Si le cœur n'a rien servi depuis la précédente, elle reste notée avec la
/// plus ancienne des deux heures ([`basalte_sched::unserved`]).
static TAKEN: [[AtomicU64; 2]; basalte_smp::MAX_CPUS] =
    [const { [const { AtomicU64::new(0) }; 2] }; basalte_smp::MAX_CPUS];
/// Dernier service d'échéances de chaque cœur sur une interruption, au TSC.
static SERVED: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(0) }; basalte_smp::MAX_CPUS];
/// Est-elle partie avant l'heure voulue ? Écrit et lu par le cœur seul.
static EARLY: [AtomicBool; basalte_smp::MAX_CPUS] =
    [const { AtomicBool::new(false) }; basalte_smp::MAX_CPUS];
/// Celle-ci était-elle un battement ? Écrit et lu par le cœur seul.
static TICKED: [AtomicBool; basalte_smp::MAX_CPUS] =
    [const { AtomicBool::new(false) }; basalte_smp::MAX_CPUS];

/// Arme la minuterie du cœur courant pour l'instant `at` du TSC, deux
/// battements au plus : elle n'est jamais laissée sans départ.
fn program(at: u64) {
    let slot = crate::entry::current_cpu();
    let tick_cycles = TICK_CYCLES.load(Ordering::Relaxed);
    let armed = arm_one_shot(
        at,
        tick_cycles,
        TICK_COUNT.load(Ordering::Relaxed),
        cpu::rdtsc,
        |count| {
            #[cfg(feature = "selftest-held-arming")]
            held_by_host(1);
            apic::write(reg::INITIAL_COUNT, count);
        },
    );
    if armed.is_late(at, tick_cycles) {
        LATE[slot].fetch_add(1, Ordering::Relaxed);
    }
    FIRES[slot].store(armed.due(at, tick_cycles), Ordering::Relaxed);
}

/// Départ de la minuterie de chaque cœur, au TSC : l'heure voulue si le
/// décompte réellement écrit la tient, sinon celle qu'il promet
/// ([`basalte_apic::Armed::due`]). [`basalte_sched::held`] n'excuse donc un cœur que si sa
/// minuterie était bien programmée.
static FIRES: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(u64::MAX) }; basalte_smp::MAX_CPUS];
/// Minuteries mal programmées ([`basalte_apic::Armed::is_late`]) ; jamais
/// pour un cœur que l'hôte a retenu à chacun des essais.
static LATE: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(0) }; basalte_smp::MAX_CPUS];

/// Fois où le cœur `slot` a mal programmé sa minuterie (`stats_read`, avec
/// les échéances perdues).
pub fn armed_late_of(slot: usize) -> u64 {
    LATE[slot].load(Ordering::Relaxed)
}

/// Noyau d'essai : l'hôte retient ce cœur 3 ms, au plus une fois toutes les
/// 100 ms par endroit : 0, entre l'heure et l'armement ; 1, entre la lecture
/// du TSC et l'écriture du décompte. Le dit à la dixième fois : sans cette
/// ligne, le scénario n'a rien éprouvé et échoue.
#[cfg(feature = "selftest-held-arming")]
pub fn held_by_host(place: usize) {
    static NEXT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    static TIMES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let ms = TICK_CYCLES.load(Ordering::Relaxed) / 10;
    let now = cpu::rdtsc();
    if now < NEXT[place].load(Ordering::Relaxed) {
        return;
    }
    NEXT[place].store(now + 100 * ms, Ordering::Relaxed);
    while cpu::rdtsc() - now < 3 * ms {
        core::hint::spin_loop();
    }
    if TIMES[place].fetch_add(1, Ordering::Relaxed) + 1 == 10 {
        println!(
            "timer: core held 10 times {}",
            ["before arming", "before its count was written"][place]
        );
    }
}

/// Le cœur `slot` sert-il les échéances fines ?
pub fn fine(slot: usize) -> bool {
    MODE[slot].load(Ordering::Relaxed) == FINE
}

/// Interruption d'échéance armée par le cœur `slot`, au TSC (`u64::MAX` :
/// aucune). Relevée par son gestionnaire avant que le cœur ne serve les
/// échéances : qui la lit encore sait qu'elles le seront ensuite.
pub fn event_of(slot: usize) -> u64 {
    EVENT[slot].load(Ordering::Acquire)
}

/// Prochaine interruption de la minuterie du cœur `slot`, échéance ou
/// battement, au TSC, d'après le décompte écrit. Passée : il est retenu et
/// ne l'a pas encore prise.
pub fn pending(slot: usize) -> u64 {
    FIRES[slot].load(Ordering::Relaxed)
}

/// Avance l'interruption du cœur courant, en mode fin, à l'instant `at` du
/// TSC, si elle ne vient pas déjà avant. Interruptions masquées.
pub fn arm_event(at: u64) {
    let slot = crate::entry::current_cpu();
    if at < event_of(slot) && at < NEXT_TICK[slot].load(Ordering::Relaxed) {
        EVENT[slot].store(at, Ordering::Release);
        program(at);
    }
}

/// Interruptions de la minuterie servies par le cœur `slot`.
pub fn interrupts_of(slot: usize) -> u64 {
    INTERRUPTS[slot].load(Ordering::SeqCst)
}

/// Celles qui n'étaient qu'une échéance (`stats_read`).
pub fn events_of(slot: usize) -> u64 {
    EVENTS[slot].load(Ordering::Relaxed)
}

/// Dernière interruption de la minuterie du cœur `slot` : (armée pour,
/// prise à), au TSC.
pub fn taken(slot: usize) -> (u64, u64) {
    let [armed, at] = &TAKEN[slot];
    (armed.load(Ordering::Relaxed), at.load(Ordering::Relaxed))
}

/// Dernier service d'échéances du cœur `slot` sur une interruption, au TSC.
pub fn served(slot: usize) -> u64 {
    SERVED[slot].load(Ordering::Relaxed)
}

/// Le cœur courant a servi les échéances à l'instant `now` du TSC.
pub fn set_served(now: u64) {
    SERVED[crate::entry::current_cpu()].store(now, Ordering::Relaxed);
}

/// La dernière interruption de la minuterie du cœur courant était-elle un
/// battement, ou une échéance seulement ?
pub fn ticked() -> bool {
    TICKED[crate::entry::current_cpu()].load(Ordering::Relaxed)
}

/// La dernière interruption de la minuterie du cœur courant est-elle partie
/// trop tôt pour servir ce qu'elle devait servir ?
pub fn early() -> bool {
    EARLY[crate::entry::current_cpu()].load(Ordering::Relaxed)
}

/// Dernière relance de chaque cœur, au TSC ([`silent`]).
static REVIVED: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(0) }; basalte_smp::MAX_CPUS];

/// Relances de chaque cœur depuis son dernier battement, et silence déjà
/// signalé.
static UNANSWERED: [AtomicU32; basalte_smp::MAX_CPUS] =
    [const { AtomicU32::new(0) }; basalte_smp::MAX_CPUS];
static SAID_SILENT: [AtomicBool; basalte_smp::MAX_CPUS] =
    [const { AtomicBool::new(false) }; basalte_smp::MAX_CPUS];
/// Relances sans réponse avant de le dire : plus de 200 ms.
const SILENT_AFTER: u32 = 10;

/// Le cœur `slot` vient d'être relancé. Resté sans réponse, il est signalé
/// au journal, une fois par démarrage. Jamais en attendant la console : ce
/// cœur la tient peut-être ; la ligne est alors reportée à la relance
/// suivante.
pub fn set_revived(slot: usize) {
    REVIVED[slot].store(cpu::rdtsc(), Ordering::Relaxed);
    let sent = UNANSWERED[slot].fetch_add(1, Ordering::Relaxed) + 1;
    if sent >= SILENT_AFTER
        && !SAID_SILENT[slot].load(Ordering::Relaxed)
        && crate::console::try_print(format_args!(
            "timer: cpu {slot} silent after {sent} wake-ups\n"
        ))
    {
        SAID_SILENT[slot].store(true, Ordering::Relaxed);
    }
}

/// Le cœur `slot` n'a plus battu, ni été relancé, depuis plus de deux
/// battements : retenu
/// par l'hôte, ou sa minuterie « une fois » perdue. Une périodique repart
/// d'elle-même, celle-ci non ; un autre cœur la relance par son vecteur.
pub fn silent(slot: usize) -> bool {
    let cycles = TICK_CYCLES.load(Ordering::Relaxed);
    let now = cpu::rdtsc();
    let mut last = NEXT_TICK[slot].load(Ordering::Relaxed);
    let revived = REVIVED[slot].load(Ordering::Relaxed);
    // Une heure à venir (horloge qui recule) ne retient pas la relance.
    if revived <= now {
        last = last.max(revived);
    }
    fine(slot) && now.saturating_sub(last) > 2 * cycles
}

/// Le battement du cœur `slot`, à l'instant `now`, est-il dû ? Le suivant
/// est alors fixé ([`basalte_sched::next_tick`]). Toujours en périodique.
fn tick_due(slot: usize, now: u64) -> bool {
    if !fine(slot) {
        return true;
    }
    let due = NEXT_TICK[slot].load(Ordering::Relaxed);
    let next = basalte_sched::next_tick(now, due, TICK_CYCLES.load(Ordering::Relaxed));
    if let Some(next) = next {
        NEXT_TICK[slot].store(next, Ordering::Relaxed);
    }
    next.is_some()
}

/// Gestionnaire du vecteur de la minuterie. Un battement est compté (et ce
/// qu'il a interrompu : un processus si `from_user`, sinon le repos ou le
/// noyau), le TSC relevé s'il est guetté ; une interruption d'échéance ne
/// l'est pas : le répartiteur la sert. Dans les deux cas la minuterie « une
/// fois » est réarmée au prochain battement, et la fin de l'interruption
/// signalée. Vrai pour un battement.
pub fn tick(from_user: bool) -> bool {
    crate::diagnostic::check_trial(false);
    let slot = crate::entry::current_cpu();
    let now = cpu::rdtsc();
    let due = NEXT_TICK[slot].load(Ordering::Relaxed);
    INTERRUPTS[slot].fetch_add(1, Ordering::SeqCst);
    let ticked = tick_due(slot, now);
    TICKED[slot].store(ticked, Ordering::Relaxed);
    if ticked {
        let class = if from_user {
            1
        } else if IDLING[slot].load(Ordering::Relaxed) {
            0
        } else {
            2
        };
        CLASS_TICKS[slot][class].fetch_add(1, Ordering::Relaxed);
    } else {
        EVENTS[slot].fetch_add(1, Ordering::Relaxed);
    }
    let n = TICKS[slot].fetch_add(u64::from(ticked), Ordering::SeqCst) + u64::from(ticked);
    if ticked && slot == 0 && n == WATCHED_TICK.load(Ordering::SeqCst) {
        WATCHED_TSC.store(now, Ordering::SeqCst);
    }
    if fine(slot) {
        EARLY[slot].store(now < event_of(slot).min(due), Ordering::Relaxed);
        let fires = FIRES[slot].load(Ordering::Relaxed);
        let (fires, taken) = basalte_sched::unserved(taken(slot), served(slot), fires, now);
        let [armed, at] = &TAKEN[slot];
        armed.store(fires, Ordering::Relaxed);
        at.store(taken, Ordering::Relaxed);
        EVENT[slot].store(u64::MAX, Ordering::Release);
        // Noyau d'essai : ce cœur perd une fois sa minuterie.
        #[cfg(feature = "selftest-timer-faults")]
        let lost = slot == 2 && n == 100 && ticked;
        #[cfg(not(feature = "selftest-timer-faults"))]
        let lost = false;
        #[cfg(feature = "selftest-timer-faults")]
        if lost {
            println!("timer: cpu {slot} loses its timer once (test)");
        }
        if !lost {
            program(NEXT_TICK[slot].load(Ordering::Relaxed));
        }
    }
    if ticked {
        UNANSWERED[slot].store(0, Ordering::Relaxed);
    }
    apic::end_of_interrupt();
    // Noyau d'essai : ce cœur reste sourd une demi-seconde, une fois.
    #[cfg(feature = "selftest-timer-faults")]
    if slot == 3 && n == 200 && ticked {
        while cpu::rdtsc() - now < 50 * TICK_CYCLES.load(Ordering::Relaxed) {
            crate::smp::poll_alone();
            core::hint::spin_loop();
        }
    }
    // Noyau d'essai : ce cœur se fige en tenant le verrou du noyau ; les
    // autres l'attendent, interruptions masquées.
    #[cfg(feature = "selftest-trial-frozen")]
    if slot == 1 && n == 200 && ticked {
        let _held = crate::objects::KERNEL.lock();
        println!("trial: cpu 1 frozen, holding the kernel lock");
        loop {
            core::hint::spin_loop();
        }
    }
    // Démarrage de diagnostic : dix secondes après le repos, redémarrage.
    if ticked && slot == 0 {
        crate::diagnostic::on_tick(n);
    }
    ticked
}

/// Battements servis par le cœur `slot`.
pub fn ticks_of(slot: usize) -> u64 {
    TICKS[slot].load(Ordering::SeqCst)
}

/// Battements servis depuis le dernier armement.
pub fn ticks() -> u64 {
    TICKS[crate::entry::current_cpu()].load(Ordering::SeqCst)
}

/// Fréquence du TSC, d'après la mesure du chargeur (`BootInfo::tsc_hz`)
/// et `CPUID` (`BootInfo::cpuid_tsc_hz`) : la mesure est la base de temps,
/// `CPUID` n'est retenu que d'accord avec elle
/// (`basalte_tsc::choose_tsc_hz`) ; panique si la mesure est absente ou
/// invraisemblable.
pub fn tsc_frequency(boot_info: &BootInfo) -> TscFrequency {
    choose_tsc_hz(boot_info.tsc_hz, boot_info.cpuid_tsc_hz).unwrap_or_else(|e| panic!("timer: {e}"))
}

/// Lecture du compte courant encadrée par deux lectures du TSC.
fn reading() -> Reading {
    let tsc_before = cpu::rdtsc();
    let count = apic::read(reg::CURRENT_COUNT);
    let tsc_after = cpu::rdtsc();
    Reading {
        tsc_before,
        count,
        tsc_after,
    }
}

/// Décomptes par seconde de la minuterie (diviseur 16), mesurés contre le
/// TSC : `CALIBRATION_SAMPLES` fenêtres de `CALIBRATION_US`, minuterie en
/// mode « une fois », masquée, partie du plus grand compte ; la fenêtre la
/// mieux encadrée est retenue. Panique si le compte ne décroît pas.
pub fn calibrate(tsc_hz: u64) -> u64 {
    apic::write(reg::DIVIDE_CONFIG, DIVIDE_BY_16);
    apic::write(reg::LVT_TIMER, lvt_timer_one_shot_masked(TIMER_VECTOR));
    let window = tsc_cycles(tsc_hz, CALIBRATION_US);
    let mut samples = [CalibrationSample {
        start: reading(),
        end: reading(),
    }; CALIBRATION_SAMPLES];
    for sample in &mut samples {
        apic::write(reg::INITIAL_COUNT, u32::MAX);
        let start = reading();
        while cpu::rdtsc().wrapping_sub(start.tsc_after) < window {
            core::hint::spin_loop();
        }
        *sample = CalibrationSample {
            start,
            end: reading(),
        };
    }
    // Compte initial nul : minuterie arrêtée (SDM vol. 3A, 13.5.4).
    apic::write(reg::INITIAL_COUNT, 0);
    timer_hz(&samples, tsc_hz).unwrap_or_else(|| panic!("timer: calibration failed"))
}

/// Compte initial d'un battement à `hz` (`TICK_HZ`, ou `CHECK_HZ` pour le
/// contrôle) pour une minuterie de `timer_hz` décomptes par seconde ;
/// panique s'il ne tient pas sur 32 bits ou est nul.
pub fn tick_count(timer_hz: u64, hz: u64) -> u32 {
    initial_count(timer_hz, hz)
        .unwrap_or_else(|| panic!("timer: no tick count for {timer_hz} Hz at {hz} Hz"))
}

/// La minuterie de l'APIC local vue par le contrôle des battements.
struct ApicTimer {
    /// Scénario `tick-stolen` : cycles du TSC par milliseconde, et TSC du
    /// dernier retour du processeur.
    #[cfg(feature = "selftest-tick-stolen")]
    stolen: (u64, u64),
}

impl ApicTimer {
    fn new(tsc_hz: u64) -> Self {
        let _ = tsc_hz;
        Self {
            #[cfg(feature = "selftest-tick-stolen")]
            stolen: (tsc_hz / 1000, cpu::rdtsc()),
        }
    }

    /// Scénario `tick-stolen` : un hôte qui ne laisse à la machine que
    /// 3 ms sur 12. Pendant les 9 ms d'absence les interruptions restent
    /// masquées : les battements échus n'en font qu'un, servi au retour,
    /// comme pour une machine virtuelle privée du processeur.
    #[cfg(feature = "selftest-tick-stolen")]
    fn steal(&mut self) {
        let (ms, resumed) = self.stolen;
        if cpu::rdtsc().wrapping_sub(resumed) >= 3 * ms {
            let gone = cpu::rdtsc();
            while cpu::rdtsc().wrapping_sub(gone) < 9 * ms {
                core::hint::spin_loop();
            }
            self.stolen.1 = cpu::rdtsc();
        }
    }
}

impl TickTimer for ApicTimer {
    fn prepare(&mut self) {
        apic::write(reg::INITIAL_COUNT, 0);
        cpu::serve_pending_interrupts();
        TICKS[0].store(0, Ordering::SeqCst);
        WATCHED_TSC.store(0, Ordering::SeqCst);
        WATCHED_TICK.store(CHECKED_TICKS, Ordering::SeqCst);
        let lvt = lvt_timer_periodic(TIMER_VECTOR);
        // Scénario `no-tick` : entrée masquée, aucun battement livré.
        #[cfg(feature = "selftest-no-tick")]
        let lvt = lvt | basalte_apic::LVT_MASKED;
        apic::write(reg::LVT_TIMER, lvt);
    }

    fn rdtsc(&mut self) -> u64 {
        cpu::rdtsc()
    }

    fn start(&mut self, count: u32) {
        apic::write(reg::INITIAL_COUNT, count);
    }

    fn poll(&mut self) -> TickWait {
        // Pas de `hlt` : si aucun battement ne vient, rien ne réveillerait
        // le processeur pour constater que le délai est passé.
        #[cfg(feature = "selftest-tick-stolen")]
        self.steal();
        cpu::serve_pending_interrupts();
        let served = ticks();
        if served < CHECKED_TICKS {
            TickWait::Served(served)
        } else {
            TickWait::Last(WATCHED_TSC.load(Ordering::SeqCst))
        }
    }
}

/// Contrôle de démarrage : la minuterie, armée au compte `count` (celui
/// de `CHECK_HZ`), bat `CHECKED_TICKS` fois en `MIN_CHECKED_US` à
/// `MAX_CHECKED_US` µs du TSC (règle des fenêtres :
/// `basalte_apic::check_ticks`) et le dit par sa ligne `timer:` ; un hôte
/// chargé qui fait perdre des battements est dit aussi, sans panique.
/// Les battements sont attendus en boucle active, interruptions permises
/// une instruction à la fois, et l'attente est bornée par le TSC : une
/// minuterie muette finit en panique lisible au bout de
/// `TICK_DEADLINE_US`, jamais en gel. La minuterie reste périodique, à
/// mettre en service par [`arm`].
pub fn check(count: u32, tsc_hz: u64) {
    match check_ticks(&mut ApicTimer::new(tsc_hz), count, tsc_hz) {
        TickVerdict::Ok(us) => println!("timer: {CHECKED_TICKS} ticks at {CHECK_HZ} Hz in {us} us"),
        // Hôte chargé : la minuterie bat à son rythme, des battements se
        // perdent. Ce n'est pas une minuterie fausse ; on le dit.
        TickVerdict::Loaded { us, gap_us } => println!(
            "timer: {CHECKED_TICKS} ticks at {CHECK_HZ} Hz in {us} us at best in {TICK_CHECK_ATTEMPTS} windows, ticks lost to a busy host (shortest gap {gap_us} us)"
        ),
        TickVerdict::TooFast(us) | TickVerdict::TooSlow(us) => panic!(
            "timer: {CHECKED_TICKS} ticks at {CHECK_HZ} Hz took {us} us at best in {TICK_CHECK_ATTEMPTS} windows (expected {MIN_CHECKED_US} to {MAX_CHECKED_US})"
        ),
        TickVerdict::NoTick { us, served } => panic!(
            "timer: no tick after {us} us ({served} of {CHECKED_TICKS} served at {CHECK_HZ} Hz)"
        ),
    }
}

/// Attente au plus longue d'une interruption pendant [`one_shot_works`] :
/// 200 ms, deux cents fois la durée armée.
const TRIAL_US: u64 = 200_000;

/// La minuterie « une fois » du cœur courant part-elle ? Deux départs de
/// 1 ms, chacun attendu en boucle active (jamais `hlt` : muette, elle ne
/// réveillerait personne) et borné par le TSC ; une interruption très en
/// avance est refusée aussi, un retard ne l'est pas (hôte chargé). Une
/// minuterie qui manque l'essai est laissée au mode périodique.
fn one_shot_works(slot: usize) -> bool {
    let tick = TICK_CYCLES.load(Ordering::Relaxed);
    let (wait, patience) = (tick / 10, tick / 10 * (TRIAL_US / 1000));
    let lvt = lvt_timer_one_shot(TIMER_VECTOR);
    #[cfg(feature = "selftest-timer-faults")]
    let lvt = if slot == 1 {
        lvt | basalte_apic::LVT_MASKED
    } else {
        lvt
    };
    apic::write(reg::LVT_TIMER, lvt);
    for _ in 0..2 {
        let (before, start) = (interrupts_of(slot), cpu::rdtsc());
        program(start + wait);
        while interrupts_of(slot) == before {
            if cpu::rdtsc().saturating_sub(start) > patience {
                return false;
            }
            crate::smp::poll_alone();
            cpu::serve_pending_interrupts();
            core::hint::spin_loop();
        }
        if cpu::rdtsc().saturating_sub(start) < wait - wait / 8 {
            return false;
        }
    }
    true
}

/// Le TSC garde sa fréquence, quoi que fasse le cœur.
pub fn invariant_tsc() -> bool {
    basalte_tsc::invariant_tsc_with_cpuid(|leaf| {
        let r = cpu::cpuid(leaf);
        [r.eax, r.ebx, r.ecx, r.edx]
    })
}

/// Mode que permet le cœur courant.
fn choose(slot: usize) -> u32 {
    if !basalte_apic::always_running(|leaf| cpu::cpuid(leaf).eax) {
        return NO_ARAT;
    }
    if !invariant_tsc() {
        NO_INVARIANT_TSC
    } else if one_shot_works(slot) {
        FINE
    } else {
        NOT_PROVED
    }
}

/// Met la minuterie du cœur courant en service, interruptions masquées :
/// « une fois », armée à son premier battement, si le cœur le permet ;
/// sinon périodique, comme jusqu'en 0.38.1.
fn start(slot: usize) {
    apic::write(reg::DIVIDE_CONFIG, DIVIDE_BY_16);
    let mode = choose(slot);
    if mode == FINE {
        let first = cpu::rdtsc() + TICK_CYCLES.load(Ordering::Relaxed);
        NEXT_TICK[slot].store(first, Ordering::Relaxed);
        MODE[slot].store(mode, Ordering::Release);
        program(first);
    } else {
        apic::write(reg::INITIAL_COUNT, 0);
        apic::write(reg::LVT_TIMER, lvt_timer_periodic(TIMER_VECTOR));
        MODE[slot].store(mode, Ordering::Release);
        apic::write(reg::INITIAL_COUNT, TICK_COUNT.load(Ordering::Relaxed));
    }
}

/// Un autre cœur, à la cadence du cœur de démarrage ([`arm`]).
pub fn arm_secondary() {
    start(crate::entry::current_cpu());
}

/// Met la minuterie en service après le contrôle : arrêtée, battement en
/// attente servi, plus aucun battement guetté, puis [`start`], un battement
/// valant `count` décomptes (celui de `TICK_HZ`) et la part du TSC qui y
/// répond.
pub fn arm(count: u32, tsc_hz: u64) {
    apic::write(reg::INITIAL_COUNT, 0);
    cpu::serve_pending_interrupts();
    WATCHED_TICK.store(0, Ordering::SeqCst);
    TICK_COUNT.store(count, Ordering::Relaxed);
    TICK_CYCLES.store(tsc_hz / TICK_HZ, Ordering::Relaxed);
    start(0);
}

/// Dit, en une ligne, si les cœurs `online` servent les échéances fines, et
/// sinon pourquoi. Attend leur choix, deux secondes au plus : chacun le
/// fait en moins de deux fois [`TRIAL_US`].
pub fn report(online: u64) {
    let end = cpu::rdtsc() + 200 * TICK_CYCLES.load(Ordering::Relaxed);
    let on = |mode: u32| {
        (0..basalte_smp::MAX_CPUS)
            .filter(|&c| online & (1 << c) != 0 && MODE[c].load(Ordering::Acquire) == mode)
            .count()
    };
    while on(CHECKING) != 0 && cpu::rdtsc() < end {
        crate::smp::poll();
        core::hint::spin_loop();
    }
    let cpus = online.count_ones() as usize;
    if on(FINE) == cpus {
        println!("timer: fine deadlines: yes");
    } else {
        println!(
            "timer: fine deadlines: no on {} of {cpus} cpus (no ARAT: {}, TSC not invariant: {}, one-shot timer not proved: {}, still checking: {})",
            cpus - on(FINE),
            on(NO_ARAT),
            on(NO_INVARIANT_TSC),
            on(NOT_PROVED),
            on(CHECKING)
        );
    }
}
