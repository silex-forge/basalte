//! Notifications liées et interruptions livrées (jalon 1.6, tâche 5) :
//! `notification_bind`, `interrupt_bind`, `interrupt_ack`,
//! `interrupt_trigger`, et la livraison différée d'un vecteur servi
//! (`interrupt_fired`) à la notification, puis au receveur de l'`Endpoint`
//! liée ou au fil en `wait`.

use super::messages::{
    buffered, call_blocks, endpoint, frame_words, info, msg, pick_one, receive_blocks,
};
use super::*;
use crate::message::Received;

const ME: u64 = basalte_abi::INIT_SELF as u64;
const SUCCESS_CODE: u64 = basalte_abi::SUCCESS;
const MANAGE: u64 = Rights::MANAGE.bits() as u64;

/// Racine, une `Endpoint` et une notification de la racine.
fn bound_pair(k: &mut Kernel<TestMachine>) -> (ProcessRef, u64, u64, u64, u64) {
    let root = k.root();
    let (ep, ep_obj) = endpoint(k, &root);
    let n = k.sys_notification_create(&root).unwrap();
    let n_obj = k.lookup(&root, n).unwrap().object;
    (root, ep, ep_obj, n, n_obj)
}

#[test]
fn notification_bind_needs_receive_on_both_and_binds_each_once() {
    let mut k = kernel(256);
    let (root, ep, _, n, _) = bound_pair(&mut k);
    let ep_send = k.sys_handle_duplicate(&root, ep, SEND, 0, 0).unwrap();
    let n_send = k.sys_handle_duplicate(&root, n, SEND, 0, 0).unwrap();
    assert_eq!(
        k.sys_notification_bind(&root, n_send, ep),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_notification_bind(&root, n, ep_send),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.sys_notification_bind(&root, ep, n), Err(Error::WrongType));
    k.sys_notification_bind(&root, n, ep).unwrap();
    // Une notification liée à une seule `Endpoint`, et réciproquement.
    let (ep2, _) = endpoint(&mut k, &root);
    let n2 = k.sys_notification_create(&root).unwrap();
    assert_eq!(k.sys_notification_bind(&root, n, ep2), Err(Error::Busy));
    assert_eq!(k.sys_notification_bind(&root, n2, ep), Err(Error::Busy));
    // `wait` sur une notification liée : `BadState` ; son `notify` reste
    // permis.
    assert_eq!(k.sys_wait(&root, n, 0), Err(Error::BadState));
    k.sys_notify(&root, 0, n_send, 1).unwrap();
    for h in [ep, ep_send, n, n_send, ep2, n2] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn a_receive_serves_the_bound_notification_before_a_queued_call() {
    let mut k = kernel(1024);
    let (root, ep, _, n, _) = bound_pair(&mut k);
    k.sys_notification_bind(&root, n, ep).unwrap();
    let (server, _) = buffered(&mut k, &root, ME);
    let (caller, _) = buffered(&mut k, &root, ME);
    call_blocks(&mut k, &root, caller, ep, msg(info(0, 0), 5));
    k.sys_notify(&root, 0, n, 0b110).unwrap();
    // Bits présents : rendus et effacés, avant l'appel en file.
    assert_eq!(
        k.sys_receive(&root, 0, &server, ep, 0),
        Ok(Received::Notification(0b110))
    );
    match k.sys_receive(&root, 0, &server, ep, 0) {
        Ok(Received::Message { message, .. }) => assert_eq!(message.words[0], 5),
        other => panic!("appel attendu : {other:?}"),
    }
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 0)).unwrap();
    let (caller, _) = pick_one(&mut k);
    assert_eq!(
        k.sys_receive(&root, 0, &server, ep, 0),
        Err(Error::WouldBlock)
    );
    for t in [server, caller] {
        k.thread_finished(t);
    }
    for h in [ep, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn a_signal_wakes_the_receiver_of_the_bound_endpoint_with_its_bits() {
    let mut k = kernel(1024);
    let (root, ep, ep_obj, n, _) = bound_pair(&mut k);
    k.sys_notification_bind(&root, n, ep).unwrap();
    let (server, _) = buffered(&mut k, &root, ME);
    let s = server.0;
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    k.sys_notify(&root, 0, n, 0b1001).unwrap();
    let (server, result) = pick_one(&mut k);
    assert_eq!(server.0, s);
    assert_eq!(result, Some((SUCCESS_CODE, 0b1001)));
    // `info` : `NOTIFICATION` seul ; mots à zéro.
    assert_eq!(
        frame_words(&k, s),
        [basalte_msg::NOTIFICATION_INFO, 0, 0, 0, 0]
    );
    assert_eq!(k.r(ep_obj + E_RECEIVING), 0, "sorti de la file");
    // Bits rendus : la notification n'en garde aucun.
    assert_eq!(
        k.sys_receive(&root, 0, &server, ep, 0),
        Err(Error::WouldBlock)
    );
    k.thread_finished(server);
    for h in [ep, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn reply_receive_takes_no_direct_switch_when_bound_bits_wait() {
    let mut k = kernel(1024);
    k.set_fast_path(true);
    let (root, ep, _, n, _) = bound_pair(&mut k);
    k.sys_notification_bind(&root, n, ep).unwrap();
    let (server, _) = buffered(&mut k, &root, ME);
    let (caller, _) = buffered(&mut k, &root, ME);
    let c = caller.0;
    call_blocks(&mut k, &root, caller, ep, msg(info(0, 0), 1));
    assert!(matches!(
        k.sys_receive(&root, 0, &server, ep, 0),
        Ok(Received::Message { .. })
    ));
    k.sys_notify(&root, 0, n, 0b10).unwrap();
    // La réception ne bloquera pas (bits liés) : l'appelant servi entre en
    // file, aucun passage direct.
    k.present_at_tick(0, 0);
    assert_eq!(
        k.sys_reply_receive(&root, 0, &server, ep, msg(info(0, 0), 2)),
        Ok(Received::Notification(0b10))
    );
    assert_eq!(k.thread_direct(0), None);
    let (caller, result) = pick_one(&mut k);
    assert_eq!((caller.0, result), (c, Some((SUCCESS_CODE, 0))));
    for t in [server, caller] {
        k.thread_finished(t);
    }
    for h in [ep, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn a_dying_receiver_is_skipped_and_the_next_one_gets_the_bits() {
    let mut k = kernel(1024);
    let (root, ep, _, n, _) = bound_pair(&mut k);
    k.sys_notification_bind(&root, n, ep).unwrap();
    let h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let recv = k.sys_process_grant(&root, h, ep, RECEIVE).unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let child = k.process_of(&root, h).unwrap();
    let (doomed, _) = buffered(&mut k, &root, h);
    let (server, _) = buffered(&mut k, &root, ME);
    let s = server.0;
    receive_blocks(&mut k, &child, doomed, recv, NO_DEADLINE);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    // Tué, pas encore démonté : il est encore en tête de file.
    k.sys_process_kill(&root, h).unwrap();
    k.sys_notify(&root, 0, n, 0b1).unwrap();
    let woken: Vec<ThreadRef> = core::iter::from_fn(|| k.thread_pick(0)).collect();
    let mut got = None;
    for t in woken {
        if t.0 == s {
            got = k.thread_take_result(&t);
            k.thread_finished(t);
        } else {
            k.thread_finished(t);
        }
    }
    assert_eq!(got, Some((SUCCESS_CODE, 0b1)));
    settle(&mut k);
    k.sys_handle_close(&root, h).unwrap();
    k.put(child);
    for h in [ep, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn a_receiver_that_times_out_passes_kept_bits_to_the_next_one() {
    let mut k = kernel(1024);
    let (root, ep, ep_obj, n, n_obj) = bound_pair(&mut k);
    k.sys_notification_bind(&root, n, ep).unwrap();
    let (first, _) = buffered(&mut k, &root, ME);
    let (second, _) = buffered(&mut k, &root, ME);
    let s = second.0;
    receive_blocks(&mut k, &root, first, ep, basalte_sched::TICK_NS);
    receive_blocks(&mut k, &root, second, ep, NO_DEADLINE);
    // Bits gardés dans la notification alors que des receveurs attendent
    // (borne de sauts atteinte, par exemple) : le premier qui sort de
    // l'attente les repasse au suivant.
    k.w(n_obj + N_BITS, 0b100);
    k.served_at_tick(0, 1);
    let woken: Vec<ThreadRef> = core::iter::from_fn(|| k.thread_pick(0)).collect();
    assert_eq!(woken.len(), 2);
    for t in woken {
        let r = k.thread_take_result(&t);
        if t.0 == s {
            assert_eq!(r, Some((SUCCESS_CODE, 0b100)));
        } else {
            assert_eq!(r, Some((Error::TimedOut.code(), 0)));
        }
        k.thread_finished(t);
    }
    assert_eq!((k.r(n_obj + N_BITS), k.r(ep_obj + E_RECEIVING)), (0, 0));
    for h in [ep, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn the_end_of_either_side_unbinds_the_other() {
    let mut k = kernel(256);
    let (root, ep, _, n, _) = bound_pair(&mut k);
    k.sys_notification_bind(&root, n, ep).unwrap();
    k.sys_handle_close(&root, ep).unwrap();
    settle(&mut k);
    // L'`Endpoint` morte : la notification se lie de nouveau, et `wait`.
    let (ep2, _) = endpoint(&mut k, &root);
    assert_eq!(k.sys_wait(&root, n, 0), Err(Error::WouldBlock));
    k.sys_notification_bind(&root, n, ep2).unwrap();
    k.sys_handle_close(&root, n).unwrap();
    settle(&mut k);
    let n2 = k.sys_notification_create(&root).unwrap();
    k.sys_notification_bind(&root, n2, ep2).unwrap();
    for h in [ep2, n2] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

/// Racine des interruptions installée, un vecteur et une notification.
fn irq_setup(k: &mut Kernel<TestMachine>) -> (ProcessRef, u64, u64) {
    k.install_interrupt_root(33, 40, 7).unwrap();
    let root = k.root();
    let irq = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    let n = k.sys_notification_create(&root).unwrap();
    (root, irq, n)
}

#[test]
fn interrupt_bind_checks_rights_and_binds_a_vector_once() {
    let mut k = kernel(256);
    let (root, irq, n) = irq_setup(&mut k);
    let irq_weak = k
        .sys_handle_duplicate(&root, irq, MANAGE | DUP, 0, 0)
        .unwrap();
    let n_weak = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    assert_eq!(
        k.sys_interrupt_bind(&root, irq_weak, n, 1),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_interrupt_bind(&root, irq, n_weak, 1),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_interrupt_bind(&root, IRQ_ROOT, n, 1),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_interrupt_bind(&root, irq, n, 0),
        Err(Error::InvalidArgument)
    );
    // Pas encore lié : rien à acquitter.
    assert_eq!(k.sys_interrupt_ack(&root, irq), Err(Error::BadState));
    assert_eq!(k.sys_interrupt_bind(&root, irq, n, 0b10), Ok(33));
    assert_eq!(k.sys_interrupt_bind(&root, irq, n, 0b10), Err(Error::Busy));
    assert_eq!(k.sys_interrupt_ack(&root, irq), Ok(33));
    assert_eq!(
        k.sys_interrupt_ack(&root, irq_weak),
        Err(Error::AccessDenied)
    );
    // `interrupt_trigger` : `MANAGE`, vecteur seulement.
    assert_eq!(k.sys_interrupt_trigger(&root, irq_weak), Ok(33));
    assert_eq!(k.sys_interrupt_trigger(&root, n), Err(Error::WrongType));
    assert_eq!(
        k.sys_interrupt_trigger(&root, IRQ_ROOT),
        Err(Error::InvalidArgument)
    );
    let irq_recv = k.sys_handle_duplicate(&root, irq, RECEIVE, 0, 0).unwrap();
    assert_eq!(
        k.sys_interrupt_trigger(&root, irq_recv),
        Err(Error::AccessDenied)
    );
    for h in [irq, irq_weak, irq_recv, n, n_weak] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn a_fired_vector_signals_its_bits_and_wakes_the_waiter() {
    let mut k = kernel(1024);
    let (root, irq, n) = irq_setup(&mut k);
    let v = k.sys_interrupt_bind(&root, irq, n, 0b100).unwrap();
    // Un vecteur sans liaison (ou hors réserve) est ignoré.
    k.interrupt_fired(0, v + 1);
    k.interrupt_fired(0, 0);
    assert_eq!(k.sys_wait(&root, n, 0), Err(Error::WouldBlock));
    k.interrupt_fired(0, v);
    assert_eq!(k.sys_wait(&root, n, 0), Ok(Waited::Bits(0b100)));
    let (t, _) = buffered(&mut k, &root, ME);
    let Ok(Waited::Block(b)) = k.sys_wait(&root, n, NO_DEADLINE) else {
        panic!("attente attendue");
    };
    k.thread_block(0, t, b);
    k.interrupt_fired(0, v);
    let (t, result) = pick_one(&mut k);
    assert_eq!(result, Some((SUCCESS_CODE, 0b100)));
    k.thread_finished(t);
    for h in [irq, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn a_vector_holds_its_notification_until_its_end_and_then_fires_nothing() {
    let mut k = kernel(1024);
    k.install_interrupt_root(33, 40, 7).unwrap();
    let root = k.root();
    let start = k.account(&root);
    let irq = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    let n = k.sys_notification_create(&root).unwrap();
    let n_obj = k.lookup(&root, n).unwrap().object;
    let v = k.sys_interrupt_bind(&root, irq, n, 1).unwrap();
    // Poignée de la notification fermée : le vecteur la tient encore.
    k.sys_handle_close(&root, n).unwrap();
    settle(&mut k);
    assert_eq!(k.otype(n_obj), ObjectType::Notification as u64);
    k.interrupt_fired(0, v);
    assert_eq!(k.r(n_obj + N_BITS), 1);
    k.sys_handle_close(&root, irq).unwrap();
    settle(&mut k);
    // Le vecteur et sa notification sont rendus.
    assert_eq!(k.account(&root), start);
    // Un autre vecteur, dans l'enregistrement repris, lié à une autre
    // notification : l'ancien vecteur, rendu, ne la signale pas.
    let again = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    let n2 = k.sys_notification_create(&root).unwrap();
    let w = k.sys_interrupt_bind(&root, again, n2, 1).unwrap();
    assert_ne!(w, v);
    k.interrupt_fired(0, v);
    assert_eq!(k.sys_wait(&root, n2, 0), Err(Error::WouldBlock));
    k.interrupt_fired(0, w);
    assert_eq!(k.sys_wait(&root, n2, 0), Ok(Waited::Bits(1)));
    for h in [again, n2] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    assert_eq!(k.account(&root), start);
    check(&k, &[&root]);
}

#[test]
fn the_end_of_a_vector_releases_its_notification() {
    let mut k = kernel(1024);
    k.install_interrupt_root(33, 40, 7).unwrap();
    let root = k.root();
    // La notification est payée par un enfant, seul à avoir un objet de sa
    // taille : sa mort se voit à son compte.
    let h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let child = k.process_of(&root, h).unwrap();
    let before = k.account(&child);
    let own = k.sys_notification_create(&child).unwrap();
    let n = k
        .copy_handle(&child, own, &root, SEND | DUP)
        .unwrap()
        .raw()
        .into();
    k.sys_handle_close(&child, own).unwrap();
    let irq = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    k.sys_interrupt_bind(&root, irq, n, 1).unwrap();
    k.sys_handle_close(&root, n).unwrap();
    settle(&mut k);
    assert_ne!(k.account(&child), before, "tenue par le vecteur");
    k.sys_handle_close(&root, irq).unwrap();
    settle(&mut k);
    assert_eq!(k.account(&child), before, "relâchée à la fin du vecteur");
    k.sys_handle_close(&root, h).unwrap();
    k.put(child);
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn the_end_of_a_vector_tells_the_machine_its_vector_is_free() {
    let mut k = kernel(1024);
    k.install_interrupt_root(33, 40, 7).unwrap();
    let root = k.root();
    let irq = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    let (_, vector) = k.sys_interrupt_msi_message(&root, irq).unwrap();
    let freed = |k: &Kernel<TestMachine>| {
        k.machine
            .events
            .iter()
            .filter(|e| matches!(e, Event::VectorFreed(_)))
            .copied()
            .collect::<Vec<_>>()
    };
    let n = k.sys_notification_create(&root).unwrap();
    k.sys_interrupt_bind(&root, irq, n, 1).unwrap();
    assert!(freed(&k).is_empty(), "vecteur tenu");
    k.sys_handle_close(&root, irq).unwrap();
    settle(&mut k);
    assert_eq!(freed(&k), [Event::VectorFreed(vector as u8)]);
    // La racine des interruptions n'a pas de vecteur à rendre.
    k.sys_handle_close(&root, IRQ_ROOT).unwrap();
    k.sys_handle_close(&root, n).unwrap();
    settle(&mut k);
    assert_eq!(freed(&k).len(), 1);
    check(&k, &[&root]);
}

/// Relecture de 0.6.2 à 0.6.9, s1 : la réserve des périphériques ne
/// couvre ni les vecteurs d'exception, ni 32, ni la classe de la minuterie
/// (240 à 255, que la priorité de tâche ne retient jamais). Une réserve
/// qui en sort est refusée, sans rien créer.
#[test]
fn the_device_reserve_stays_between_the_exception_vectors_and_the_timer_class() {
    for (first, last) in [
        (32, 40),
        (17, 40),
        (0, 255),
        (33, 240),
        (33, 254),
        (240, 255),
    ] {
        let mut k = kernel(256);
        let root = k.root();
        let start = k.account(&root);
        assert_eq!(
            k.install_interrupt_root(first, last, 0),
            Err(Error::InvalidArgument),
            "{first}..={last}"
        );
        assert_eq!(k.account(&root), start);
        assert_eq!(k.lookup(&root, IRQ_ROOT).err(), Some(Error::InvalidHandle));
    }
    let mut k = kernel(256);
    assert_eq!(
        k.install_interrupt_root(crate::FIRST_DEVICE_VECTOR, crate::LAST_DEVICE_VECTOR, 0),
        Ok(())
    );
    assert_eq!(
        (crate::FIRST_DEVICE_VECTOR, crate::LAST_DEVICE_VECTOR),
        (33, 239)
    );
}

/// Relecture de 0.6.2 à 0.6.9, s1 : `interrupt_bind` refuse tout vecteur
/// hors de la réserve attribuée (ici un enregistrement forgé : aucun
/// appel ne crée un tel objet), sans rien lier ni retenir.
#[test]
fn a_vector_outside_the_reserve_is_never_bound() {
    for forged in [17u64, 32, 41, 240, 254, 255] {
        let mut k = kernel(256);
        let (root, irq, n) = irq_setup(&mut k);
        let obj = k.lookup(&root, irq).unwrap().object;
        let nobj = k.lookup(&root, n).unwrap().object;
        let refs = k.r(nobj + REFS);
        let honest = k.r(obj + crate::layout::I_VECTOR);
        k.w(obj + crate::layout::I_VECTOR, forged);
        assert_eq!(
            k.sys_interrupt_bind(&root, irq, n, 1),
            Err(Error::BadState),
            "{forged}"
        );
        assert_eq!(k.r(nobj + REFS), refs, "{forged}");
        assert_eq!(k.bound_vectors[forged as usize], 0, "{forged}");
        // Le vecteur honnête, lui, se lie.
        k.w(obj + crate::layout::I_VECTOR, honest);
        assert_eq!(k.sys_interrupt_bind(&root, irq, n, 1), Ok(honest as u8));
    }
}

#[test]
fn isa_lines_are_exclusive_by_pin_and_released_by_the_last_handle() {
    use basalte_apic::ioapic::Line;
    let mut k = kernel(256);
    let root = k.root();
    k.install_interrupt_root(33, 35, 7).unwrap();
    let mut lines = core::array::from_fn(|irq| {
        Some(Line {
            controller: 0,
            pin: irq as u8,
            active_low: false,
            level: false,
        })
    });
    lines[0] = lines[2];
    lines[7] = lines[0];
    lines[3] = Some(Line {
        active_low: true,
        ..lines[1].unwrap()
    });
    lines[4] = None;
    lines[5] = Some(Line {
        controller: u8::MAX,
        ..lines[1].unwrap()
    });
    k.install_isa_lines(lines).unwrap();
    let read = k.sys_handle_duplicate(&root, IRQ_ROOT, READ, 0, 0).unwrap();
    assert_eq!(
        k.sys_interrupt_create_line(&root, read, 1),
        Err(Error::AccessDenied)
    );
    for (irq, error) in [
        (16, Error::InvalidArgument),
        (u64::MAX, Error::InvalidArgument),
        (0, Error::AccessDenied),
        (2, Error::AccessDenied),
        (7, Error::AccessDenied),
        (4, Error::NotSupported),
        (5, Error::NotSupported),
    ] {
        assert_eq!(
            k.sys_interrupt_create_line(&root, IRQ_ROOT, irq),
            Err(error)
        );
    }
    let h = k.sys_interrupt_create_line(&root, IRQ_ROOT, 1).unwrap();
    assert!(
        k.machine
            .events
            .contains(&Event::Line(lines[1].unwrap(), 33, 7))
    );
    assert_eq!(k.install_isa_lines(lines), Err(Error::Busy));
    assert_eq!(
        k.sys_interrupt_msi_message(&root, h),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_interrupt_create_line(&root, h, 12),
        Err(Error::InvalidArgument)
    );
    assert_eq!(k.sys_interrupt_ack(&root, h), Err(Error::BadState));
    let n = k.sys_notification_create(&root).unwrap();
    let copy = k.sys_handle_duplicate(&root, h, RECEIVE, 0, 0).unwrap();
    assert_eq!(k.sys_interrupt_bind(&root, copy, n, 8), Ok(33));
    k.sys_handle_close(&root, h).unwrap();
    for alias in [1, 3] {
        assert_eq!(
            k.sys_interrupt_create_line(&root, IRQ_ROOT, alias),
            Err(Error::Busy)
        );
    }
    k.interrupt_fired(0, 33);
    assert_eq!(k.sys_wait(&root, n, 0), Ok(Waited::Bits(8)));
    assert_eq!(k.sys_interrupt_ack(&root, copy), Ok(33));
    let mouse = k.sys_interrupt_create_line(&root, IRQ_ROOT, 12).unwrap();
    assert_eq!(k.allocated_lines, (1 << 1) | (1 << 12));
    k.sys_handle_close(&root, copy).unwrap();
    assert!(k.machine.events.contains(&Event::VectorFreed(33)));
    k.interrupt_fired(0, 33);
    assert_eq!(k.sys_wait(&root, n, 0), Err(Error::WouldBlock));
    let again = k.sys_interrupt_create_line(&root, IRQ_ROOT, 3).unwrap();
    k.sys_object_destroy(&root, again).unwrap();
    for h in [mouse, read, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    assert_eq!(k.allocated_lines, 0);
    check(&k, &[&root]);
}
