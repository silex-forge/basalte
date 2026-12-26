//! Heure UTC (jalon 1.5 ; 0.20.0, demande K4) : le noyau n'en garde qu'un
//! mot, l'origine UTC — l'heure murale, en ns depuis 1970, quand
//! l'horloge monotone valait 0. Elle vient au démarrage des secondes Unix
//! et du TSC du même instant que lit le chargeur (`GetTime`, la RTC, juste
//! avant la sortie des services de démarrage), puis de `clock_set`, que
//! seul un service qui tient la capacité de l'heure appelle. Base de
//! `clock_now(Utc)` et du mot `CLOCK_UTC_BASE` de la page de l'horloge.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_boot_info::BootInfo;
use basalte_sched::TscScale;

use crate::println;

/// Heure lue par le chargeur : (ns depuis 1970, TSC du même instant).
static BOOT_UTC: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static VALID: AtomicBool = AtomicBool::new(false);
/// Origine UTC, valide si `VALID` (posée par [`set_base`] ou [`set_utc_base`]).
static UTC_BASE: AtomicU64 = AtomicU64::new(0);

/// Garde l'heure transmise ; ligne `time: utc <secondes>` ou `time: utc
/// absent`. L'origine est calculée par [`set_base`], quand la fréquence
/// du TSC est connue.
pub fn init(boot_info: &BootInfo) {
    if boot_info.has_utc() && boot_info.utc_nanos < 1_000_000_000 {
        let ns = boot_info
            .utc_seconds
            .saturating_mul(1_000_000_000)
            .saturating_add(boot_info.utc_nanos);
        BOOT_UTC[0].store(ns, Ordering::Relaxed);
        BOOT_UTC[1].store(boot_info.utc_tsc, Ordering::Relaxed);
        VALID.store(true, Ordering::Relaxed);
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
    // Origine UTC : l'heure du chargeur, plus ce qui s'est écoulé jusqu'à
    // l'entrée du noyau (origine de l'horloge monotone).
    let (ns, tsc) = (
        BOOT_UTC[0].load(Ordering::Relaxed),
        BOOT_UTC[1].load(Ordering::Relaxed),
    );
    UTC_BASE.store(
        basalte_sched::utc_ns(ns, tsc, start_tsc, tsc_hz),
        Ordering::Release,
    );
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
    ns_at(crate::cpu::rdtsc())
}

/// La même horloge à l'instant `tsc` : qui a besoin des deux n'en lit qu'un.
/// Deux lectures sont deux instants, entre lesquels l'hôte ou le
/// micrologiciel peut retenir le cœur (0.39.0).
pub fn ns_at(tsc: u64) -> u64 {
    scale().ns(tsc.saturating_sub(START_TSC.load(Ordering::Relaxed)))
}

/// Origine UTC publiée (ns depuis 1970 à l'instant 0 de l'horloge
/// monotone) ; `None` sans heure.
pub fn utc_base() -> Option<u64> {
    VALID
        .load(Ordering::Acquire)
        .then(|| UTC_BASE.load(Ordering::Acquire))
}

/// `clock_set` (0.20.0) : la nouvelle origine, déjà publiée dans la page
/// par `basalte-cap`.
pub fn set_utc_base(base: u64) {
    UTC_BASE.store(base, Ordering::Release);
    VALID.store(true, Ordering::Release);
}

/// Heure UTC en nanosecondes depuis 1970 ; `None` sans heure.
pub fn utc_ns() -> Option<u64> {
    utc_base().map(|base| base.saturating_add(monotonic_ns()))
}
