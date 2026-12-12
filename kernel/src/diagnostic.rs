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

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use basalte_acpi::ResetRegister;
use basalte_apic::TICK_HZ;
use basalte_uart16550::PortIo;

use crate::port::X86Ports;
use crate::{bootraw, console, println, timer};

/// Port du registre de contrôle de réinitialisation.
const RESET_CONTROL: u16 = 0xCF9;
/// Réinitialisation à chaud demandée (bit 1), pas encore déclenchée.
const WARM: u8 = 0x02;
/// Front montant du bit 2 : la réinitialisation part.
const WARM_NOW: u8 = 0x06;
/// Secondes entre le repos et le redémarrage.
pub const REST_SECONDS: u64 = 10;
/// Tours d'attente après chaque écriture, le temps que la machine
/// redémarre.
const SETTLE_SPINS: u32 = 50_000_000;

/// Le contrat validé demande un démarrage de diagnostic.
static ENABLED: AtomicBool = AtomicBool::new(false);
/// Registre de réinitialisation de la FADT : port << 8 | valeur, bit 31
/// levé s'il existe.
static ACPI_RESET: AtomicU32 = AtomicU32::new(0);
const ACPI_RESET_KNOWN: u32 = 1 << 31;
/// Battement auquel redémarrer ; nul tant que le noyau ne s'est pas reposé.
static REBOOT_AT: AtomicU64 = AtomicU64::new(0);

/// Prend le mode du contrat validé ; le dit s'il est demandé.
pub fn init(diagnostic: bool) {
    ENABLED.store(diagnostic, Ordering::Relaxed);
    if diagnostic {
        println!("diagnostic: on, warm reboot {REST_SECONDS} s after rest, at once after a panic");
    }
}

/// Garde le registre de réinitialisation décrit par la FADT.
pub fn set_acpi_reset(reset: Option<ResetRegister>) {
    if let Some(reset) = reset {
        ACPI_RESET.store(
            ACPI_RESET_KNOWN | u32::from(reset.port) << 8 | u32::from(reset.value),
            Ordering::Relaxed,
        );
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

/// Les deux moyens de réinitialisation, l'un après l'autre ; revient si
/// aucun n'a pris.
fn reset() {
    let mut ports = X86Ports;
    ports.write(RESET_CONTROL, WARM);
    ports.write(RESET_CONTROL, WARM_NOW);
    settle();
    let acpi = ACPI_RESET.load(Ordering::Relaxed);
    if acpi & ACPI_RESET_KNOWN != 0 {
        ports.write((acpi >> 8) as u16, acpi as u8);
        settle();
    }
}

/// Laisse à la machine le temps de redémarrer.
fn settle() {
    for _ in 0..SETTLE_SPINS {
        core::hint::spin_loop();
    }
}
