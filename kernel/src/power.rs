//! Arrêt et redémarrage de la machine (0.7.14), demandés par un service
//! qui en tient la capacité (`system_power`, `dispatch`) ; le redémarrage
//! de diagnostic (`diagnostic`) emploie les mêmes écritures.
//!
//! **Arrêt** : état S5 de l'ACPI, d'après la FADT et le paquet `\_S5` de
//! la DSDT (`basalte_acpi::power`, sans interpréteur AML). Le noyau passe
//! la machine en mode ACPI si elle n'y est pas (`SMI_CMD`), puis écrit le
//! type de sommeil et `SLP_EN` dans les blocs de contrôle PM1. Sans S5
//! lisible, rien n'est tenté : l'appel rend `NotSupported`, la machine
//! continue. La méthode `\_PTS` n'est pas appelée.
//!
//! **Redémarrage**, trois moyens l'un après l'autre : le registre de
//! réinitialisation de la FADT s'il est dans l'espace des ports, le
//! registre de contrôle du port `0xCF9`, puis une triple faute (table des
//! interruptions vide, exception), qui réinitialise tout processeur x86.
//! Aucun appel au micrologiciel.

use core::arch::asm;
use core::sync::atomic::{AtomicU32, Ordering};

use basalte_abi::Error;
use basalte_acpi::AcpiTables;
use basalte_acpi::power::{ControlPorts, NoPowerOff, PM1_SCI_EN, PowerOff};
use basalte_uart16550::PortIo;

use crate::port::X86Ports;
use crate::sync::SpinLock;
use crate::{println, wallclock};

/// Port du registre de contrôle de réinitialisation.
const RESET_CONTROL: u16 = 0xCF9;
/// Réinitialisation à chaud demandée (bit 1), pas encore déclenchée.
const WARM: u8 = 0x02;
/// Front montant du bit 2 : la réinitialisation part.
const WARM_NOW: u8 = 0x06;
/// Tours d'attente après une écriture de réinitialisation, le temps que
/// la machine redémarre.
const SETTLE_SPINS: u32 = 50_000_000;
/// Attente du passage en mode ACPI, puis de l'extinction.
const ACPI_ENABLE_NS: u64 = 1_000_000_000;
const POWER_OFF_NS: u64 = 2_000_000_000;

/// Registre de réinitialisation de la FADT : port << 8 | valeur, bit 31
/// levé s'il existe.
static ACPI_RESET: AtomicU32 = AtomicU32::new(0);
const ACPI_RESET_KNOWN: u32 = 1 << 31;

/// Ce qu'il faut pour éteindre la machine, ou pourquoi on ne le peut pas ;
/// `NoFadt` tant que les tables ne sont pas lues.
static POWER_OFF: SpinLock<Result<PowerOff, NoPowerOff>> = SpinLock::new(Err(NoPowerOff::NoFadt));

/// Ports de commande de l'alimentation que nomme la FADT, lus que la
/// machine puisse être éteinte ou non (0.36.0).
static CONTROL_PORTS: SpinLock<ControlPorts> = SpinLock::new(ControlPorts {
    pm1a: None,
    pm1b: None,
    smi: None,
});

/// Garde ce que les tables ACPI disent de l'arrêt et de la
/// réinitialisation. Sans un mot : appelée avant les lignes du démarrage
/// qui suivent la lecture des tables ; [`report`] le dit plus tard.
pub fn init(tables: &AcpiTables) {
    if let Some(reset) = tables.reset {
        ACPI_RESET.store(
            ACPI_RESET_KNOWN | u32::from(reset.port) << 8 | u32::from(reset.value),
            Ordering::Relaxed,
        );
    }
    *POWER_OFF.lock() = tables.power_off;
    *CONTROL_PORTS.lock() = tables.control_ports;
}

/// Ligne `power: off by ACPI S5 (PM1a <port> type <n>[, PM1b <port> type
/// <n>]), reboot by <moyens>` ou `power: no ACPI power off (<raison>),
/// reboot by <moyens>`.
pub fn report() {
    let reboot = if ACPI_RESET.load(Ordering::Relaxed) & ACPI_RESET_KNOWN != 0 {
        "the ACPI reset register, port 0xcf9, triple fault"
    } else {
        "port 0xcf9, triple fault"
    };
    match *POWER_OFF.lock() {
        Ok(PowerOff {
            pm1a,
            pm1b: Some(pm1b),
            type_a,
            type_b,
            ..
        }) => println!(
            "power: off by ACPI S5 (PM1a {pm1a:#x} type {type_a}, PM1b {pm1b:#x} type {type_b}), reboot by {reboot}"
        ),
        Ok(PowerOff { pm1a, type_a, .. }) => {
            println!("power: off by ACPI S5 (PM1a {pm1a:#x} type {type_a}), reboot by {reboot}")
        }
        Err(why) => println!("power: no ACPI power off ({why:?}), reboot by {reboot}"),
    }
}

/// Plages de ports (bornes incluses) qu'aucun pilote ne doit recevoir :
/// les blocs de contrôle PM1 (16 bits) et le port SMI. Les plages
/// inutilisées sont vides.
pub fn reserved_ports() -> ([(u16, u16); 3], usize) {
    let mut ranges = [(1, 0); 3];
    let mut count = 0;
    let ports = *CONTROL_PORTS.lock();
    let block = |port: u16| (port, port.saturating_add(1));
    let found = [
        ports.pm1a.map(block),
        ports.pm1b.map(block),
        ports.smi.map(|port| (port, port)),
    ];
    for range in found.into_iter().flatten() {
        ranges[count] = range;
        count += 1;
    }
    (ranges, count)
}

fn read16(port: u16) -> u16 {
    let value: u16;
    // SAFETY: `in` ne lit qu'un port d'E/S, sans toucher à la mémoire ni
    // à la pile ; le noyau tourne en anneau 0.
    unsafe {
        asm!("in ax, dx", out("ax") value, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    value
}

fn write16(port: u16, value: u16) {
    // SAFETY: `out` n'écrit que sur un port d'E/S, sans toucher à la
    // mémoire ni à la pile ; le noyau tourne en anneau 0.
    unsafe {
        asm!("out dx, ax", in("dx") port, in("ax") value, options(nomem, nostack, preserves_flags));
    }
}

/// Attend que `done` soit vrai, `ns` nanosecondes au plus ; rend ce qu'il
/// vaut à la fin.
fn wait_for(ns: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = wallclock::monotonic_ns().saturating_add(ns);
    while !done() {
        if wallclock::monotonic_ns() >= end {
            return done();
        }
        core::hint::spin_loop();
    }
    true
}

/// Éteint la machine. Ne rend que si elle ne s'est pas éteinte :
/// `NotSupported` sans S5 lisible (rien n'a été écrit), `TimedOut` si
/// l'écriture n'a pas eu d'effet.
pub fn off() -> Error {
    let power = match *POWER_OFF.lock() {
        Ok(power) => power,
        Err(why) => {
            println!("power: off refused, no ACPI power off ({why:?})");
            return Error::NotSupported;
        }
    };
    println!("power: off requested, entering ACPI S5");
    if cfg!(feature = "selftest-power-stuck") {
        // Machine qui ignore l'écriture : rien n'est écrit.
        println!("power: the machine did not power off");
        return Error::TimedOut;
    }
    if read16(power.pm1a) & PM1_SCI_EN == 0
        && let Some(enable) = power.enable
    {
        X86Ports.write(enable.port, enable.value);
        if wait_for(ACPI_ENABLE_NS, || read16(power.pm1a) & PM1_SCI_EN != 0) {
            println!("power: ACPI mode enabled");
        } else {
            println!("power: ACPI mode not enabled, trying anyway");
        }
    }
    write16(
        power.pm1a,
        PowerOff::control_word(read16(power.pm1a), power.type_a),
    );
    if let Some(pm1b) = power.pm1b {
        write16(pm1b, PowerOff::control_word(read16(pm1b), power.type_b));
    }
    wait_for(POWER_OFF_NS, || false);
    println!("power: the machine did not power off");
    Error::TimedOut
}

/// Laisse à la machine le temps de redémarrer.
fn settle() {
    for _ in 0..SETTLE_SPINS {
        core::hint::spin_loop();
    }
}

/// Réinitialisation à chaud par le port `0xCF9` ; revient si elle n'a pas
/// pris.
pub fn port_reset() {
    let mut ports = X86Ports;
    ports.write(RESET_CONTROL, WARM);
    ports.write(RESET_CONTROL, WARM_NOW);
    settle();
}

/// Réinitialisation par le registre de la FADT, s'il est connu ; revient
/// si elle n'a pas pris. Rend faux sans registre.
pub fn acpi_reset() -> bool {
    let acpi = ACPI_RESET.load(Ordering::Relaxed);
    if acpi & ACPI_RESET_KNOWN == 0 {
        return false;
    }
    X86Ports.write((acpi >> 8) as u16, acpi as u8);
    settle();
    true
}

/// Opérande de `lidt` : limite puis adresse.
#[repr(C, packed)]
struct TablePointer {
    limit: u16,
    base: u64,
}

/// Redémarre la machine ; ne revient pas.
pub fn reboot() -> ! {
    println!("power: reboot requested");
    if cfg!(not(feature = "selftest-reboot-fallback")) {
        // Construction d'essai : à chaud d'abord, pour garder le journal en
        // mémoire ; rien ne dit qu'il survive au registre de l'ACPI.
        if crate::diagnostic::TRIAL {
            println!("power: reset by port 0xcf9");
            port_reset();
        }
        if ACPI_RESET.load(Ordering::Relaxed) & ACPI_RESET_KNOWN != 0 {
            println!("power: reset by the ACPI reset register");
            acpi_reset();
        }
        if !crate::diagnostic::TRIAL {
            println!("power: reset by port 0xcf9");
            port_reset();
        }
    }
    println!("power: reset by triple fault");
    triple_fault()
}

/// Réinitialise le processeur, donc la machine, par une triple faute.
pub fn triple_fault() -> ! {
    let empty = TablePointer { limit: 0, base: 0 };
    // SAFETY: fin voulue du noyau. Avec une table des interruptions vide,
    // l'exception levée par `int3` ne trouve pas sa porte, ni la faute
    // qui s'ensuit : le processeur se réinitialise (triple faute). `lidt`
    // ne lit que son opérande ; rien ne s'exécute après.
    unsafe {
        asm!(
            "lidt [{pointer}]",
            "int3",
            pointer = in(reg) &raw const empty,
            options(noreturn)
        );
    }
}
