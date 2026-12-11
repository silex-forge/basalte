//! Révocation par étiquette (`endpoint_revoke`, N15, jalon 1.6, tâche 6) :
//! les poignées `SEND` sans `RECEIVE` ni `MANAGE` dont `étiquette & masque
//! == valeur` sont vidées, dans toutes les tables, y compris celles qu'un
//! appel en file transporte ; travail borné par appel, repris par
//! l'appelant, les poignées visées mortes dès le premier.

use super::messages::{buffered, call_blocks, endpoint, info, msg, pick_one, put_handles};
use super::*;
use crate::message::Received;

const ME: u64 = basalte_abi::INIT_SELF as u64;
const MANAGE: u64 = Rights::MANAGE.bits() as u64;
const RECEIVE: u64 = Rights::RECEIVE.bits() as u64;

/// Copie `rights` de `ep` portant l'étiquette `tag`.
fn tagged(k: &mut Kernel<TestMachine>, p: &ProcessRef, ep: u64, rights: u64, tag: u64) -> u64 {
    k.sys_handle_duplicate(p, ep, rights, tag, SET_TAG).unwrap()
}

/// La poignée est-elle encore trouvée ?
fn alive(k: &Kernel<TestMachine>, p: &ProcessRef, h: u64) -> bool {
    k.lookup(p, h).is_ok()
}

/// `endpoint_revoke` repris jusqu'à la fin : total vidé, appels faits.
fn revoke_all(
    k: &mut Kernel<TestMachine>,
    p: &ProcessRef,
    ep: u64,
    mask: u64,
    value: u64,
) -> (u64, u64) {
    let (mut total, mut calls) = (0, 0);
    loop {
        let (n, more) = k.sys_endpoint_revoke(p, ep, mask, value).unwrap();
        total += n;
        calls += 1;
        if !more {
            return (total, calls);
        }
    }
}

#[test]
fn revoke_needs_manage_and_closes_only_matching_send_handles() {
    let mut k = kernel(256);
    let root = k.root();
    let start = k.account(&root);
    let (ep, _) = endpoint(&mut k, &root);
    let a = tagged(&mut k, &root, ep, SEND, 0x11);
    let b = tagged(&mut k, &root, ep, SEND | DUP, 0x12);
    let c = tagged(&mut k, &root, ep, SEND, 0x21);
    // Les poignées de serveur (jamais étiquetées : étiqueter réduit aux
    // droits `TAGGED`) ne sont jamais visées, même par un filtre nul.
    let d = k
        .sys_handle_duplicate(&root, ep, SEND | RECEIVE, 0, 0)
        .unwrap();
    let e = k
        .sys_handle_duplicate(&root, ep, SEND | MANAGE, 0, 0)
        .unwrap();
    let send_only = tagged(&mut k, &root, ep, SEND, 0x30);
    assert_eq!(
        k.sys_endpoint_revoke(&root, send_only, 0xF0, 0x10),
        Err(Error::AccessDenied)
    );
    let n = k.sys_notification_create(&root).unwrap();
    assert_eq!(
        k.sys_endpoint_revoke(&root, n, 0xF0, 0x10),
        Err(Error::WrongType)
    );
    // Une valeur hors du masque ne vise rien : `étiquette & masque` ne
    // l'atteint jamais.
    assert_eq!(k.sys_endpoint_revoke(&root, ep, 0xF0, 0x11), Ok((0, false)));
    assert!(alive(&k, &root, a));
    assert_eq!(k.sys_endpoint_revoke(&root, ep, 0xF0, 0x10), Ok((2, false)));
    assert!(!alive(&k, &root, a) && !alive(&k, &root, b));
    for h in [c, d, e, send_only] {
        assert!(alive(&k, &root, h));
    }
    // Rien de plus à vider : 0.
    assert_eq!(k.sys_endpoint_revoke(&root, ep, 0xF0, 0x10), Ok((0, false)));
    // Masque nul, valeur nulle : toute poignée `SEND` seule (`c`,
    // `send_only`) ; `ep`, `d`, `e` restent.
    assert_eq!(k.sys_endpoint_revoke(&root, e, 0, 0), Ok((2, false)));
    assert!(!alive(&k, &root, c) && !alive(&k, &root, send_only));
    for h in [ep, d, e] {
        assert!(alive(&k, &root, h));
    }
    for h in [ep, d, e, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    assert_eq!(k.account(&root), start);
    check(&k, &[&root]);
}

#[test]
fn revoke_reaches_every_table_and_the_handles_a_queued_call_carries() {
    let mut k = kernel(1024);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (ep2, _) = endpoint(&mut k, &root);
    let child_h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let mine = tagged(&mut k, &root, ep, SEND, 7);
    let theirs = tagged(&mut k, &root, ep, SEND | TRANSFER | DUP, 7);
    let kept = tagged(&mut k, &root, ep, SEND | DUP, 8);
    let c_theirs = k
        .sys_process_grant(&root, child_h, theirs, SEND | TRANSFER)
        .unwrap();
    let c_kept = k.sys_process_grant(&root, child_h, kept, SEND).unwrap();
    let c_ep2 = k.sys_process_grant(&root, child_h, ep2, SEND).unwrap();
    k.sys_process_start(&root, 0, child_h).unwrap();
    let child = k.process_of(&root, child_h).unwrap();
    // L'enfant appelle `ep2` en transférant sa poignée étiquetée 7 de `ep` :
    // l'appel attend en file, la poignée encore dans sa table.
    let (caller, cbuf) = buffered(&mut k, &root, child_h);
    let tc = caller.0;
    put_handles(&mut k, cbuf, &[c_theirs], &[0]);
    call_blocks(&mut k, &child, caller, c_ep2, msg(info(0, 1), 0));
    assert_eq!(
        k.sys_endpoint_revoke(&root, ep, u64::MAX, 7),
        Ok((3, false))
    );
    assert!(!alive(&k, &root, mine) && !alive(&k, &root, theirs));
    assert!(!alive(&k, &child, c_theirs));
    assert!(alive(&k, &child, c_kept) && alive(&k, &root, kept));
    // La livraison de l'appel en file échoue : `InvalidHandle` pour
    // l'appelant, et la réception est refaite.
    let (server, _) = buffered(&mut k, &root, ME);
    assert_eq!(
        k.sys_receive(&root, 0, &server, ep2, 0),
        Ok(Received::Again)
    );
    let (t, result) = pick_one(&mut k);
    assert_eq!((t.0, result), (tc, Some((Error::InvalidHandle.code(), 0))));
    k.thread_finished(t);
    k.thread_finished(server);
    let _ = k.sys_process_kill(&root, child_h);
    settle(&mut k);
    for h in [ep, ep2, kept, child_h] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    k.put(child);
    check(&k, &[&root]);
}

#[test]
fn a_long_revoke_is_bounded_resumed_and_kills_its_targets_at_once() {
    let mut k = kernel(1024);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    // 200 poignées, les paires visées (étiquette 1), les impaires non.
    let all: Vec<u64> = (0..200)
        .map(|i| tagged(&mut k, &root, ep, SEND, i % 2 + 1))
        .collect();
    let (n, more) = k.sys_endpoint_revoke(&root, ep, u64::MAX, 1).unwrap();
    assert!(more, "borné : {n}");
    assert!(n <= DESTROY_STEP);
    // Toutes les visées sont mortes dès le premier appel, vidées ou non.
    for (i, &h) in all.iter().enumerate() {
        assert_eq!(alive(&k, &root, h), i % 2 == 1, "{i}");
    }
    // Une autre révocation attend la fin de celle-ci.
    assert_eq!(
        k.sys_endpoint_revoke(&root, ep, u64::MAX, 2),
        Err(Error::Busy)
    );
    // Entre deux appels : les poignées non visées sont fermées par leur
    // détenteur (le curseur de la révocation en désigne une) ; une poignée
    // visée créée pendant la révocation l'est aussi, et comptée.
    let cursor = k.r(obj + E_REVOKE_CURSOR);
    assert_ne!(cursor, 0);
    assert_eq!(k.r(cursor + S_TAG), 2, "le curseur désigne une non visée");
    for (i, &h) in all.iter().enumerate() {
        if i % 2 == 1 {
            k.sys_handle_close(&root, h).unwrap();
        }
    }
    let late = tagged(&mut k, &root, ep, SEND, 1);
    assert!(!alive(&k, &root, late));
    let (rest, calls) = revoke_all(&mut k, &root, ep, u64::MAX, 1);
    assert_eq!(n + rest, 101);
    assert!(calls >= 1);
    // Finie, une autre peut commencer ; la nouvelle poignée vit.
    let fresh = tagged(&mut k, &root, ep, SEND, 1);
    assert!(alive(&k, &root, fresh));
    assert_eq!(
        k.sys_endpoint_revoke(&root, ep, u64::MAX, 2),
        Ok((0, false))
    );
    for h in [ep, fresh] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

#[test]
fn an_endpoint_destroyed_or_a_holder_killed_during_a_revoke_stays_consistent() {
    let mut k = kernel(1024);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let child_h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let src = tagged(&mut k, &root, ep, SEND | DUP, 3);
    let child = k.process_of(&root, child_h).unwrap();
    for _ in 0..100 {
        k.sys_process_grant(&root, child_h, src, SEND).unwrap();
    }
    for _ in 0..100 {
        tagged(&mut k, &root, ep, SEND, 3);
    }
    let (n, more) = k.sys_endpoint_revoke(&root, ep, u64::MAX, 3).unwrap();
    assert!(more);
    // Le détenteur meurt : ses poignées partent avec lui, hors du compte.
    k.sys_process_kill(&root, child_h).unwrap();
    settle(&mut k);
    let (rest, _) = revoke_all(&mut k, &root, ep, u64::MAX, 3);
    // Les 100 poignées de la racine (posées en dernier, en tête : le
    // premier pas n'examine qu'elles) et `src` ; celles de l'enfant ne sont
    // pas comptées.
    assert_eq!(n, DESTROY_STEP);
    assert_eq!(n + rest, 101);
    // Une `Endpoint` détruite au milieu d'une révocation.
    let (ep2, _) = endpoint(&mut k, &root);
    let keep = k
        .sys_handle_duplicate(&root, ep2, SEND | MANAGE | DUP, 0, 0)
        .unwrap();
    for _ in 0..150 {
        tagged(&mut k, &root, ep2, SEND, 5);
    }
    assert!(k.sys_endpoint_revoke(&root, ep2, u64::MAX, 5).unwrap().1);
    k.sys_object_destroy(&root, keep).unwrap();
    settle(&mut k);
    assert_eq!(
        k.sys_endpoint_revoke(&root, ep2, u64::MAX, 5),
        Err(Error::InvalidHandle)
    );
    for h in [ep, src, child_h, ep2] {
        let _ = k.sys_handle_close(&root, h);
    }
    settle(&mut k);
    k.put(child);
    check(&k, &[&root]);
}
