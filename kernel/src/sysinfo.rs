//! Faits de la machine figés au démarrage, rendus par `system_info` (77) à
//! tout processus, sans capacité : rien qui varie dans le temps, aucune
//! adresse.

use core::sync::atomic::{AtomicU64, Ordering};

static USABLE_BYTES: AtomicU64 = AtomicU64::new(0);
static RAM_BYTES: AtomicU64 = AtomicU64::new(0);

/// Inscrit la mémoire lue dans la carte du chargeur ; une fois, avant le
/// premier processus.
pub fn set_memory(usable: u64, ram: u64) {
    USABLE_BYTES.store(usable, Ordering::Relaxed);
    RAM_BYTES.store(ram, Ordering::Relaxed);
}

/// (octets utilisables, octets de mémoire vive de la carte).
pub fn memory() -> (u64, u64) {
    (
        USABLE_BYTES.load(Ordering::Relaxed),
        RAM_BYTES.load(Ordering::Relaxed),
    )
}
