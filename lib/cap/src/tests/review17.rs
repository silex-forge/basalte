//! Preuves de la relecture indépendante de 0.6.2 à 0.6.9 (2026-12-12),
//! reprises telles quelles : chacune était rouge avant sa correction.

use super::messages::{buffered, endpoint, info, msg, put_handles, receive_blocks};
use super::*;
use std::println;

const ME: u64 = basalte_abi::INIT_SELF as u64;
const RECEIVE: u64 = Rights::RECEIVE.bits() as u64;

/// Mise en place commune de C1 : une `Endpoint` dont la seule poignée
/// restante est celle de l'appelant, un receveur en file dans un processus
/// qui meurt (pas encore atteint par son démontage). Rend le noyau, la
/// racine, le fil appelant, sa poignée, l'objet, le fil receveur et la
/// référence de l'enfant.
#[allow(clippy::type_complexity)]
fn c1_setup() -> (
    Kernel<TestMachine>,
    ProcessRef,
    ThreadRef,
    u64,
    u64,
    u64,
    ProcessRef,
) {
    c1_setup_with(true)
}

/// [`c1_setup`], l'enfant fermant ou non sa poignée `RECEIVE` avant de
/// finir.
#[allow(clippy::type_complexity)]
fn c1_setup_with(
    child_closes: bool,
) -> (
    Kernel<TestMachine>,
    ProcessRef,
    ThreadRef,
    u64,
    u64,
    u64,
    ProcessRef,
) {
    let mut k = kernel(2048);
    let root = k.root();
    k.thread_tick(0, 1);
    let (ep, obj) = endpoint(&mut k, &root);
    let h2 = k.sys_process_create(&root, 64, 0, 0, 0).unwrap();
    let sep2 = k.sys_process_grant(&root, h2, ep, RECEIVE).unwrap();
    k.sys_process_start(&root, 0, h2).unwrap();
    let child = k.process_of(&root, h2).unwrap();
    let (server, _) = buffered(&mut k, &root, h2);
    let (client, cframe) = buffered(&mut k, &root, ME);
    while let Some(t) = k.thread_pick(0) {
        if t.0 != server.0 && t.0 != client.0 {
            k.thread_finished(t);
        }
    }
    // L'enfant : un fil attend en `receive`, un autre ferme la poignée
    // `RECEIVE` puis termine le processus (`process_exit`).
    let server_at = server.0;
    receive_blocks(&mut k, &child, server, sep2, NO_DEADLINE);
    let (other, _) = buffered(&mut k, &root, h2);
    while let Some(t) = k.thread_pick(0) {
        assert_eq!(t.0, other.0);
    }
    if child_closes {
        k.sys_handle_close(&child, sep2).unwrap();
    }
    k.thread_process_ends(&other, End::Exited(0));
    k.thread_finished(other);
    assert!(k.reap_pending(), "l'enfant meurt, pas encore démonté");
    // L'appelant envoie, par `call`, la poignée même de l'`Endpoint` : la
    // dernière.
    put_handles(&mut k, cframe, &[ep], &[0]);
    (k, root, client, ep, obj, server_at, child)
}

/// C1 : usage après libération de l'`Endpoint`. Séquence du répartiteur
/// (`kernel/src/dispatch.rs`, bras `Syscall::Call`) : `sys_call`, puis
/// `k.put(caller)` (qui vide la liste d'attente : `drain`), puis
/// `thread_block`. La livraison à un receveur mourant ferme la dernière
/// poignée, `leave_endpoint` relâche la dernière référence, `put` libère
/// l'enregistrement, et `thread_block` (`enter_reply_list`, 0.6.2) écrit
/// dedans.
#[test]
fn c1_call_to_a_dying_receiver_writes_into_a_freed_endpoint() {
    let (mut k, root, client, ep, obj, _server, child) = c1_setup();
    let b = k
        .sys_call(&root, 0, &client, ep, msg(info(0, 1), 10))
        .unwrap();
    // Ce que fait le répartiteur entre `sys_call` et `block` :
    let caller = k.root();
    k.put(caller);
    // L'enregistrement de l'`Endpoint` est rendu au slab : un objet neuf
    // le reprend (même adresse).
    let n = k.sys_notification_create(&root).unwrap();
    let nobj = k.lookup(&root, n).unwrap().object;
    let reused = nobj == obj;
    let refs_before = k.r(nobj + REFS);
    let word_before = k.r(obj + E_REPLY_WAIT);
    let client_at = client.0;
    k.thread_block(0, client, b);
    let refs_after = k.r(nobj + REFS);
    let word_after = k.r(obj + E_REPLY_WAIT);
    println!(
        "C1: endpoint record {obj:#x} reused by a new object: {reused}; REFS {refs_before} -> \
         {refs_after}; word at +E_REPLY_WAIT {word_before:#x} -> {word_after:#x} (caller thread \
         {:#x}); T_REPLY_EP of caller = {:#x}",
        client_at,
        k.r(client_at + T_REPLY_EP)
    );
    assert!(
        !(reused && (refs_after != refs_before || word_after != word_before)),
        "C1 : thread_block a écrit dans un enregistrement libéré puis réalloué"
    );
    k.put(child);
}

/// C1, suite sans réallocation : l'appelant sort de son attente (le fil
/// serveur est démonté), `end_reply_wait` relâche l'enregistrement déjà
/// libéré, qui est libéré une seconde fois.
#[test]
fn c1_then_the_freed_endpoint_is_freed_again() {
    let (mut k, root, client, ep, obj, _server, child) = c1_setup();
    let b = k
        .sys_call(&root, 0, &client, ep, msg(info(0, 1), 10))
        .unwrap();
    let caller = k.root();
    k.put(caller);
    k.thread_block(0, client, b);
    println!(
        "C1b: after block, freed record {obj:#x}: REFS = {}, META = {:#x}",
        k.r(obj + REFS),
        k.r(obj + META)
    );
    settle(&mut k);
    println!("C1b: settled without panic; REFS = {}", k.r(obj + REFS));
    // Deux objets neufs : s'ils ont la même adresse, le slab a rendu deux
    // fois la même case.
    let a = k.sys_notification_create(&root).unwrap();
    let b2 = k.sys_notification_create(&root).unwrap();
    let (oa, ob) = (
        k.lookup(&root, a).unwrap().object,
        k.lookup(&root, b2).unwrap().object,
    );
    println!("C1b: two new objects at {oa:#x} and {ob:#x}");
    assert_ne!(
        oa, ob,
        "C1 : double libération, deux objets à la même adresse"
    );
    k.put(child);
    check(&k, &[&root]);
}

/// C1, issue de l'appel : le démontage de l'enfant atteint le receveur
/// livré, et l'appelant sort avec `PeerClosed` — il n'attend pas toujours.
#[test]
fn c1_the_caller_of_a_dying_receiver_ends_with_peer_closed() {
    let (mut k, root, client, ep, _obj, _server, child) = c1_setup();
    let client_at = client.0;
    let b = k
        .sys_call(&root, 0, &client, ep, msg(info(0, 1), 10))
        .unwrap();
    k.thread_block(0, client, b);
    k.put(child);
    settle(&mut k);
    let t = k.thread_pick(0).expect("l'appelant est réveillé");
    assert_eq!(t.0, client_at);
    assert_eq!(
        k.thread_take_result(&t),
        Some((Error::PeerClosed.code(), 0))
    );
    assert_eq!(k.sys_handle_info(&root, ep, 0), Err(Error::InvalidHandle));
    k.thread_finished(t);
    check(&k, &[&root]);
}

/// C1, toute la classe : chaque combinaison de ce qui tient encore
/// l'`Endpoint` quand l'appelant bloque, dans l'ordre du répartiteur.
/// L'enfant a fermé ou non sa poignée ; la racine garde ou non une
/// seconde poignée ; la poignée déplacée est celle de l'appel ou un
/// double ; le démontage a commencé ou non avant l'appel ; l'appelant
/// attend la fin du démontage, ou son `Endpoint` est d'abord repris par un
/// objet neuf. Dans tous les cas : aucune écriture hors d'un objet vivant
/// (le slab simulé panique sinon), aucun enregistrement rendu deux fois,
/// comptes cohérents.
#[test]
fn c1_every_holder_combination_keeps_the_endpoint_until_the_caller_leaves() {
    const ALL: u64 = (Rights::SEND.bits()
        | Rights::RECEIVE.bits()
        | Rights::TRANSFER.bits()
        | Rights::DUPLICATE.bits()) as u64;
    for mask in 0..32u32 {
        let (child_closes, second, dup, early, churn) = (
            mask & 1 != 0,
            mask & 2 != 0,
            mask & 4 != 0,
            mask & 8 != 0,
            mask & 16 != 0,
        );
        let (mut k, root, client, ep, _obj, _server, child) = c1_setup_with(child_closes);
        let client_at = client.0;
        let cframe = k.r(client_at + T_MSG_FRAME);
        let extra = second.then(|| k.sys_handle_duplicate(&root, ep, ALL, 0, 0).unwrap());
        let sent = if dup {
            k.sys_handle_duplicate(&root, ep, ALL, 0, 0).unwrap()
        } else {
            ep
        };
        put_handles(&mut k, cframe, &[sent], &[0]);
        if early {
            k.reap(0, 1);
        }
        match k.sys_call(&root, 0, &client, ep, msg(info(0, 1), 10)) {
            Ok(b) => {
                k.thread_block(0, client, b);
                if churn {
                    // Des objets neufs reprennent toute case rendue à tort.
                    for _ in 0..8 {
                        let n = k.sys_notification_create(&root).unwrap();
                        k.sys_handle_close(&root, n).unwrap();
                    }
                }
                k.put(child);
                settle(&mut k);
                if let Some(t) = k.thread_pick(0) {
                    assert_eq!(t.0, client_at, "combinaison {mask}");
                    k.thread_finished(t);
                } else {
                    // Encore en file : personne ne recevra jamais, sauf
                    // par la poignée gardée, que l'on ferme.
                    for h in [Some(ep), extra].into_iter().flatten() {
                        let _ = k.sys_handle_close(&root, h);
                    }
                    let t = k.thread_pick(0).expect("appelant congédié");
                    assert_eq!(t.0, client_at, "combinaison {mask}");
                    k.thread_finished(t);
                }
            }
            Err(e) => {
                assert_eq!(e, Error::PeerClosed, "combinaison {mask}");
                k.thread_finished(client);
                k.put(child);
                settle(&mut k);
            }
        }
        // Deux objets neufs n'ont jamais la même case.
        let a = k.sys_notification_create(&root).unwrap();
        let b = k.sys_notification_create(&root).unwrap();
        assert_ne!(
            k.lookup(&root, a).unwrap().object,
            k.lookup(&root, b).unwrap().object,
            "combinaison {mask}"
        );
        check(&k, &[&root]);
    }
}

/// Écart M1 jugé : la coupure du chemin rapide « le temps de servir la
/// liste de travail » n'a pas de borne si un processus sans privilège
/// nourrit la liste. Ici, à chaque battement, l'attaquant crée une
/// notification, en duplique 131 fois la poignée et détruit l'objet
/// (133 appels) : `object_destroy` vide 64 poignées, les autres passent
/// par la liste de travail du cœur. Pendant 200 battements, aucun
/// aller-retour entre deux autres fils ne bascule directement.
#[test]
fn e2_an_unprivileged_feeder_keeps_the_fast_path_off_for_the_whole_core() {
    use super::messages::call_blocks;
    use crate::message::Received;
    let mut k = kernel(8192);
    k.set_fast_path(true);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, _) = buffered(&mut k, &root, ME);
    while let Some(t) = k.thread_pick(0) {
        if t.0 != server.0 && t.0 != client.0 {
            k.thread_finished(t);
        }
    }
    let mut tick = 1;
    // Seule retouche à la preuve du relecteur : le battement est servi
    // par `serve_tick`, comme dans le noyau (depuis 0.6.12 un battement
    // n'est servi qu'avec son pas du démontage ; `thread_tick` seul ne
    // sert que les roues).
    k.served_at_tick(0, tick);
    k.present_at_tick(0, tick);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    let round = |k: &mut Kernel<TestMachine>, client: ThreadRef| -> (ThreadRef, u64) {
        let before = k.thread_direct_switches(0);
        call_blocks(k, &root, client, ep, msg(info(0, 0), 1));
        let s = k
            .thread_direct(0)
            .unwrap_or_else(|| k.thread_pick(0).unwrap());
        let _ = k.thread_take_result(&s);
        let r = k
            .sys_reply_receive(&root, 0, &s, ep, msg(info(0, 0), 2))
            .unwrap();
        let Received::Block(b) = r else {
            panic!("{r:?}")
        };
        k.thread_block(0, s, b);
        let c = k
            .thread_direct(0)
            .unwrap_or_else(|| k.thread_pick(0).unwrap());
        let _ = k.thread_take_result(&c);
        (c, k.thread_direct_switches(0) - before)
    };
    let (mut client, n) = round(&mut k, client);
    assert_eq!(n, 2, "sans attaquant : deux bascules directes");
    let (mut direct, mut rounds) = (0, 0);
    // Sous Miri, 3 battements au lieu de 200 (26 600 appels de
    // l'attaquant y prennent plus d'une demi-heure) : les comptes sont
    // prouvés sur l'hôte, Miri ne juge que les accès.
    let beats = if cfg!(miri) { 3 } else { 200 };
    for _ in 0..beats {
        // L'attaquant, dans sa tranche de temps.
        let victim = k.sys_notification_create(&root).unwrap();
        let all = k.lookup(&root, victim).unwrap().rights.bits() as u64;
        for _ in 0..131 {
            k.sys_handle_duplicate(&root, victim, all, 0, 0).unwrap();
        }
        k.sys_object_destroy(&root, victim).unwrap();
        // Les deux autres fils échangent.
        let (c, n) = round(&mut k, client);
        client = c;
        direct += n;
        rounds += 1;
        tick += 1;
        k.served_at_tick(0, tick);
        k.present_at_tick(0, tick);
    }
    println!(
        "E2: {rounds} round trips under the feeder, {direct} direct switches (400 expected \
         without it); work list still pending: {}",
        k.reap_pending()
    );
    assert_eq!(
        direct,
        2 * beats,
        "I-1 : la liste de travail nourrie par un tiers ne coupe aucun passage direct"
    );
    assert!(
        direct > 0,
        "E2 : chemin rapide coupé pour tout le cœur pendant 200 battements par 133 appels par \
         battement d'un tiers"
    );
}

/// m1 — `BUFFER_ACCEPT` vaut pour le prochain message reçu, pas au-delà.
/// Preuve du relecteur (`m_accept_is_sticky_not_for_the_next_message_only`,
/// rouge avant 0.6.14 : « set once to 1, 3 messages with a handle
/// delivered »), reprise avec sa mise en place, sa boucle et son compte ;
/// seule adaptation : le deuxième et le troisième appel, maintenant
/// refusés à la réception (`Received::Again`), réveillent l'appelant avec
/// `AccessDenied`, sa poignée lui reste.
#[test]
fn m1_accept_is_for_the_next_message_only() {
    use super::messages::{accept, call_blocks, pick_one};
    use crate::message::Received;
    let mut k = kernel(2048);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, sframe) = buffered(&mut k, &root, ME);
    let (client, cframe) = buffered(&mut k, &root, ME);
    while let Some(t) = k.thread_pick(0) {
        if t.0 != server.0 && t.0 != client.0 {
            k.thread_finished(t);
        }
    }
    accept(&mut k, sframe, 1);
    let mut client = client;
    let mut delivered = 0;
    for _ in 0..3 {
        let n = k.sys_notification_create(&root).unwrap();
        put_handles(&mut k, cframe, &[n], &[0]);
        call_blocks(&mut k, &root, client, ep, msg(info(0, 1), 1));
        match k.sys_receive(&root, 0, &server, ep, NO_DEADLINE) {
            Ok(Received::Message { .. }) => {
                delivered += 1;
                assert_eq!(k.r(sframe + basalte_abi::BUFFER_ACCEPT), 0, "mot consommé");
                k.sys_reply(&root, 0, &server, msg(info(0, 0), 2)).unwrap();
                let (c, _) = pick_one(&mut k);
                client = c;
            }
            Ok(Received::Again) => {
                let (c, r) = pick_one(&mut k);
                client = c;
                assert_eq!(r.map(|r| r.0), Some(Error::AccessDenied.code()));
                assert!(k.lookup(&root, n).is_ok(), "la poignée refusée reste");
            }
            other => panic!("receive : {other:?}"),
        }
    }
    println!("ACCEPT: set once to 1, {delivered} messages with a handle delivered");
    assert_eq!(
        delivered, 1,
        "BUFFER_ACCEPT vaut au-delà du prochain message"
    );
}

/// m1, les autres sens : un message sans poignée consomme aussi le mot
/// (c'est « le prochain message », pas « le prochain qui porte des
/// poignées »), la réponse à un `call` de même ; un message refusé ne le
/// consomme pas.
#[test]
fn m1_any_delivered_message_spends_the_accept_word_and_a_refused_one_does_not() {
    use super::messages::{accept, call_blocks, pick_one};
    use crate::message::Received;
    let mut k = kernel(2048);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, sframe) = buffered(&mut k, &root, ME);
    let (client, cframe) = buffered(&mut k, &root, ME);
    while let Some(t) = k.thread_pick(0) {
        if t.0 != server.0 && t.0 != client.0 {
            k.thread_finished(t);
        }
    }
    let word = |k: &Kernel<TestMachine>, f: u64| k.r(f + basalte_abi::BUFFER_ACCEPT);
    // Refusé (deux poignées, une acceptée) : le mot reste.
    accept(&mut k, sframe, 1);
    let a = k.sys_notification_create(&root).unwrap();
    let b = k.sys_notification_create(&root).unwrap();
    put_handles(&mut k, cframe, &[a, b], &[0, 0]);
    call_blocks(&mut k, &root, client, ep, msg(info(0, 2), 1));
    assert!(matches!(
        k.sys_receive(&root, 0, &server, ep, NO_DEADLINE),
        Ok(Received::Again)
    ));
    assert_eq!(word(&k, sframe), 1);
    let (client, r) = pick_one(&mut k);
    assert_eq!(r.map(|r| r.0), Some(Error::AccessDenied.code()));
    // Message sans poignée, livré : le mot du serveur est consommé.
    accept(&mut k, cframe, 4);
    call_blocks(&mut k, &root, client, ep, msg(info(0, 0), 1));
    assert!(matches!(
        k.sys_receive(&root, 0, &server, ep, NO_DEADLINE),
        Ok(Received::Message { .. })
    ));
    assert_eq!(word(&k, sframe), 0);
    // La réponse, livrée à l'appelant : son mot est consommé aussi.
    assert_eq!(word(&k, cframe), 4);
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 2)).unwrap();
    assert_eq!(word(&k, cframe), 0);
    let _ = pick_one(&mut k);
}

/// m4 — un receveur mourant ne refuse rien, quel que soit son
/// `BUFFER_ACCEPT` (garde sans test à la relecture : inverser les deux
/// contrôles de `deliver` ne faisait échouer aucun test). Il n'installe
/// rien : la poignée déplacée quitte l'émetteur et l'appel part, pour
/// finir en `PeerClosed`.
#[test]
fn m4_a_dying_receiver_refuses_nothing_whatever_its_accept_word() {
    for accept in [0, 1, 4] {
        let (mut k, root, client, ep, _obj, server, _child) = c1_setup();
        let frame = k.r(server + T_MSG_FRAME);
        k.w(frame + basalte_abi::BUFFER_ACCEPT, accept);
        let b = k
            .sys_call(&root, 0, &client, ep, msg(info(0, 1), 10))
            .unwrap_or_else(|e| panic!("accept {accept} : refusé par un mourant ({e:?})"));
        assert_eq!(
            k.lookup(&root, ep).err(),
            Some(Error::InvalidHandle),
            "accept {accept} : la poignée a quitté l'émetteur"
        );
        k.thread_block(0, client, b);
    }
}
