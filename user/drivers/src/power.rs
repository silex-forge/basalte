//! Sonde de l'arrêt et du redémarrage (scénarios `power-off`,
//! `power-reboot`, `power-reboot-fallback`, `power-off-stuck`), lancée
//! deux fois par le même manifeste sur un noyau livré :
//!
//! - sans la capacité `power` (service `bystander`) : elle présente à
//!   `system_power` chacune de ses poignées possibles, pour les deux
//!   demandes, constate que tout est refusé et que la machine tourne
//!   encore, puis finit ;
//! - avec la capacité (service `power-probe`) : elle vérifie sa poignée,
//!   puis demande l'arrêt, ou le redémarrage avec la fonctionnalité
//!   `power-reboot`. Si l'appel revient, elle le dit et finit.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::{Cap, start_block};
use basalte_sys::{
    Error, ObjectType, POWER_OFF, POWER_REBOOT, Rights, clock_now, handle_duplicate, handle_info,
    info_word, log_write, notification_create, process_exit, system_power, wait,
};

#[used]
static TEST_BUILD: [u8; 31] = *b"BASALTE-TEST-BUILD: power-probe";

/// Ce que demande le détenteur de la capacité.
const REQUEST: u64 = if cfg!(feature = "power-reboot") {
    POWER_REBOOT
} else {
    POWER_OFF
};

/// Poignées essayées sans la capacité : bien au-delà de celles qu'un
/// service reçoit.
const HANDLES: u64 = 64;

fn fail(log: u64, why: &[u8]) -> ! {
    let mut line = [0u8; 64];
    let head = b"FAILED ";
    line[..head.len()].copy_from_slice(head);
    let n = why.len().min(line.len() - head.len());
    line[head.len()..head.len() + n].copy_from_slice(&why[..n]);
    let _ = log_write(log, &line[..head.len() + n]);
    process_exit(1)
}

/// Sans la capacité : rien de ce que tient le service n'arrête la machine.
fn bystander(log: u64) -> ! {
    for h in 0..HANDLES {
        for request in [POWER_OFF, POWER_REBOOT] {
            match system_power(h, request) {
                Error::InvalidHandle | Error::WrongType | Error::AccessDenied => {}
                _ => fail(log, b"request not refused"),
            }
        }
    }
    if log_write(
        log,
        b"128 requests refused without the capability, still running",
    )
    .is_err()
    {
        process_exit(4);
    }
    process_exit(0)
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: ce processus est un service lancé par `init` (manifeste
    // `power-probe.silex`), `word` est son mot de départ.
    let Ok(block) = (unsafe { start_block(word) }) else {
        process_exit(2)
    };
    let Some(log) = block.handle(Cap::Log).map(u64::from) else {
        process_exit(3)
    };
    let Some(power) = block.handle(Cap::Power).map(u64::from) else {
        bystander(log)
    };
    let check = |ok: bool, why: &[u8]| {
        if !ok {
            fail(log, why);
        }
    };
    // Laisse le service sans capacité finir ses essais : ses lignes
    // précèdent la demande.
    let n = notification_create().unwrap_or_else(|_| fail(log, b"notification"));
    let now = clock_now(0).unwrap_or_else(|_| fail(log, b"clock"));
    let _ = wait(n, now + 300_000_000);

    // La poignée : la capacité d'arrêt, `MANAGE` seul ; elle ne se
    // double pas. Une demande inconnue est refusée, une autre poignée
    // aussi, et la machine tourne encore.
    let info = handle_info(power, 0).unwrap_or_else(|_| fail(log, b"handle"));
    check(
        info.word == info_word(ObjectType::Power, Rights::MANAGE, false),
        b"object type or rights",
    );
    check(
        handle_duplicate(power, u64::from(Rights::MANAGE.bits()), 0, 0).is_err(),
        b"capability duplicated",
    );
    check(
        system_power(power, 2) == Error::InvalidArgument,
        b"unknown request",
    );
    check(
        system_power(log, REQUEST) == Error::WrongType,
        b"another object",
    );
    check(system_power(1, REQUEST) == Error::WrongType, b"own process");
    let asking: &[u8] = if REQUEST == POWER_REBOOT {
        b"capability checked, asking for a reboot"
    } else {
        b"capability checked, asking for power off"
    };
    check(log_write(log, asking).is_ok(), b"line");
    let line: &[u8] = match system_power(power, REQUEST) {
        Error::TimedOut => b"still running, the request timed out",
        Error::NotSupported => b"still running, the request is not supported",
        _ => fail(log, b"unexpected error"),
    };
    check(log_write(log, line).is_ok(), b"line");
    process_exit(0)
}
