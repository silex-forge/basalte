//! Notification orpheline (0.35.0, demande P1 de Pyrite) : une
//! `Notification` compte ceux qui peuvent la signaler (poignées avec
//! `SEND`, tenues du noyau) ; au dernier perdu, elle est orpheline pour
//! toujours, ses fils en attente sont réveillés avec `NOTIFY_ORPHANED`, et
//! tout `wait` le rend aussitôt.

use super::messages::{
    buffered, call_blocks, endpoint, info, msg, pick_one, put_handles, receive_blocks,
};
use super::*;
use basalte_abi::{INFO_ORPHANED, NOTIFY_ORPHANED};

const SUCCESS_CODE: u64 = basalte_abi::SUCCESS;

/// Ceux qui peuvent signaler la notification de `h` (taille rendue par
/// `handle_info`) et son bit d'orpheline.
fn senders(k: &mut Kernel<TestMachine>, p: &ProcessRef, h: u64) -> (u64, bool) {
    let (word, size, _) = k.sys_handle_info(p, h, 0).unwrap();
    (size, word & INFO_ORPHANED != 0)
}

#[test]
fn the_send_count_follows_every_path_that_makes_or_drops_a_handle() {
    let mut k = kernel(1024);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    assert_eq!(senders(&mut k, &root, n), (1, false), "création");
    let s = k.sys_handle_duplicate(&root, n, SEND, 0, 0).unwrap();
    assert_eq!(
        senders(&mut k, &root, n),
        (2, false),
        "duplication avec SEND"
    );
    let r = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    assert_eq!(
        senders(&mut k, &root, r),
        (2, false),
        "duplication sans SEND"
    );
    // `process_grant` à un enfant jamais démarré, avec et sans `SEND`.
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    k.sys_process_grant(&root, child, n, SEND).unwrap();
    assert_eq!(senders(&mut k, &root, n), (3, false), "process_grant");
    k.sys_process_grant(&root, child, n, RECEIVE).unwrap();
    assert_eq!(senders(&mut k, &root, n), (3, false));
    k.sys_handle_close(&root, s).unwrap();
    assert_eq!(senders(&mut k, &root, n), (2, false), "fermeture");
    // Démontage de l'enfant (jamais démarré) : sa poignée part.
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    assert_eq!(senders(&mut k, &root, n), (1, false), "démontage");
    assert_eq!(k.sys_wait(&root, r, 0), Err(Error::WouldBlock));
    // Le dernier `SEND` fermé : orpheline, pour toujours.
    k.sys_handle_close(&root, n).unwrap();
    assert_eq!(senders(&mut k, &root, r), (0, true));
    for _ in 0..3 {
        assert_eq!(k.sys_wait(&root, r, 0), Ok(Waited::Bits(NOTIFY_ORPHANED)));
        assert_eq!(
            k.sys_wait(&root, r, NO_DEADLINE),
            Ok(Waited::Bits(NOTIFY_ORPHANED))
        );
    }
    check(&k, &[&root]);
    k.sys_handle_close(&root, r).unwrap();
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn notify_refuses_the_reserved_bit_and_so_do_end_and_interrupt_bits() {
    let mut k = kernel(256);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    assert_eq!(
        k.sys_notify(&root, 0, n, NOTIFY_ORPHANED),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_notify(&root, 0, n, NOTIFY_ORPHANED | 1),
        Err(Error::InvalidArgument)
    );
    assert_eq!(k.sys_wait(&root, n, 0), Err(Error::WouldBlock), "rien posé");
    // Fin d'un fil : bits de fin avec le bit réservé refusés.
    let me = u64::from(basalte_abi::INIT_SELF);
    let s = basalte_abi::ThreadSpec {
        handles: n << 32,
        end_bits: NOTIFY_ORPHANED,
        ..spec(VA, VA + 16 * PAGE)
    };
    assert_eq!(
        k.sys_thread_create(&root, me, &s, 64).err(),
        Some(Error::InvalidArgument)
    );
    assert_eq!(senders(&mut k, &root, n), (1, false), "rien de tenu");
    k.sys_handle_close(&root, n).unwrap();
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn the_orphan_wakes_every_waiter_then_every_wait_returns_at_once() {
    let mut k = kernel(256);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let r = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    let mut threads = three_threads(&mut k, &root);
    let ids: Vec<u64> = threads.iter().map(|(_, t)| t.0).collect();
    for (_, t) in threads.drain(..) {
        let Ok(Waited::Block(b)) = k.sys_wait(&root, r, NO_DEADLINE) else {
            panic!("attente attendue");
        };
        k.thread_block(0, t, b);
    }
    k.sys_handle_close(&root, n).unwrap();
    // Réveils par pas de la liste de travail, dans l'ordre d'arrivée.
    settle(&mut k);
    let woken: Vec<ThreadRef> = (0..3).map(|_| k.thread_pick(0).unwrap()).collect();
    assert_eq!(k.thread_pick(0), None);
    assert_eq!(woken.iter().map(|t| t.0).collect::<Vec<_>>(), ids);
    for t in &woken {
        assert_eq!(
            k.thread_take_result(t),
            Some((SUCCESS_CODE, NOTIFY_ORPHANED))
        );
    }
    assert_eq!(k.sys_wait(&root, r, 0), Ok(Waited::Bits(NOTIFY_ORPHANED)));
    for t in woken {
        k.thread_finished(t);
    }
    k.sys_handle_close(&root, r).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Bits posés avant le dernier `SEND` fermé : rendus avec le bit, effacés ;
/// le bit, lui, ne s'efface jamais.
#[test]
fn bits_present_at_the_orphaning_come_with_the_bit_once() {
    let mut k = kernel(256);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let r = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    k.sys_notify(&root, 0, n, 0b110).unwrap();
    k.sys_handle_close(&root, n).unwrap();
    assert_eq!(
        k.sys_wait(&root, r, 0),
        Ok(Waited::Bits(NOTIFY_ORPHANED | 0b110))
    );
    assert_eq!(k.sys_wait(&root, r, 0), Ok(Waited::Bits(NOTIFY_ORPHANED)));
    k.sys_handle_close(&root, r).unwrap();
    check(&k, &[&root]);
    k.put(root);
}

/// Mort d'un détenteur (une faute tue comme `process_kill`) : l'orpheline
/// se voit au démontage, pas avant.
#[test]
fn the_death_of_the_last_holder_orphans_the_notification_at_its_teardown() {
    let mut k = kernel(1024);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let r = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    k.sys_process_grant(&root, child, n, SEND).unwrap();
    k.sys_process_start(&root, 0, child).unwrap();
    k.sys_handle_close(&root, n).unwrap();
    assert_eq!(senders(&mut k, &root, r), (1, false));
    k.sys_process_kill(&root, child).unwrap();
    settle(&mut k);
    assert_eq!(senders(&mut k, &root, r), (0, true));
    assert_eq!(k.sys_wait(&root, r, 0), Ok(Waited::Bits(NOTIFY_ORPHANED)));
    for h in [child, r] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// `object_destroy` révoque toutes les poignées : le fil qui attend encore
/// est réveillé avec le bit.
#[test]
fn destroying_the_notification_wakes_its_waiter_with_the_bit() {
    let mut k = kernel(256);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let mut threads = three_threads(&mut k, &root);
    let (_, t) = threads.remove(0);
    let Ok(Waited::Block(b)) = k.sys_wait(&root, n, NO_DEADLINE) else {
        panic!("attente attendue");
    };
    k.thread_block(0, t, b);
    k.sys_object_destroy(&root, n).unwrap();
    settle(&mut k);
    let (t, result) = pick_one(&mut k);
    assert_eq!(result, Some((SUCCESS_CODE, NOTIFY_ORPHANED)));
    k.thread_finished(t);
    for (_, t) in threads {
        k.thread_finished(t);
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Ce que le noyau signalera compte : la fin d'un fil tient sa
/// notification jusqu'à sa fin, qui pose ses bits puis la rend orpheline.
#[test]
fn an_end_notification_held_by_the_kernel_counts_until_the_end_is_signalled() {
    let mut k = kernel(256);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let r = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    let me = u64::from(basalte_abi::INIT_SELF);
    let s = basalte_abi::ThreadSpec {
        handles: n << 32,
        end_bits: 0b1000,
        ..spec(VA, VA + 16 * PAGE)
    };
    let (h, t) = k.sys_thread_create(&root, me, &s, 64).unwrap();
    k.sys_handle_close(&root, n).unwrap();
    assert_eq!(senders(&mut k, &root, r), (1, false), "tenue par le fil");
    assert_eq!(k.sys_wait(&root, r, 0), Err(Error::WouldBlock));
    k.thread_finished(t);
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    assert_eq!(
        k.sys_wait(&root, r, 0),
        Ok(Waited::Bits(NOTIFY_ORPHANED | 0b1000))
    );
    k.sys_handle_close(&root, r).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Transfert par message : la poignée est inscrite chez le receveur avant
/// d'être retirée chez l'émetteur, le compte ne passe jamais par 0 ; un
/// transfert refusé ne change rien.
#[test]
fn a_transfer_never_takes_the_count_through_zero() {
    let mut k = kernel(1024);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let child = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let child_ep = k
        .sys_process_grant(&root, child, ep, SEND | TRANSFER)
        .unwrap();
    k.sys_process_start(&root, 0, child).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let n = k.sys_notification_create(&cp).unwrap();
    let r = k.sys_handle_duplicate(&cp, n, RECEIVE, 0, 0).unwrap();
    let (server, _) = buffered(&mut k, &root, basalte_abi::INIT_SELF as u64);
    let (client, cbuf) = buffered(&mut k, &root, child);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    // Refusé (poignée inconnue) : rien ne bouge, rien d'orphelin.
    put_handles(&mut k, cbuf, &[n, 0x7777], &[SEND as u16, 0]);
    assert_eq!(
        k.sys_call(&cp, 0, &client, child_ep, msg(info(0, 2), 0))
            .err(),
        Some(Error::InvalidHandle)
    );
    assert_eq!(senders(&mut k, &cp, r), (1, false));
    // Livré : la seule poignée `SEND` passe à la racine.
    put_handles(&mut k, cbuf, &[n], &[SEND as u16]);
    call_blocks(&mut k, &cp, client, child_ep, msg(info(0, 1), 0));
    let (server, _) = pick_one(&mut k);
    assert_eq!(k.lookup(&cp, n).err(), Some(Error::InvalidHandle));
    assert_eq!(senders(&mut k, &cp, r), (1, false), "jamais passé par 0");
    assert_eq!(k.sys_wait(&cp, r, 0), Err(Error::WouldBlock));
    check(&k, &[&root, &cp]);
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 0)).unwrap();
    let (client, _) = pick_one(&mut k);
    k.thread_finished(server);
    k.thread_finished(client);
    let _ = k.sys_process_kill(&root, child);
    settle(&mut k);
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    k.put(cp);
    check(&k, &[&root]);
    k.put(root);
}

/// Liée à une `Endpoint` : le bit est rendu une fois par `receive`, puis
/// plus rien ; une orpheline ne se lie plus (`BadState`).
#[test]
fn a_bound_orphan_reaches_the_receiver_once_and_cannot_be_bound_again() {
    let mut k = kernel(1024);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let n = k.sys_notification_create(&root).unwrap();
    let r = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    k.sys_notification_bind(&root, r, ep).unwrap();
    let (server, _) = buffered(&mut k, &root, basalte_abi::INIT_SELF as u64);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    k.sys_handle_close(&root, n).unwrap();
    settle(&mut k);
    let (server, result) = pick_one(&mut k);
    assert_eq!(result, Some((SUCCESS_CODE, NOTIFY_ORPHANED)));
    // Une fois : le receveur suivant attend.
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    settle(&mut k);
    assert!(k.thread_pick(0).is_none(), "rendu une seule fois");
    // Une autre `Endpoint` : la lier à l'orpheline est refusé.
    let (other, _) = endpoint(&mut k, &root);
    let n2 = k.sys_notification_create(&root).unwrap();
    let r2 = k.sys_handle_duplicate(&root, n2, RECEIVE, 0, 0).unwrap();
    k.sys_handle_close(&root, n2).unwrap();
    assert_eq!(
        k.sys_notification_bind(&root, r2, other),
        Err(Error::BadState)
    );
    k.sys_object_destroy(&root, ep).unwrap();
    settle(&mut k);
    let (server, _) = pick_one(&mut k);
    k.thread_finished(server);
    for h in [r, r2, other] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Une notification que des fils attendent ne se lie pas (`Busy`) : liée
/// sous eux, l'orphelinage n'en réveillait qu'un, les autres dormaient sans
/// fin. Le dernier émetteur perdu, tous sont réveillés.
#[test]
fn a_notification_with_waiting_threads_cannot_be_bound() {
    let mut k = kernel(1024);
    let root = k.root();
    let me = basalte_abi::INIT_SELF as u64;
    let (ep, _) = endpoint(&mut k, &root);
    let n = k.sys_notification_create(&root).unwrap();
    let r = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    for _ in 0..3 {
        let (t, _) = buffered(&mut k, &root, me);
        let Ok(Waited::Block(b)) = k.sys_wait(&root, r, NO_DEADLINE) else {
            panic!("le fil devait attendre");
        };
        k.thread_block(0, t, b);
    }
    assert_eq!(k.sys_notification_bind(&root, r, ep), Err(Error::Busy));
    k.sys_handle_close(&root, n).unwrap();
    settle(&mut k);
    let woken: Vec<ThreadRef> = core::iter::from_fn(|| k.thread_pick(0)).collect();
    assert_eq!(woken.len(), 3, "tous réveillés");
    for t in woken {
        assert_eq!(
            k.thread_take_result(&t),
            Some((SUCCESS_CODE, NOTIFY_ORPHANED))
        );
        k.thread_finished(t);
    }
    // Le refus n'a rien lié : l'`Endpoint` prend une autre notification.
    let other = k.sys_notification_create(&root).unwrap();
    k.sys_notification_bind(&root, other, ep).unwrap();
    for h in [r, other, ep] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}
