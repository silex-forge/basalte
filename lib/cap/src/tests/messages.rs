//! Messages (jalon 1.6, tâche 2) : `call`, `receive`, `reply`,
//! `reply_receive` par les files d'une `Endpoint`, transfert de poignées,
//! sorties d'attente (mort, destruction, échéance), budgets.

use super::*;
use crate::message::{Message, Received};
use basalte_abi::{
    BUFFER_ACCEPT, BUFFER_DEADLINE, BUFFER_HANDLES, BUFFER_RIGHTS, INFO_DEADLINE,
    MESSAGE_MAX_HANDLES, message_info,
};
use basalte_sched::FINE_PER_TICK;

const ME: u64 = basalte_abi::INIT_SELF as u64;
const MANAGE: u64 = Rights::MANAGE.bits() as u64;
const SUCCESS_CODE: u64 = basalte_abi::SUCCESS;

/// Mot `info` d'un message de `len` octets et `handles` poignées.
pub(super) fn info(len: u64, handles: u64) -> u64 {
    message_info(len, handles, 0x51, false)
}

/// Message de mots `w`, `w + 1`, `w + 2`, `w + 3`.
pub(super) fn msg(info: u64, w: u64) -> Message {
    Message {
        info,
        words: [w, w + 1, w + 2, w + 3],
    }
}

/// Fil neuf du processus `proc` (poignée de `owner`) avec un tampon de
/// messages d'une page (payée par `owner`, poignée fermée) ; rend le fil
/// et la trame de son tampon. Le tampon neuf n'accepte aucune poignée
/// (`BUFFER_ACCEPT` à 0, vérifié) ; les tests l'ouvrent à quatre, ceux de
/// M3 le referment ([`accept`]).
pub(super) fn buffered(
    k: &mut Kernel<TestMachine>,
    owner: &ProcessRef,
    proc: u64,
) -> (ThreadRef, u64) {
    let m = k.sys_memory_create(owner, 1, 0, 0).unwrap();
    let s = basalte_abi::ThreadSpec {
        handles: m,
        ..spec(VA, VA + 16 * PAGE)
    };
    let (h, t) = k.sys_thread_create(owner, proc, &s, 64).unwrap();
    k.sys_handle_close(owner, h).unwrap();
    k.sys_handle_close(owner, m).unwrap();
    let frame = k.r(t.0 + T_MSG_FRAME);
    assert_eq!(
        k.r(frame + BUFFER_ACCEPT),
        0,
        "tampon neuf : aucune poignée"
    );
    accept(k, frame, MESSAGE_MAX_HANDLES);
    (t, frame)
}

/// Le fil du tampon `frame` acceptera `n` poignées dans le prochain
/// message reçu (M3).
pub(super) fn accept(k: &mut Kernel<TestMachine>, frame: u64, n: u64) {
    k.w(frame + BUFFER_ACCEPT, n);
}

/// Registres `rsi`, `rdx`, `r10`, `r8`, `r9` du cadre du fil `t`.
pub(super) fn frame_words(k: &Kernel<TestMachine>, t: u64) -> [u64; 5] {
    let f = t + T_FRAME;
    [FRAME_RSI, FRAME_RDX, FRAME_R10, FRAME_R8, FRAME_R9].map(|o| k.r(f + o))
}

/// Écrit `bytes` à l'octet `at` du tampon de trame `frame`.
pub(super) fn put_bytes(k: &mut Kernel<TestMachine>, frame: u64, at: u64, bytes: &[u8]) {
    for (i, &b) in bytes.iter().enumerate() {
        let a = at + i as u64;
        let word = frame + (a & !7);
        let mut w = k.r(word).to_le_bytes();
        w[(a % 8) as usize] = b;
        k.w(word, u64::from_le_bytes(w));
    }
}

/// Octets `[at, at + len)` du tampon de trame `frame`.
fn get_bytes(k: &Kernel<TestMachine>, frame: u64, at: u64, len: usize) -> Vec<u8> {
    (0..len as u64)
        .map(|i| k.r(frame + ((at + i) & !7)).to_le_bytes()[((at + i) % 8) as usize])
        .collect()
}

/// Poignées à envoyer et leurs masques, dans le tampon `frame`.
pub(super) fn put_handles(k: &mut Kernel<TestMachine>, frame: u64, handles: &[u64], masks: &[u16]) {
    let mut h = [0u8; 16];
    for (i, &x) in handles.iter().enumerate() {
        h[4 * i..4 * i + 4].copy_from_slice(&(x as u32).to_le_bytes());
    }
    let mut m = [0u8; 8];
    for (i, &x) in masks.iter().enumerate() {
        m[2 * i..2 * i + 2].copy_from_slice(&x.to_le_bytes());
    }
    put_bytes(k, frame, BUFFER_HANDLES, &h);
    put_bytes(k, frame, BUFFER_RIGHTS, &m);
}

/// Poignées installées (zone 256 à 271) du tampon `frame`.
fn installed(k: &Kernel<TestMachine>, frame: u64) -> [u64; 4] {
    let a = k.r(frame + BUFFER_HANDLES);
    let b = k.r(frame + BUFFER_HANDLES + 8);
    [a & 0xFFFF_FFFF, a >> 32, b & 0xFFFF_FFFF, b >> 32]
}

/// `receive` qui doit attendre : le fil y est mis.
pub(super) fn receive_blocks(
    k: &mut Kernel<TestMachine>,
    p: &ProcessRef,
    t: ThreadRef,
    ep: u64,
    deadline: u64,
) {
    match k.sys_receive(p, 0, &t, ep, deadline) {
        Ok(Received::Block(b)) => k.thread_block(0, t, b),
        other => panic!("receive : {other:?}"),
    }
}

/// `call` : le fil attend toujours (en file, ou sa réponse).
pub(super) fn call_blocks(
    k: &mut Kernel<TestMachine>,
    p: &ProcessRef,
    t: ThreadRef,
    ep: u64,
    m: Message,
) {
    let b = k.sys_call(p, 0, &t, ep, m).unwrap();
    k.thread_block(0, t, b);
}

/// Le seul fil en file du cœur 0, élu, et son résultat (`rax`, `rdi`).
pub(super) fn pick_one(k: &mut Kernel<TestMachine>) -> (ThreadRef, Option<(u64, u64)>) {
    let t = k.thread_pick(0).expect("un fil prêt");
    assert!(k.thread_pick(0).is_none(), "un seul fil prêt");
    let result = k.thread_take_result(&t);
    (t, result)
}

/// Une `Endpoint` de la racine et la table telle qu'elle est.
pub(super) fn endpoint(k: &mut Kernel<TestMachine>, root: &ProcessRef) -> (u64, u64) {
    let ep = k.sys_endpoint_create(root).unwrap();
    let obj = k.lookup(root, ep).unwrap().object;
    (ep, obj)
}

#[test]
fn trap_frame_offsets_match_basalte_trap() {
    use basalte_trap::TrapFrame;
    use core::mem::offset_of;
    for (ours, theirs) in [
        (FRAME_RSI, offset_of!(TrapFrame, rsi)),
        (FRAME_RDX, offset_of!(TrapFrame, rdx)),
        (FRAME_R10, offset_of!(TrapFrame, r10)),
        (FRAME_R8, offset_of!(TrapFrame, r8)),
        (FRAME_R9, offset_of!(TrapFrame, r9)),
    ] {
        assert_eq!(ours, theirs as u64);
    }
}

#[test]
fn a_call_meets_a_waiting_receiver_and_the_reply_returns_to_the_caller() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let tagged = k
        .sys_handle_duplicate(&root, ep, SEND, 0xC0FFEE, SET_TAG)
        .unwrap();
    let (server, sbuf) = buffered(&mut k, &root, ME);
    let (client, cbuf) = buffered(&mut k, &root, ME);
    let (s, c) = (server.0, client.0);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    assert_eq!(k.r(obj + E_RECEIVING), s);
    // 13 octets : le dernier mot partiel garde les octets du receveur.
    k.w(sbuf + 8, u64::MAX);
    put_bytes(&mut k, cbuf, 0, b"ping, round 1");
    put_bytes(&mut k, cbuf, 13, &[0xEE; 3]);
    call_blocks(&mut k, &root, client, tagged, msg(info(13, 0), 10));
    // Le receveur sort de la file, l'appelant attend sa réponse.
    assert_eq!(k.r(obj + E_RECEIVING), 0);
    assert_eq!(k.r(obj + E_CALLERS), 0);
    assert_eq!(k.r(s + T_REPLY), c);
    assert_eq!((k.r(c + T_SERVER), k.r(c + T_STATE)), (s, TS_WAITING));
    let (server, result) = pick_one(&mut k);
    assert_eq!(
        result,
        Some((SUCCESS_CODE, 0xC0FFEE)),
        "étiquette de la poignée SEND"
    );
    assert_eq!(
        frame_words(&k, s),
        [message_info(13, 0, 0x51, false), 10, 11, 12, 13]
    );
    assert_eq!(
        get_bytes(&k, sbuf, 0, 16),
        b"ping, round 1\xFF\xFF\xFF".to_vec()
    );
    // Réponse : 3 octets, mots 20…23, appelant prêt.
    put_bytes(&mut k, sbuf, 0, b"pon");
    k.sys_reply(&root, 0, &server, msg(info(3, 0), 20)).unwrap();
    assert_eq!(k.r(s + T_REPLY), 0);
    assert_eq!(
        k.sys_reply(&root, 0, &server, msg(info(0, 0), 0)),
        Err(Error::BadState),
        "reply sans appel tenu"
    );
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((SUCCESS_CODE, 0)));
    assert_eq!(
        frame_words(&k, c),
        [message_info(3, 0, 0x51, false), 20, 21, 22, 23]
    );
    assert_eq!(
        get_bytes(&k, cbuf, 0, 4),
        b"pong".to_vec(),
        "octets au-delà gardés"
    );
    assert_eq!(k.r(c + T_SERVER), 0);
    for t in [server, client] {
        k.thread_finished(t);
    }
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_receive_takes_the_oldest_queued_call_in_its_return_values() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let (server, sbuf) = buffered(&mut k, &root, ME);
    let (a, abuf) = buffered(&mut k, &root, ME);
    let (b, _) = buffered(&mut k, &root, ME);
    let (ta, tb) = (a.0, b.0);
    put_bytes(&mut k, abuf, 0, b"first");
    call_blocks(&mut k, &root, a, ep, msg(info(5, 0), 1));
    call_blocks(&mut k, &root, b, ep, msg(info(0, 0), 5));
    assert_eq!((k.r(obj + E_CALLERS), k.r(obj + E_CALLERS + 8)), (ta, tb));
    assert_eq!(
        k.r(obj + REFS),
        2,
        "chaque appelant en file tient l'Endpoint"
    );
    match k.sys_receive(&root, 0, &server, ep, 0).unwrap() {
        Received::Message { label, message } => {
            assert_eq!(label, 0);
            assert_eq!(message, msg(message_info(5, 0, 0x51, false), 1));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(get_bytes(&k, sbuf, 0, 5), b"first".to_vec());
    assert_eq!(k.r(obj + E_CALLERS), tb, "le suivant reste en file");
    assert_eq!(
        (k.r(ta + T_SERVER), k.r(ta + T_STATE)),
        (server.0, TS_WAITING)
    );
    // Seconde réception sans réponse : le premier appelant est libéré
    // avec `PeerClosed`, le second livré.
    assert!(matches!(
        k.sys_receive(&root, 0, &server, ep, 0),
        Ok(Received::Message { .. })
    ));
    let (a, result) = pick_one(&mut k);
    assert_eq!(a.0, ta);
    assert_eq!(result, Some((Error::PeerClosed.code(), 0)));
    assert_eq!(k.r(server.0 + T_REPLY), tb);
    // Plus personne en file ; l'appelant livré qui attend sa réponse tient
    // l'`Endpoint` (liste des réponses en attente, relecture 1.6, I1).
    assert_eq!((k.r(obj + REFS), k.r(obj + E_REPLY_WAIT)), (1, tb));
    // Plus rien : `WouldBlock` sans échéance ; l'appel tenu reste tenu.
    assert_eq!(
        k.sys_receive(&root, 0, &server, ep, 0),
        Err(Error::WouldBlock)
    );
    assert_eq!(k.r(server.0 + T_REPLY), tb);
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 0)).unwrap();
    let (b, _) = pick_one(&mut k);
    for t in [server, a, b] {
        k.thread_finished(t);
    }
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn receivers_are_served_in_arrival_order() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (r1, _) = buffered(&mut k, &root, ME);
    let (r2, _) = buffered(&mut k, &root, ME);
    let (c, _) = buffered(&mut k, &root, ME);
    let first = r1.0;
    receive_blocks(&mut k, &root, r1, ep, NO_DEADLINE);
    receive_blocks(&mut k, &root, r2, ep, NO_DEADLINE);
    call_blocks(&mut k, &root, c, ep, msg(info(0, 0), 0));
    let (r1, _) = pick_one(&mut k);
    assert_eq!(r1.0, first, "le premier arrivé est servi");
    k.thread_finished(r1);
    // L'appelant est réveillé par la fin du fil qui le tenait.
    let (c, result) = pick_one(&mut k);
    assert_eq!(result, Some((Error::PeerClosed.code(), 0)));
    k.thread_finished(c);
    // Le second receveur attend toujours : la destruction le réveille.
    k.sys_object_destroy(&root, ep).unwrap();
    let (r2, result) = pick_one(&mut k);
    assert_eq!(result, Some((Error::InvalidHandle.code(), 0)));
    k.thread_finished(r2);
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn every_refusal_is_checked_before_any_effect() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let send = k.sys_handle_duplicate(&root, ep, SEND, 0, 0).unwrap();
    let recv = k.sys_handle_duplicate(&root, ep, RECEIVE, 0, 0).unwrap();
    let notif = k.sys_notification_create(&root).unwrap();
    let (t, _) = buffered(&mut k, &root, ME);
    let bare = k.thread_new(&root, XSAVE).unwrap();
    let good = msg(info(0, 0), 0);
    let before = k.account(&root);
    for (m, h, e) in [
        (good, recv, Error::AccessDenied),
        (good, notif, Error::WrongType),
        (good, 0x7777, Error::InvalidHandle),
        (msg(1 << 14, 0), send, Error::InvalidArgument),
        (msg(info(257, 0), 0), send, Error::InvalidArgument),
        (msg(info(0, 5), 0), send, Error::InvalidArgument),
    ] {
        assert_eq!(k.sys_call(&root, 0, &t, h, m).err(), Some(e), "{m:?}");
    }
    assert_eq!(
        k.sys_call(&root, 0, &bare, send, good).err(),
        Some(Error::BadState)
    );
    for (h, e) in [(send, Error::AccessDenied), (notif, Error::WrongType)] {
        assert_eq!(k.sys_receive(&root, 0, &t, h, 0).err(), Some(e));
        assert_eq!(k.sys_reply_receive(&root, 0, &t, h, good).err(), Some(e));
    }
    assert_eq!(
        k.sys_receive(&root, 0, &bare, recv, 0).err(),
        Some(Error::BadState)
    );
    assert_eq!(
        k.sys_reply(&root, 0, &t, msg(info(0, 0) | INFO_DEADLINE, 0))
            .err(),
        Some(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_reply(&root, 0, &bare, good).err(),
        Some(Error::BadState)
    );
    assert_eq!(k.account(&root), before, "rien débité");
    assert_eq!(
        (
            k.r(obj + E_CALLERS),
            k.r(obj + E_RECEIVING),
            k.r(obj + REFS)
        ),
        (0, 0, 0)
    );
    for x in [t, bare] {
        k.thread_finished(x);
    }
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn length_and_handle_count_pass_through_the_index_clamp() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (r, _) = buffered(&mut k, &root, ME);
    let (c, cbuf) = buffered(&mut k, &root, ME);
    let mem = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    put_handles(&mut k, cbuf, &[mem], &[0]);
    receive_blocks(&mut k, &root, r, ep, NO_DEADLINE);
    k.machine.clamps.borrow_mut().clear();
    call_blocks(&mut k, &root, c, ep, msg(info(200, 1), 0));
    let clamps = k.machine.clamps.borrow().clone();
    assert!(clamps.contains(&(1, 5)), "nombre de poignées : {clamps:?}");
    assert!(clamps.contains(&(200, 257)), "longueur : {clamps:?}");
    let (r, _) = pick_one(&mut k);
    k.thread_finished(r);
    let (c, _) = pick_one(&mut k);
    k.thread_finished(c);
    check(&k, &[&root]);
    k.put(root);
}

/// Racine et enfant démarré qui tient `SEND` sur une `Endpoint` de la
/// racine ; un fil serveur de la racine en réception, un fil client de
/// l'enfant.
struct Pair {
    root: ProcessRef,
    child: ProcessRef,
    child_h: u64,
    ep: u64,
    obj: u64,
    child_ep: u64,
}

fn pair(k: &mut Kernel<TestMachine>, quota: u64) -> Pair {
    let root = k.root();
    let (ep, obj) = endpoint(k, &root);
    let child_h = k.sys_process_create(&root, quota, 2, 0, 0).unwrap();
    let child_ep = k
        .sys_process_grant(&root, child_h, ep, SEND | TRANSFER | DUP)
        .unwrap();
    k.sys_process_start(&root, 0, child_h).unwrap();
    let child = k.process_of(&root, child_h).unwrap();
    Pair {
        root,
        child,
        child_h,
        ep,
        obj,
        child_ep,
    }
}

impl Pair {
    fn end(self, k: &mut Kernel<TestMachine>) {
        let _ = k.sys_process_kill(&self.root, self.child_h);
        settle(k);
        k.sys_handle_close(&self.root, self.child_h).unwrap();
        settle(k);
        check(k, &[&self.root]);
        k.put(self.child);
        k.put(self.root);
    }
}

#[test]
fn four_handles_move_with_reduced_rights_and_their_tags() {
    let mut k = kernel(1024);
    let p = pair(&mut k, 64);
    let (server, sbuf) = buffered(&mut k, &p.root, ME);
    let (client, cbuf) = buffered(&mut k, &p.root, p.child_h);
    let s = server.0;
    // Quatre poignées de l'enfant : mémoire, notification, sa propre
    // `Endpoint` (étiquetée) et une copie de son SEND.
    let mem = k.sys_memory_create(&p.child, 1, 0, 0).unwrap();
    let n = k.sys_notification_create(&p.child).unwrap();
    let mine = k.sys_endpoint_create(&p.child).unwrap();
    let tagged = k
        .sys_handle_duplicate(&p.child, mine, SEND | TRANSFER, 0xAB, SET_TAG)
        .unwrap();
    let mem_obj = k.lookup(&p.child, mem).unwrap().object;
    put_handles(
        &mut k,
        cbuf,
        &[mem, n, tagged, p.child_ep],
        &[READ as u16 | TRANSFER as u16, SEND as u16, 0, SEND as u16],
    );
    let child_used = k.account(&p.child).used;
    receive_blocks(&mut k, &p.root, server, p.ep, NO_DEADLINE);
    call_blocks(&mut k, &p.child, client, p.child_ep, msg(info(0, 4), 0));
    let (server, _) = pick_one(&mut k);
    // Partis de l'enfant…
    for h in [mem, n, tagged, p.child_ep] {
        assert_eq!(k.lookup(&p.child, h).err(), Some(Error::InvalidHandle));
    }
    assert_eq!(
        k.account(&p.child).used,
        child_used,
        "rien débité à l'émetteur"
    );
    // … arrivés chez la racine, droits réduits, étiquette gardée.
    let got = installed(&k, sbuf);
    let caps: Vec<Cap> = got.iter().map(|&h| k.lookup(&p.root, h).unwrap()).collect();
    assert_eq!(caps[0].object, mem_obj);
    assert_eq!(caps[0].rights, Rights::READ | Rights::TRANSFER);
    assert_eq!(caps[1].rights, Rights::SEND);
    assert_eq!(
        (caps[2].rights, caps[2].tag),
        (Rights::SEND | Rights::TRANSFER, 0xAB)
    );
    assert_eq!((caps[3].object, caps[3].rights), (p.obj, Rights::SEND));
    assert_eq!(
        k.r(s + T_FRAME + FRAME_RSI),
        message_info(0, 4, 0x51, false)
    );
    // La réponse en rend une : installée chez l'enfant.
    let cbuf_before = installed(&k, cbuf);
    assert_eq!(cbuf_before[0], mem, "zone d'envoi intacte chez l'émetteur");
    put_handles(&mut k, sbuf, &[got[0]], &[READ as u16]);
    k.sys_reply(&p.root, 0, &server, msg(info(0, 1), 0))
        .unwrap();
    let (client, _) = pick_one(&mut k);
    let back = installed(&k, cbuf);
    assert_eq!(back[1..], [0, 0, 0], "cases restantes à 0");
    let cap = k.lookup(&p.child, back[0]).unwrap();
    assert_eq!((cap.object, cap.rights), (mem_obj, Rights::READ));
    for t in [server, client] {
        k.thread_finished(t);
    }
    p.end(&mut k);
}

/// QB-15 (0.7.15) : le tampon d'écran voyage dans un message. Celui qui
/// le tient en envoie un double avec `TRANSFER` dans une réponse ; le
/// receveur le projette et l'écrit, l'émetteur ne tient plus ce double.
#[test]
fn the_framebuffer_moves_in_a_message_and_the_receiver_maps_it() {
    let mut k = kernel_with_devices(1024);
    let p = pair(&mut k, 64);
    let fb = derived_framebuffer(&mut k, &p.root, 3);
    let obj = k.lookup(&p.root, fb).unwrap().object;
    k.install_framebuffer(fb).unwrap();
    let four = u64::from(basalte_abi::INIT_FRAMEBUFFER);
    let screen = Rights::READ | Rights::WRITE | Rights::MAP;
    let double = k
        .sys_handle_duplicate(
            &p.root,
            four,
            u64::from((screen | Rights::TRANSFER).bits()),
            0,
            0,
        )
        .unwrap();
    let (server, sbuf) = buffered(&mut k, &p.root, ME);
    let (client, cbuf) = buffered(&mut k, &p.root, p.child_h);
    accept(&mut k, cbuf, 1);
    receive_blocks(&mut k, &p.root, server, p.ep, NO_DEADLINE);
    call_blocks(&mut k, &p.child, client, p.child_ep, msg(info(0, 0), 0));
    let (server, _) = pick_one(&mut k);
    put_handles(&mut k, sbuf, &[double], &[screen.bits()]);
    k.sys_reply(&p.root, 0, &server, msg(info(0, 1), 0))
        .unwrap();
    assert_eq!(
        k.lookup(&p.root, double).err(),
        Some(Error::InvalidHandle),
        "parti de l'émetteur"
    );
    let got = installed(&k, cbuf)[0];
    let cap = k.lookup(&p.child, got).unwrap();
    assert_eq!((cap.object, cap.rights), (obj, screen));
    assert_eq!(k.device_span(&p.child, got), Some((FB_PAGE * 4096, 3)));
    k.sys_memory_map(&p.child, ME, got, VA, 0, 3, R | W)
        .unwrap();
}

/// Tables de la racine et de l'enfant : (indice, objet, droits, étiquette)
/// de chaque case pleine, et comptes.
fn tables(k: &Kernel<TestMachine>, ps: &[&ProcessRef]) -> Vec<(u64, u64, u64, u64, Account)> {
    let mut all = Vec::new();
    for &p in ps {
        for i in 1..k.r(p.0 + P_NEXT_INDEX) {
            if let Some(slot) = k.slot_of(p.0, i) {
                all.push((
                    i,
                    k.r(slot + S_OBJECT),
                    k.r(slot + S_RIGHTS),
                    k.r(slot + S_TAG),
                    k.account(p),
                ));
            }
        }
    }
    all
}

/// M3 : un serveur qui n'accepte aucune poignée (tampon neuf) fait
/// échouer chez l'émetteur l'appel qui en porte, qu'il attende déjà
/// (`AccessDenied` rendu à `call`) ou que l'appel soit en file (appelant
/// réveillé avec `AccessDenied`, la réception refaite) ; rien ne bouge
/// des tables. Ouvert à deux, il en prend deux, pas trois.
#[test]
fn a_server_refuses_more_handles_than_it_accepts_and_the_caller_fails() {
    let mut k = kernel(1024);
    let p = pair(&mut k, 64);
    let (server, sbuf) = buffered(&mut k, &p.root, ME);
    let (client, cbuf) = buffered(&mut k, &p.root, p.child_h);
    accept(&mut k, sbuf, 0);
    let mems: Vec<u64> = (0..3)
        .map(|_| k.sys_memory_create(&p.child, 1, 0, 0).unwrap())
        .collect();
    put_handles(&mut k, cbuf, &mems, &[0, 0, 0]);
    // Serveur en attente : refus à l'appel, rien déplacé.
    receive_blocks(&mut k, &p.root, server, p.ep, NO_DEADLINE);
    let before = tables(&k, &[&p.root, &p.child]);
    assert_eq!(
        k.sys_call(&p.child, 0, &client, p.child_ep, msg(info(0, 1), 0))
            .err(),
        Some(Error::AccessDenied)
    );
    assert_eq!(tables(&k, &[&p.root, &p.child]), before);
    // Sans poignée, l'appel passe.
    call_blocks(&mut k, &p.child, client, p.child_ep, msg(info(0, 0), 7));
    let (server, _) = pick_one(&mut k);
    k.sys_reply(&p.root, 0, &server, msg(info(0, 0), 0))
        .unwrap();
    let (client, _) = pick_one(&mut k);
    // Appel en file, serveur qui reçoit ensuite : l'appelant sort avec
    // `AccessDenied`, la réception est refaite et ne trouve rien. (La
    // réponse a remis à zéro la zone des poignées du client.)
    put_handles(&mut k, cbuf, &mems, &[0, 0, 0]);
    call_blocks(&mut k, &p.child, client, p.child_ep, msg(info(0, 2), 0));
    let before = tables(&k, &[&p.root, &p.child]);
    assert!(matches!(
        k.sys_receive(&p.root, 0, &server, p.ep, 0),
        Ok(Received::Again)
    ));
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((Error::AccessDenied.code(), 0)));
    assert_eq!(tables(&k, &[&p.root, &p.child]), before);
    assert_eq!(
        k.sys_receive(&p.root, 0, &server, p.ep, 0).err(),
        Some(Error::WouldBlock)
    );
    // Ouvert à deux : trois refusées, deux prises.
    accept(&mut k, sbuf, 2);
    receive_blocks(&mut k, &p.root, server, p.ep, NO_DEADLINE);
    assert_eq!(
        k.sys_call(&p.child, 0, &client, p.child_ep, msg(info(0, 3), 0))
            .err(),
        Some(Error::AccessDenied)
    );
    call_blocks(&mut k, &p.child, client, p.child_ep, msg(info(0, 2), 0));
    let (server, _) = pick_one(&mut k);
    let got = installed(&k, sbuf);
    assert!(got[0] != 0 && got[1] != 0 && got[2] == 0, "{got:?}");
    assert_eq!(k.lookup(&p.child, mems[2]).map(|_| ()), Ok(()));
    k.sys_reply(&p.root, 0, &server, msg(info(0, 0), 0))
        .unwrap();
    let (client, _) = pick_one(&mut k);
    for t in [server, client] {
        k.thread_finished(t);
    }
    p.end(&mut k);
}

/// M3, sens de la réponse : un client qui n'accepte aucune poignée fait
/// échouer chez le serveur la réponse qui en porte (`AccessDenied`) ; il
/// attend toujours, et une réponse sans poignée lui parvient.
#[test]
fn a_caller_refuses_handles_in_the_reply_unless_it_accepts_them() {
    let mut k = kernel(1024);
    let p = pair(&mut k, 64);
    let (server, sbuf) = buffered(&mut k, &p.root, ME);
    let (client, cbuf) = buffered(&mut k, &p.root, p.child_h);
    accept(&mut k, cbuf, 0);
    receive_blocks(&mut k, &p.root, server, p.ep, NO_DEADLINE);
    call_blocks(&mut k, &p.child, client, p.child_ep, msg(info(0, 0), 1));
    let (server, _) = pick_one(&mut k);
    let mem = k.sys_memory_create(&p.root, 1, 0, 0).unwrap();
    put_handles(&mut k, sbuf, &[mem], &[0]);
    let before = tables(&k, &[&p.root, &p.child]);
    assert_eq!(
        k.sys_reply(&p.root, 0, &server, msg(info(0, 1), 0)).err(),
        Some(Error::AccessDenied)
    );
    assert_eq!(tables(&k, &[&p.root, &p.child]), before);
    assert!(k.thread_pick(0).is_none(), "le client attend toujours");
    k.sys_reply(&p.root, 0, &server, msg(info(0, 0), 2))
        .unwrap();
    let (client, result) = pick_one(&mut k);
    assert_eq!(result.map(|r| r.0), Some(SUCCESS_CODE));
    for t in [server, client] {
        k.thread_finished(t);
    }
    k.sys_handle_close(&p.root, mem).unwrap();
    p.end(&mut k);
}

#[test]
fn a_failed_transfer_leaves_both_tables_and_the_receiver_as_they_were() {
    let mut k = kernel(1024);
    let p = pair(&mut k, 64);
    let (server, _) = buffered(&mut k, &p.root, ME);
    let (client, cbuf) = buffered(&mut k, &p.root, p.child_h);
    let s = server.0;
    let mem = k.sys_memory_create(&p.child, 1, 0, 0).unwrap();
    let plain = k.sys_handle_duplicate(&p.child, mem, READ, 0, 0).unwrap();
    // Un processus encore `Created`, dont l'enfant tient une poignée.
    let created = k.sys_process_create(&p.child, 8, 2, 0, 0).unwrap();
    receive_blocks(&mut k, &p.root, server, p.ep, NO_DEADLINE);
    let cases: [(&[u64], &[u16], u64, Error); 6] = [
        (&[0x7777], &[0], 1, Error::InvalidHandle),
        (&[mem, mem], &[0, 0], 2, Error::InvalidArgument),
        (&[mem, plain], &[0, 0], 2, Error::AccessDenied),
        (
            &[mem],
            &[(READ | MANAGE) as u16 | 1 << 15],
            1,
            Error::InvalidArgument,
        ),
        (&[mem], &[DUP as u16 | 1 << 9], 1, Error::AccessDenied),
        (&[mem, created], &[0, 0], 2, Error::BadState),
    ];
    for (handles, masks, count, error) in cases {
        put_handles(&mut k, cbuf, handles, masks);
        let before = tables(&k, &[&p.root, &p.child]);
        assert_eq!(
            k.sys_call(&p.child, 0, &client, p.child_ep, msg(info(8, count), 0))
                .err(),
            Some(error),
            "{handles:?} {masks:?}"
        );
        assert_eq!(tables(&k, &[&p.root, &p.child]), before);
        assert_eq!(k.r(p.obj + E_RECEIVING), s, "le receveur attend toujours");
        assert_eq!(k.r(s + T_STATE), TS_WAITING);
    }
    k.thread_finished(client);
    k.sys_object_destroy(&p.root, p.ep).unwrap();
    let (server, _) = pick_one(&mut k);
    k.thread_finished(server);
    p.end(&mut k);
}

#[test]
fn a_full_or_poor_receiver_table_refuses_the_transfer_whole() {
    let mut k = kernel(2048);
    let p = pair(&mut k, 64);
    // Serveur dans un second enfant au quota juste : sa table n'a plus de
    // case libre, une page de cases lui manque.
    let srv_h = k.sys_process_create(&p.root, 8, 2, 0, 0).unwrap();
    let srv_ep = k.sys_process_grant(&p.root, srv_h, p.ep, RECEIVE).unwrap();
    k.sys_process_start(&p.root, 0, srv_h).unwrap();
    let srv = k.process_of(&p.root, srv_h).unwrap();
    let (server, _) = buffered(&mut k, &p.root, srv_h);
    let (client, cbuf) = buffered(&mut k, &p.root, p.child_h);
    let s = server.0;
    // La table du serveur remplie jusqu'au bout de sa première page.
    while k.r(srv.0 + P_NEXT_INDEX) < SLOTS_PER_PAGE {
        k.sys_notification_create(&srv).unwrap();
    }
    // Quota épuisé : pas de quoi payer la page suivante (limite ramenée à
    // ce qui est débité, rendue après).
    let limit = k.r(srv.0 + P_LIMIT);
    k.w(
        srv.0 + P_LIMIT,
        k.r(srv.0 + P_USED) + k.r(srv.0 + P_RESERVED),
    );
    let mems: Vec<u64> = (0..2)
        .map(|_| k.sys_memory_create(&p.child, 1, 0, 0).unwrap())
        .collect();
    put_handles(&mut k, cbuf, &mems, &[0, 0]);
    receive_blocks(&mut k, &srv, server, srv_ep, NO_DEADLINE);
    let before = tables(&k, &[&p.child, &srv]);
    assert_eq!(
        k.sys_call(&p.child, 0, &client, p.child_ep, msg(info(0, 2), 0))
            .err(),
        Some(Error::QuotaExceeded)
    );
    assert_eq!(tables(&k, &[&p.child, &srv]), before);
    assert_eq!(k.r(p.obj + E_RECEIVING), s);
    k.w(srv.0 + P_LIMIT, limit);
    k.thread_finished(client);
    k.sys_process_kill(&p.root, srv_h).unwrap();
    settle(&mut k);
    k.sys_handle_close(&p.root, srv_h).unwrap();
    k.put(srv);
    p.end(&mut k);
}

#[test]
fn a_transfer_takes_the_slot_page_it_needs_from_the_receiver_account() {
    let mut k = kernel(1024);
    let p = pair(&mut k, 64);
    let (server, sbuf) = buffered(&mut k, &p.root, ME);
    let (client, cbuf) = buffered(&mut k, &p.root, p.child_h);
    // Table de la racine pleine jusqu'au bout de sa page courante.
    while k.r(p.root.0 + P_NEXT_INDEX) % SLOTS_PER_PAGE != SLOTS_PER_PAGE - 1 {
        k.sys_notification_create(&p.root).unwrap();
    }
    let used = k.account(&p.root).used;
    let mems: Vec<u64> = (0..3)
        .map(|_| k.sys_memory_create(&p.child, 1, 0, 0).unwrap())
        .collect();
    put_handles(&mut k, cbuf, &mems, &[0, 0, 0]);
    receive_blocks(&mut k, &p.root, server, p.ep, NO_DEADLINE);
    call_blocks(&mut k, &p.child, client, p.child_ep, msg(info(0, 3), 0));
    let (server, _) = pick_one(&mut k);
    assert_eq!(
        k.account(&p.root).used,
        used + 1,
        "une page de cases débitée"
    );
    for h in &installed(&k, sbuf)[..3] {
        assert!(k.lookup(&p.root, *h).is_ok());
    }
    k.sys_reply(&p.root, 0, &server, msg(info(0, 0), 0))
        .unwrap();
    let (client, _) = pick_one(&mut k);
    for t in [server, client] {
        k.thread_finished(t);
    }
    p.end(&mut k);
}

#[test]
fn a_queued_call_whose_handle_is_gone_fails_alone_and_the_receive_retries() {
    let mut k = kernel(1024);
    let p = pair(&mut k, 64);
    let (server, sbuf) = buffered(&mut k, &p.root, ME);
    let (a, abuf) = buffered(&mut k, &p.root, p.child_h);
    let (b, bbuf) = buffered(&mut k, &p.root, p.child_h);
    let (ta, tb) = (a.0, b.0);
    let mem = k.sys_memory_create(&p.child, 1, 0, 0).unwrap();
    put_handles(&mut k, abuf, &[mem], &[0]);
    call_blocks(&mut k, &p.child, a, p.child_ep, msg(info(0, 1), 0));
    put_bytes(&mut k, bbuf, 0, b"b");
    call_blocks(&mut k, &p.child, b, p.child_ep, msg(info(1, 0), 7));
    // La poignée du premier appel disparaît pendant qu'il attend en file.
    k.sys_handle_close(&p.child, mem).unwrap();
    let before = tables(&k, &[&p.root]);
    assert_eq!(
        k.sys_receive(&p.root, 0, &server, p.ep, 0),
        Ok(Received::Again)
    );
    assert_eq!(tables(&k, &[&p.root]), before, "rien reçu");
    assert_eq!(k.r(p.obj + E_CALLERS), tb);
    assert_eq!(k.r(server.0 + T_REPLY), 0);
    let (a, result) = pick_one(&mut k);
    assert_eq!((a.0, result), (ta, Some((Error::InvalidHandle.code(), 0))));
    // Refait, l'appel suivant est livré.
    match k.sys_receive(&p.root, 0, &server, p.ep, 0) {
        Ok(Received::Message { message, .. }) => assert_eq!(message.words[0], 7),
        other => panic!("{other:?}"),
    }
    assert_eq!(get_bytes(&k, sbuf, 0, 1), b"b".to_vec());
    k.thread_finished(server);
    let (b, result) = pick_one(&mut k);
    assert_eq!((b.0, result), (tb, Some((Error::PeerClosed.code(), 0))));
    for t in [a, b] {
        k.thread_finished(t);
    }
    p.end(&mut k);
}

#[test]
fn reply_receive_answers_then_receives_and_reads_its_deadline_in_the_buffer() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let (server, sbuf) = buffered(&mut k, &root, ME);
    let (client, _) = buffered(&mut k, &root, ME);
    let (s, c) = (server.0, client.0);
    // Premier tour : rien à qui répondre, réception sans attente à
    // l'échéance 0 lue dans le tampon.
    k.w(sbuf + BUFFER_DEADLINE, 0);
    let with_deadline = msg(info(0, 0) | INFO_DEADLINE, 0);
    assert_eq!(
        k.sys_reply_receive(&root, 0, &server, ep, with_deadline),
        Err(Error::WouldBlock)
    );
    // Échéance au battement 5 : le serveur attend en file, à échéance.
    k.w(sbuf + BUFFER_DEADLINE, 5 * basalte_sched::TICK_NS);
    match k.sys_reply_receive(&root, 0, &server, ep, with_deadline) {
        Ok(Received::Block(b)) => k.thread_block(0, server, b),
        other => panic!("{other:?}"),
    }
    assert_eq!(k.r(s + T_DUE), 5 * FINE_PER_TICK);
    call_blocks(&mut k, &root, client, ep, msg(info(0, 0), 3));
    assert_eq!(k.r(s + T_DUE), 0, "sorti de la roue à la livraison");
    let (server, _) = pick_one(&mut k);
    // Réponse et nouvelle réception sans échéance : l'appelant est
    // réveillé, le serveur attend en file.
    match k.sys_reply_receive(&root, 0, &server, ep, msg(info(0, 0), 9)) {
        Ok(Received::Block(b)) => k.thread_block(0, server, b),
        other => panic!("{other:?}"),
    }
    assert_eq!(k.r(obj + E_RECEIVING), s);
    let (client, result) = pick_one(&mut k);
    assert_eq!((client.0, result), (c, Some((SUCCESS_CODE, 0))));
    assert_eq!(frame_words(&k, c)[1], 9);
    k.thread_finished(client);
    k.sys_object_destroy(&root, ep).unwrap();
    let (server, _) = pick_one(&mut k);
    k.thread_finished(server);
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_receive_deadline_times_out_and_leaves_the_queue() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let s = server.0;
    receive_blocks(&mut k, &root, server, ep, 3 * basalte_sched::TICK_NS);
    assert_eq!(k.r(obj + REFS), 1);
    k.served_at_tick(0, 2);
    assert_eq!(k.r(obj + E_RECEIVING), s, "jamais en avance");
    k.served_at_tick(0, 3);
    assert_eq!((k.r(obj + E_RECEIVING), k.r(obj + REFS)), (0, 0));
    let (server, result) = pick_one(&mut k);
    assert_eq!(result, Some((Error::TimedOut.code(), 0)));
    k.thread_finished(server);
    k.sys_handle_close(&root, ep).unwrap();
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_dying_queued_caller_or_receiver_leaves_the_queue_cleanly() {
    let mut k = kernel(1024);
    let p = pair(&mut k, 64);
    let recv = k
        .sys_handle_duplicate(&p.root, p.ep, RECEIVE | TRANSFER, 0, 0)
        .unwrap();
    let (a, _) = buffered(&mut k, &p.root, p.child_h);
    let (b, _) = buffered(&mut k, &p.root, p.child_h);
    let (other, _) = buffered(&mut k, &p.root, ME);
    let o = other.0;
    call_blocks(&mut k, &p.child, a, p.child_ep, msg(info(0, 0), 0));
    call_blocks(&mut k, &p.root, other, p.ep, msg(info(0, 0), 0));
    call_blocks(&mut k, &p.child, b, p.child_ep, msg(info(0, 0), 0));
    assert_eq!(k.r(p.obj + REFS), 3);
    k.sys_process_kill(&p.root, p.child_h).unwrap();
    settle(&mut k);
    // Seul l'appelant de la racine reste en file, la file recousue.
    assert_eq!((k.r(p.obj + E_CALLERS), k.r(p.obj + E_CALLERS + 8)), (o, o));
    assert_eq!((k.r(o + T_NEXT), k.r(o + T_WAIT_PREV)), (0, 0));
    assert_eq!(k.r(p.obj + REFS), 1);
    k.sys_handle_close(&p.root, recv).unwrap();
    k.sys_object_destroy(&p.root, p.ep).unwrap();
    let (other, result) = pick_one(&mut k);
    assert_eq!(result, Some((Error::PeerClosed.code(), 0)));
    k.thread_finished(other);
    p.end(&mut k);
}

#[test]
fn a_receiver_killed_before_its_deadline_leaves_the_wheel() {
    let mut k = kernel(1024);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let recv = k.sys_process_grant(&root, h, ep, RECEIVE).unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let child = k.process_of(&root, h).unwrap();
    let (t, _) = buffered(&mut k, &root, h);
    receive_blocks(&mut k, &child, t, recv, 5 * basalte_sched::TICK_NS);
    assert_eq!(wheel_threads(&k).len(), 1);
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    assert!(wheel_threads(&k).is_empty(), "sorti de la roue à sa mort");
    assert_eq!(k.r(obj + E_RECEIVING), 0);
    k.served_at_tick(0, 10);
    assert!(k.thread_pick(0).is_none());
    k.sys_handle_close(&root, h).unwrap();
    k.put(child);
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn the_caller_of_a_server_that_dies_gets_peer_closed_and_its_own_death_empties_the_slot() {
    let mut k = kernel(2048);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    // Serveur dans un enfant, tué entre la réception et la réponse.
    let srv_h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let srv_ep = k.sys_process_grant(&root, srv_h, ep, RECEIVE).unwrap();
    k.sys_process_start(&root, 0, srv_h).unwrap();
    let srv = k.process_of(&root, srv_h).unwrap();
    let (server, _) = buffered(&mut k, &root, srv_h);
    let (client, _) = buffered(&mut k, &root, ME);
    receive_blocks(&mut k, &srv, server, srv_ep, NO_DEADLINE);
    call_blocks(&mut k, &root, client, ep, msg(info(0, 0), 0));
    let (server, _) = pick_one(&mut k);
    k.sys_process_kill(&root, srv_h).unwrap();
    // Le fil serveur, courant, finit au retour de son appel.
    assert!(k.thread_must_end(&server));
    k.thread_finished(server);
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((Error::PeerClosed.code(), 0)));
    assert_eq!(k.r(client.0 + T_SERVER), 0);
    // L'appelant meurt en attendant sa réponse : l'emplacement du serveur
    // est vidé, la réponse rend `BadState`.
    let cli_h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let cli_ep = k.sys_process_grant(&root, cli_h, ep, SEND).unwrap();
    k.sys_process_start(&root, 0, cli_h).unwrap();
    let cli = k.process_of(&root, cli_h).unwrap();
    let (server2, _) = buffered(&mut k, &root, ME);
    let (caller2, _) = buffered(&mut k, &root, cli_h);
    let s2 = server2.0;
    receive_blocks(&mut k, &root, server2, ep, NO_DEADLINE);
    call_blocks(&mut k, &cli, caller2, cli_ep, msg(info(0, 0), 0));
    let (server2, _) = pick_one(&mut k);
    k.sys_process_kill(&root, cli_h).unwrap();
    settle(&mut k);
    assert_eq!(k.r(s2 + T_REPLY), 0, "appelant mort oublié");
    assert_eq!(
        k.sys_reply(&root, 0, &server2, msg(info(0, 0), 0)),
        Err(Error::BadState)
    );
    for t in [server2, client] {
        k.thread_finished(t);
    }
    for (h, r) in [(srv_h, srv), (cli_h, cli)] {
        k.sys_handle_close(&root, h).unwrap();
        k.put(r);
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_call_to_a_dying_receiver_consumes_its_handles_and_ends_in_peer_closed() {
    let mut k = kernel(2048);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let srv_h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let srv_ep = k.sys_process_grant(&root, srv_h, ep, RECEIVE).unwrap();
    k.sys_process_start(&root, 0, srv_h).unwrap();
    let srv = k.process_of(&root, srv_h).unwrap();
    let (server, sbuf) = buffered(&mut k, &root, srv_h);
    let (client, cbuf) = buffered(&mut k, &root, ME);
    let (s, c) = (server.0, client.0);
    receive_blocks(&mut k, &srv, server, srv_ep, NO_DEADLINE);
    // Le processus du serveur meurt par la sortie d'un autre de ses fils ;
    // son démontage ne l'a pas encore atteint.
    let (other, _) = buffered(&mut k, &root, srv_h);
    k.thread_process_ends(&other, End::Exited(0));
    k.thread_finished(other);
    assert_eq!(k.r(obj + E_RECEIVING), s);
    let mem = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    put_handles(&mut k, cbuf, &[mem], &[0]);
    put_bytes(&mut k, cbuf, 0, b"lost");
    let srv_used = k.account(&srv).used;
    call_blocks(&mut k, &root, client, ep, msg(info(4, 1), 0));
    assert_eq!(k.lookup(&root, mem).err(), Some(Error::InvalidHandle));
    assert_eq!(
        k.account(&srv).used,
        srv_used,
        "rien installé chez le mourant"
    );
    assert_eq!(get_bytes(&k, sbuf, 0, 4), [0; 4].to_vec(), "rien copié");
    assert_eq!(k.r(obj + E_RECEIVING), 0);
    // Le receveur, réveillé, est fini par l'élection (son processus
    // meurt) ; l'appelant, libéré, reçoit `PeerClosed`.
    let (client, result) = pick_one(&mut k);
    assert_eq!(client.0, c);
    assert_eq!(result, Some((Error::PeerClosed.code(), 0)));
    k.thread_finished(client);
    k.sys_handle_close(&root, srv_h).unwrap();
    k.put(srv);
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn destroying_an_endpoint_dismisses_its_waiters_by_bounded_steps() {
    let mut k = kernel(4096);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let n = DESTROY_STEP + 10;
    let mut threads = Vec::new();
    for _ in 0..n {
        let (t, _) = buffered(&mut k, &root, ME);
        threads.push(t.0);
        call_blocks(&mut k, &root, t, ep, msg(info(0, 0), 0));
    }
    k.sys_object_destroy(&root, ep).unwrap();
    // Une poignée vidée et 63 appelants réveillés ; le reste par pas.
    let mut woken = 0;
    while k.thread_pick(0).map(|t| k.thread_finished(t)).is_some() {
        woken += 1;
    }
    assert_eq!(woken, DESTROY_STEP - 1, "travail borné par appel");
    assert!(k.endpoint_waiters(obj));
    settle(&mut k);
    let mut rest = 0;
    while let Some(t) = k.thread_pick(0) {
        assert_eq!(
            k.thread_take_result(&t),
            Some((Error::PeerClosed.code(), 0))
        );
        k.thread_finished(t);
        rest += 1;
    }
    assert_eq!(woken + rest, n);
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// `PeerClosed` (b) : la dernière poignée `RECEIVE` fermée, les appelants
/// en file sont congédiés par pas de la liste de travail (aucun dans
/// l'appel qui ferme), et un appel qui ne trouve aucun receveur échoue
/// aussitôt (personne ne pourra plus jamais recevoir).
#[test]
fn closing_the_last_receive_handle_dismisses_queued_callers_by_bounded_steps() {
    let mut k = kernel(4096);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let send = k.sys_handle_duplicate(&root, ep, SEND, 0, 0).unwrap();
    let spare = k.sys_handle_duplicate(&root, ep, RECEIVE, 0, 0).unwrap();
    let n = DESTROY_STEP + 10;
    for _ in 0..n {
        let (t, _) = buffered(&mut k, &root, ME);
        call_blocks(&mut k, &root, t, send, msg(info(0, 0), 0));
    }
    // Un détenteur de `RECEIVE` reste : les appelants attendent toujours.
    k.sys_handle_close(&root, ep).unwrap();
    settle(&mut k);
    assert!(k.thread_pick(0).is_none(), "un détenteur de RECEIVE reste");
    assert_eq!(k.r(obj + E_RECEIVERS), 1);
    k.sys_handle_close(&root, spare).unwrap();
    assert_eq!(k.r(obj + E_RECEIVERS), 0);
    assert!(k.thread_pick(0).is_none(), "aucun congé dans l'appel");
    // Une unité de travail par appelant congédié.
    assert!(k.reap(0, DESTROY_STEP), "il en reste");
    let mut woken = 0;
    while let Some(t) = k.thread_pick(0) {
        assert_eq!(
            k.thread_take_result(&t),
            Some((Error::PeerClosed.code(), 0))
        );
        k.thread_finished(t);
        woken += 1;
    }
    assert_eq!(woken, DESTROY_STEP, "travail borné par pas");
    settle(&mut k);
    while let Some(t) = k.thread_pick(0) {
        assert_eq!(
            k.thread_take_result(&t),
            Some((Error::PeerClosed.code(), 0))
        );
        k.thread_finished(t);
        woken += 1;
    }
    assert_eq!(woken, n);
    assert!(!k.endpoint_waiters(obj));
    // Plus personne ne recevra : un appel échoue aussitôt, sans effet.
    let (t, _) = buffered(&mut k, &root, ME);
    assert_eq!(
        k.sys_call(&root, 0, &t, send, msg(info(0, 0), 0)),
        Err(Error::PeerClosed)
    );
    assert!(!k.endpoint_waiters(obj));
    k.thread_finished(t);
    k.sys_handle_close(&root, send).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Un receveur en file dont la poignée `RECEIVE` est fermée entre-temps
/// attend toujours : un appel lui est livré. La destruction de l'`Endpoint`
/// pendant le congé des appelants ne congédie personne deux fois.
#[test]
fn a_queued_receiver_outlives_its_handle_and_destruction_during_the_dismissal_is_safe() {
    let mut k = kernel(4096);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let send = k.sys_handle_duplicate(&root, ep, SEND, 0, 0).unwrap();
    let (server, _) = buffered(&mut k, &root, ME);
    let s = server.0;
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    k.sys_handle_close(&root, ep).unwrap();
    assert_eq!(k.r(obj + E_RECEIVERS), 0);
    let (client, _) = buffered(&mut k, &root, ME);
    let c = client.0;
    call_blocks(&mut k, &root, client, send, msg(info(0, 0), 7));
    let (server, result) = pick_one(&mut k);
    assert_eq!(server.0, s);
    assert_eq!(result, Some((SUCCESS_CODE, 0)), "livré au receveur en file");
    assert_eq!(k.r(s + T_REPLY), c);
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 0)).unwrap();
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((SUCCESS_CODE, 0)));
    for t in [server, client] {
        k.thread_finished(t);
    }
    // Congé en cours, puis destruction : chaque appelant sort une fois.
    let (ep2, _) = endpoint(&mut k, &root);
    let send2 = k
        .sys_handle_duplicate(&root, ep2, SEND | MANAGE, 0, 0)
        .unwrap();
    let n = 2 * DESTROY_STEP;
    for _ in 0..n {
        let (t, _) = buffered(&mut k, &root, ME);
        call_blocks(&mut k, &root, t, send2, msg(info(0, 0), 0));
    }
    k.sys_handle_close(&root, ep2).unwrap();
    k.reap(0, 3);
    k.sys_object_destroy(&root, send2).unwrap();
    settle(&mut k);
    let mut woken = 0;
    while let Some(t) = k.thread_pick(0) {
        assert_eq!(
            k.thread_take_result(&t),
            Some((Error::PeerClosed.code(), 0))
        );
        k.thread_finished(t);
        woken += 1;
    }
    assert_eq!(woken, n);
    k.sys_handle_close(&root, send).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_reply_to_a_caller_of_an_exhausted_group_sets_it_aside_with_its_reply() {
    let mut k = kernel(2048);
    let root = k.root();
    k.thread_tick(0, 1);
    let (ep, _) = endpoint(&mut k, &root);
    // Client dans un groupe de 10 ms par 100 ms (battements 1 à 10).
    let h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    k.sys_process_set_budget(&root, h, 10 * MS, 100 * MS)
        .unwrap();
    let cep = k.sys_process_grant(&root, h, ep, SEND).unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let child = k.process_of(&root, h).unwrap();
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, _) = buffered(&mut k, &root, h);
    let c = client.0;
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    // Le client épuise son budget, puis appelle.
    k.thread_charge(&client, 1, 10 * MS);
    call_blocks(&mut k, &child, client, cep, msg(info(0, 0), 0));
    let (server, _) = pick_one(&mut k);
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 42)).unwrap();
    assert_eq!(
        k.r(c + T_STATE),
        TS_THROTTLED,
        "mis de côté avec sa réponse"
    );
    assert!(k.thread_pick(0).is_none());
    k.thread_tick(0, 11);
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((SUCCESS_CODE, 0)));
    assert_eq!(frame_words(&k, c)[1], 42);
    for t in [server, client] {
        k.thread_finished(t);
    }
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    k.sys_handle_close(&root, h).unwrap();
    k.put(child);
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_message_buffer_cannot_be_sealed_while_a_thread_holds_it() {
    let mut k = kernel(512);
    let root = k.root();
    let m = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    let s = basalte_abi::ThreadSpec {
        handles: m,
        ..spec(VA, VA + 16 * PAGE)
    };
    let (h, t) = k.sys_thread_create(&root, ME, &s, 64).unwrap();
    let rx = basalte_abi::ACCESS_READ | basalte_abi::ACCESS_EXECUTE;
    assert_eq!(
        k.sys_memory_map(&root, ME, m, VA, 0, 1, rx).err(),
        Some(Error::Busy),
        "le noyau écrit ce tampon par la projection physique"
    );
    k.thread_finished(t);
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    k.sys_memory_map(&root, ME, m, VA, 0, 1, rx).unwrap();
    k.sys_memory_unmap(&root, ME, VA, 1).unwrap();
    k.sys_handle_close(&root, m).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

// ---- Entrelacements aléatoires des messages ----

/// Rôle d'un fil dans un échange, vu par le test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// A appelé : en file ou en attente de sa réponse.
    Calling,
    /// Attend en réception.
    Receiving,
}

/// Processus du test : référence, poignée dans la table de la racine (0 :
/// la racine) et ses poignées des deux `Endpoint`.
struct Party {
    p: ProcessRef,
    h: u64,
    eps: [u64; 2],
    /// Poignées de client étiquetées (`SEND | TRANSFER`, étiquette = la
    /// bande de l'enfant) sur les deux `Endpoint`, visées par les
    /// révocations de la racine ; 0 si la racine n'a pas pu en faire.
    clients: [u64; 2],
    /// Pas où chaque poignée de client est née (0 pour les premiers
    /// enfants) : une révocation commencée après ne l'a pas épargnée.
    born: [u64; 2],
}

/// Poignées `SEND` sans étiquette de plus sur `ep`, chez la racine : la
/// liste des poignées dépasse un pas de révocation (`DESTROY_STEP`), une
/// révocation dure plusieurs tirages et les appels, créations et
/// transferts tombent pendant qu'elle court.
fn pad(k: &mut Kernel<TestMachine>, root: &ProcessRef, ep: u64) {
    for _ in 0..DESTROY_STEP + 8 {
        k.sys_handle_duplicate(root, ep, SEND, 0, 0).unwrap();
    }
}

/// Registre de la propriété de la révocation par étiquette dans les
/// échanges aléatoires (M4, propriété d'I1) : aucun appel fait par une
/// poignée née avant le début d'une révocation qui la vise n'est livré
/// après ce début, ni répondu après sa fin. Pas comptés depuis 1 dans la
/// boucle (0 : avant la boucle).
#[derive(Default, Debug)]
struct Ledger {
    /// Pas courant.
    now: u64,
    /// Dernier appel de chaque fil fait par une poignée étiquetée :
    /// (`Endpoint`, étiquette, naissance de la poignée).
    calls: BTreeMap<u64, (u64, u64, u64)>,
    /// Poignée de client par laquelle chaque fil a fait cet appel, s'il n'y
    /// joignait aucune poignée.
    bare: BTreeMap<u64, u64>,
    /// Révocations vues en cours, puis finies : (`Endpoint`, valeur, pas).
    started: Vec<(u64, u64, u64)>,
    finished: Vec<(u64, u64, u64)>,
    /// Livraisons et réponses d'appels étiquetés contrôlées.
    checked: u64,
    /// Poignées de client refaites par leur enfant ou envoyées dans un
    /// appel (créations et transferts que la révocation doit refuser).
    moved: u64,
    /// Fins de révocation vérifiées (plus aucune poignée visée).
    ends: u64,
    /// Appels refusés `Busy` : poignée visée, utilisée ou transférée
    /// pendant une révocation.
    busy: u64,
}

impl Ledger {
    /// L'appel `call` est visé par une révocation de `list`, venue après la
    /// naissance de sa poignée (filtre des deux bits bas, celui du test).
    fn targeted(list: &[(u64, u64, u64)], call: (u64, u64, u64)) -> bool {
        let (obj, tag, born) = call;
        list.iter()
            .any(|&(o, v, at)| o == obj && tag & 3 == v && at > born)
    }

    /// L'appel du fil `id` vient d'être livré.
    fn delivered(&mut self, id: u64) {
        if let Some(&call) = self.calls.get(&id) {
            self.checked += 1;
            assert!(
                !Self::targeted(&self.started, call),
                "appel visé livré après le début de sa révocation : {call:?}"
            );
        }
    }

    /// L'appel du fil `id` vient d'être répondu.
    fn replied(&mut self, id: u64) {
        if let Some(&call) = self.calls.get(&id) {
            self.checked += 1;
            assert!(
                !Self::targeted(&self.finished, call),
                "appel visé répondu après la fin de sa révocation : {call:?}"
            );
        }
    }

    /// L'appel du fil `id`, dans le processus `p`, a été congédié
    /// (`InvalidHandle`) : sa poignée de client est morte, sinon le congé
    /// était faux (filtre d'une révocation finie appliqué à une poignée née
    /// après, par exemple).
    fn dismissed(&mut self, k: &Kernel<TestMachine>, id: u64) {
        let p = k.r(id + T_PROCESS);
        if let Some(&raw) = self.bare.get(&id)
            && k.state(p) < PROCESS_DYING
        {
            self.checked += 1;
            assert!(
                k.find(p, raw).is_err(),
                "appel congédié, poignée de client vivante : {:?}",
                self.calls.get(&id)
            );
        }
    }

    /// Fin de la révocation `(obj, 3, value)` : plus aucune poignée visée
    /// ne vit, dans aucune table (propriété d'I2).
    fn ended(&mut self, k: &Kernel<TestMachine>, obj: u64, value: u64) {
        self.ends += 1;
        self.finished.push((obj, value, self.now));
        assert_eq!(
            super::revoke::targeted_alive(k, obj, 3, value),
            0,
            "poignée visée vivante après la fin de la révocation ({obj:#x}, {value})"
        );
    }

    /// Filtre en cours sur `obj` (masque 3), s'il y en a un.
    fn active(k: &Kernel<TestMachine>, obj: u64) -> Option<u64> {
        (k.flags(obj) & FLAG_REVOKE_TAG != 0 && k.r(obj + E_REVOKE_MASK) == 3)
            .then(|| k.r(obj + E_REVOKE_VALUE))
    }
}

/// Ce qu'une séquence a exercé.
#[derive(Default, Debug)]
struct Seen {
    delivered_at_call: u64,
    queued_calls: u64,
    /// Appels à échéance (0.30.0), et ceux sortis par elle.
    timed_calls: u64,
    call_timeouts: u64,
    received_at_once: u64,
    blocked_receives: u64,
    replies: u64,
    moved_handles: u64,
    peer_closed: u64,
    timed_out: u64,
    dismissed: u64,
    retried: u64,
    deaths_in_exchange: u64,
    reaped_from_wheel: u64,
    direct_switches: u64,
    /// `Endpoint` entrées dans la liste de congé (dernier `RECEIVE` fermé,
    /// appelants en file) et appels refusés faute de receveur possible.
    closed_queues: u64,
    refused_calls: u64,
    /// Messages refusés parce qu'ils portaient plus de poignées que le
    /// receveur n'en acceptait (M3), à l'appel ou à la réception.
    refused_handles: u64,
    /// Propriété de la révocation (M4).
    ledger: Ledger,
    /// M4 : poignées et appels coupés par les révocations, appels par une poignée étiquetée,
    /// poignées d'`Endpoint` envoyées, notifications signalées et reçues,
    /// interruptions livrées par la porte.
    revoked: u64,
    tagged_calls: u64,
    endpoint_sends: u64,
    notifies: u64,
    notified: u64,
    interrupts: u64,
    /// Appels (`call`, `reply_receive`) entrés avec un battement présent
    /// pas encore servi ou un démontage en attente : passage direct refusé
    /// (relecture du jalon 1.6, M1).
    unserved_at_call: u64,
}

impl Seen {
    fn add(&mut self, o: &Self) {
        self.delivered_at_call += o.delivered_at_call;
        self.queued_calls += o.queued_calls;
        self.timed_calls += o.timed_calls;
        self.call_timeouts += o.call_timeouts;
        self.received_at_once += o.received_at_once;
        self.blocked_receives += o.blocked_receives;
        self.replies += o.replies;
        self.moved_handles += o.moved_handles;
        self.peer_closed += o.peer_closed;
        self.timed_out += o.timed_out;
        self.dismissed += o.dismissed;
        self.retried += o.retried;
        self.deaths_in_exchange += o.deaths_in_exchange;
        self.reaped_from_wheel += o.reaped_from_wheel;
        self.direct_switches += o.direct_switches;
        self.closed_queues += o.closed_queues;
        self.refused_calls += o.refused_calls;
        self.refused_handles += o.refused_handles;
        self.revoked += o.revoked;
        self.tagged_calls += o.tagged_calls;
        self.endpoint_sends += o.endpoint_sends;
        self.notifies += o.notifies;
        self.notified += o.notified;
        self.interrupts += o.interrupts;
        self.ledger.checked += o.ledger.checked;
        self.ledger.moved += o.ledger.moved;
        self.ledger.ends += o.ledger.ends;
        self.ledger.busy += o.ledger.busy;
        self.unserved_at_call += o.unserved_at_call;
    }
}

/// Invariants des échanges après chaque pas : files de chaque `Endpoint`
/// (jamais les deux non vides, liens, fils en attente qui la désignent,
/// une référence par fil en file), emplacements de réponse symétriques,
/// chaque fil en attente dans exactement une attente, la roue portant
/// exactement les attentes à échéance, aucun fil dans deux listes.
fn exchange_invariants(k: &Kernel<TestMachine>, eps: &[u64], parties: &[Party]) {
    let mut listed: BTreeMap<u64, &str> = BTreeMap::new();
    let (heads, _) = k.queues[0].parts();
    for head in heads {
        let mut t = head;
        while t != 0 {
            assert!(listed.insert(t, "file").is_none(), "fil {t:#x} deux fois");
            assert_eq!(k.r(t + T_STATE), TS_QUEUED);
            t = k.r(t + T_NEXT);
        }
    }
    for &ep in eps {
        let q = k.queues_of(ep);
        assert!(q.consistent(), "appelants et receveurs en file à la fois");
        let mut held = 0;
        for (queue, calling) in [(q.callers, 1), (q.receivers, 0)] {
            let (mut t, mut prev) = (queue.head, 0);
            while t != 0 {
                assert!(
                    listed.insert(t, "endpoint").is_none(),
                    "fil {t:#x} deux fois"
                );
                assert_eq!(k.r(t + T_STATE), TS_WAITING);
                assert_eq!((k.r(t + T_EP_WAIT), k.r(t + T_EP_CALLING)), (ep, calling));
                assert_eq!(k.r(t + T_WAIT_PREV), prev, "lien précédent");
                assert_eq!(k.r(t + T_SERVER), 0);
                held += 1;
                prev = t;
                t = k.r(t + T_NEXT);
            }
            assert_eq!(queue.tail, prev, "queue de la file");
        }
        // Appelants livrés qui attendent une réponse : liste doublement
        // chaînée, chacun tient l'`Endpoint` (relecture 1.6, I1).
        let (mut t, mut prev) = (k.r(ep + E_REPLY_WAIT), 0);
        while t != 0 {
            assert!(listed.insert(t, "reply").is_none(), "fil {t:#x} deux fois");
            assert_eq!(k.r(t + T_STATE), TS_WAITING);
            assert_ne!(k.r(t + T_SERVER), 0, "attend un serveur");
            assert_eq!(k.r(t + T_REPLY_EP), ep);
            assert_eq!(k.r(t + T_WAIT_PREV), prev, "lien précédent");
            held += 1;
            prev = t;
            t = k.r(t + T_NEXT);
        }
        // Une référence par fil en file ou en attente de réponse, plus celle
        // du test, plus celle de la liste de congé si elle y est
        // (`PeerClosed` (b)) ; des appelants en file sans détenteur de
        // `RECEIVE` y sont toujours.
        let closing = closing_list(k).contains(&ep);
        assert_eq!(
            k.r(ep + REFS),
            held + 1 + u64::from(closing),
            "références de l'Endpoint"
        );
        if !q.callers.is_empty() && k.r(ep + E_RECEIVERS) == 0 {
            assert!(closing, "appelants sans receveur hors du congé");
        }
    }
    let mut timed = Vec::new();
    for party in parties {
        let mut t = k.r(party.p.0 + P_THREAD_HEAD);
        while t != 0 {
            let state = k.r(t + T_STATE);
            let (ep, server, reply) = (k.r(t + T_EP_WAIT), k.r(t + T_SERVER), k.r(t + T_REPLY));
            if state == TS_WAITING {
                assert!(
                    (ep != 0) ^ (server != 0),
                    "fil {t:#x} en attente : file {ep:#x}, serveur {server:#x}"
                );
            } else {
                assert_eq!((ep, server), (0, 0), "fil {t:#x} hors attente");
                assert!(listed.get(&t).is_none_or(|&w| w != "endpoint"));
            }
            if ep != 0 {
                assert_eq!(listed.get(&t), Some(&"endpoint"));
            }
            if server != 0 {
                assert_eq!(k.r(server + T_REPLY), t, "emplacement du serveur");
                assert_eq!(listed.get(&t), Some(&"reply"), "liste des réponses");
            } else {
                assert_eq!(k.r(t + T_REPLY_EP), 0, "hors des réponses");
            }
            if reply != 0 {
                assert_eq!(k.r(reply + T_SERVER), t, "appelant tenu");
                assert_eq!(k.r(reply + T_STATE), TS_WAITING);
            }
            if state == TS_WAITING && k.r(t + T_DUE) != 0 {
                timed.push(t);
            }
            t = k.r(t + T_PROC_NEXT);
        }
    }
    let mut wheel = wheel_threads(k);
    wheel.sort_unstable();
    timed.sort_unstable();
    assert_eq!(wheel, timed, "roue et attentes à échéance");
}

/// `Endpoint` de la liste de congé du cœur 0, dans l'ordre.
fn closing_list(k: &Kernel<TestMachine>) -> Vec<u64> {
    let (mut ep, mut list) = (k.closing, Vec::new());
    while ep != 0 {
        list.push(ep);
        ep = k.r(ep + E_CLOSE_NEXT);
    }
    assert_eq!(list.last().copied().unwrap_or(0), k.closing_tail);
    list
}

/// Un fil du processus de `t` (ou de `t` lui-même, processus) est-il dans
/// un échange : en file d'une `Endpoint`, en attente d'une réponse, ou
/// tenant un appel ?
fn engaged(k: &Kernel<TestMachine>, t_or_p: u64) -> bool {
    let p = if k.otype(t_or_p) == ObjectType::Thread as u64 {
        k.r(t_or_p + T_PROCESS)
    } else {
        t_or_p
    };
    let mut t = k.r(p + P_THREAD_HEAD);
    while t != 0 {
        if k.r(t + T_EP_WAIT) | k.r(t + T_SERVER) | k.r(t + T_REPLY) != 0 {
            return true;
        }
        t = k.r(t + T_PROC_NEXT);
    }
    false
}

/// Fils de la roue d'un processus mourant sortis de la roue par `serve`
/// avant leur échéance (le battement `tick` atteint) : sortis par leur
/// mort.
fn reaped_from_wheel(
    k: &mut Kernel<TestMachine>,
    tick: u64,
    serve: impl FnOnce(&mut Kernel<TestMachine>),
) -> u64 {
    let dying: Vec<(u64, u64)> = wheel_threads(k)
        .into_iter()
        .filter(|&t| k.state(k.r(t + T_PROCESS)) >= PROCESS_DYING)
        .map(|t| (t, k.r(t + T_DUE)))
        .collect();
    serve(k);
    let still = wheel_threads(k);
    dying
        .iter()
        .filter(|&&(t, at)| at > tick * FINE_PER_TICK && !still.contains(&t))
        .count() as u64
}

/// Enfant du test : processus démarré (quota 48) qui tient `SEND` et
/// `RECEIVE` (avec `TRANSFER`) sur les deux `Endpoint` de la racine ;
/// `SEND` seul sur celle dont la racine a cédé `RECEIVE`.
fn exchange_child(
    k: &mut Kernel<TestMachine>,
    root: &ProcessRef,
    eps: [u64; 2],
    band: u64,
    budget: bool,
) -> Option<Party> {
    let h = k.sys_process_create(root, 48, band, 0, 0).ok()?;
    // Budget serré (10 ms par 100 ms) : groupe épuisé puis rechargé par la
    // roue des recharges au fil des battements.
    if budget {
        k.sys_process_set_budget(root, h, 10 * MS, 100 * MS)
            .unwrap();
    }
    let mut granted = [0; 2];
    for (g, &ep) in granted.iter_mut().zip(&eps) {
        *g = k
            .sys_process_grant(root, h, ep, SEND | RECEIVE | TRANSFER)
            .or_else(|_| k.sys_process_grant(root, h, ep, SEND | TRANSFER))
            .unwrap_or(0);
    }
    // Poignées de client étiquetées, faites par la racine (qui prouve
    // `RECEIVE`) puis cédées : refusées pendant une révocation qui les
    // viserait, ou quand la racine n'a plus `RECEIVE`.
    let mut clients = [0; 2];
    for (c, &ep) in clients.iter_mut().zip(&eps) {
        if let Ok(tagged) = k.sys_handle_duplicate(root, ep, SEND | TRANSFER | DUP, band, SET_TAG) {
            *c = k
                .sys_process_grant(root, h, tagged, SEND | TRANSFER | DUP)
                .unwrap_or(0);
            k.sys_handle_close(root, tagged).unwrap();
        }
    }
    k.sys_process_start(root, 0, h).unwrap();
    let p = k.process_of(root, h).unwrap();
    Some(Party {
        p,
        h,
        eps: granted,
        clients,
        born: [0; 2],
    })
}

/// Un fil de plus (avec tampon) pour `party`, prêt ; rien s'il meurt, en a
/// déjà quatre, ou si la racine ne peut plus payer.
fn exchange_thread(k: &mut Kernel<TestMachine>, root: &ProcessRef, party: &Party) {
    if k.state(party.p.0) >= PROCESS_DYING || k.r(party.p.0 + P_THREADS) >= 4 {
        return;
    }
    let target = if party.h == 0 { ME } else { party.h };
    let Ok(m) = k.sys_memory_create(root, 1, 0, 0) else {
        return;
    };
    let s = basalte_abi::ThreadSpec {
        handles: m,
        ..spec(VA, VA + 16 * PAGE)
    };
    if let Ok((th, t)) = k.sys_thread_create(root, target, &s, 64) {
        k.sys_handle_close(root, th).unwrap();
        // Un fil sur quatre n'accepte aucune poignée (M3) : les messages
        // qui lui en portent échouent chez leur émetteur.
        let n = if k.r(party.p.0 + P_THREADS) % 4 == 3 {
            0
        } else {
            4
        };
        accept(k, k.r(t.0 + T_MSG_FRAME), n);
        k.thread_ready(0, t);
    }
    k.sys_handle_close(root, m).unwrap();
}

/// Conduite d'une séquence d'échanges : `eager`, le fil qui se met en
/// attente est aussitôt remplacé, comme par `run_next` (passage direct si
/// `fast` le permet, sinon battement présent servi puis élection) ; le
/// temps passe parfois sans que son battement soit servi (interruption pas
/// encore prise), les enfants ont un budget et le fil courant est compté
/// avant chaque appel. Sinon l'élection est un pas tiré au hasard.
#[derive(Clone, Copy)]
pub(super) struct Mode {
    pub(super) eager: bool,
    pub(super) fast: bool,
}

impl Mode {
    const LAZY: Self = Self {
        eager: false,
        fast: false,
    };
}

/// Prend ce qu'a reçu le fil `t` (cadre ou valeurs rendues) : l'identité
/// de l'appelant en `mr0` et dans ses octets ; chaque poignée annoncée par
/// `info` installée (une poignée refusée fait échouer l'appel, elle n'est
/// jamais perdue en route : I2, M3).
fn took(k: &Kernel<TestMachine>, t: u64, id: u64, info: u64, holds: &mut BTreeMap<u64, u64>) {
    assert_eq!(k.r(k.r(t + T_MSG_FRAME)), id, "octets de l'appelant");
    let count = basalte_msg::Info::parse(info).map_or(0, |i| i.handles);
    if k.state(k.r(t + T_PROCESS)) < PROCESS_DYING {
        let got = installed(k, k.r(t + T_MSG_FRAME));
        assert!(
            got[..count].iter().all(|&h| h != 0),
            "poignée perdue en route : {got:?}"
        );
    }
    let held = k.r(t + T_REPLY);
    // L'appelant a pu mourir depuis la livraison.
    assert!(held == id || held == 0, "appel tenu {held:#x} ≠ {id:#x}");
    holds.insert(t, id);
}

/// Le fil `t` vient d'être élu (ou désigné) : son résultat d'attente lu et
/// vérifié selon son rôle.
fn elected(
    k: &mut Kernel<TestMachine>,
    t: &ThreadRef,
    roles: &mut BTreeMap<u64, Role>,
    holds: &mut BTreeMap<u64, u64>,
    seen: &mut Seen,
) {
    let result = k.thread_take_result(t);
    match (roles.remove(&t.0), result) {
        (Some(Role::Calling), Some((0, _))) => {
            assert_eq!(k.r(t.0 + T_FRAME + FRAME_RDX), t.0, "réponse égarée");
            seen.replies += 1;
        }
        (Some(Role::Receiving), Some((0, _)))
            if k.r(t.0 + T_FRAME + FRAME_RSI) == basalte_msg::NOTIFICATION_INFO =>
        {
            seen.notified += 1;
        }
        (Some(Role::Receiving), Some((0, _))) => {
            let id = k.r(t.0 + T_FRAME + FRAME_RDX);
            // Livré à l'appel (contrôlé là), pas à l'élection.
            took(k, t.0, id, k.r(t.0 + T_FRAME + FRAME_RSI), holds);
        }
        (_, Some((code, _))) if code == Error::PeerClosed.code() => seen.peer_closed += 1,
        (Some(Role::Calling), Some((code, _))) if code == Error::TimedOut.code() => {
            seen.call_timeouts += 1;
        }
        (_, Some((code, _))) if code == Error::TimedOut.code() => seen.timed_out += 1,
        (Some(Role::Calling), Some((code, _))) if code == Error::InvalidHandle.code() => {
            seen.dismissed += 1;
            seen.ledger.dismissed(k, t.0);
        }
        (_, Some((code, _))) if code == Error::InvalidHandle.code() => seen.dismissed += 1,
        (_, Some((code, _))) if code == Error::AccessDenied.code() => seen.refused_handles += 1,
        (_, Some((code, _))) if code == Error::Busy.code() => seen.ledger.busy += 1,
        _ => {}
    }
}

/// Le fil courant vient de se mettre en attente : en mode `eager`, le
/// suivant tout de suite, comme le répartiteur (désigné, sinon élu).
fn elect_now(
    k: &mut Kernel<TestMachine>,
    mode: Mode,
    tick: u64,
    roles: &mut BTreeMap<u64, Role>,
    holds: &mut BTreeMap<u64, u64>,
    seen: &mut Seen,
) -> Option<ThreadRef> {
    if !mode.eager {
        return None;
    }
    let next = match k.thread_direct(0) {
        Some(t) => {
            seen.direct_switches += 1;
            Some(t)
        }
        // Le vrai chemin lent : `run_next` sert le battement présent, puis
        // élit.
        None => {
            k.served_at_tick(0, tick);
            k.thread_pick(0)
        }
    };
    if let Some(t) = &next {
        elected(k, t, roles, holds, seen);
    }
    next
}

/// Listes d'un cœur, par cœur.
type PerCpu = [u64; CPUS];

/// État du noyau comparé par le test différentiel : mémoire simulée,
/// files d'exécution, roues, horloges, listes du démontage, fil courant.
/// Comparé par `==` : sous Miri, une empreinte mot à mot de la mémoire et
/// l'écriture en texte des deux roues (256 cases chacune) coûtaient à
/// chaque pas plus que le pas lui-même. Les deux modes avancent ensemble,
/// un état à la fois (jamais toute la trace en mémoire).
#[derive(PartialEq)]
struct State {
    memory: basalte_slab::sim::Snapshot,
    queues: ([u64; basalte_sched::BANDS], [u64; basalte_sched::BANDS]),
    wheels: (
        basalte_sched::Wheel,
        basalte_sched::Fine,
        basalte_sched::Wheel,
    ),
    ticks: u64,
    revoking: (u64, u64, u8, u64),
    closing: (u64, u64, PerCpu),
    outstanding: u64,
    current: Option<u64>,
    events: usize,
}

/// [`State`] de `k`, `current` étant le fil courant.
fn state(k: &Kernel<TestMachine>, current: Option<&ThreadRef>) -> State {
    State {
        memory: k.machine.sim.snapshot(),
        queues: k.queues[0].parts(),
        wheels: (k.wheel.clone(), k.fine.clone(), k.group_wheel.clone()),
        ticks: k.ticks,
        revoking: (k.revoking, k.revoking_tail, k.reap_turn, k.reap_steps),
        closing: (k.closing, k.closing_tail, k.late_set_asides),
        outstanding: k.outstanding(),
        current: current.map(|t| t.0),
        events: k.machine.events.len(),
    }
}

/// Une séquence aléatoire d'échanges (graine `seed`, `steps` pas) entre la
/// racine et trois enfants autour de deux `Endpoint` : élections, `call`
/// (avec ou sans poignée), `receive` sans attendre, sans ou avec échéance,
/// `reply`, `reply_receive`, battements, cession, fin de fil ou de
/// processus, `process_kill` (démontage parfois servi aussitôt, sans
/// battement), poignées fermées, destruction d'une
/// `Endpoint` remplacée par une neuve, `RECEIVE` cédé par la racine (les
/// enfants, seuls détenteurs, congédient en fermant ou en mourant),
/// nouveaux fils, enfants remplacés.
/// Chaque appelant envoie son identité (adresse de son fil) en `mr0` et
/// dans ses octets ; chaque serveur la renvoie en `mr0` de sa réponse :
/// une réponse reçue par un autre fil que son appelant est vue. Invariants
/// après chaque pas, puis tout est défait. `sink` reçoit l'état après
/// chaque pas (test différentiel) ; sans lui, l'état n'est pas photographié
/// (sous Miri, la photographie de chaque pas coûtait deux tiers du test).
fn exchange(seed: u64, steps: usize, mode: Mode, mut sink: Option<&mut dyn FnMut(State)>) -> Seen {
    let mut k = kernel(4096);
    k.set_fast_path(mode.fast);
    let root = k.root();
    let mut rng = Rng(seed);
    let mut seen = Seen::default();
    let mut eps = [0u64; 2];
    let mut objs = Vec::new();
    for e in &mut eps {
        let (h, obj) = endpoint(&mut k, &root);
        k.hold(obj);
        objs.push(obj);
        *e = h;
        pad(&mut k, &root, h);
    }
    let mut parties = Vec::from([Party {
        p: k.root(),
        h: 0,
        eps,
        clients: [0; 2],
        born: [0; 2],
    }]);
    // Une notification liée à la première `Endpoint` (signalée par la
    // racine), une autre à la seconde, signalée par un vecteur dont la
    // porte est jouée ici (`gate_fire`, `gate_ack`) comme par le
    // gestionnaire et `interrupt_ack`.
    let mut notif = k.sys_notification_create(&root).unwrap();
    k.sys_notification_bind(&root, notif, eps[0]).unwrap();
    let irq_notif = k.sys_notification_create(&root).unwrap();
    k.sys_notification_bind(&root, irq_notif, eps[1]).unwrap();
    k.install_interrupt_root(33, 35, 0).unwrap();
    let irq = k
        .sys_interrupt_create(&root, u64::from(basalte_abi::INIT_INTERRUPT_ROOT), 0)
        .unwrap();
    let vector = k.sys_interrupt_bind(&root, irq, irq_notif, 2).unwrap();
    let mut gate = basalte_msg::GATE_ARMED;
    let mut children = [1, 2, 3];
    for band in 1..=3 {
        let c = exchange_child(&mut k, &root, eps, band, mode.eager).unwrap();
        parties.push(c);
    }
    for party in &parties {
        for _ in 0..2 {
            exchange_thread(&mut k, &root, party);
        }
    }
    let party_of = |k: &Kernel<TestMachine>, parties: &[Party], t: u64| {
        let p = k.r(t + T_PROCESS);
        parties.iter().position(|a| a.p.0 == p).unwrap()
    };
    // Rôle de chaque fil engagé, et identité de l'appel que tient chaque
    // serveur (lue dans ce qu'il a reçu).
    let mut roles: BTreeMap<u64, Role> = BTreeMap::new();
    let mut holds: BTreeMap<u64, u64> = BTreeMap::new();
    let mut current: Option<ThreadRef> = None;
    let mut tick = 0;
    for step in 0..steps {
        seen.ledger.now = step as u64 + 1;
        let r = rng.next();
        let pick = (r >> 8) as usize;
        let closing_before = k.closing_tail;
        match r % 36 {
            0..=5 => {
                if current.is_none() {
                    // Élection : en mode `eager`, celle de `run_next`.
                    if mode.eager {
                        k.served_at_tick(0, tick);
                    }
                    current = k.thread_pick(0);
                    if let Some(t) = &current {
                        elected(&mut k, t, &mut roles, &mut holds, &mut seen);
                    }
                }
            }
            6..=9 => {
                if let Some(t) = current.take() {
                    let a = &parties[party_of(&k, &parties, t.0)];
                    let frame = k.r(t.0 + T_MSG_FRAME);
                    k.w(frame, t.0);
                    let (mut n, mut sent) = (0, 0);
                    if pick & 3 == 0
                        && let Ok(h) = k.sys_notification_create(&a.p)
                    {
                        put_handles(&mut k, frame, &[h], &[0]);
                        (n, sent) = (1, h);
                    } else if pick & 3 == 1
                        && let Ok(h) = k.sys_handle_duplicate(
                            &a.p,
                            a.eps[(pick >> 3) & 1],
                            SEND | TRANSFER,
                            0,
                            0,
                        )
                    {
                        // Une poignée d'`Endpoint` transférée (M4).
                        put_handles(&mut k, frame, &[h], &[0]);
                        (n, sent) = (1, h);
                        seen.endpoint_sends += 1;
                    } else if pick & 3 == 2
                        && a.clients[(pick >> 3) & 1] != 0
                        && k.lookup(&a.p, a.clients[(pick >> 3) & 1]).is_ok()
                    {
                        // La poignée de client étiquetée elle-même,
                        // transférée : refusée pendant une révocation qui la
                        // vise (I2).
                        let h = a.clients[(pick >> 3) & 1];
                        put_handles(&mut k, frame, &[h], &[0]);
                        (n, sent) = (1, h);
                        seen.ledger.moved += 1;
                    } else if pick & 3 == 3
                        && let Ok(h) = k.sys_handle_duplicate(
                            &a.p,
                            a.eps[(pick >> 3) & 1],
                            SEND | RECEIVE | TRANSFER,
                            0,
                            0,
                        )
                    {
                        // Poignée de la racine (seule à porter `DUP`) avec
                        // `RECEIVE`, hors d'atteinte d'une révocation,
                        // transférée réduite à `SEND` : visée une fois
                        // réduite par une révocation du filtre nul (I2,
                        // « même réduite par son masque »).
                        put_handles(&mut k, frame, &[h], &[SEND as u16]);
                        (n, sent) = (1, h);
                        seen.ledger.moved += 1;
                    }
                    let mut ep = a.eps[(pick >> 2) & 1];
                    // Par la poignée de client étiquetée, parfois : la
                    // révocation de la racine la vise (M4).
                    let client = a.clients[(pick >> 2) & 1];
                    let mut tagged = None;
                    if pick & 64 != 0
                        && client != 0
                        && let Ok(cap) = k.lookup(&a.p, client)
                    {
                        ep = client;
                        tagged = Some((cap.object, cap.tag, a.born[(pick >> 2) & 1]));
                        seen.tagged_calls += 1;
                    }
                    // Conduite du répartiteur : l'appel va de préférence où
                    // un receveur attend (passages directs plus fréquents).
                    let waiting = |k: &Kernel<TestMachine>, ep| {
                        k.lookup(&a.p, ep)
                            .is_ok_and(|cap| k.r(cap.object + E_RECEIVING) != 0)
                    };
                    let other = a.eps[((pick >> 2) & 1) ^ 1];
                    if mode.eager && !waiting(&k, ep) && waiting(&k, other) {
                        ep = other;
                    }
                    let queued = k
                        .lookup(&a.p, ep)
                        .is_ok_and(|cap| k.r(cap.object + E_RECEIVING) == 0);
                    if mode.eager {
                        // Temps du fil courant jusqu'à l'appel, puis
                        // battement présent lu par le répartiteur.
                        k.thread_charge(&t, 0, (pick as u64 >> 5) % 4 * MS);
                        k.present_at_tick(0, tick);
                        seen.unserved_at_call += u64::from(!k.tick_quiet(0));
                    }
                    // Un appel sur trois à échéance (0.30.0), d'un à quatre
                    // battements : en file ou en attente de la réponse.
                    let timed = (pick >> 7).is_multiple_of(3);
                    let call_info = if timed {
                        let frame = k.r(t.0 + T_MSG_FRAME);
                        let at = tick + 1 + (pick >> 9) as u64 % 4;
                        k.w(frame + BUFFER_DEADLINE, at * basalte_sched::TICK_NS);
                        info(8, n) | INFO_DEADLINE
                    } else {
                        info(8, n)
                    };
                    match k.sys_call(&a.p, 0, &t, ep, msg(call_info, t.0)) {
                        Ok(b) => {
                            seen.timed_calls += u64::from(timed);
                            match tagged.filter(|_| ep == client) {
                                Some(call) => seen.ledger.calls.insert(t.0, call),
                                None => seen.ledger.calls.remove(&t.0),
                            };
                            if ep == client && n == 0 {
                                seen.ledger.bare.insert(t.0, client);
                            } else {
                                seen.ledger.bare.remove(&t.0);
                            }
                            if !queued {
                                // Livré à un receveur qui attendait.
                                seen.ledger.delivered(t.0);
                            }
                            if queued {
                                seen.queued_calls += 1;
                            } else {
                                seen.delivered_at_call += 1;
                                seen.moved_handles += n;
                            }
                            roles.insert(t.0, Role::Calling);
                            k.thread_block(0, t, b);
                            current =
                                elect_now(&mut k, mode, tick, &mut roles, &mut holds, &mut seen);
                            // Un autre fil ferme la poignée à envoyer : la
                            // réception de cet appel échouera.
                            if queued && n == 1 && pick & 16 != 0 {
                                k.sys_handle_close(&a.p, sent).unwrap();
                            }
                        }
                        Err(e) => {
                            if e == Error::PeerClosed {
                                seen.refused_calls += 1;
                            }
                            if e == Error::AccessDenied {
                                seen.refused_handles += 1;
                            }
                            if e == Error::Busy {
                                seen.ledger.busy += 1;
                            }
                            current = Some(t);
                        }
                    }
                }
            }
            10..=15 => {
                if let Some(t) = current.take() {
                    let a = &parties[party_of(&k, &parties, t.0)];
                    let ep = a.eps[(pick >> 2) & 1];
                    let deadline = match pick % 3 {
                        0 => 0,
                        1 => NO_DEADLINE,
                        _ => (tick + 1 + (pick >> 4) as u64 % 4) * basalte_sched::TICK_NS,
                    };
                    let reply = r % 32 >= 14 && holds.contains_key(&t.0);
                    let got = if reply {
                        let id = holds.remove(&t.0).unwrap();
                        let frame = k.r(t.0 + T_MSG_FRAME);
                        k.w(frame + BUFFER_DEADLINE, deadline);
                        let held = k.r(t.0 + T_REPLY) != 0;
                        if mode.eager {
                            k.thread_charge(&t, 0, (pick as u64 >> 5) % 4 * MS);
                            k.present_at_tick(0, tick);
                            seen.unserved_at_call += u64::from(!k.tick_quiet(0));
                        }
                        let res = k.sys_reply_receive(
                            &a.p,
                            0,
                            &t,
                            ep,
                            msg(info(0, 0) | INFO_DEADLINE, id),
                        );
                        if held && res.is_ok() {
                            // Réponse donnée (elle précède la réception).
                            seen.ledger.replied(id);
                        }
                        res
                    } else {
                        k.sys_receive(&a.p, 0, &t, ep, deadline)
                    };
                    match got {
                        Ok(Received::Message { message, .. }) => {
                            seen.received_at_once += 1;
                            seen.ledger.delivered(message.words[0]);
                            took(&k, t.0, message.words[0], message.info, &mut holds);
                            current = Some(t);
                        }
                        Ok(Received::Block(b)) => {
                            seen.blocked_receives += 1;
                            holds.remove(&t.0);
                            roles.insert(t.0, Role::Receiving);
                            k.thread_block(0, t, b);
                            current =
                                elect_now(&mut k, mode, tick, &mut roles, &mut holds, &mut seen);
                        }
                        Ok(Received::Again) => {
                            seen.retried += 1;
                            current = Some(t);
                        }
                        Ok(Received::Notification(_)) => {
                            seen.notified += 1;
                            current = Some(t);
                        }
                        Err(_) => current = Some(t),
                    }
                }
            }
            16 | 17 => {
                if let Some(t) = &current
                    && let Some(&id) = holds.get(&t.0)
                {
                    let a = &parties[party_of(&k, &parties, t.0)];
                    if k.sys_reply(&a.p, 0, t, msg(info(0, 0), id)).is_ok() {
                        seen.ledger.replied(id);
                        holds.remove(&t.0);
                    }
                }
            }
            18..=20 => {
                tick += 1 + (pick % 3) as u64;
                // Conduite du répartiteur : parfois le temps passe sans que
                // son battement soit servi, la prochaine élection le sert.
                if !(mode.eager && pick & 4 != 0) {
                    seen.reaped_from_wheel += reaped_from_wheel(&mut k, tick, |k| {
                        k.served_at_tick(0, tick);
                    });
                }
            }
            21 => {
                if let Some(t) = current.take() {
                    k.thread_ready(0, t);
                }
            }
            22 => {
                if let Some(t) = current.take() {
                    holds.remove(&t.0);
                    if pick.is_multiple_of(2) || party_of(&k, &parties, t.0) == 0 {
                        k.thread_finished(t);
                    } else {
                        seen.deaths_in_exchange += u64::from(engaged(&k, t.0));
                        k.thread_process_ends(&t, End::Exited(0));
                        k.thread_finished(t);
                    }
                }
            }
            23 | 24 => {
                let i = children[pick % 3];
                let p = parties[i].p.0;
                let alive = k.state(p) < PROCESS_DYING;
                if alive && k.sys_process_kill(&root, parties[i].h).is_ok() {
                    seen.deaths_in_exchange += u64::from(engaged(&k, p));
                    // Parfois démonté aussitôt, sans battement : ses
                    // receveurs à échéance sortent de la roue par leur mort,
                    // jamais par l'échéance (le démontage par battements est
                    // trop lent pour les atteindre avant elle).
                    // (En mode `eager`, plus souvent : un démontage en
                    // cours interdit le passage direct.)
                    if pick & 8 != 0 || (mode.eager && pick & 0x60 != 0) {
                        seen.reaped_from_wheel += reaped_from_wheel(&mut k, tick, settle);
                    }
                }
            }
            25 => {
                let a = &parties[children[pick % 3]];
                let _ = k.sys_handle_close(&a.p, a.eps[(pick >> 2) & 1]);
            }
            26 => {
                // Une `Endpoint` détruite, remplacée par une neuve chez la
                // racine (les enfants gardent des poignées mortes).
                let slot = (pick >> 2) & 1;
                if pick.is_multiple_of(8) {
                    k.sys_object_destroy(&root, eps[slot]).unwrap();
                    let (h, obj) = endpoint(&mut k, &root);
                    k.hold(obj);
                    objs.push(obj);
                    eps[slot] = h;
                    pad(&mut k, &root, h);
                    parties[0].eps = eps;
                    // Une notification neuve liée à la neuve (l'ancienne
                    // reste liée à la morte, que les tests tiennent) ; le
                    // vecteur, lui, signale toujours l'ancienne seconde.
                    if slot == 0 {
                        k.sys_handle_close(&root, notif).unwrap();
                        notif = k.sys_notification_create(&root).unwrap();
                        k.sys_notification_bind(&root, notif, h).unwrap();
                    }
                } else if pick % 16 == 4 {
                    // La racine cède `RECEIVE` (elle garde de quoi détruire
                    // et transmettre) : les enfants en restent les seuls
                    // détenteurs, leur fermeture ou leur mort congédie les
                    // appelants en file (`PeerClosed` (b)).
                    let all = SEND | MANAGE | DUP | TRANSFER;
                    if let Ok(h) = k.sys_handle_duplicate(&root, eps[slot], all, 0, 0) {
                        k.sys_handle_close(&root, eps[slot]).unwrap();
                        eps[slot] = h;
                        parties[0].eps = eps;
                    }
                }
            }
            32 | 33 if pick & 128 != 0 => {
                // Un enfant refait sa poignée de client (duplication, qui
                // garde l'étiquette) : refusée pendant une révocation qui
                // la vise (I2).
                let i = children[pick % 3];
                let slot = (pick >> 2) & 1;
                let a = &parties[i];
                let old = a.clients[slot];
                if old != 0
                    && k.state(a.p.0) < PROCESS_DYING
                    && let Ok(h) = k
                        .sys_handle_duplicate(&a.p, old, SEND | TRANSFER | DUP, 0, 0)
                        .inspect_err(|&e| seen.ledger.busy += u64::from(e == Error::Busy))
                {
                    let _ = k.sys_handle_close(&a.p, old);
                    parties[i].clients[slot] = h;
                    parties[i].born[slot] = seen.ledger.now;
                    seen.ledger.moved += 1;
                }
            }
            32 | 33 => {
                // Révocation par étiquette d'un pas, reprise aux tirages
                // suivants (M4) : filtre des deux bits bas de l'étiquette,
                // valeur 1 à 3 (une bande), ou, une fois sur quatre, 0 : il
                // vise aussi les poignées `SEND` seules sans étiquette
                // (bourrage, `SEND` cédé aux enfants, poignées réduites en
                // route).
                let slot = (pick >> 2) & 1;
                let value = if pick % 4 == 1 {
                    0
                } else {
                    1 + (pick >> 4) as u64 % 3
                };
                if let Ok(obj) = k.lookup(&root, eps[slot]).map(|cap| cap.object) {
                    let before = Ledger::active(&k, obj);
                    let now = seen.ledger.now;
                    let res = k.sys_endpoint_revoke(&root, eps[slot], 3, value);
                    // Jamais `Busy` : une révocation en cours, d'un autre
                    // filtre, est avancée d'un pas (M2).
                    assert_ne!(res, Err(Error::Busy), "révocation refusée");
                    if let Ok((cut, more)) = res {
                        seen.revoked += cut;
                        let after = Ledger::active(&k, obj);
                        let ledger = &mut seen.ledger;
                        if let Some(v) = after {
                            ledger.started.push((obj, v, now));
                        }
                        if let Some(v) = before.filter(|&v| after != Some(v)) {
                            ledger.ended(&k, obj, v);
                        }
                        if !more {
                            ledger.started.push((obj, value, now));
                            ledger.ended(&k, obj, value);
                        }
                    }
                }
            }
            34 => {
                if k.sys_notify(&root, 0, notif, 1 << (pick % 4)).is_ok() {
                    seen.notifies += 1;
                }
            }
            35 => {
                // Interruption reçue (porte jouée comme par le
                // gestionnaire), ou acquittée par son pilote.
                let signal = if pick.is_multiple_of(2) {
                    let (next, signal) = basalte_msg::gate_fire(gate);
                    gate = next;
                    signal
                } else if k.sys_interrupt_ack(&root, irq) == Ok(vector) {
                    let (next, signal) = basalte_msg::gate_ack(gate);
                    gate = next;
                    signal
                } else {
                    false
                };
                if signal {
                    k.interrupt_fired(0, vector);
                    seen.interrupts += 1;
                }
            }
            27..=29 => {
                let i = if pick.is_multiple_of(4) {
                    0
                } else {
                    children[pick % 3]
                };
                exchange_thread(&mut k, &root, &parties[i]);
            }
            _ => {
                let slot = pick % 3;
                let old = children[slot];
                if k.state(parties[old].p.0) >= PROCESS_DYING && parties[old].h != 0 {
                    k.sys_handle_close(&root, parties[old].h).unwrap();
                    parties[old].h = 0;
                }
                if parties[old].h == 0
                    && let Some(mut c) =
                        exchange_child(&mut k, &root, eps, 1 + slot as u64, mode.eager)
                {
                    c.born = [seen.ledger.now; 2];
                    parties.push(c);
                    children[slot] = parties.len() - 1;
                    let i = children[slot];
                    for _ in 0..2 {
                        exchange_thread(&mut k, &root, &parties[i]);
                    }
                }
            }
        }
        if current.as_ref().is_some_and(|t| k.thread_must_end(t)) {
            let t = current.take().unwrap();
            holds.remove(&t.0);
            k.thread_finished(t);
        }
        if k.closing_tail != 0 && k.closing_tail != closing_before {
            seen.closed_queues += 1;
        }
        exchange_invariants(&k, &objs, &parties);
        assert_eq!(k.finish_refusals(), 0, "fil fini deux fois");
        assert_eq!(k.direct[0], 0, "passage direct non suivi");
        if let Some(sink) = sink.as_mut() {
            sink(state(&k, current.as_ref()));
        }
    }
    // Défait : enfants tués, `Endpoint` détruites (attentes congédiées),
    // fils finis.
    if let Some(t) = current.take() {
        k.thread_finished(t);
    }
    for &i in &children {
        let _ = k.sys_process_kill(&root, parties[i].h);
    }
    for e in eps {
        k.sys_object_destroy(&root, e).unwrap();
    }
    for h in [irq, notif, irq_notif] {
        k.sys_handle_close(&root, h).unwrap();
    }
    for _ in 0..64 {
        tick += 1;
        k.served_at_tick(0, tick);
        while let Some(t) = k.thread_pick(0) {
            k.thread_finished(t);
        }
    }
    exchange_invariants(&k, &objs, &parties);
    for a in parties.drain(1..) {
        if a.h != 0 {
            k.sys_handle_close(&root, a.h).unwrap();
        }
        k.put(a.p);
    }
    let first = parties.pop().unwrap();
    k.put(first.p);
    for obj in objs {
        k.release(obj);
    }
    settle(&mut k);
    check(&k, &[&root]);
    if let Some(sink) = sink.as_mut() {
        sink(state(&k, None));
    }
    k.put(root);
    seen
}

/// Entrelacements aléatoires des messages : sur l'hôte, 96 graines de
/// 2 000 pas ; sous Miri, deux séquences de 1 200 pas choisies sur
/// l'hôte (depuis 0.30.0 : l'ancienne gardée comme cas de régression).
/// Chaque issue d'un échange au moins six fois (sous Miri, les rares au
/// moins une fois). Depuis 0.6.5 (relecture finale, M4), la séquence mêle
/// aussi des révocations par étiquette d'un pas (poignées de client
/// étiquetées des enfants, appels faits par elles), des notifications
/// liées aux deux `Endpoint` (signalées par la racine, ou par un vecteur
/// dont la porte est jouée comme par le gestionnaire et `interrupt_ack`)
/// et des poignées d'`Endpoint` transférées.
#[test]
fn random_exchanges_keep_queues_reply_slots_and_the_wheel_consistent() {
    let (seeds, steps): (Vec<u64>, usize) = if cfg!(miri) {
        (
            Vec::from([EXCHANGE_MIRI_SEED, EXCHANGE_MIRI_SEED_0_6_18]),
            1200,
        )
    } else {
        ((1..=96).collect(), 2000)
    };
    let mut all = Seen::default();
    for &seed in &seeds {
        let seed = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        all.add(&exchange(seed, steps, Mode::LAZY, None));
    }
    std::eprintln!("échanges : {all:?}");
    for (what, count) in [
        ("livraisons à l'appel", all.delivered_at_call),
        ("appels en file", all.queued_calls),
        ("réceptions immédiates", all.received_at_once),
        ("réceptions en attente", all.blocked_receives),
        ("réponses reçues", all.replies),
        ("poignées déplacées", all.moved_handles),
        ("PeerClosed", all.peer_closed),
        ("échéances", all.timed_out),
        ("appels à échéance", all.timed_calls),
        ("appels sortis à l'échéance", all.call_timeouts),
        ("congés par destruction", all.dismissed),
        ("réceptions refaites", all.retried),
        ("morts pendant un échange", all.deaths_in_exchange),
        (
            "receveurs à échéance sortis de la roue par leur mort",
            all.reaped_from_wheel,
        ),
        (
            "files congédiées (dernier RECEIVE fermé)",
            all.closed_queues,
        ),
        ("appels refusés sans receveur", all.refused_calls),
        ("poignées refusées par le receveur", all.refused_handles),
        ("coupés par révocation", all.revoked),
        ("appels par une poignée étiquetée", all.tagged_calls),
        ("poignées d'Endpoint envoyées", all.endpoint_sends),
        ("notifications reçues", all.notified),
        ("interruptions livrées", all.interrupts),
        (
            "appels étiquetés contrôlés après révocation",
            all.ledger.checked,
        ),
        ("poignées étiquetées refaites ou envoyées", all.ledger.moved),
        ("fins de révocation vérifiées", all.ledger.ends),
        ("appels refusés pendant une révocation", all.ledger.busy),
    ] {
        // Sous Miri, les issues rares au moins une fois.
        let rare = [
            "poignées déplacées",
            "receveurs",
            "files congédiées",
            "réceptions refaites",
            "poignées refusées",
            "congés par destruction",
            "coupés par révocation",
            "appels par une poignée étiquetée",
            "poignées d'Endpoint",
            "notifications reçues",
            "interruptions livrées",
            "appels étiquetés contrôlés",
            "poignées étiquetées",
            "fins de révocation",
            "appels refusés pendant",
            "appels sortis à l'échéance",
        ];
        let least = if cfg!(miri) && rare.iter().any(|r| what.starts_with(r)) {
            1
        } else {
            6
        };
        assert!(count >= least, "{what} : {count}");
    }
}

/// Graine de la séquence exécutée sous Miri (choisie sur l'hôte parmi les
/// graines 1 à 120 000 par `pick_miri_seeds`, celle qui tient le plus de
/// critères : chaque issue commune au moins six fois en 1 200 pas, sauf
/// les poignées déplacées (2) ; les rares au moins une fois : sortie de la
/// roue par la mort, files congédiées, réceptions refaites, poignées
/// refusées par le receveur (0.6.4), et celles de M4 (0.6.5) : coupés par
/// révocation, appels étiquetés, poignées d'`Endpoint` envoyées,
/// notifications reçues, interruptions livrées, appels étiquetés
/// contrôlés, poignées étiquetées refaites ou envoyées, fins de révocation
/// vérifiées, appels refusés pendant une révocation). Aucune graine ne les
/// tient toutes.
// Rechoisie en 0.6.18, comme celle du test différentiel en 0.6.16 : depuis
// 0.6.14 (mot d'acceptation valable pour un seul message) la graine
// d'avant (1064) ne portait plus que cinq livraisons à l'appel sur les six
// exigées. 14014 tenait les vingt-quatre critères.
// Rechoisie en 0.30.0 : les appels à échéance changent les séquences, et
// 14014 ne portait plus que cinq PeerClosed. Deux critères de plus, les
// appels à échéance (communs) et ceux sortis par elle (rares) ; aucune
// graine sous 24 000 ne tenait les vingt-six, d'où la recherche jusqu'à
// 120 000. 66263 les tient tous.
const EXCHANGE_MIRI_SEED: u64 = 66263;

/// Graine de 0.6.18 à 0.29.0, gardée sous Miri comme cas de régression
/// (0.30.0) : ses invariants tiennent toujours (files, emplacements de
/// réponse, roue, révocations) ; seul son compte de `PeerClosed` est
/// passé de 7 à 5, sous les six exigés, parce que quatre de ses appels
/// sont désormais à échéance et sortent avec `TimedOut` avant que la mort
/// ou la fermeture du serveur ne les congédie. Les comptes sont exigés sur
/// la somme des deux séquences.
const EXCHANGE_MIRI_SEED_0_6_18: u64 = 14014;

/// Chemin rapide équivalent au chemin lent (tâche 3, relecture M1 à M3) :
/// les mêmes séquences aléatoires, le fil qui attend remplacé aussitôt
/// comme par `run_next` (sert le battement présent, puis élit), enfants à
/// budget serré comptés avant chaque appel, battements parfois laissés à
/// servir, jouées sans puis avec passage direct en même temps (deux fils,
/// un état en vol : la trace n'est jamais gardée), donnent après chaque
/// pas le même état (mémoire, files, roues, horloges, fil courant) et les
/// mêmes issues ; le passage direct a servi souvent, y compris refusé pour
/// un battement à servir. Sur l'hôte, DIFF_SEEDS graines de 2 000 pas ;
/// sous Miri, une séquence de DIFF_MIRI_STEPS pas.
#[test]
fn the_fast_path_leaves_every_state_as_the_slow_path_does() {
    let (seeds, steps): (Vec<u64>, usize) = if cfg!(miri) {
        (Vec::from([DIFF_MIRI_SEED]), DIFF_MIRI_STEPS)
    } else {
        ((1..=DIFF_SEEDS).collect(), 2000)
    };
    let (mut direct, mut unserved) = (0, 0);
    for &seed in &seeds {
        let seed = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mode = |fast| Mode { eager: true, fast };
        let (tx, rx) = std::sync::mpsc::sync_channel::<State>(1);
        let slow = std::thread::spawn(move || {
            exchange(seed, steps, mode(false), Some(&mut |s| tx.send(s).unwrap()))
        });
        let mut step = 0;
        let fast = exchange(
            seed,
            steps,
            mode(true),
            Some(&mut |s| {
                let other = rx.recv().expect("chemin lent plus court");
                assert!(
                    other == s,
                    "graine {seed:#x} : états différents au pas {step}"
                );
                step += 1;
            }),
        );
        let slow = slow.join().unwrap();
        assert!(rx.recv().is_err(), "chemin lent plus long");
        assert_eq!(slow.direct_switches, 0);
        assert_eq!(
            std::format!("{slow:?}"),
            std::format!(
                "{:?}",
                Seen {
                    direct_switches: 0,
                    ..fast
                }
            )
        );
        direct += fast.direct_switches;
        unserved += fast.unserved_at_call;
    }
    std::eprintln!("passages directs : {direct}, appels à battement non servi : {unserved}");
    let (least, least_unserved) = if cfg!(miri) {
        (DIFF_MIRI_DIRECT, 1)
    } else {
        // 1 150 en 0.6.4 (M3 : un fil sur quatre refuse les poignées) ;
        // depuis 0.6.5 (M4), les notifications liées et les interruptions
        // réveillent des receveurs qui auraient attendu un appel : deux
        // fois plus de graines, 900 exigés.
        (900, 100)
    };
    assert!(direct >= least, "passages directs : {direct}");
    assert!(
        unserved >= least_unserved,
        "battements non servis : {unserved}"
    );
}

/// Graines de l'hôte du test différentiel.
const DIFF_SEEDS: u64 = 128;
/// Séquence de Miri du test différentiel (choisie sur l'hôte), sa longueur
/// et le nombre de passages directs qu'elle porte au moins.
// Rechoisie en 0.6.16 : depuis 0.6.14 le mot d'acceptation ne vaut que
// pour un message, les transferts de poignées de la séquence sont plus
// souvent refusés et la graine d'avant (4746) ne portait plus que quatre
// passages directs. La meilleure des 6 000 graines en porte dix.
const DIFF_MIRI_SEED: u64 = 2655;
const DIFF_MIRI_STEPS: usize = 200;
const DIFF_MIRI_DIRECT: u64 = 10;

/// Choix des graines de Miri (lancé à la main sur l'hôte :
/// `cargo test -p basalte-cap --lib pick_miri_seeds -- --ignored
/// --nocapture`) : pour `random_exchanges_…`, les graines de 1 à 2 400
/// dont chaque issue atteint six en 1 200 pas, sauf les rares (une) ; pour
/// le test différentiel, les passages directs et battements non servis
/// de chaque graine en DIFF_MIRI_STEPS pas.
#[test]
#[ignore]
fn pick_miri_seeds() {
    let mut best: Option<(u64, u64)> = None;
    for seed in 1..=120_000u64 {
        let s = exchange(
            seed.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            1200,
            Mode::LAZY,
            None,
        );
        let common = [
            s.delivered_at_call,
            s.queued_calls,
            s.received_at_once,
            s.blocked_receives,
            s.replies,
            s.peer_closed,
            s.timed_out,
            s.dismissed,
            s.deaths_in_exchange,
            s.refused_calls,
            s.timed_calls,
        ];
        let rare = [
            s.call_timeouts,
            s.moved_handles,
            s.reaped_from_wheel,
            s.closed_queues,
            s.retried,
            s.refused_handles,
            s.revoked,
            s.tagged_calls,
            s.endpoint_sends,
            s.notified,
            s.interrupts,
            s.ledger.checked,
            s.ledger.moved,
            s.ledger.ends,
            s.ledger.busy,
        ];
        // Critères tenus : chaque issue commune à six, chaque rare à un.
        let held =
            common.iter().filter(|&&c| c >= 6).count() + rare.iter().filter(|&&c| c >= 1).count();
        if best.is_none_or(|(_, b)| held as u64 > b) {
            best = Some((seed, held as u64));
            std::eprintln!("échanges : graine {seed}, {held} critères, {common:?} {rare:?}");
        }
    }
    std::eprintln!("échanges : meilleure {best:?}");
    let mut best_diff: Option<(u64, u64)> = None;
    for seed in 1..=6000u64 {
        let fast = exchange(
            seed.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            DIFF_MIRI_STEPS,
            Mode {
                eager: true,
                fast: true,
            },
            None,
        );
        if fast.unserved_at_call >= 1 && best_diff.is_none_or(|(_, d)| fast.direct_switches > d) {
            best_diff = Some((seed, fast.direct_switches));
        }
    }
    std::eprintln!("différentiel : meilleure {best_diff:?}");
}

/// Audit 0.28.0, constat D1 : l'appel en file d'un processus tué (son
/// démontage pas encore arrivé à ses fils) n'est plus livré : ni son
/// message ni ses poignées n'atteignent le serveur ; l'appelant sort avec
/// `PeerClosed`, la réception est à refaire.
#[test]
fn audit_d1_a_queued_call_of_a_killed_process_is_not_delivered() {
    let mut k = kernel(1024);
    let p = pair(&mut k, 64);
    let (server, _) = buffered(&mut k, &p.root, ME);
    let (a, abuf) = buffered(&mut k, &p.root, p.child_h);
    let n = k.sys_notification_create(&p.child).unwrap();
    put_handles(&mut k, abuf, &[n], &[0]);
    call_blocks(&mut k, &p.child, a, p.child_ep, msg(info(0, 1), 5));
    k.sys_process_kill(&p.root, p.child_h).unwrap();
    let before = tables(&k, &[&p.root]);
    assert_eq!(
        k.sys_receive(&p.root, 0, &server, p.ep, 0),
        Ok(Received::Again)
    );
    assert_eq!(tables(&k, &[&p.root]), before, "rien reçu");
    assert_eq!(k.r(server.0 + T_REPLY), 0);
    // L'appelant a quitté la file ; son processus mourant le finit.
    assert_eq!(k.r(p.obj + E_CALLERS), 0);
    assert_eq!(
        k.sys_receive(&p.root, 0, &server, p.ep, 0),
        Err(Error::WouldBlock)
    );
    k.thread_finished(server);
    p.end(&mut k);
}

// ---- Échéance d'un appel (0.30.0, audit de l'assemblage) ----

/// `call` à échéance : `INFO_DEADLINE`, échéance absolue à l'octet 280 du
/// tampon de l'appelant.
fn timed_call(
    k: &mut Kernel<TestMachine>,
    p: &ProcessRef,
    t: ThreadRef,
    frame: u64,
    ep: u64,
    tick: u64,
) {
    k.w(frame + BUFFER_DEADLINE, tick * basalte_sched::TICK_NS);
    call_blocks(k, p, t, ep, msg(info(0, 0) | INFO_DEADLINE, 0));
}

/// Un appel à échéance resté en file (aucun receveur) sort à l'échéance
/// avec `TimedOut`, jamais avant ; il quitte la file : le serveur ne le
/// reçoit jamais, et l'`Endpoint` est relâchée.
#[test]
fn a_queued_call_times_out_at_its_deadline() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let (client, cbuf) = buffered(&mut k, &root, ME);
    let (server, _) = buffered(&mut k, &root, ME);
    let c = client.0;
    timed_call(&mut k, &root, client, cbuf, ep, 3);
    assert_eq!(k.queues_of(obj).callers.head, c);
    assert_eq!(k.r(c + T_DUE), 3 * FINE_PER_TICK);
    assert_eq!(wheel_threads(&k), [c]);
    k.served_at_tick(0, 2);
    assert!(k.thread_pick(0).is_none(), "jamais en avance");
    k.served_at_tick(0, 3);
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((Error::TimedOut.code(), 0)));
    assert_eq!(k.queues_of(obj).callers.head, 0, "sorti de la file");
    assert_eq!(k.r(obj + REFS), 0);
    assert!(wheel_threads(&k).is_empty());
    assert_eq!(
        k.sys_receive(&root, 0, &server, ep, 0).err(),
        Some(Error::WouldBlock),
        "l'appel échu n'est jamais livré"
    );
    for t in [client, server] {
        k.thread_finished(t);
    }
    k.sys_handle_close(&root, ep).unwrap();
    check(&k, &[&root]);
    k.put(root);
}

/// Un appel livré dont la réponse tarde sort à l'échéance avec
/// `TimedOut` ; le serveur n'en souffre pas : sa réponse tardive rend
/// `BadState` (comme pour un appelant mort), et il reçoit l'appel suivant
/// comme d'habitude.
#[test]
fn a_call_awaiting_its_reply_times_out_and_the_late_reply_is_refused() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, obj) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, cbuf) = buffered(&mut k, &root, ME);
    let (s, c) = (server.0, client.0);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    timed_call(&mut k, &root, client, cbuf, ep, 4);
    let (server, got) = pick_one(&mut k);
    assert_eq!(got.map(|r| r.0), Some(SUCCESS_CODE));
    assert_eq!(k.r(s + T_REPLY), c, "le serveur tient l'appel");
    assert_eq!(k.r(c + T_SERVER), s);
    assert_eq!(
        wheel_threads(&k),
        [c],
        "l'échéance court pendant la réponse"
    );
    k.served_at_tick(0, 4);
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((Error::TimedOut.code(), 0)));
    assert_eq!((k.r(s + T_REPLY), k.r(c + T_SERVER)), (0, 0));
    assert_eq!(k.r(obj + E_REPLY_WAIT), 0, "hors des réponses en attente");
    assert_eq!(
        k.sys_reply(&root, 0, &server, msg(info(0, 0), 7)),
        Err(Error::BadState)
    );
    // Le serveur continue : l'appel suivant, sans échéance, est servi.
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    call_blocks(&mut k, &root, client, ep, msg(info(0, 0), 1));
    let (server, _) = pick_one(&mut k);
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 9)).unwrap();
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((SUCCESS_CODE, 0)));
    assert_eq!(frame_words(&k, c)[1], 9);
    for t in [client, server] {
        k.thread_finished(t);
    }
    k.sys_handle_close(&root, ep).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// L'échéance d'un appel en file court encore quand un receveur le prend :
/// l'appelant passe de la file à l'attente de la réponse sans quitter la
/// roue.
#[test]
fn a_call_deadline_survives_the_move_from_the_queue_to_the_reply_wait() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, cbuf) = buffered(&mut k, &root, ME);
    let (s, c) = (server.0, client.0);
    timed_call(&mut k, &root, client, cbuf, ep, 5);
    k.served_at_tick(0, 1);
    match k.sys_receive(&root, 0, &server, ep, 0) {
        Ok(Received::Message { .. }) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(k.r(c + T_SERVER), s);
    assert_eq!(k.r(c + T_DUE), 5 * FINE_PER_TICK);
    assert_eq!(wheel_threads(&k), [c]);
    k.served_at_tick(0, 5);
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((Error::TimedOut.code(), 0)));
    assert_eq!(k.r(s + T_REPLY), 0);
    k.thread_finished(client);
    k.thread_finished(server);
    k.sys_handle_close(&root, ep).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Une réponse avant l'échéance la retire de la roue : rien ne se passe à
/// l'échéance, et l'appelant a sa réponse.
#[test]
fn a_call_answered_in_time_leaves_the_wheel() {
    let mut k = kernel(512);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    let (client, cbuf) = buffered(&mut k, &root, ME);
    let c = client.0;
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    timed_call(&mut k, &root, client, cbuf, ep, 5);
    let (server, _) = pick_one(&mut k);
    k.served_at_tick(0, 2);
    k.sys_reply(&root, 0, &server, msg(info(0, 0), 3)).unwrap();
    assert_eq!(k.r(c + T_DUE), 0);
    assert!(wheel_threads(&k).is_empty());
    let (client, result) = pick_one(&mut k);
    assert_eq!(result, Some((SUCCESS_CODE, 0)));
    k.served_at_tick(0, 6);
    assert!(k.thread_pick(0).is_none());
    for t in [client, server] {
        k.thread_finished(t);
    }
    k.sys_handle_close(&root, ep).unwrap();
    check(&k, &[&root]);
    k.put(root);
}

/// Un appelant à échéance tué pendant qu'il attend sa réponse quitte la
/// roue avec le reste : rien n'y reste d'un fil démonté.
#[test]
fn a_timed_caller_killed_while_awaiting_its_reply_leaves_the_wheel() {
    let mut k = kernel(2048);
    let root = k.root();
    let (ep, _) = endpoint(&mut k, &root);
    let cli_h = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let cli_ep = k.sys_process_grant(&root, cli_h, ep, SEND).unwrap();
    k.sys_process_start(&root, 0, cli_h).unwrap();
    let cli = k.process_of(&root, cli_h).unwrap();
    let (server, _) = buffered(&mut k, &root, ME);
    let (caller, cbuf) = buffered(&mut k, &root, cli_h);
    let s = server.0;
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    timed_call(&mut k, &cli, caller, cbuf, cli_ep, 5);
    let (server, _) = pick_one(&mut k);
    k.sys_process_kill(&root, cli_h).unwrap();
    settle(&mut k);
    assert!(wheel_threads(&k).is_empty(), "fil démonté hors de la roue");
    assert_eq!(k.r(s + T_REPLY), 0);
    k.served_at_tick(0, 6);
    assert!(k.thread_pick(0).is_none());
    k.thread_finished(server);
    k.sys_handle_close(&root, cli_h).unwrap();
    k.put(cli);
    k.sys_handle_close(&root, ep).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}
