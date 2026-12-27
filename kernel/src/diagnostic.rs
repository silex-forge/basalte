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
//!
//! **Échéance d'essai** (0.42.0, construction `trial-deadline`, jamais
//! livrée) : la machine redémarre de même [`TRIAL_SECONDS`] après la mise en
//! route de la minuterie, et aussitôt après une panique ou la fin d'`init`.
//! Rien ne repousse l'échéance. Tout cœur la regarde ([`check_trial`]) à
//! chaque interruption de sa minuterie et à chaque tour d'attente d'un verrou
//! ou d'une invalidation : un seul cœur qui bat, ou qui attend un cœur figé,
//! suffit. Elle ne prend aucun verrou. Hors d'atteinte : un blocage avant la
//! minuterie, ou tous les cœurs figés à la fois hors de ces attentes, dont le
//! cas le plus probable : une panique, qui arrête les autres cœurs, et dont
//! le cœur se bloque avant de redémarrer.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_apic::TICK_HZ;

use crate::{bootraw, console, cpu, power, println, timer};

/// Secondes entre le repos et le redémarrage.
pub const REST_SECONDS: u64 = 10;

/// Le contrat validé demande un démarrage de diagnostic.
static ENABLED: AtomicBool = AtomicBool::new(false);
/// Battement auquel redémarrer ; nul tant que le noyau ne s'est pas reposé.
static REBOOT_AT: AtomicU64 = AtomicU64::new(0);

/// Construction d'essai à échéance.
pub const TRIAL: bool = cfg!(feature = "trial-deadline");
/// Secondes entre la mise en route de la minuterie et le redémarrage.
const TRIAL_SECONDS: u64 = if cfg!(feature = "selftest-trial-short") {
    8
} else {
    240
};
/// Instant du TSC auquel l'échéance a été posée, et sa durée en cycles :
/// nulle tant qu'elle ne l'est pas.
static TRIAL_FROM: AtomicU64 = AtomicU64::new(0);
static TRIAL_CYCLES: AtomicU64 = AtomicU64::new(0);
/// Battements déjà comptés à l'armement (ceux du contrôle de la minuterie, à
/// une autre fréquence) : hors du décompte.
static TRIAL_TICKS_BEFORE: AtomicU64 = AtomicU64::new(0);
/// La raison du redémarrage a été dite, ou essayée, par un cœur.
static TRIAL_SAID: AtomicBool = AtomicBool::new(false);

/// La minuterie bat : pose l'échéance d'essai et le dit. Rien dans un noyau
/// ordinaire.
pub fn arm_trial(tsc_hz: u64) {
    if TRIAL {
        TRIAL_FROM.store(cpu::rdtsc(), Ordering::Relaxed);
        TRIAL_TICKS_BEFORE.store(timer::ticks(), Ordering::Relaxed);
        TRIAL_CYCLES.store(TRIAL_SECONDS * tsc_hz, Ordering::Release);
        println!(
            "diagnostic: trial deadline {TRIAL_SECONDS} s, warm reboot then, whatever runs, or at once after a panic"
        );
        if !timer::invariant_tsc() {
            println!(
                "diagnostic: TSC not invariant, trial deadline also counted in ticks, late if every core freezes"
            );
        }
    }
}

/// Redémarre si l'échéance d'essai est passée. Sans verrou ni attente.
/// `waiting` : ce cœur attend un autre cœur (verrou, acquittement). Deux horloges,
/// la première arrivée : le TSC, et les battements servis par ce cœur (tirés
/// de l'APIC là où le TSC peut ralentir).
#[inline]
pub fn check_trial(waiting: bool) {
    if TRIAL {
        let cycles = TRIAL_CYCLES.load(Ordering::Acquire);
        if cycles != 0
            && (basalte_tsc::elapsed(TRIAL_FROM.load(Ordering::Relaxed), cpu::rdtsc(), cycles)
                || timer::ticks().saturating_sub(TRIAL_TICKS_BEFORE.load(Ordering::Relaxed))
                    >= TRIAL_SECONDS * TICK_HZ)
        {
            trial_reboot(if waiting {
                "trial deadline reached while waiting for a core"
            } else {
                "trial deadline reached"
            });
        }
    }
}

/// Tours laissés à la ligne d'un autre cœur (quelques millisecondes au
/// moins), avant de redémarrer sans plus l'attendre.
const TRIAL_LINE_SPINS: u32 = 5_000_000;

/// Fin d'un essai : dit `why` si la console est libre, puis redémarre. Deux
/// cœurs peuvent y être à la fois : chaque écriture demande la même chose.
pub fn trial_reboot(why: &str) -> ! {
    cpu::disable_interrupts();
    if !TRIAL_SAID.swap(true, Ordering::Relaxed) {
        console::try_print(format_args!("diagnostic: {why}, warm reboot\n"));
    } else {
        // Un autre cœur la dit : le temps qu'il finisse, borné.
        for _ in 0..TRIAL_LINE_SPINS {
            core::hint::spin_loop();
        }
    }
    reset();
    power::triple_fault()
}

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
    if TRIAL || ENABLED.load(Ordering::Relaxed) || bootraw::is_diagnostic() {
        console::panic_print(format_args!("diagnostic: warm reboot after a panic\n"));
        warm_reboot();
    }
}

/// Après une panique qui ne peut plus rien écrire (troisième panique
/// imbriquée) : en diagnostic, redémarre sans un mot — le journal
/// préservé porte ce qui a pu être écrit ; sinon arrête la machine.
pub fn after_silent_panic() -> ! {
    if TRIAL || ENABLED.load(Ordering::Relaxed) || bootraw::is_diagnostic() {
        reset();
        // Pas par `exit_qemu`, qui écrirait d'abord dans une console
        // abandonnée.
        if TRIAL {
            power::triple_fault();
        }
    }
    crate::exit::exit_qemu(crate::exit::ExitCode::Failure)
}

/// Redémarre à chaud, au mieux ; ne revient pas.
fn warm_reboot() -> ! {
    reset();
    if TRIAL {
        power::triple_fault();
    }
    console::panic_print(format_args!("diagnostic: the machine did not reboot\n"));
    crate::exit::halt()
}

/// Les deux moyens de réinitialisation, l'un après l'autre (`power`) :
/// à chaud par le port `0xCF9` d'abord, pour garder la mémoire vive, puis
/// par le registre de la FADT ; revient si aucun n'a pris.
fn reset() {
    if cfg!(feature = "selftest-panic-nested") {
        return;
    }
    power::port_reset();
    power::acpi_reset();
}
