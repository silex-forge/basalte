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
    info_word, log_write, notification_create, process_exit, system_info, system_memory,
    system_power, wait,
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

/// Écrit `n` en décimal à partir de `at` ; rend la position suivante.
fn decimal(line: &mut [u8], at: usize, n: u64) -> usize {
    let mut digits = [0u8; 20];
    let (mut len, mut rest) = (0, n);
    loop {
        digits[len] = b'0' + (rest % 10) as u8;
        (len, rest) = (len + 1, rest / 10);
        if rest == 0 {
            break;
        }
    }
    for (i, digit) in digits[..len].iter().rev().enumerate() {
        line[at + i] = *digit;
    }
    at + len
}

/// La mémoire de la machine, lue par `system_info` (0.8.0) : aucune
/// capacité n'est demandée, ce service ne tient que son journal. Des faits
/// figés : deux lectures rendent la même chose ; une page inconnue est
/// refusée.
fn memory(log: u64) {
    const MIB: u64 = 1 << 20;
    let Ok(info) = system_memory() else {
        fail(log, b"memory not read")
    };
    if info.usable == 0 || info.usable > info.ram || info.usable % 4096 != 0 || info.ram % 4096 != 0
    {
        fail(log, b"memory figures");
    }
    if system_memory() != Ok(info) {
        fail(log, b"memory changed");
    }
    // Page 1 (0.12.0) : le nombre de cœurs ; les suivantes, inconnues.
    if !basalte_sys::cpu_count().is_ok_and(|n| n >= 1) {
        fail(log, b"cpu count");
    }
    for page in [2, 3, u64::MAX] {
        if system_info(page).result() != Err(Error::InvalidArgument) {
            fail(log, b"unknown page not refused");
        }
    }
    let mut line = [0u8; 96];
    let mut at = 0;
    for (text, n) in [
        (&b"memory "[..], Some(info.usable / MIB)),
        (b" MiB usable of ", Some(info.ram / MIB)),
        (b" MiB, read without a capability", None),
    ] {
        line[at..at + text.len()].copy_from_slice(text);
        at += text.len();
        if let Some(n) = n {
            at = decimal(&mut line, at, n);
        }
    }
    if log_write(log, &line[..at]).is_err() {
        process_exit(4);
    }
}

/// Sans la capacité : rien de ce que tient le service n'arrête la machine.
fn bystander(log: u64) -> ! {
    memory(log);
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
