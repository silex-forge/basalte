use super::*;

const PORT_ROOT: u64 = basalte_abi::INIT_IOPORTS_ROOT as u64;

#[test]
fn ports_reserved_hardware_and_integer_overflow_are_rejected_before_allocation() {
    let mut k = kernel(256);
    let root = k.root();
    k.install_ioports_root(Some(0xABCD)).unwrap();
    let account = k.account(&root);
    assert_eq!(k.install_ioports_root(None), Err(Error::Busy));
    assert_eq!(
        k.sys_ioports_read(&root, PORT_ROOT, 0x60),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_ioports_write(&root, PORT_ROOT, 0x60, 0),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_ioports_derive(&root, 1, 0x60, 1),
        Err(Error::WrongType)
    );
    for (first, count) in [
        (0, 0),
        (1, 65536),
        (u64::MAX, 2),
        (65536, 1),
        (64, u64::MAX),
    ] {
        assert_eq!(
            k.sys_ioports_derive(&root, PORT_ROOT, first, count),
            Err(Error::InvalidArgument)
        );
    }
    for p in [
        0x20, 0x21, 0x40, 0x43, 0x61, 0xA0, 0xA1, 0xF4, 0xF7, 0x3F8, 0x3FF, 0xCF8, 0xCF9, 0xCFF,
        0xABCD,
    ] {
        for (start, count) in [(p, 1), (p - 1, 2), (p - 1, 3)] {
            assert_eq!(
                k.sys_ioports_derive(&root, PORT_ROOT, start, count),
                Err(Error::AccessDenied)
            );
        }
    }
    assert_eq!(k.account(&root), account);
    let last = k.sys_ioports_derive(&root, PORT_ROOT, 0xFFFE, 2).unwrap();
    assert_eq!(k.sys_ioports_read(&root, last, 0xFFFF), Ok(0xFA));
    k.sys_handle_close(&root, last).unwrap();
    check(&k, &[&root]);
}

#[test]
fn ports_are_absolute_and_every_operation_checks_type_rights_and_width() {
    let mut k = kernel(256);
    let root = k.root();
    k.install_ioports_root(None).unwrap();
    let h = k.sys_ioports_derive(&root, PORT_ROOT, 0x64, 2).unwrap();
    let r = k
        .sys_handle_duplicate(&root, h, u64::from(Rights::READ.bits()), 0, 0)
        .unwrap();
    let w = k
        .sys_handle_duplicate(&root, h, u64::from(Rights::WRITE.bits()), 0, 0)
        .unwrap();
    k.machine.events.clear();
    assert_eq!(
        k.sys_ioports_derive(&root, h, 0x64, 3),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_ioports_derive(&root, r, 0x64, 1),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.sys_ioports_read(&root, 1, 0x64), Err(Error::WrongType));
    assert_eq!(k.sys_ioports_read(&root, w, 0x64), Err(Error::AccessDenied));
    assert_eq!(
        k.sys_ioports_write(&root, r, 0x64, 1),
        Err(Error::AccessDenied)
    );
    for port in [0, 0x63, 0x66, 0x1_0064, u64::MAX] {
        assert_eq!(
            k.sys_ioports_read(&root, h, port),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            k.sys_ioports_write(&root, h, port, 1),
            Err(Error::InvalidArgument)
        );
    }
    assert_eq!(
        k.sys_ioports_write(&root, h, 0x64, 256),
        Err(Error::InvalidArgument)
    );
    assert!(k.machine.events.is_empty());
    assert_eq!(k.sys_ioports_read(&root, r, 0x65), Ok(0xFA));
    assert_eq!(k.sys_ioports_write(&root, w, 0x64, 255), Ok(()));
    k.sys_object_destroy(&root, h).unwrap();
    assert_eq!(
        k.sys_ioports_read(&root, r, 0x65),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        k.sys_ioports_write(&root, w, 0x64, 0),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        &k.machine.events[..2],
        &[Event::ReadPort(0x65), Event::WritePort(0x64, 255)]
    );
    assert!(
        !k.machine.events[2..]
            .iter()
            .any(|e| matches!(e, Event::ReadPort(_) | Event::WritePort(_, _)))
    );
    check(&k, &[&root]);
}

/// Audit 0.28.0, constat B4 : le port A de contrôle du système (0x92 :
/// bit 0 réinitialisation rapide, bit 1 porte A20) est réservé comme 0xCF9.
#[test]
fn audit_b4_the_fast_reset_port_is_reserved() {
    let mut k = kernel(256);
    let root = k.root();
    k.install_ioports_root(None).unwrap();
    for (first, count) in [(0x92, 1), (0x90, 4)] {
        assert_eq!(
            k.sys_ioports_derive(&root, PORT_ROOT, first, count),
            Err(Error::AccessDenied)
        );
    }
}
