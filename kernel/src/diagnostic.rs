//! Démarrage de diagnostic (bit `BOOT_INFO_DIAGNOSTIC` du contrat de
//! démarrage) : sur une machine sans clavier ni port série, le noyau
//! redémarre **à chaud** dix secondes après le repos, et aussitôt après
//! une panique, pour que le chargeur retrouve le journal préservé en
//! mémoire et l'écrive dans un fichier. Sans ce bit, jamais de
//! redémarrage automatique.
//!
//! Deux moyens, rien d'autre : le registre de contrôle de réinitialisation
//! du port `0xCF9` (réinitialisation à chaud, sans coupure
//! d'alimentation : la mémoire vive a les meilleures chances de survivre),
//! puis le registre de réinitialisation de la FADT s'il est dans l'espace
//! des ports. Aucun appel au micrologiciel. « Au mieux » : rien ne
//! garantit que la mémoire survive, ni que la machine redémarre.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_apic::TICK_HZ;

use crate::{bootraw, console, println, timer};

/// Secondes entre le repos et le redémarrage.
pub const REST_SECONDS: u64 = 10;

/// Le contrat validé demande un démarrage de diagnostic.
static ENABLED: AtomicBool = AtomicBool::new(false);
/// Battement auquel redémarrer ; nul tant que le noyau ne s'est pas reposé.
static REBOOT_AT: AtomicU64 = AtomicU64::new(0);

/// Prend le mode du contrat validé ; le dit s'il est demandé.
pub fn init(diagnostic: bool) {
    ENABLED.store(diagnostic, Ordering::Relaxed);
    if diagnostic {
        println!("diagnostic: on, warm reboot {REST_SECONDS} s after rest, at once after a panic");
    }
}

/// Le noyau vient d'annoncer le repos : en diagnostic, le redémarrage est
/// inscrit [`REST_SECONDS`] plus tard. Une seule fois.
pub fn rested() {
    if ENABLED.load(Ordering::Relaxed) {
        let _ = REBOOT_AT.compare_exchange(
            0,
            timer::ticks() + REST_SECONDS * TICK_HZ,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }
}

/// À chaque battement `ticks` (gestionnaire de la minuterie, interruption
/// acquittée) : redémarre si l'heure inscrite par [`rested`] est venue.
pub fn on_tick(ticks: u64) {
    let at = REBOOT_AT.load(Ordering::Relaxed);
    if at != 0 && ticks >= at {
        println!("diagnostic: warm reboot {REST_SECONDS} s after rest");
        warm_reboot();
    }
}

/// Après une panique écrite : en diagnostic, redémarre aussitôt. Une
/// panique survenue avant la validation du contrat le lit brut.
pub fn after_panic() {
    if ENABLED.load(Ordering::Relaxed) || bootraw::is_diagnostic() {
        console::panic_print(format_args!("diagnostic: warm reboot after a panic\n"));
        warm_reboot();
    }
}

/// Après une panique qui ne peut plus rien écrire (troisième panique
/// imbriquée) : en diagnostic, redémarre sans un mot — le journal
/// préservé porte ce qui a pu être écrit ; sinon arrête la machine.
pub fn after_silent_panic() -> ! {
    if ENABLED.load(Ordering::Relaxed) || bootraw::is_diagnostic() {
        reset();
    }
    crate::exit::exit_qemu(crate::exit::ExitCode::Failure)
}

/// Redémarre à chaud, au mieux ; ne revient pas.
fn warm_reboot() -> ! {
    reset();
    console::panic_print(format_args!("diagnostic: the machine did not reboot\n"));
    crate::exit::halt()
}

/// Les deux moyens de réinitialisation, l'un après l'autre (`power`) :
/// à chaud par le port `0xCF9` d'abord, pour garder la mémoire vive, puis
/// par le registre de la FADT ; revient si aucun n'a pris.
fn reset() {
    crate::power::port_reset();
    crate::power::acpi_reset();
}
