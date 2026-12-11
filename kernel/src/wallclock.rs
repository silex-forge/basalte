//! Heure UTC du démarrage (jalon 1.5) : secondes Unix et TSC du même
//! instant, lus par le chargeur (`GetTime` juste avant la sortie des
//! services de démarrage). Base de `clock_now(Utc)`.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_boot_info::BootInfo;
use basalte_sched::TscScale;

use crate::println;

static VALID: AtomicBool = AtomicBool::new(false);
static SECONDS: AtomicU64 = AtomicU64::new(0);
static NANOS: AtomicU64 = AtomicU64::new(0);
static TSC: AtomicU64 = AtomicU64::new(0);

/// Garde l'heure transmise ; ligne `time: utc <secondes>` ou `time: utc
/// absent`.
pub fn init(boot_info: &BootInfo) {
    if boot_info.has_utc() && boot_info.utc_nanos < 1_000_000_000 {
        SECONDS.store(boot_info.utc_seconds, Ordering::Relaxed);
        NANOS.store(boot_info.utc_nanos, Ordering::Relaxed);
        TSC.store(boot_info.utc_tsc, Ordering::Relaxed);
        VALID.store(true, Ordering::Release);
        println!("time: utc {}", boot_info.utc_seconds);
    } else {
        println!("time: utc absent");
    }
}

/// TSC à l'entrée du noyau et fréquence : base de `clock_now(Monotonic)`.
static START_TSC: AtomicU64 = AtomicU64::new(0);
static TSC_HZ: AtomicU64 = AtomicU64::new(0);
/// Conversion des cycles en ns à cette fréquence, précalculée
/// (`TscScale::parts`) : la lecture de l'horloge, sur le chemin de chaque
/// appel, ne divise pas (partie C du jalon 1.6).
static SCALE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Pose la base du temps monotone : TSC à l'entrée du noyau, fréquence.
pub fn set_base(start_tsc: u64, tsc_hz: u64) {
    START_TSC.store(start_tsc, Ordering::Relaxed);
    TSC_HZ.store(tsc_hz, Ordering::Relaxed);
    for (word, part) in SCALE.iter().zip(TscScale::new(tsc_hz).parts()) {
        word.store(part, Ordering::Relaxed);
    }
}

/// Conversion des cycles du TSC en ns posée par [`set_base`] (toujours 0
/// avant) : exactement `basalte_sched::elapsed_ns`, sans division.
pub fn scale() -> TscScale {
    TscScale::from_parts(SCALE.each_ref().map(|w| w.load(Ordering::Relaxed)))
}

/// Fréquence du TSC posée par [`set_base`] (0 avant).
pub fn tsc_hz() -> u64 {
    TSC_HZ.load(Ordering::Relaxed)
}

/// Nanosecondes depuis l'entrée du noyau.
pub fn monotonic_ns() -> u64 {
    let start = START_TSC.load(Ordering::Relaxed);
    scale().ns(crate::cpu::rdtsc().saturating_sub(start))
}

/// Heure UTC en nanosecondes depuis 1970 ; `None` sans heure transmise.
pub fn utc_ns() -> Option<u64> {
    if !VALID.load(Ordering::Acquire) {
        return None;
    }
    let at = SECONDS
        .load(Ordering::Relaxed)
        .saturating_mul(1_000_000_000)
        .saturating_add(NANOS.load(Ordering::Relaxed));
    Some(basalte_sched::utc_ns(
        at,
        TSC.load(Ordering::Relaxed),
        crate::cpu::rdtsc(),
        TSC_HZ.load(Ordering::Relaxed),
    ))
}
