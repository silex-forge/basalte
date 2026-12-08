//! Heure UTC du démarrage (jalon 1.5) : secondes Unix et TSC du même
//! instant, lus par le chargeur (`GetTime` juste avant la sortie des
//! services de démarrage). Base de `clock_now(Utc)`.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use silex_boot_info::BootInfo;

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
