//! Chemin rapide (jalon 1.6, tâche 3) : passage direct d'un fil à l'autre
//! quand l'élection qui suivrait l'élirait de toute façon, sans la file
//! d'exécution ; équivalence avec le chemin lent.

use super::messages::{
    buffered, call_blocks, endpoint, frame_words, info, msg, pick_one, receive_blocks,
};
use super::*;
use crate::message::Received;

const ME: u64 = basalte_abi::INIT_SELF as u64;
const SUCCESS_CODE: u64 = basalte_abi::SUCCESS;
const MS: u64 = 1_000_000;

/// Le fil `t`, qui attend en réception sur `ep` de la racine, en est
/// congédié par la destruction de `ep` puis fini.
fn dismiss(k: &mut Kernel<TestMachine>, root: &ProcessRef, ep: u64) {
    k.sys_object_destroy(root, ep).unwrap();
    settle(k);
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
}

/// `reply_receive` du fil courant `t` qui doit attendre : il y est mis.
fn reply_receive_blocks(
    k: &mut Kernel<TestMachine>,
    p: &ProcessRef,
    t: ThreadRef,
    ep: u64,
    w: u64,
) {
    match k.sys_reply_receive(p, 0, &t, ep, msg(info(0, 0), w)) {
        Ok(Received::Block(b)) => k.thread_block(0, t, b),
        other => panic!("reply_receive : {other:?}"),
    }
}

#[test]
fn without_the_fast_path_nothing_is_switched_to_directly() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, _) = buffered(&mut k, &root, ME);
    let s = server.0;
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    call_blocks(&mut k, &root, client, ep, msg(info(0, 0), 10));
    assert!(k.thread_direct(0).is_none());
    let (server, result) = pick_one(&mut k);
    assert_eq!((server.0, result), (s, Some((SUCCESS_CODE, 0))));
    k.thread_finished(server);
    dismiss(&mut k, &root, ep);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_call_and_the_reply_receive_that_answers_it_switch_directly() {
    let mut k = kernel(512);
    k.set_fast_path(true);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, _) = buffered(&mut k, &root, ME);
    let (s, c) = (server.0, client.0);
    let tagged = k
        .sys_handle_duplicate(&root, ep, SEND, 0xC0FFEE, SET_TAG)
        .unwrap();
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    call_blocks(&mut k, &root, client, tagged, msg(info(0, 0), 10));
    assert!(!k.thread_queued(0), "jamais dans la file d'exécution");
    let server = k.thread_direct(0).expect("passage direct au receveur");
    assert_eq!((server.0, k.r(s + T_STATE)), (s, TS_RUNNING));
    assert!(k.thread_direct(0).is_none(), "désigné une seule fois");
    assert_eq!(
        k.thread_take_result(&server),
        Some((SUCCESS_CODE, 0xC0FFEE)),
        "étiquette de la poignée SEND"
    );
    assert_eq!(frame_words(&k, s)[1], 10);
    // La réponse, puis une réception qui attend : retour direct.
    reply_receive_blocks(&mut k, &root, server, ep, 20);
    assert!(!k.thread_queued(0));
    let client = k.thread_direct(0).expect("passage direct à l'appelant");
    assert_eq!(client.0, c);
    assert_eq!(k.thread_take_result(&client), Some((SUCCESS_CODE, 0)));
    assert_eq!(frame_words(&k, c)[1], 20);
    k.thread_finished(client);
    dismiss(&mut k, &root, ep);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn the_fast_path_never_overtakes_a_ready_thread_of_the_same_band() {
    let mut k = kernel(512);
    k.set_fast_path(true);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, _) = buffered(&mut k, &root, ME);
    let (other, _) = buffered(&mut k, &root, ME);
    let (s, o) = (server.0, other.0);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    k.thread_ready(0, other);
    call_blocks(&mut k, &root, client, ep, msg(info(0, 0), 10));
    assert!(k.thread_direct(0).is_none(), "le receveur passerait devant");
    let other = k.thread_pick(0).unwrap();
    assert_eq!(other.0, o, "le plus ancien de la bande d'abord");
    let (server, result) = pick_one(&mut k);
    assert_eq!((server.0, result), (s, Some((SUCCESS_CODE, 0))));
    // `reply` seul : le serveur continue, l'appelant passe par la file.
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 1)).unwrap();
    assert!(k.thread_direct(0).is_none());
    let (client, _) = pick_one(&mut k);
    for t in [other, server, client] {
        k.thread_finished(t);
    }
    dismiss(&mut k, &root, ep);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_ready_thread_of_a_lower_band_does_not_stop_the_fast_path() {
    let mut k = kernel(1024);
    k.set_fast_path(true);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let (low, _) = buffered(&mut k, &root, h);
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, _) = buffered(&mut k, &root, ME);
    let s = server.0;
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    k.thread_ready(0, low);
    call_blocks(&mut k, &root, client, ep, msg(info(0, 0), 10));
    let server = k.thread_direct(0).expect("bande 0 devant la bande 2");
    assert_eq!(server.0, s);
    k.thread_take_result(&server);
    // Le serveur répond par `reply_receive` : l'appelant (bande 0) passe
    // encore devant le fil de la bande 2, resté en file.
    reply_receive_blocks(&mut k, &root, server, ep, 20);
    let client = k.thread_direct(0).expect("retour direct devant la bande 2");
    let (low, _) = pick_one(&mut k);
    for t in [low, client] {
        k.thread_finished(t);
    }
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    k.sys_handle_close(&root, h).unwrap();
    dismiss(&mut k, &root, ep);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_receiver_of_an_exhausted_group_or_a_dying_process_is_not_switched_to() {
    let mut k = kernel(2048);
    k.set_fast_path(true);
    let root = k.root();
    k.thread_tick(0, 1);
    let (ep, _) = endpoint(&mut k, &root);
    // Receveur d'un groupe de 10 ms par 100 ms, épuisé.
    let h = k.sys_process_create(&root, 64, 0, 0, 0).unwrap();
    k.sys_process_set_budget(&root, h, 10 * MS, 100 * MS)
        .unwrap();
    let sep = k.sys_process_grant(&root, h, ep, RECEIVE).unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let child = k.process_of(&root, h).unwrap();
    let (server, _) = buffered(&mut k, &root, h);
    let (client, _) = buffered(&mut k, &root, ME);
    let s = server.0;
    receive_blocks(&mut k, &child, server, sep, NO_DEADLINE);
    k.thread_charge(&ThreadRef(s), 1, 10 * MS);
    call_blocks(&mut k, &root, client, ep, msg(info(0, 0), 10));
    assert!(k.thread_direct(0).is_none(), "groupe épuisé");
    assert_eq!(
        k.r(s + T_STATE),
        TS_THROTTLED,
        "mis de côté avec son message"
    );
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    // Receveur d'un processus qui meurt (sortie d'un autre de ses fils),
    // pas encore atteint par son démontage. Ici l'appelant de la première
    // partie attend encore en file : la bande refuserait aussi ; le cas
    // isolé (file vide, seule la liste de travail refuse) est
    // `a_dying_receiver_is_refused_by_the_work_list_alone` (relecture
    // finale, M1).
    let h2 = k.sys_process_create(&root, 64, 0, 0, 0).unwrap();
    let sep2 = k.sys_process_grant(&root, h2, ep, RECEIVE).unwrap();
    k.sys_process_start(&root, 0, h2).unwrap();
    let child2 = k.process_of(&root, h2).unwrap();
    let (server2, _) = buffered(&mut k, &root, h2);
    let (client2, _) = buffered(&mut k, &root, ME);
    receive_blocks(&mut k, &child2, server2, sep2, NO_DEADLINE);
    let (other, _) = buffered(&mut k, &root, h2);
    k.thread_process_ends(&other, End::Exited(0));
    k.thread_finished(other);
    call_blocks(&mut k, &root, client2, ep, msg(info(0, 0), 10));
    assert!(k.thread_direct(0).is_none(), "processus mourant");
    // L'élection finit le receveur ; les deux appelants reçoivent
    // `PeerClosed`.
    let mut closed = 0;
    while let Some(t) = k.thread_pick(0) {
        if k.thread_take_result(&t) == Some((Error::PeerClosed.code(), 0)) {
            closed += 1;
        }
        k.thread_finished(t);
    }
    assert_eq!(closed, 2);
    for (hh, p) in [(h, child), (h2, child2)] {
        k.sys_handle_close(&root, hh).unwrap();
        k.put(p);
    }
    settle(&mut k);
    k.sys_object_destroy(&root, ep).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_reply_receive_that_finds_a_queued_call_wakes_its_caller_through_the_run_queue() {
    let mut k = kernel(512);
    k.set_fast_path(true);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let (c1, _) = buffered(&mut k, &root, ME);
    let (c2, _) = buffered(&mut k, &root, ME);
    let (a, b) = (c1.0, c2.0);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    call_blocks(&mut k, &root, c1, ep, msg(info(0, 0), 10));
    let server = k.thread_direct(0).unwrap();
    k.thread_take_result(&server);
    call_blocks(&mut k, &root, c2, ep, msg(info(0, 0), 30));
    assert!(
        k.thread_direct(0).is_none(),
        "en file : personne à qui passer"
    );
    match k.sys_reply_receive(&root, 0, &server, ep, msg(info(0, 0), 20)) {
        Ok(Received::Message { message, .. }) => assert_eq!(message.words[0], 30),
        other => panic!("{other:?}"),
    }
    assert!(k.thread_direct(0).is_none(), "le serveur continue");
    let (c1, result) = pick_one(&mut k);
    assert_eq!((c1.0, result), (a, Some((SUCCESS_CODE, 0))));
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 40)).unwrap();
    let (c2, _) = pick_one(&mut k);
    assert_eq!(c2.0, b);
    for t in [server, c1, c2] {
        k.thread_finished(t);
    }
    dismiss(&mut k, &root, ep);
    check(&k, &[&root]);
    k.put(root);
}

/// Relecture du jalon 1.6, M1 : le passage direct n'est pris que si
/// `serve_tick` du battement présent n'aurait rien fait. Un fil de la bande
/// 0 dont l'échéance (battement 2) est passée au battement présent 3, pas
/// encore servi, est élu par le chemin lent (`run_next` : `serve_tick` puis
/// élection) ; le chemin rapide le refuse et donne le même élu. Puis, le
/// battement servi, le passage direct reprend.
#[test]
fn the_fast_path_waits_for_a_due_tick_as_the_slow_path_does() {
    for fast in [false, true] {
        let mut k = kernel(2048);
        k.set_fast_path(fast);
        let root = k.root();
        k.thread_tick(0, 1);
        let (ep, _) = endpoint(&mut k, &root);
        let h = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
        let sep = k.sys_process_grant(&root, h, ep, RECEIVE).unwrap();
        k.sys_process_start(&root, 0, h).unwrap();
        let child = k.process_of(&root, h).unwrap();
        let (server, _) = buffered(&mut k, &root, h);
        let s = server.0;
        receive_blocks(&mut k, &child, server, sep, NO_DEADLINE);
        let n = k.sys_notification_create(&root).unwrap();
        let (w, _) = buffered(&mut k, &root, ME);
        let wt = w.0;
        match k.sys_wait(&root, n, 2 * basalte_sched::TICK_NS).unwrap() {
            Waited::Block(b) => k.thread_block(0, w, b),
            Waited::Bits(_) => panic!("attente attendue"),
        }
        // Battement présent 3, lu par le répartiteur à l'entrée de l'appel.
        k.present_at_tick(0, 3);
        let (client, _) = buffered(&mut k, &root, ME);
        let b = k
            .sys_call(&root, 0, &client, ep, msg(info(0, 0), 1))
            .unwrap();
        k.thread_block(0, client, b);
        let next = match k.thread_direct(0) {
            Some(t) => t,
            None => {
                k.served_at_tick(0, 3);
                k.thread_pick(0).unwrap()
            }
        };
        assert_eq!(
            next.0, wt,
            "fast={fast} : W (bande 0, échéance due) d'abord"
        );
        // Battement servi : W attend de nouveau, le serveur répond et attend,
        // le client est désigné par le chemin rapide.
        k.thread_take_result(&next);
        match k.sys_wait(&root, n, NO_DEADLINE).unwrap() {
            Waited::Block(b) => k.thread_block(0, next, b),
            Waited::Bits(_) => panic!("attente attendue"),
        }
        let server = k.thread_pick(0).unwrap();
        assert_eq!(server.0, s);
        k.thread_take_result(&server);
        k.present_at_tick(0, 3);
        let r = k.sys_reply_receive(&child, 0, &server, sep, msg(info(0, 0), 2));
        let Ok(Received::Block(b)) = r else {
            panic!("réception en attente attendue")
        };
        k.thread_block(0, server, b);
        assert_eq!(k.thread_direct(0).is_some(), fast, "fast={fast}");
        drop(k);
        let _ = (child, n);
    }
}

/// Serveur de la bande 1, en réception sur `ep` de la racine ; rend son
/// fil.
fn band_one_server(k: &mut Kernel<TestMachine>, root: &ProcessRef, ep: u64) -> u64 {
    let h = k.sys_process_create(root, 64, 1, 0, 0).unwrap();
    let sep = k.sys_process_grant(root, h, ep, RECEIVE).unwrap();
    k.sys_process_start(root, 0, h).unwrap();
    let child = k.process_of(root, h).unwrap();
    let (server, _) = buffered(k, root, h);
    let s = server.0;
    receive_blocks(k, &child, server, sep, NO_DEADLINE);
    k.put(child);
    s
}

/// Un appel de la racine au battement présent `now` vers `ep`, puis l'élu :
/// le fil désigné, sinon celui du chemin lent (`run_next` : `serve_tick`
/// du battement présent, puis élection).
fn call_then_elect(k: &mut Kernel<TestMachine>, root: &ProcessRef, ep: u64, now: u64) -> u64 {
    k.present_at_tick(0, now);
    let (client, _) = buffered(k, root, ME);
    call_blocks(k, root, client, ep, msg(info(0, 0), 1));
    match k.thread_direct(0) {
        Some(t) => t.0,
        None => {
            k.served_at_tick(0, now);
            k.thread_pick(0).unwrap().0
        }
    }
}

/// Relecture du jalon 1.6, M1, roue des échéances arrêtée à sa borne : W
/// (bande 0), inscrit avant [`WAKE_STEP`] fils de la bande 2 échus au même
/// battement, reste dans la roue après un premier service du battement 3 ;
/// le battement présent n'est donc pas entièrement servi. Le chemin lent le
/// sert et élit W ; le chemin rapide doit s'en abstenir (il passerait au
/// serveur de la bande 1).
#[test]
fn the_fast_path_waits_for_the_deadlines_left_by_the_wake_bound() {
    for fast in [false, true] {
        let mut k = kernel(8192);
        k.set_fast_path(fast);
        let root = k.root();
        k.thread_tick(0, 1);
        let (ep, _) = endpoint(&mut k, &root);
        band_one_server(&mut k, &root, ep);
        let n = k.sys_notification_create(&root).unwrap();
        let low = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
        k.sys_process_start(&root, 0, low).unwrap();
        let mut wt = 0;
        for i in 0..=WAKE_STEP {
            let t = buffered(&mut k, &root, if i == 0 { ME } else { low }).0;
            if i == 0 {
                wt = t.0;
            }
            match k.sys_wait(&root, n, 2 * basalte_sched::TICK_NS).unwrap() {
                Waited::Block(b) => k.thread_block(0, t, b),
                Waited::Bits(_) => panic!("attente attendue"),
            }
        }
        assert!(k.served_at_tick(0, 3), "roue arrêtée à sa borne");
        assert_eq!(k.r(wt + T_STATE), TS_WAITING, "W encore dans la roue");
        let elected = call_then_elect(&mut k, &root, ep, 3);
        assert_eq!(elected, wt, "fast={fast} : W (bande 0, échu) d'abord");
        drop(k);
    }
}

/// Relecture du jalon 1.6, M1, roue des recharges arrêtée à sa borne : le
/// groupe de G (bande 0), épuisé avant [`REFILL_STEP`] groupes de la bande
/// 2 épuisés au même battement, n'est pas rechargé au premier service ; le
/// chemin lent le recharge et élit G ; le chemin rapide doit s'en abstenir.
#[test]
fn the_fast_path_waits_for_the_refills_left_by_the_refill_bound() {
    for fast in [false, true] {
        let mut k = kernel(16384);
        k.set_fast_path(fast);
        let root = k.root();
        k.thread_tick(0, 1);
        let (ep, _) = endpoint(&mut k, &root);
        band_one_server(&mut k, &root, ep);
        let mut g = 0;
        for i in 0..=REFILL_STEP {
            let band = if i == 0 { 0 } else { 2 };
            let h = k.sys_process_create(&root, 64, band, 0, 0).unwrap();
            k.sys_process_set_budget(&root, h, 10 * MS, 100 * MS)
                .unwrap();
            k.sys_process_start(&root, 0, h).unwrap();
            let (t, _) = buffered(&mut k, &root, h);
            k.thread_charge(&t, 1, 10 * MS);
            if i == 0 {
                g = t.0;
            }
            k.thread_ready(0, t);
        }
        assert_eq!(k.r(g + T_STATE), TS_THROTTLED);
        assert!(
            k.served_at_tick(0, 100),
            "roue des recharges arrêtée à sa borne"
        );
        assert_eq!(k.r(g + T_STATE), TS_THROTTLED, "G pas encore rechargé");
        let elected = call_then_elect(&mut k, &root, ep, 100);
        assert_eq!(elected, g, "fast={fast} : G (bande 0, rechargé) d'abord");
        drop(k);
    }
}

/// File vide, battement servi, receveur d'un processus mourant : seul
/// l'état de son processus refuse le passage direct (0.6.12, relecture
/// I-1 ; jusqu'à 0.6.11 c'était la liste de travail non vide, pour tout le
/// cœur). Sans ce contrôle, le noyau basculerait vers un fil qui ne doit
/// plus jamais tourner.
#[test]
fn a_dying_receiver_is_refused_by_the_state_of_its_process_alone() {
    let mut k = kernel(2048);
    k.set_fast_path(true);
    let root = k.root();
    k.thread_tick(0, 1);
    let (ep, _) = endpoint(&mut k, &root);
    let h2 = k.sys_process_create(&root, 64, 0, 0, 0).unwrap();
    let sep2 = k.sys_process_grant(&root, h2, ep, RECEIVE).unwrap();
    k.sys_process_start(&root, 0, h2).unwrap();
    let child2 = k.process_of(&root, h2).unwrap();
    let (server2, _) = buffered(&mut k, &root, h2);
    let (client2, _) = buffered(&mut k, &root, ME);
    // Les fils neufs sont en file : vidée avant l'échange.
    while let Some(t) = k.thread_pick(0) {
        if t.0 != server2.0 && t.0 != client2.0 {
            k.thread_finished(t);
        }
    }
    receive_blocks(&mut k, &child2, server2, sep2, NO_DEADLINE);
    let (other, _) = buffered(&mut k, &root, h2);
    while let Some(t) = k.thread_pick(0) {
        assert_eq!(t.0, other.0);
    }
    k.thread_process_ends(&other, End::Exited(0));
    k.thread_finished(other);
    assert!(!k.thread_queued(0), "file vide : la bande ne refuse rien");
    assert!(k.reap_pending(), "le processus mourant est dans la liste");
    assert!(k.tick_quiet(0), "battement servi : il ne refuse rien");
    let before = k.thread_direct_switches(0);
    call_blocks(&mut k, &root, client2, ep, msg(info(0, 0), 10));
    assert!(
        k.thread_direct(0).is_none(),
        "passage direct vers un mourant"
    );
    assert_eq!(k.thread_direct_switches(0), before);
    let _ = k.sys_process_kill(&root, h2);
    settle(&mut k);
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
    k.sys_handle_close(&root, h2).unwrap();
    k.sys_handle_close(&root, ep).unwrap();
    settle(&mut k);
    k.put(child2);
    check(&k, &[&root]);
}

/// Un démontage en cours ne coupe le chemin rapide d'aucun autre fil
/// (0.6.12, relecture I-1 ; jusqu'à 0.6.11 il le coupait pour tout le
/// cœur). Un aller-retour entre deux fils de la racine bascule
/// directement ; pendant le démontage d'un enfant qui tenait 600 poignées
/// (plusieurs pas de `REAP_STEP`), toujours ; le démontage, lui, avance
/// d'un pas par battement exactement, que les fils échangent ou non :
/// aucune élection ne le sert.
#[test]
fn a_teardown_never_turns_the_fast_path_off_for_the_other_threads() {
    let mut k = kernel(4096);
    k.set_fast_path(true);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, _) = buffered(&mut k, &root, ME);
    let mut tick = 1;
    k.served_at_tick(0, tick);
    k.present_at_tick(0, tick);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    // Un aller-retour : `call` livre au serveur qui attend (passage
    // direct), le serveur répond et attend (passage direct).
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
    let (client, n) = round(&mut k, client);
    assert_eq!(n, 2, "sans démontage : deux bascules directes");
    // Un enfant qui tient 600 poignées, tué : son démontage prend
    // plusieurs pas de la liste de travail.
    let h = k.sys_process_create(&root, 64, 0, 0, 0).unwrap();
    // Sous Miri, 150 poignées et un aller-retour par battement : les
    // comptes sont prouvés sur l'hôte, Miri ne juge que les accès.
    let (handles, rounds) = if cfg!(miri) { (150u64, 1) } else { (600, 3) };
    for _ in 0..handles {
        k.sys_process_grant(&root, h, ep, SEND).unwrap();
    }
    k.sys_process_kill(&root, h).unwrap();
    let mut client = client;
    let mut ticks = 0;
    let steps = k.reap_steps();
    while k.reap_pending() {
        // Trois allers-retours par battement : aucun ne sert la liste.
        for _ in 0..rounds {
            let (c, n) = round(&mut k, client);
            client = c;
            assert_eq!(n, 2, "démontage en cours : toujours direct");
        }
        assert_eq!(k.reap_steps() - steps, ticks, "un pas par battement");
        tick += 1;
        ticks += 1;
        k.served_at_tick(0, tick);
        k.present_at_tick(0, tick);
        // Le même battement servi de nouveau ne sert pas un second pas.
        k.served_at_tick(0, tick);
        assert_eq!(k.reap_steps() - steps, ticks, "un pas par battement");
        assert!(ticks < 64, "démontage borné");
    }
    // Mesuré : 22 battements pour 600 poignées, 15 pour 150 (le démontage
    // sert aussi la table, le compte et les genres de travail tour à
    // tour) ; plusieurs pas, et la borne de la boucle (64).
    assert!(ticks >= 2, "battements : {ticks}");
    // Battement dont seules les roues sont servies (`thread_tick`), du
    // travail en attente : son pas du démontage reste dû, `run_next` le
    // servirait avant d'élire ; pas de passage direct avant lui.
    let h2 = k.sys_process_create(&root, 64, 0, 0, 0).unwrap();
    k.sys_process_kill(&root, h2).unwrap();
    assert!(k.reap_pending());
    tick += 1;
    k.thread_tick(0, tick);
    k.present_at_tick(0, tick);
    let (client, n) = round(&mut k, client);
    assert_eq!(n, 0, "pas du battement encore dû : chemin lent");
    k.served_at_tick(0, tick);
    settle(&mut k);
    k.sys_handle_close(&root, h2).unwrap();
    let (client, n) = round(&mut k, client);
    assert_eq!(n, 2, "liste vidée : toujours direct");
    std::eprintln!(
        "démontage de {handles} poignées : {ticks} battements, chemin rapide jamais coupé"
    );
    k.thread_finished(client);
    k.sys_object_destroy(&root, ep).unwrap();
    settle(&mut k);
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
}

/// Le cœur sans fil à élire donne son temps au démontage (`serve_idle` :
/// un pas à chaque tour, sans attendre de battement), là où une élection
/// ne sert qu'un pas par battement (`serve_tick`).
#[test]
fn an_idle_core_serves_the_work_list_without_waiting_for_ticks() {
    let mut k = kernel(4096);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    k.served_at_tick(0, 1);
    let h = k.sys_process_create(&root, 64, 0, 0, 0).unwrap();
    for _ in 0..if cfg!(miri) { 150 } else { 600 } {
        k.sys_process_grant(&root, h, ep, SEND).unwrap();
    }
    k.sys_process_kill(&root, h).unwrap();
    let steps = k.reap_steps();
    // Élections du même battement : rien n'est servi.
    for _ in 0..5 {
        assert!(k.served_at_tick(0, 1), "du travail reste");
    }
    assert_eq!(k.reap_steps(), steps);
    // Cœur au repos à un battement neuf : son pas est celui du battement,
    // une élection qui suit n'en sert pas un second.
    assert!(k.idle_at_tick(0, 2));
    assert_eq!(k.reap_steps() - steps, 1);
    assert!(k.served_at_tick(0, 2));
    assert_eq!(k.reap_steps() - steps, 1);
    // Cœur au repos, même battement : un pas par tour, jusqu'au bout.
    let mut turns = 1;
    while k.idle_at_tick(0, 2) {
        turns += 1;
        assert_eq!(k.reap_steps() - steps, turns);
        assert!(turns < 64);
    }
    assert!(turns >= 2, "plusieurs pas : {turns}");
    assert!(!k.reap_pending());
    k.sys_handle_close(&root, h).unwrap();
    k.sys_handle_close(&root, ep).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
}
