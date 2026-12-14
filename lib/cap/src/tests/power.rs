use super::*;

use basalte_abi::{POWER_OFF, POWER_REBOOT};

const POWER: u64 = basalte_abi::INIT_POWER as u64;

fn with_power() -> (Kernel<TestMachine>, ProcessRef) {
    let mut k = kernel_with_devices(256);
    let root = k.root();
    k.install_power().unwrap();
    (k, root)
}

/// La capacité d'arrêt est posée une fois, à l'indice 11 d'`init`, avec
/// `MANAGE` et `DUPLICATE` : `init` peut la donner, rien d'autre.
#[test]
fn the_power_capability_sits_at_index_11_of_init() {
    let (mut k, root) = with_power();
    assert_eq!(k.install_power(), Err(Error::Busy));
    let cap = k.lookup(&root, POWER).unwrap();
    assert_eq!(cap.otype, ObjectType::Power);
    assert_eq!(cap.rights, Rights::MANAGE | Rights::DUPLICATE);
    assert_eq!(
        k.sys_system_power(&root, POWER, POWER_OFF),
        Ok(PowerRequest::Off)
    );
    assert_eq!(
        k.sys_system_power(&root, POWER, POWER_REBOOT),
        Ok(PowerRequest::Reboot)
    );
    assert_eq!(
        k.sys_system_power(&root, POWER, 2),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_system_power(&root, POWER, u64::MAX),
        Err(Error::InvalidArgument)
    );
}

/// Rien n'arrête la machine sans la capacité : aucune autre poignée, pas
/// même une racine, et pas un double privé de `MANAGE`.
#[test]
fn nothing_but_the_power_capability_with_manage_is_accepted() {
    let (mut k, root) = with_power();
    k.install_log_root().unwrap();
    k.install_ioports_root(None).unwrap();
    let me = u64::from(basalte_abi::INIT_SELF);
    let memory = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    let notification = k.sys_notification_create(&root).unwrap();
    for (h, why) in [
        (me, Error::WrongType),
        (memory, Error::WrongType),
        (notification, Error::WrongType),
        (u64::from(basalte_abi::INIT_DEVICE_ROOT), Error::WrongType),
        (u64::from(basalte_abi::INIT_LOG_ROOT), Error::WrongType),
        (u64::from(basalte_abi::INIT_IOPORTS_ROOT), Error::WrongType),
        (0, Error::InvalidHandle),
        (0x7FFF, Error::InvalidHandle),
    ] {
        for action in [POWER_OFF, POWER_REBOOT] {
            assert_eq!(k.sys_system_power(&root, h, action), Err(why), "{h}");
        }
    }
    // Un double sans `MANAGE` ne sert à rien, et ne retrouve pas le droit.
    let weak = k
        .sys_handle_duplicate(&root, POWER, u64::from(Rights::DUPLICATE.bits()), 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_system_power(&root, weak, POWER_OFF),
        Err(Error::AccessDenied)
    );
    let all = u64::from((Rights::MANAGE | Rights::DUPLICATE).bits());
    assert_eq!(
        k.sys_handle_duplicate(&root, weak, all, 0, 0),
        Err(Error::AccessDenied)
    );
    // La capacité fermée, plus rien ne l'ouvre.
    k.sys_handle_close(&root, POWER).unwrap();
    assert_eq!(
        k.sys_system_power(&root, POWER, POWER_OFF),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        k.sys_system_power(&root, weak, POWER_REBOOT),
        Err(Error::AccessDenied)
    );
}

/// Donnée à un service avec `MANAGE` seul : il peut demander l'arrêt, pas
/// la redonner ; un service qui ne l'a pas reçue n'a rien à présenter.
#[test]
fn a_service_given_the_capability_may_ask_and_cannot_pass_it_on() {
    let (mut k, root) = with_power();
    let manage = u64::from(Rights::MANAGE.bits());
    let holder = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let granted = k.sys_process_grant(&root, holder, POWER, manage).unwrap();
    let other = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let hp = k.process_of(&root, holder).unwrap();
    let op = k.process_of(&root, other).unwrap();
    assert_eq!(
        k.sys_system_power(&hp, granted, POWER_REBOOT),
        Ok(PowerRequest::Reboot)
    );
    assert_eq!(
        k.sys_handle_duplicate(&hp, granted, manage, 0, 0),
        Err(Error::AccessDenied)
    );
    for h in 0..32 {
        assert!(k.sys_system_power(&op, h, POWER_OFF).is_err(), "{h}");
    }
    k.put(hp);
    k.put(op);
}

/// Les ports qui éteignent ou réinitialisent la machine (blocs de
/// contrôle PM1, port SMI) ne se dérivent pas de la racine des ports : un
/// pilote ne peut pas contourner la capacité d'arrêt.
#[test]
fn the_power_ports_cannot_be_derived_from_the_port_root() {
    let (mut k, root) = with_power();
    k.install_ioports_root(Some(0xCF9)).unwrap();
    let ports = u64::from(basalte_abi::INIT_IOPORTS_ROOT);
    k.reserve_power_ports(&[(0x604, 0x605), (0xB2, 0xB2)])
        .unwrap();
    for (first, count) in [(0x604, 1), (0x605, 1), (0x600, 8), (0xB2, 1), (0xB0, 4)] {
        assert_eq!(
            k.sys_ioports_derive(&root, ports, first, count),
            Err(Error::AccessDenied),
            "{first:#x}+{count}"
        );
    }
    // Les voisins restent dérivables.
    assert!(k.sys_ioports_derive(&root, ports, 0x600, 4).is_ok());
    assert!(k.sys_ioports_derive(&root, ports, 0x606, 2).is_ok());
    assert!(k.sys_ioports_derive(&root, ports, 0xB3, 1).is_ok());
    // Trois plages (deux blocs de contrôle et le port SMI) : permis, et
    // la réserve précédente est remplacée.
    k.reserve_power_ports(&[(0x1804, 0x1805), (0x1904, 0x1905), (0xB2, 0xB2)])
        .unwrap();
    assert_eq!(
        k.sys_ioports_derive(&root, ports, 0x1904, 2),
        Err(Error::AccessDenied)
    );
    assert!(k.sys_ioports_derive(&root, ports, 0x604, 2).is_ok());
    // Trois plages au plus, bornes dans l'ordre.
    assert_eq!(
        k.reserve_power_ports(&[(1, 1), (2, 2), (3, 3), (4, 4)]),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.reserve_power_ports(&[(5, 4)]),
        Err(Error::InvalidArgument)
    );
}
