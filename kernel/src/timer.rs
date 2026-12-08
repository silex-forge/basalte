//! Minuterie de l'APIC local : étalonnage par le TSC, battement périodique
//! à `TICK_HZ`, contrôle de démarrage de ses battements.
//!
//! Le gestionnaire ([`tick`]) respecte la règle des gestionnaires : il ne
//! touche que des atomiques et le registre de fin d'interruption de l'APIC
//! (`apic::end_of_interrupt`, sans verrou : le mode est un atomique fixé
//! avant le premier battement) ; il n'alloue rien, ne prend aucun verrou
//! et n'attend rien.

use core::sync::atomic::{AtomicU64, Ordering};

use silex_apic::{
    CALIBRATION_SAMPLES, CALIBRATION_US, CHECKED_TICKS, CalibrationSample, DIVIDE_BY_16,
    MAX_CHECKED_MS, MIN_CHECKED_MS, Reading, TICK_CHECK_ATTEMPTS, TICK_HZ, TickVerdict,
    initial_count, judge_ticks, lvt_timer_one_shot_masked, lvt_timer_periodic, reg, timer_hz,
};
use silex_boot_info::BootInfo;
use silex_trap::TIMER_VECTOR;
use silex_tsc::{tsc_cycles, tsc_hz_with_cpuid};

use crate::{apic, cpu};

/// Battements servis depuis le dernier armement.
static TICKS: AtomicU64 = AtomicU64::new(0);
/// Numéro du battement dont le TSC est relevé (0 : aucun).
static WATCHED_TICK: AtomicU64 = AtomicU64::new(0);
/// TSC lu par le gestionnaire au battement [`WATCHED_TICK`].
static WATCHED_TSC: AtomicU64 = AtomicU64::new(0);

/// Gestionnaire du vecteur de la minuterie : compte le battement, relève
/// le TSC s'il est guetté, signale la fin de l'interruption.
pub fn tick() {
    let n = TICKS.fetch_add(1, Ordering::SeqCst) + 1;
    if n == WATCHED_TICK.load(Ordering::SeqCst) {
        WATCHED_TSC.store(cpu::rdtsc(), Ordering::SeqCst);
    }
    apic::end_of_interrupt();
}

/// Battements servis depuis le dernier armement.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::SeqCst)
}

/// Fréquence du TSC : `CPUID` d'abord (feuilles 0x15, 0x16), sinon la
/// mesure du chargeur (`BootInfo::tsc_hz`) ; panique si aucune ne la donne.
pub fn tsc_hz(boot_info: &BootInfo) -> u64 {
    let cpuid = |leaf| {
        let r = cpu::cpuid(leaf);
        [r.eax, r.ebx, r.ecx, r.edx]
    };
    match tsc_hz_with_cpuid(cpuid) {
        Some((hz, _)) => hz,
        None if boot_info.tsc_hz != 0 => boot_info.tsc_hz,
        None => panic!("timer: TSC frequency unknown"),
    }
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

/// Compte initial du battement à `TICK_HZ` pour une minuterie de
/// `timer_hz` décomptes par seconde ; panique s'il ne tient pas sur
/// 32 bits ou est nul.
pub fn tick_count(timer_hz: u64) -> u32 {
    initial_count(timer_hz, TICK_HZ)
        .unwrap_or_else(|| panic!("timer: no tick count for {timer_hz} Hz"))
}

/// Arrête la minuterie, sert le battement qui attendait peut-être, remet
/// le compte à zéro, guette le battement `CHECKED_TICKS` puis arme la
/// minuterie, périodique, au compte `count` ; rend le TSC de l'armement.
fn arm(count: u32) -> u64 {
    apic::write(reg::INITIAL_COUNT, 0);
    cpu::serve_pending_interrupts();
    TICKS.store(0, Ordering::SeqCst);
    WATCHED_TSC.store(0, Ordering::SeqCst);
    WATCHED_TICK.store(CHECKED_TICKS, Ordering::SeqCst);
    apic::write(reg::LVT_TIMER, lvt_timer_periodic(TIMER_VECTOR));
    // L'écriture du compte initial démarre la minuterie ; le TSC est lu
    // après, si bien que la durée mesurée ne peut que sous-estimer.
    apic::write(reg::INITIAL_COUNT, count);
    cpu::rdtsc()
}

/// Contrôle de démarrage : la minuterie, armée au compte `count`, bat
/// `CHECKED_TICKS` fois en `MIN_CHECKED_MS` à `MAX_CHECKED_MS` ms du TSC.
/// Les battements sont attendus interruptions permises dans `hlt`
/// seulement. Une fenêtre trop lente est mesurée de nouveau (battements
/// perdus quand la machine virtuelle n'avait pas le processeur), jusqu'à
/// `TICK_CHECK_ATTEMPTS` fois ; une fenêtre trop rapide est une panique
/// immédiate. La minuterie reste armée.
pub fn check(count: u32, tsc_hz: u64) {
    let mut verdict = TickVerdict::TooSlow(0);
    for _ in 0..TICK_CHECK_ATTEMPTS {
        let armed = arm(count);
        while ticks() < CHECKED_TICKS {
            cpu::wait_for_interrupt();
        }
        let elapsed = WATCHED_TSC.load(Ordering::SeqCst).wrapping_sub(armed);
        verdict = judge_ticks(elapsed, tsc_hz);
        if !verdict.worth_retrying() {
            break;
        }
    }
    match verdict {
        TickVerdict::Ok(_) => {}
        TickVerdict::TooFast(ms) => panic!(
            "timer: {CHECKED_TICKS} ticks took {ms} ms (expected {MIN_CHECKED_MS} to {MAX_CHECKED_MS})"
        ),
        TickVerdict::TooSlow(ms) => panic!(
            "timer: {CHECKED_TICKS} ticks took {ms} ms in each of {TICK_CHECK_ATTEMPTS} windows (expected {MIN_CHECKED_MS} to {MAX_CHECKED_MS})"
        ),
    }
}
