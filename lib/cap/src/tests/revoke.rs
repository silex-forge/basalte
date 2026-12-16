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

/// 0.14.0 (`receive+tag`, demande d'Ardoise) : un détenteur de `RECEIVE`
/// sans `MANAGE` révoque les seules étiquettes du serveur
/// (`SERVER_TAG`, bit 63, dans le masque et dans la valeur) ; celles
/// qu'`init` pose (indices, masques de classes) lui échappent toujours.
#[test]
fn a_receiver_revokes_only_its_own_tag_space() {
    use basalte_abi::SERVER_TAG;
    let mut k = kernel(256);
    let root = k.root();
    let start = k.account(&root);
    let (ep, _) = endpoint(&mut k, &root);
    let server = k
        .sys_handle_duplicate(
            &root,
            ep,
            RECEIVE | SEND | DUP | Rights::TRANSFER.bits() as u64,
            0,
            0,
        )
        .unwrap();
    let derived = tagged(&mut k, &root, server, SEND | DUP, SERVER_TAG | 7);
    let other = tagged(&mut k, &root, server, SEND, SERVER_TAG | 8);
    let from_init = tagged(&mut k, &root, ep, SEND, 3);
    let wide = tagged(&mut k, &root, ep, SEND, SERVER_TAG | 3);
    // Hors de l'espace du serveur : refusé sans rien couper.
    for (mask, value) in [
        (0, 0),
        (0xFF, 3),
        (SERVER_TAG, 0),
        (0, SERVER_TAG),
        (u64::MAX >> 1, 3),
    ] {
        assert_eq!(
            k.sys_endpoint_revoke(&root, server, mask, value),
            Err(Error::AccessDenied),
            "{mask:#x} {value:#x}"
        );
    }
    let send_dup = tagged(&mut k, &root, ep, SEND | DUP, 0x40);
    assert_eq!(
        k.sys_endpoint_revoke(&root, send_dup, SERVER_TAG, SERVER_TAG),
        Err(Error::AccessDenied),
        "SEND seul : jamais"
    );
    for h in [derived, other, from_init, wide] {
        assert!(alive(&k, &root, h));
    }
    // Une dérivée exacte.
    assert_eq!(
        k.sys_endpoint_revoke(&root, server, u64::MAX, SERVER_TAG | 7),
        Ok((1, false))
    );
    assert!(!alive(&k, &root, derived) && alive(&k, &root, other));
    // Tout l'espace du serveur : `other` et `wide`, jamais `from_init`.
    assert_eq!(
        k.sys_endpoint_revoke(&root, server, SERVER_TAG, SERVER_TAG),
        Ok((2, false))
    );
    assert!(!alive(&k, &root, other) && !alive(&k, &root, wide));
    assert!(alive(&k, &root, from_init) && alive(&k, &root, send_dup));
    for h in [ep, server, from_init, send_dup] {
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
    // Une autre révocation n'est jamais refusée : elle fait avancer celle
    // en cours, et dit de reprendre (relecture 1.6, M2).
    let (m, again) = k.sys_endpoint_revoke(&root, ep, u64::MAX, 2).unwrap();
    assert!(again && m <= DESTROY_STEP);
    // Entre deux appels : les poignées non visées sont fermées par leur
    // détenteur (le curseur de la révocation en désigne une) ; une poignée
    // visée n'est pas créée pendant la révocation (relecture 1.6, I2).
    let cursor = k.r(obj + E_REVOKE_CURSOR);
    assert_ne!(cursor, 0);
    assert_eq!(k.r(cursor + S_TAG), 2, "le curseur désigne une non visée");
    for (i, &h) in all.iter().enumerate() {
        if i % 2 == 1 {
            k.sys_handle_close(&root, h).unwrap();
        }
    }
    assert_eq!(
        k.sys_handle_duplicate(&root, ep, SEND, 1, SET_TAG),
        Err(Error::Busy)
    );
    let (rest, calls) = revoke_all(&mut k, &root, ep, u64::MAX, 1);
    assert_eq!(n + m + rest, 100);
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

// ---- Relecture du jalon 1.6 : I1, I2, M2 ----

/// Toutes les poignées vivantes de `ep` dans la table de `p` qui portent
/// `SEND` sans `RECEIVE` ni `MANAGE` et `étiquette & masque == valeur`.
pub(super) fn targeted_alive(k: &Kernel<TestMachine>, obj: u64, mask: u64, value: u64) -> u64 {
    let mut n = 0;
    let mut slot = k.r(obj + HANDLES);
    while slot != 0 {
        let rights = Rights::from_bits(k.r(slot + S_RIGHTS) & 0xFFFF).unwrap();
        if basalte_msg::revoked(rights, k.r(slot + S_TAG), mask, value) {
            n += 1;
        }
        slot = k.r(slot + S_NEXT);
    }
    n
}

/// Preuve R1 du relecteur (I2) : le curseur tombe à 0 par une fermeture
/// extérieure (la case qu'il désignait était la dernière de la liste)
/// alors que le filtre reste posé ; une poignée visée créée ensuite aurait
/// été posée en tête, jamais examinée. Désormais, aucune poignée visée
/// n'est créée pendant la révocation (`Busy`), et la fin dit vrai.
#[test]
fn review_r1_a_targeted_handle_made_after_the_cursor_fell_to_zero_survives() {
    let mut k = kernel(1024);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    // Liste (tête → queue) : visées…, m, ep.
    let m = k
        .sys_handle_duplicate(&root, ep, SEND | RECEIVE | MANAGE | DUP, 0, 0)
        .unwrap();
    let n_targets = DESTROY_STEP - 1;
    for _ in 0..n_targets {
        tagged(&mut k, &root, m, SEND, 1);
    }
    let (n, more) = k.sys_endpoint_revoke(&root, m, u64::MAX, 1).unwrap();
    assert_eq!((n, more), (n_targets, true));
    // Le curseur désigne `ep`, la dernière case.
    let cursor = k.r(obj + E_REVOKE_CURSOR);
    assert_eq!(k.r(cursor + S_NEXT), 0, "curseur sur la dernière case");
    k.sys_handle_close(&root, ep).unwrap();
    assert_eq!(k.r(obj + E_REVOKE_CURSOR), 0, "curseur tombé à 0");
    // Poignée visée créée pendant la révocation : refusée.
    assert_eq!(
        k.sys_handle_duplicate(&root, m, SEND, 1, SET_TAG),
        Err(Error::Busy)
    );
    let (_, more2) = k.sys_endpoint_revoke(&root, m, u64::MAX, 1).unwrap();
    assert!(!more2);
    assert_eq!(
        targeted_alive(&k, obj, u64::MAX, 1),
        0,
        "R1 : visée vivante"
    );
    // Finie : la même poignée se crée et vit.
    let late = tagged(&mut k, &root, m, SEND, 1);
    assert!(alive(&k, &root, late));
    for h in [m, late] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

/// Preuve R2 du relecteur (I1) : un appel en file fait avec une poignée
/// `SEND` étiquetée, révoquée ensuite par `endpoint_revoke`, n'est plus
/// livré ; son appelant est réveillé avec `InvalidHandle`.
#[test]
fn review_r2_a_queued_call_survives_the_revocation_of_its_send_handle() {
    let mut k = kernel(1024);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let client = tagged(&mut k, &root, ep, SEND, 0x77);
    let (caller, _) = buffered(&mut k, &root, ME);
    let tc = caller.0;
    call_blocks(&mut k, &root, caller, client, msg(info(0, 0), 5));
    // La poignée et l'appel en file : deux coupés.
    assert_eq!(
        k.sys_endpoint_revoke(&root, ep, u64::MAX, 0x77),
        Ok((2, false))
    );
    assert!(k.lookup(&root, client).is_err());
    let (t, result) = pick_one(&mut k);
    assert_eq!((t.0, result), (tc, Some((Error::InvalidHandle.code(), 0))));
    let (server, _) = buffered(&mut k, &root, ME);
    match k.sys_receive(&root, 0, &server, ep, 0) {
        Ok(Received::Message { label, .. }) => {
            panic!("R2 : appel livré après révocation, étiquette {label:#x}")
        }
        other => assert_eq!(other, Err(Error::WouldBlock)),
    }
    k.thread_finished(t);
    k.thread_finished(server);
    k.sys_handle_close(&root, ep).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
}

/// I1, réponses en attente : un appel livré avant la révocation, dont le
/// serveur n'a pas encore répondu, est annulé (appelant réveillé avec
/// `InvalidHandle`) ; la réponse du serveur rend `BadState`, comme à un
/// appelant mort. Un appel d'un autre client, livré lui aussi, n'est pas
/// touché.
#[test]
fn a_revoke_cancels_the_delivered_calls_that_wait_for_a_reply() {
    let mut k = kernel(1024);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let gone = tagged(&mut k, &root, ep, SEND, 0x10);
    let kept = tagged(&mut k, &root, ep, SEND, 0x20);
    let (a, _) = buffered(&mut k, &root, ME);
    let (b, _) = buffered(&mut k, &root, ME);
    let (ta, tb) = (a.0, b.0);
    call_blocks(&mut k, &root, a, gone, msg(info(0, 0), 1));
    call_blocks(&mut k, &root, b, kept, msg(info(0, 0), 2));
    let (s1, _) = buffered(&mut k, &root, ME);
    let (s2, _) = buffered(&mut k, &root, ME);
    for s in [&s1, &s2] {
        assert!(matches!(
            k.sys_receive(&root, 0, s, ep, 0),
            Ok(Received::Message { .. })
        ));
    }
    assert_ne!(k.r(obj + E_REPLY_WAIT), 0, "deux réponses attendues");
    assert_eq!(k.r(obj + REFS), 2, "chaque appelant livré tient l'Endpoint");
    assert_eq!(
        k.sys_endpoint_revoke(&root, ep, u64::MAX, 0x10),
        Ok((2, false))
    );
    let (t, result) = pick_one(&mut k);
    assert_eq!((t.0, result), (ta, Some((Error::InvalidHandle.code(), 0))));
    assert_eq!(k.r(obj + REFS), 1);
    // `s1` tenait l'appel annulé : sa réponse ne trouve plus personne.
    assert_eq!(
        k.sys_reply(&root, 0, &s1, msg(info(0, 0), 0)),
        Err(Error::BadState)
    );
    k.sys_reply(&root, 0, &s2, msg(info(0, 0), 0)).unwrap();
    let (u, result) = pick_one(&mut k);
    assert_eq!((u.0, result), (tb, Some((0, 0))));
    assert_eq!((k.r(obj + REFS), k.r(obj + E_REPLY_WAIT)), (0, 0));
    for x in [t, u, s1, s2] {
        k.thread_finished(x);
    }
    for h in [ep, kept] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

/// I1 : pendant une révocation longue (pas encore à la file), un appel
/// visé en file n'est plus livré : la réception le congédie
/// (`InvalidHandle`) et se refait ; un appel non visé derrière lui est
/// livré.
#[test]
fn a_targeted_queued_call_is_not_delivered_while_the_revoke_runs() {
    let mut k = kernel(2048);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let gone = tagged(&mut k, &root, ep, SEND, 1);
    let kept = tagged(&mut k, &root, ep, SEND, 2);
    let (a, _) = buffered(&mut k, &root, ME);
    let (b, _) = buffered(&mut k, &root, ME);
    let (ta, tb) = (a.0, b.0);
    call_blocks(&mut k, &root, a, gone, msg(info(0, 0), 1));
    call_blocks(&mut k, &root, b, kept, msg(info(0, 0), 2));
    for _ in 0..2 * DESTROY_STEP {
        tagged(&mut k, &root, ep, SEND, 2);
    }
    let (_, more) = k.sys_endpoint_revoke(&root, ep, u64::MAX, 1).unwrap();
    assert!(more, "encore aux poignées");
    let (server, _) = buffered(&mut k, &root, ME);
    assert_eq!(k.sys_receive(&root, 0, &server, ep, 0), Ok(Received::Again));
    let (t, result) = pick_one(&mut k);
    assert_eq!((t.0, result), (ta, Some((Error::InvalidHandle.code(), 0))));
    match k.sys_receive(&root, 0, &server, ep, 0) {
        Ok(Received::Message { label, message }) => {
            assert_eq!((label, message.words[0]), (2, 2));
        }
        other => panic!("{other:?}"),
    }
    let (_, calls) = revoke_all(&mut k, &root, ep, u64::MAX, 1);
    assert!(calls >= 1);
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 0)).unwrap();
    let (u, _) = pick_one(&mut k);
    assert_eq!(u.0, tb);
    for x in [t, u, server] {
        k.thread_finished(x);
    }
    k.sys_handle_close(&root, ep).unwrap();
    k.sys_handle_close(&root, kept).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
}

/// I2 : pendant une révocation, aucune poignée visée n'est créée ni
/// installée : duplication étiquetée, duplication qui réduit une poignée
/// de serveur à `SEND` seul (filtre nul), `process_grant`, transfert par
/// message réduit par son masque (tout ou rien : l'appel échoue, rien ne
/// bouge). Une poignée non visée se crée.
#[test]
fn no_targeted_handle_is_made_or_moved_while_a_revoke_runs() {
    let mut k = kernel(2048);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let (ep2, _) = endpoint(&mut k, &root);
    let server = k
        .sys_handle_duplicate(&root, ep, SEND | RECEIVE | DUP | TRANSFER, 0, 0)
        .unwrap();
    for _ in 0..2 * DESTROY_STEP {
        tagged(&mut k, &root, ep, SEND, 9);
    }
    // Filtre nul : toute poignée `SEND` seule.
    let (_, more) = k.sys_endpoint_revoke(&root, ep, 0, 0).unwrap();
    assert!(more);
    assert_eq!(
        k.sys_handle_duplicate(&root, ep, SEND, 3, SET_TAG),
        Err(Error::Busy)
    );
    // m4 (relecture de 0.6.2 à 0.6.9) : la pose à un indice réservé de la
    // racine passe par la même garde (aucune `Endpoint` n'y est posée
    // aujourd'hui : la garde était sans test). Visée : refusée, la case
    // reste vide et l'objet ne gagne aucune poignée.
    let handles = k.r(obj + META);
    assert_eq!(
        k.insert_at(root.0, 4, obj, ObjectType::Endpoint, Rights::SEND)
            .map(|_| ()),
        Err(Error::Busy)
    );
    assert_eq!(k.lookup(&root, 4).err(), Some(Error::InvalidHandle));
    assert_eq!(k.r(obj + META), handles);
    assert_eq!(
        k.sys_handle_duplicate(&root, server, SEND, 0, 0),
        Err(Error::Busy)
    );
    let child = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    assert_eq!(
        k.sys_process_grant(&root, child, server, SEND),
        Err(Error::Busy)
    );
    // Sans `RECEIVE` ni `MANAGE`, `SEND | DUP` est visée elle aussi.
    assert_eq!(
        k.sys_handle_duplicate(&root, server, SEND | DUP, 0, 0),
        Err(Error::Busy)
    );
    let fine = k
        .sys_handle_duplicate(&root, server, SEND | RECEIVE, 0, 0)
        .unwrap();
    // Transfert réduit à `SEND` seul : refusé avant tout effet.
    let (caller, cbuf) = buffered(&mut k, &root, ME);
    let (rx, _) = buffered(&mut k, &root, ME);
    let b = k.sys_receive(&root, 0, &rx, ep2, NO_DEADLINE).unwrap();
    let Received::Block(b) = b else { panic!() };
    k.thread_block(0, rx, b);
    put_handles(&mut k, cbuf, &[server], &[SEND as u16]);
    assert_eq!(
        k.sys_call(&root, 0, &caller, ep2, msg(info(0, 1), 0)),
        Err(Error::Busy)
    );
    assert!(alive(&k, &root, server), "rien n'a bougé");
    let (_, calls) = revoke_all(&mut k, &root, ep, 0, 0);
    assert!(calls >= 1);
    assert_eq!(targeted_alive(&k, obj, 0, 0), 0);
    k.thread_finished(caller);
    let _ = k.sys_process_kill(&root, child);
    k.sys_object_destroy(&root, ep2).unwrap();
    settle(&mut k);
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
    for h in [ep, server, fine, child] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
}

/// M2 : une révocation abandonnée en route (son auteur mort) ne bloque
/// personne : un autre détenteur de `MANAGE`, avec un autre filtre, la
/// fait avancer (`à reprendre`), puis fait la sienne ; à la fin, ni les
/// visées de l'une ni celles de l'autre ne vivent.
#[test]
fn an_abandoned_revoke_is_finished_by_any_manage_holder() {
    let mut k = kernel(4096);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let child_h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let c_ep = k
        .sys_process_grant(&root, child_h, ep, SEND | MANAGE)
        .unwrap();
    k.sys_process_start(&root, 0, child_h).unwrap();
    let child = k.process_of(&root, child_h).unwrap();
    for i in 0..3 * DESTROY_STEP {
        tagged(&mut k, &root, ep, SEND, i % 3);
    }
    // L'enfant commence la révocation de l'étiquette 1, puis meurt.
    assert!(k.sys_endpoint_revoke(&child, c_ep, u64::MAX, 1).unwrap().1);
    k.sys_process_kill(&root, child_h).unwrap();
    settle(&mut k);
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
    // La racine révoque l'étiquette 2 : jamais `Busy`.
    let (_, calls) = revoke_all(&mut k, &root, ep, u64::MAX, 2);
    assert!(calls >= 2, "la révocation abandonnée d'abord : {calls}");
    assert_eq!(targeted_alive(&k, obj, u64::MAX, 1), 0, "abandonnée finie");
    assert_eq!(targeted_alive(&k, obj, u64::MAX, 2), 0, "la sienne aussi");
    assert_eq!(targeted_alive(&k, obj, u64::MAX, 0), DESTROY_STEP);
    assert_eq!(k.flags(obj) & FLAG_REVOKE_TAG, 0);
    k.sys_handle_close(&root, ep).unwrap();
    k.sys_handle_close(&root, child_h).unwrap();
    settle(&mut k);
    k.put(child);
    check(&k, &[&root]);
}

/// Une poignée de client suivie par le test aléatoire : poignée, étiquette,
/// droits, identité (jamais réutilisée).
#[derive(Clone, Copy)]
struct Client {
    h: u64,
    tag: u64,
    rights: Rights,
    id: u64,
}

/// Filtres tirés par le test aléatoire : étiquettes exactes, deux bits
/// bas, filtre nul (toute poignée `SEND` sans `RECEIVE` ni `MANAGE`).
const FILTERS: [(u64, u64); 7] = [
    (u64::MAX, 0),
    (u64::MAX, 1),
    (u64::MAX, 2),
    (u64::MAX, 3),
    (3, 1),
    (2, 2),
    (0, 0),
];

/// Ce qui vit encore de visé par le filtre en cours de `obj` (ou par
/// `(mask, value)`) : poignées de toutes les tables, appelants en file,
/// appelants livrés qui attendent une réponse.
fn targeted_anywhere(k: &Kernel<TestMachine>, obj: u64, mask: u64, value: u64) -> u64 {
    let mut n = targeted_alive(k, obj, mask, value);
    let rev = |t: u64| {
        let rights = Rights::from_bits(k.r(t + T_CALL_RIGHTS)).unwrap();
        u64::from(basalte_msg::revoked(rights, k.r(t + T_LABEL), mask, value))
    };
    let mut t = k.queues_of(obj).callers.head;
    while t != 0 {
        n += rev(t);
        t = k.r(t + T_NEXT);
    }
    let mut t = k.r(obj + E_REPLY_WAIT);
    while t != 0 {
        n += rev(t);
        t = k.r(t + T_NEXT);
    }
    n
}

/// I1, I2 et M2 sur des suites aléatoires d'opérations entrelacées avec
/// des révocations : création de poignées étiquetées ou non (refusée,
/// `Busy`, exactement quand la révocation en cours la viserait), appels
/// (livrés aussitôt ou en file), réceptions, réponses, fermetures,
/// révocations par la racine ou par un enfant qui meurt en route, avec des
/// filtres différents (jamais `Busy`). Propriétés : quand un appel rend
/// « fini », plus rien de visé ne vit (poignée, appel en file, réponse en
/// attente) ; aucun appel fait par une poignée visée par une révocation
/// commencée n'est livré ensuite, aucune réponse ne lui parvient après la
/// fin ; à la fin, tout est rendu.
#[test]
fn random_revokes_leave_no_targeted_handle_call_or_reply_alive() {
    let (seeds, steps): (Vec<u64>, usize) = if cfg!(miri) {
        (Vec::from([3]), 300)
    } else {
        ((1..=40).collect(), 1500)
    };
    let (mut finished, mut refused, mut cancelled, mut delivered, mut taken_over) = (0, 0, 0, 0, 0);
    let mut woken_cancelled = 0;
    for seed in seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut k = kernel(8192);
        let root = k.root();
        let (ep, obj) = endpoint(&mut k, &root);
        let child_h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
        let c_ep = k
            .sys_process_grant(&root, child_h, ep, SEND | MANAGE)
            .unwrap();
        k.sys_process_start(&root, 0, child_h).unwrap();
        let child = k.process_of(&root, child_h).unwrap();
        let mut child_alive = true;
        let mut clients: Vec<Client> = Vec::new();
        let mut next_id = 1;
        // Identités marquées : poignées visées par une révocation commencée
        // (`dead`), et par une révocation finie (`gone`).
        let mut dead: BTreeMap<u64, ()> = BTreeMap::new();
        let mut gone: BTreeMap<u64, ()> = BTreeMap::new();
        // Droits et étiquette de chaque identité : un appel en file reste
        // visé même si sa poignée a été fermée depuis.
        let mut ids: BTreeMap<u64, (Rights, u64)> = BTreeMap::new();
        let mut idle: Vec<ThreadRef> = (0..6).map(|_| buffered(&mut k, &root, ME).0).collect();
        let mut servers: Vec<ThreadRef> = (0..2).map(|_| buffered(&mut k, &root, ME).0).collect();
        // Fil appelant → identité de la poignée de son appel ; serveur →
        // appelant tenu.
        let mut calls: BTreeMap<u64, u64> = BTreeMap::new();
        let mut holds: BTreeMap<u64, u64> = BTreeMap::new();
        for _ in 0..steps {
            let r = rng.next();
            let pick = (r >> 8) as usize;
            let flag = k.flags(obj) & FLAG_REVOKE_TAG != 0;
            let filter = (k.r(obj + E_REVOKE_MASK), k.r(obj + E_REVOKE_VALUE));
            match r % 16 {
                0..=2 => {
                    // Poignée de client : étiquetée (droits `TAGGED`), ou
                    // copie sans étiquette, `SEND` seul ou de serveur.
                    let (rights, tag, set) = match pick % 4 {
                        0 | 1 => (SEND | DUP | TRANSFER, (pick >> 2) as u64 % 4, SET_TAG),
                        2 => (SEND, 0, 0),
                        _ => (SEND | RECEIVE, 0, 0),
                    };
                    let rr = Rights::from_bits(rights).unwrap();
                    let hit = flag && basalte_msg::revoked(rr, tag, filter.0, filter.1);
                    // Parfois par lots : des révocations longues, sur
                    // plusieurs appels.
                    let batch = if pick & 0x1000 != 0 {
                        1 + (pick >> 13) % 48
                    } else {
                        1
                    };
                    for _ in 0..batch {
                        match k.sys_handle_duplicate(&root, ep, rights, tag, set) {
                            Ok(h) => {
                                assert!(!hit, "poignée visée créée pendant la révocation");
                                clients.push(Client {
                                    h,
                                    tag,
                                    rights: rr,
                                    id: next_id,
                                });
                                ids.insert(next_id, (rr, tag));
                                next_id += 1;
                            }
                            Err(e) => {
                                assert_eq!((e, hit), (Error::Busy, true));
                                refused += 1;
                            }
                        }
                    }
                }
                3..=5 => {
                    if clients.is_empty() || idle.is_empty() {
                        continue;
                    }
                    let c = clients[pick % clients.len()];
                    let t = idle.pop().unwrap();
                    let hit = flag && basalte_msg::revoked(c.rights, c.tag, filter.0, filter.1);
                    let direct = k.queues_of(obj).receivers.head != 0;
                    let res = k.sys_call(&root, 0, &t, c.h, msg(info(0, 0), t.0));
                    match res {
                        Ok(b) => {
                            assert!(!hit, "appel par une poignée visée");
                            // Livré aussitôt au receveur qui attendait.
                            delivered += u64::from(direct);
                            calls.insert(t.0, c.id);
                            k.thread_block(0, t, b);
                        }
                        Err(_) => idle.push(t),
                    }
                }
                6..=8 => {
                    let Some(s) = servers.pop() else { continue };
                    let deadline = if pick & 1 == 0 { 0 } else { NO_DEADLINE };
                    match k.sys_receive(&root, 0, &s, ep, deadline) {
                        Ok(Received::Message { message, .. }) => {
                            let caller = message.words[0];
                            let id = calls[&caller];
                            assert!(!dead.contains_key(&id), "appel révoqué livré");
                            holds.insert(s.0, caller);
                            delivered += 1;
                            servers.push(s);
                        }
                        Ok(Received::Block(b)) => {
                            holds.remove(&s.0);
                            k.thread_block(0, s, b);
                        }
                        Ok(Received::Again) => servers.push(s),
                        _ => servers.push(s),
                    }
                }
                9 | 10 => {
                    let Some(s) = servers.get(pick % servers.len().max(1)) else {
                        continue;
                    };
                    if let Some(&caller) = holds.get(&s.0) {
                        let res = k.sys_reply(&root, 0, s, msg(info(0, 0), caller));
                        if res.is_ok() {
                            assert!(!gone.contains_key(&calls[&caller]), "réponse après la fin");
                        }
                        holds.remove(&s.0);
                    }
                }
                11 | 12 => {
                    let (mask, value) = FILTERS[pick % FILTERS.len()];
                    let by_child = child_alive && pick & 0x100 != 0;
                    let res = if by_child {
                        k.sys_endpoint_revoke(&child, c_ep, mask, value)
                    } else {
                        k.sys_endpoint_revoke(&root, ep, mask, value)
                    };
                    let (n, more) = res.expect("jamais Busy");
                    // La révocation qui était en cours a pu finir ici.
                    if flag {
                        for (&id, &(rights, tag)) in &ids {
                            if basalte_msg::revoked(rights, tag, filter.0, filter.1) {
                                dead.insert(id, ());
                            }
                        }
                    }
                    cancelled += n;
                    if flag && filter != (mask, value) {
                        assert!(more, "une autre révocation en cours : à reprendre");
                        taken_over += 1;
                    }
                    // Une révocation en cours : ses visées sont mortes.
                    if k.flags(obj) & FLAG_REVOKE_TAG != 0 {
                        let (m, v) = (k.r(obj + E_REVOKE_MASK), k.r(obj + E_REVOKE_VALUE));
                        for (&id, &(rights, tag)) in &ids {
                            if basalte_msg::revoked(rights, tag, m, v) {
                                dead.insert(id, ());
                            }
                        }
                    }
                    if !more {
                        assert_eq!(targeted_anywhere(&k, obj, mask, value), 0, "fini");
                        for (&id, &(rights, tag)) in &ids {
                            if basalte_msg::revoked(rights, tag, mask, value) {
                                dead.insert(id, ());
                                gone.insert(id, ());
                            }
                        }
                        finished += 1;
                    }
                    if by_child && pick & 0x600 == 0 {
                        // Le révocateur meurt en route.
                        k.sys_process_kill(&root, child_h).unwrap();
                        child_alive = false;
                    }
                    clients.retain(|c| alive(&k, &root, c.h));
                }
                13 => {
                    if !clients.is_empty() {
                        let c = clients.remove(pick % clients.len());
                        k.sys_handle_close(&root, c.h).unwrap();
                    }
                }
                _ => {
                    settle(&mut k);
                    while let Some(t) = k.thread_pick(0) {
                        let result = k.thread_take_result(&t);
                        if let Some(id) = calls.remove(&t.0) {
                            if result == Some((Error::InvalidHandle.code(), 0)) {
                                assert!(dead.contains_key(&id), "annulé sans révocation");
                                woken_cancelled += 1;
                            }
                            idle.push(t);
                        } else {
                            // Serveur réveillé par un appel livré (avant
                            // toute révocation qui le viserait : vérifié à
                            // l'appel) : il le tient, s'il n'a pas été
                            // annulé depuis.
                            holds.remove(&t.0);
                            if result.is_some_and(|(code, _)| code == 0) && k.r(t.0 + T_REPLY) != 0
                            {
                                holds.insert(t.0, k.r(t.0 + T_FRAME + FRAME_RDX));
                            }
                            servers.push(t);
                        }
                    }
                }
            }
            // Pendant une révocation, rien de visé n'entre : poignées
            // nouvelles refusées, appels refusés ou congédiés.
            if k.flags(obj) & FLAG_REVOKE_TAG != 0 {
                let (m, v) = (k.r(obj + E_REVOKE_MASK), k.r(obj + E_REVOKE_VALUE));
                for c in &clients {
                    if basalte_msg::revoked(c.rights, c.tag, m, v) {
                        assert!(!alive(&k, &root, c.h), "visée trouvée");
                    }
                }
            }
        }
        // Défait : l'Endpoint détruite congédie les attentes.
        if child_alive {
            k.sys_process_kill(&root, child_h).unwrap();
        }
        k.sys_object_destroy(&root, ep).unwrap();
        settle(&mut k);
        for t in servers.drain(..).chain(idle.drain(..)) {
            k.thread_finished(t);
        }
        loop {
            settle(&mut k);
            let Some(t) = k.thread_pick(0) else { break };
            k.thread_finished(t);
        }
        for c in clients {
            let _ = k.sys_handle_close(&root, c.h);
        }
        k.sys_handle_close(&root, child_h).unwrap();
        settle(&mut k);
        k.put(child);
        check(&k, &[&root]);
    }
    std::eprintln!(
        "révocations finies {finished}, refus {refused}, coupées {cancelled}, livrés {delivered}, reprises {taken_over}, appels annulés {woken_cancelled}"
    );
    let least = if cfg!(miri) { 1 } else { 50 };
    for (what, n) in [
        ("révocations finies", finished),
        ("créations refusées", refused),
        ("coupées", cancelled),
        ("livraisons", delivered),
        ("reprises d'une autre", taken_over),
        ("appels annulés", woken_cancelled),
    ] {
        assert!(n >= least, "{what} : {n}");
    }
}
