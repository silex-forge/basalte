//! Minuterie de l'APIC local : étalonnage par le TSC, battement périodique
//! à `TICK_HZ`, contrôle de démarrage de ses battements.
//!
//! Le gestionnaire ([`tick`]) respecte la règle des gestionnaires : il ne
//! touche que des atomiques et le registre de fin d'interruption de l'APIC
//! (`apic::end_of_interrupt`, sans verrou : le mode est un atomique fixé
//! avant le premier battement) ; il n'alloue rien, ne prend aucun verrou
//! et n'attend rien.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_apic::{
    CALIBRATION_SAMPLES, CALIBRATION_US, CHECK_HZ, CHECKED_TICKS, CalibrationSample, DIVIDE_BY_16,
    MAX_CHECKED_US, MIN_CHECKED_US, Reading, TICK_CHECK_ATTEMPTS, TickTimer, TickVerdict, TickWait,
    check_ticks, initial_count, lvt_timer_one_shot_masked, lvt_timer_periodic, reg, timer_hz,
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

/// Gestionnaire du vecteur de la minuterie : compte le battement (et ce
/// qu'il a interrompu : un processus si `from_user`, sinon le repos ou le
/// noyau), relève le TSC s'il est guetté, signale la fin de
/// l'interruption.
pub fn tick(from_user: bool) {
    let slot = crate::entry::current_cpu();
    let class = if from_user {
        1
    } else if IDLING[slot].load(Ordering::Relaxed) {
        0
    } else {
        2
    };
    CLASS_TICKS[slot][class].fetch_add(1, Ordering::Relaxed);
    let n = TICKS[slot].fetch_add(1, Ordering::SeqCst) + 1;
    if slot == 0 && n == WATCHED_TICK.load(Ordering::SeqCst) {
        WATCHED_TSC.store(cpu::rdtsc(), Ordering::SeqCst);
    }
    apic::end_of_interrupt();
    // Démarrage de diagnostic : dix secondes après le repos, redémarrage.
    if slot == 0 {
        crate::diagnostic::on_tick(n);
    }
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
/// `TICK_DEADLINE_US`, jamais en gel. La minuterie reste armée, à réarmer
/// au compte du battement ([`arm`]).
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

/// Même diviseur et même compte que le cœur de démarrage.
pub fn arm_secondary(count: u32) {
    apic::write(reg::DIVIDE_CONFIG, DIVIDE_BY_16);
    apic::write(reg::LVT_TIMER, lvt_timer_periodic(TIMER_VECTOR));
    apic::write(reg::INITIAL_COUNT, count);
}

/// Réarme la minuterie périodique au compte `count` (celui de `TICK_HZ`),
/// après le contrôle : arrêtée, battement en attente servi, plus aucun
/// battement guetté, puis repartie.
pub fn arm(count: u32) {
    apic::write(reg::INITIAL_COUNT, 0);
    cpu::serve_pending_interrupts();
    WATCHED_TICK.store(0, Ordering::SeqCst);
    apic::write(reg::INITIAL_COUNT, count);
}
