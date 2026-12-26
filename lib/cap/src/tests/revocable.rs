//! `memory_revoke` (0.38.0, demande OB-6 d'Opale) : celui qui a dérivé une
//! mémoire la reprend à tous ceux à qui il l'a confiée, projections
//! comprises ; sa mort la reprend aussi. Note de conception :
//! `docs/design/2026-12-26-revocation-des-projections.md`.

use super::messages::{accept, buffered, endpoint, info, msg, put_handles, receive_blocks};
use super::*;
use crate::revocable::MAX_DERIVE_DEPTH;

const ME: u64 = basalte_abi::INIT_SELF as u64;
const ARENA_H: u64 = basalte_abi::INIT_DMA_ARENA as u64;
const Y: u64 = basalte_abi::ACCESS_REVOCABLE;
const LENT: u64 = READ | WRITE | MAP | DUP | TRANSFER;
const DIED: u64 = 0b100;
/// Projections d'un client bavard : plus que deux passes n'en défont (8
/// chacune), moins sous Miri, qui y passerait des minutes.
const MANY: u64 = if cfg!(miri) { 20 } else { 40 };

/// Un pilote et deux clients, enfants démarrés de la racine ; le pilote
/// tient `window`, une mémoire de 64 pages que la racine garde.
struct Scene {
    root: ProcessRef,
    driver: ProcessRef,
    driver_h: u64,
    client: ProcessRef,
    client_h: u64,
    other: ProcessRef,
    other_h: u64,
    /// La fenêtre chez la racine, puis chez le pilote.
    source: u64,
    window: u64,
    /// Notification de la mort du pilote.
    ended: u64,
}

fn scene(k: &mut Kernel<TestMachine>) -> Scene {
    let root = k.root();
    let source = k.sys_memory_create(&root, 64, 0, 0).unwrap();
    let ended = k.sys_notification_create(&root).unwrap();
    let driver_h = k.sys_process_create(&root, 200, 1, ended, DIED).unwrap();
    let client_h = k.sys_process_create(&root, 900, 1, 0, 0).unwrap();
    let other_h = k.sys_process_create(&root, 200, 1, 0, 0).unwrap();
    let window = k.sys_process_grant(&root, driver_h, source, LENT).unwrap();
    let [driver, client, other] = [driver_h, client_h, other_h].map(|h| {
        k.sys_process_start(&root, 0, h).unwrap();
        k.process_of(&root, h).unwrap()
    });
    Scene {
        root,
        driver,
        driver_h,
        client,
        client_h,
        other,
        other_h,
        source,
        window,
        ended,
    }
}

/// Tout se défait et rien ne reste : ni page, ni référence.
fn undo(mut k: Kernel<TestMachine>, s: Scene, before: (Account, usize)) {
    for p in [s.driver, s.client, s.other] {
        k.put(p);
    }
    for h in [s.driver_h, s.client_h, s.other_h] {
        k.sys_process_kill(&s.root, h).unwrap();
        settle(&mut k);
        k.sys_handle_close(&s.root, h).unwrap();
    }
    k.sys_handle_close(&s.root, s.source).unwrap();
    k.sys_handle_close(&s.root, s.ended).unwrap();
    settle(&mut k);
    check(&k, &[&s.root]);
    assert_eq!((k.account(&s.root), k.machine.free_frames()), before);
    k.put(s.root);
    assert_eq!(k.outstanding(), 0);
}

fn before(k: &mut Kernel<TestMachine>) -> (Account, usize) {
    let root = k.root();
    // La case de la fenêtre et du reste vient d'une page de la dalle que
    // la dernière fermeture rend : rien d'autre à compter.
    let b = (k.account(&root), k.machine.free_frames());
    k.put(root);
    b
}

/// Dérivée révocable des pages `[at, at + pages)` de la fenêtre, chez le
/// pilote.
fn blob(k: &mut Kernel<TestMachine>, s: &Scene, at: u64, pages: u64) -> u64 {
    k.sys_memory_derive(&s.driver, s.window, at, pages, LENT | REVOKE, 0)
        .unwrap()
}

/// `h` de `from`, confiée à `to`.
fn give(k: &mut Kernel<TestMachine>, from: &ProcessRef, h: u64, to: &ProcessRef) -> u64 {
    u64::from(k.copy_handle(from, h, to, LENT).unwrap().raw())
}

fn map(k: &mut Kernel<TestMachine>, p: &ProcessRef, h: u64, va: u64, pages: u64) {
    k.sys_memory_map(p, ME, h, va, 0, pages, R | W | Y).unwrap();
    for i in 0..pages {
        k.user_fault(p, va + i * PAGE, R | W).unwrap();
    }
}

/// Révocation entière, comme le répartiteur la refait ; rend ses passes.
fn revoke(k: &mut Kernel<TestMachine>, p: &ProcessRef, h: u64) -> u64 {
    let mut passes = 1;
    loop {
        match k.sys_memory_revoke(p, h) {
            Ok(()) => return passes,
            Err(e) => assert_eq!(e, Error::WouldBlock),
        }
        passes += 1;
    }
}

/// Tout ce qui est suivi se tient : chaque projection d'une mémoire suivie
/// est une fois dans la liste de cette mémoire, et rien d'autre n'y est ;
/// l'arbre est symétrique ; l'auteur tient ses révocables.
fn check_tracked(k: &Kernel<TestMachine>, processes: &[&ProcessRef]) {
    let mut mapped: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for p in processes {
        for i in 0..k.map_count(p.0) {
            let rec = k.map_at(p.0, i);
            let mem = k.r(rec + MAP_MEM);
            if k.tracked(mem) {
                mapped.entry(mem).or_default().insert(rec);
                seen.insert(mem);
            }
        }
        for i in 1..k.r(p.0 + P_NEXT_INDEX) {
            let obj = k.slot_of(p.0, i).map_or(0, |slot| k.r(slot + S_OBJECT));
            if obj != 0 && k.otype(obj) == ObjectType::Memory as u64 && k.tracked(obj) {
                seen.insert(obj);
            }
        }
        let (mut m, mut last) = (k.r(p.0 + P_REVOCABLE), 0);
        while m != 0 {
            assert_eq!(k.r(m + OWNER), p.0);
            assert_eq!(k.r(m + V_AUTHOR_PREV), last);
            seen.insert(m);
            (last, m) = (m, k.r(m + V_AUTHOR_NEXT));
        }
    }
    for &mem in &seen {
        let mut listed = BTreeSet::new();
        let (mut rec, mut last) = (k.r(mem + V_MAPS), 0);
        while rec != 0 {
            assert_eq!(k.r(rec + MAP_PREV), last);
            assert!(listed.insert(rec));
            (last, rec) = (rec, k.r(rec + MAP_NEXT));
        }
        assert_eq!(listed, mapped.remove(&mem).unwrap_or_default());
        let (mut c, mut last) = (k.r(mem + V_CHILD), 0);
        while c != 0 {
            assert_eq!((k.r(c + V_PARENT), k.r(c + V_PREV)), (mem, last));
            assert_eq!(k.r(c + V_DEPTH), k.r(mem + V_DEPTH) + 1);
            (last, c) = (c, k.r(c + V_NEXT));
        }
    }
}

/// Le critère d'Opale : le client garde sa projection, la mémoire est
/// révoquée, une autre prend sa place ; il ne l'atteint pas, sa lecture
/// est une faute ; toutes les poignées sont mortes, la source sert encore.
#[test]
fn a_kept_projection_faults_after_the_revocation_and_never_reaches_the_next_memory() {
    let mut k = kernel_with_arena(2048);
    let start = before(&mut k);
    let s = scene(&mut k);
    let d = blob(&mut k, &s, 8, 4);
    let c = give(&mut k, &s.driver, d, &s.client);
    map(&mut k, &s.client, c, VA, 4);
    check(&k, &[&s.root, &s.driver, &s.client, &s.other]);
    check_tracked(&k, &[&s.driver, &s.client]);
    let space = k.space_root(&s.client).unwrap();
    k.machine.flushed.clear();
    revoke(&mut k, &s.driver, d);
    for i in 0..4 {
        let va = VA + i * PAGE;
        assert_eq!(k.translate(&s.client, va), None);
        assert!(k.machine.flushed.contains(&(space, va)), "TLB de {va:#x}");
        assert_eq!(k.user_fault(&s.client, va, R), Err(Error::BadAddress));
    }
    assert_eq!(k.lookup(&s.client, c), Err(Error::InvalidHandle));
    assert_eq!(k.lookup(&s.driver, d), Err(Error::InvalidHandle));
    // La même place, redonnée à un autre.
    let next = blob(&mut k, &s, 8, 4);
    let o = give(&mut k, &s.driver, next, &s.other);
    map(&mut k, &s.other, o, VA, 4);
    assert_eq!(k.user_fault(&s.client, VA, R), Err(Error::BadAddress));
    assert!(k.translate(&s.other, VA).is_some());
    check(&k, &[&s.root, &s.driver, &s.client, &s.other]);
    undo(k, s, start);
}

/// Une mémoire de périphérique (la fenêtre d'une carte graphique) : ses
/// entrées sont présentes dès la projection, toutes retirées.
#[test]
fn a_device_window_is_revoked_like_ordinary_memory() {
    let mut k = kernel_with_devices(1024);
    let root = k.root();
    let rights = LENT | REVOKE;
    let d = k
        .sys_memory_derive(&root, DEVICE_ROOT, 0xF000_0000 / PAGE, 600, rights, 0)
        .unwrap();
    // Projetée chez le révocateur lui-même : reprise à lui aussi.
    for (va, at, n) in [(VA, 0, 512), (VA + 512 * PAGE, 512, 88)] {
        k.sys_memory_map(&root, ME, d, va, at, n, R | W | Y)
            .unwrap();
    }
    assert!(k.translate(&root, VA + 599 * PAGE).is_some());
    assert!(revoke(&mut k, &root, d) >= 2, "600 pages en une passe");
    assert!((0..600).all(|i| k.translate(&root, VA + i * PAGE).is_none()));
    assert_eq!(k.user_fault(&root, VA, R), Err(Error::BadAddress));
    assert_eq!(k.map_count(root.0), 0);
    k.put(root);
}

/// Les dérivées des dérivées tombent avec elle, même quand le maillon du
/// milieu n'est plus tenu par personne ; la révocation du milieu laisse
/// le haut.
#[test]
fn every_descendant_falls_even_through_a_closed_link() {
    let mut k = kernel_with_arena(2048);
    let start = before(&mut k);
    let s = scene(&mut k);
    let d = blob(&mut k, &s, 0, 8);
    let c = give(&mut k, &s.driver, d, &s.client);
    map(&mut k, &s.client, c, VA, 8);
    let c2 = k
        .sys_memory_derive(&s.client, c, 2, 4, LENT | REVOKE, 0)
        .unwrap();
    let c3 = k.sys_memory_derive(&s.client, c2, 1, 2, LENT, 0).unwrap();
    let o = give(&mut k, &s.client, c3, &s.other);
    map(&mut k, &s.other, o, VA, 2);
    k.sys_handle_close(&s.client, c3).unwrap();
    check_tracked(&k, &[&s.driver, &s.client, &s.other]);
    // Celle du client : la sienne et ce qui en vient, pas celle du pilote.
    revoke(&mut k, &s.client, c2);
    assert_eq!(k.translate(&s.other, VA), None);
    assert!(k.translate(&s.client, VA).is_some());
    assert!(k.lookup(&s.client, c).is_ok());
    // Un maillon fermé et déprojeté transmet encore la révocation.
    let c2 = k.sys_memory_derive(&s.client, c, 2, 4, LENT, 0).unwrap();
    let o = give(&mut k, &s.client, c2, &s.other);
    let deep = k.sys_memory_derive(&s.other, o, 1, 2, LENT, 0).unwrap();
    map(&mut k, &s.other, deep, VA, 2);
    k.sys_handle_close(&s.client, c2).unwrap();
    k.sys_handle_close(&s.other, o).unwrap();
    k.sys_handle_close(&s.client, c).unwrap();
    assert_eq!(k.sys_memory_unmap(&s.client, ME, VA, 8), Ok(8));
    check_tracked(&k, &[&s.driver, &s.client, &s.other]);
    revoke(&mut k, &s.driver, d);
    assert_eq!(k.translate(&s.other, VA), None);
    assert_eq!(k.lookup(&s.other, deep), Err(Error::InvalidHandle));
    check(&k, &[&s.root, &s.driver, &s.client, &s.other]);
    undo(k, s, start);
}

/// Un client qui multiplie projections et poignées : chaque passe est
/// bornée ; dès la première, plus rien de neuf ne naît de la mémoire
/// (projection, page prise, dérivée, double, envoi), si bien que la
/// révocation finit.
#[test]
fn a_long_revocation_goes_by_bounded_steps_and_nothing_new_is_born_meanwhile() {
    let mut k = kernel_with_arena(4096);
    let start = before(&mut k);
    let s = scene(&mut k);
    let d = blob(&mut k, &s, 0, 8);
    let c = give(&mut k, &s.driver, d, &s.client);
    let far = |i: u64| VA + i * (4 << 20);
    for i in 0..MANY {
        map(&mut k, &s.client, c, far(i), 2);
        k.sys_handle_duplicate(&s.client, c, LENT, 0, 0).unwrap();
    }
    let child = k.sys_memory_derive(&s.client, c, 0, 1, LENT, 0).unwrap();
    check_tracked(&k, &[&s.driver, &s.client]);
    let mut passes = 0;
    loop {
        let worst = k.machine.accesses.get();
        let r = k.sys_memory_revoke(&s.driver, d);
        let spent = k.machine.accesses.get() - worst;
        assert!(spent < 60_000, "une passe : {spent} mots");
        check_tracked(&k, &[&s.driver, &s.client]);
        passes += 1;
        if r.is_ok() {
            break;
        }
        assert_eq!(r, Err(Error::WouldBlock));
        // Chez le client, toute poignée est déjà morte.
        let dead = Err(Error::InvalidHandle);
        for h in [c, child] {
            assert_eq!(k.sys_memory_derive(&s.client, h, 0, 1, READ, 0), dead);
            assert_eq!(k.sys_handle_duplicate(&s.client, h, READ, 0, 0), dead);
            let at = 1 << 40;
            assert_eq!(
                k.sys_memory_map(&s.client, ME, h, at, 0, 1, R | Y),
                Err(Error::InvalidHandle)
            );
        }
        // Celle du pilote ne sert plus qu'à finir.
        assert_eq!(k.sys_memory_derive(&s.driver, d, 0, 1, READ, 0), dead);
        assert_eq!(k.sys_handle_close(&s.driver, d), Err(Error::InvalidHandle));
        for i in 0..k.map_count(s.client.0) {
            let va = k.r(k.map_at(s.client.0, i) + MAP_START);
            assert_eq!(k.user_fault(&s.client, va, R), Err(Error::BadAddress));
            assert_eq!(
                k.sys_memory_protect(&s.client, ME, va, 1, R),
                Err(Error::AccessDenied)
            );
        }
    }
    assert!(passes > MANY / 8, "{passes} passes");
    assert_eq!(k.map_count(s.client.0), 0);
    check(&k, &[&s.root, &s.driver, &s.client, &s.other]);
    undo(k, s, start);
}

/// Le client agit entre deux passes : retirer lui-même ses projections,
/// les couper, fermer ce qui lui reste ou mourir ne gêne rien.
#[test]
fn the_client_may_unmap_or_die_between_two_steps() {
    for dies in [false, true] {
        let mut k = kernel_with_arena(4096);
        let start = before(&mut k);
        let s = scene(&mut k);
        let d = blob(&mut k, &s, 0, 8);
        let c = give(&mut k, &s.driver, d, &s.client);
        for i in 0..MANY {
            map(&mut k, &s.client, c, VA + i * (4 << 20), 8);
        }
        let mut i = MANY - 1;
        while k.sys_memory_revoke(&s.driver, d) == Err(Error::WouldBlock) {
            if dies {
                let _ = k.sys_process_kill(&s.root, s.client_h);
                k.reap(0, 7);
            } else {
                // Une page au milieu : la projection se coupe en deux.
                let va = VA + i * (4 << 20) + 3 * PAGE;
                assert_eq!(k.sys_memory_unmap(&s.client, ME, va, 1), Ok(1));
                i -= 1;
            }
            check_tracked(&k, &[&s.driver, &s.client]);
        }
        settle(&mut k);
        assert_eq!(k.map_count(s.client.0), 0);
        undo(k, s, start);
    }
}

/// Projections coupées, protégées et refondues d'une mémoire suivie :
/// toutes restent dans sa liste, toutes tombent.
#[test]
fn split_and_merged_projections_all_fall() {
    let mut k = kernel_with_arena(2048);
    let start = before(&mut k);
    let s = scene(&mut k);
    let d = blob(&mut k, &s, 0, 16);
    let c = give(&mut k, &s.driver, d, &s.client);
    map(&mut k, &s.client, c, VA, 16);
    assert_eq!(k.sys_memory_unmap(&s.client, ME, VA + 4 * PAGE, 2), Ok(2));
    assert_eq!(
        k.sys_memory_protect(&s.client, ME, VA + 8 * PAGE, 3, R),
        Ok(3)
    );
    assert_eq!(k.map_count(s.client.0), 4);
    check_tracked(&k, &[&s.client]);
    assert_eq!(
        k.sys_memory_protect(&s.client, ME, VA + 8 * PAGE, 3, R | W),
        Ok(3)
    );
    assert_eq!(k.map_count(s.client.0), 2);
    check_tracked(&k, &[&s.client]);
    // Le drapeau d'acceptation n'est pas un accès.
    assert_eq!(
        k.sys_memory_protect(&s.client, ME, VA, 1, R | Y),
        Err(Error::InvalidArgument)
    );
    revoke(&mut k, &s.driver, d);
    assert_eq!(k.map_count(s.client.0), 0);
    check(&k, &[&s.root, &s.driver, &s.client, &s.other]);
    undo(k, s, start);
}

/// Sans l'avoir accepté, personne ne projette une mémoire qu'on peut lui
/// reprendre, ni ce qui en vient : un serveur ne meurt pas du tampon d'un
/// client. Une autre mémoire se projette avec ou sans le drapeau.
#[test]
fn a_revocable_memory_is_mapped_only_by_who_accepts_it() {
    let mut k = kernel_with_arena(2048);
    let start = before(&mut k);
    let s = scene(&mut k);
    let d = blob(&mut k, &s, 0, 4);
    let c = give(&mut k, &s.driver, d, &s.client);
    let c2 = k.sys_memory_derive(&s.client, c, 0, 2, LENT, 0).unwrap();
    for h in [c, c2] {
        assert_eq!(
            k.sys_memory_map(&s.client, ME, h, VA, 0, 1, R),
            Err(Error::AccessDenied)
        );
    }
    let plain = k
        .sys_memory_derive(&s.driver, s.window, 0, 1, LENT, 0)
        .unwrap();
    k.sys_memory_map(&s.driver, ME, plain, VA, 0, 1, R).unwrap();
    k.sys_memory_map(&s.driver, ME, plain, VA + PAGE, 0, 1, R | Y)
        .unwrap();
    // Le drapeau n'ouvre aucun droit et n'est pas gardé.
    let ro = k.sys_handle_duplicate(&s.client, c, READ | MAP, 0, 0);
    assert_eq!(
        k.sys_memory_map(&s.client, ME, ro.unwrap(), VA, 0, 1, R | W | Y),
        Err(Error::AccessDenied)
    );
    k.sys_memory_map(&s.client, ME, c, VA, 0, 1, R | Y).unwrap();
    assert_eq!(k.r(k.map_at(s.client.0, 0) + MAP_ACCESS), R);
    undo(k, s, start);
}

/// Seul l'auteur révoque : `REVOKE` ne se copie, ne se confie ni ne
/// s'envoie ; rien d'autre qu'une dérivée ne le porte.
#[test]
fn only_the_author_of_a_derivation_revokes_it() {
    let mut k = kernel_with_arena(2048);
    let start = before(&mut k);
    let s = scene(&mut k);
    let d = blob(&mut k, &s, 0, 4);
    let c = give(&mut k, &s.driver, d, &s.client);
    let denied = Err(Error::AccessDenied);
    assert_eq!(k.sys_memory_revoke(&s.client, c), denied);
    assert_eq!(k.sys_memory_revoke(&s.driver, s.window), denied);
    assert_eq!(k.sys_memory_revoke(&s.root, s.source), denied);
    assert_eq!(k.sys_memory_revoke(&s.root, ARENA_H), denied);
    assert_eq!(k.sys_memory_revoke(&s.root, s.ended), Err(Error::WrongType));
    assert_eq!(k.sys_memory_revoke(&s.root, 0), Err(Error::InvalidHandle));
    assert_eq!(
        k.sys_handle_duplicate(&s.driver, d, LENT | REVOKE, 0, 0),
        Err(Error::AccessDenied)
    );
    assert!(k.copy_handle(&s.driver, d, &s.client, REVOKE).is_err());
    let made = k.sys_process_create(&s.driver, 20, 1, 0, 0).unwrap();
    assert_eq!(
        k.sys_process_grant(&s.driver, made, d, READ | REVOKE),
        Err(Error::AccessDenied)
    );
    k.sys_handle_close(&s.driver, made).unwrap();
    // Aucun droit de plus que ceux de la source, `REVOKE` à part.
    assert_eq!(
        k.sys_memory_derive(&s.client, c, 0, 1, READ | DMA | REVOKE, 0),
        Err(Error::AccessDenied)
    );
    // Rien de tout cela n'a révoqué quoi que ce soit.
    map(&mut k, &s.client, c, VA, 4);
    undo(k, s, start);
}

/// Par message : la poignée qui porte `REVOKE` ne part pas telle quelle ;
/// réduite par son masque, elle part sans lui.
#[test]
fn a_message_never_carries_the_right_to_revoke() {
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let d = k
        .sys_memory_derive(&root, m, 0, 2, LENT | REVOKE, 0)
        .unwrap();
    let (ep, _) = endpoint(&mut k, &root);
    let (a, a_frame) = buffered(&mut k, &root, ME);
    let (b, b_frame) = buffered(&mut k, &root, ME);
    accept(&mut k, b_frame, 1);
    receive_blocks(&mut k, &root, b, ep, NO_DEADLINE);
    put_handles(&mut k, a_frame, &[d], &[0]);
    assert_eq!(
        k.sys_call(&root, 0, &a, ep, msg(info(0, 1), 1)).map(|_| ()),
        Err(Error::AccessDenied)
    );
    assert!(k.lookup(&root, d).is_ok(), "rien n'est parti");
    put_handles(&mut k, a_frame, &[d], &[(READ | REVOKE) as u16]);
    assert_eq!(
        k.sys_call(&root, 0, &a, ep, msg(info(0, 1), 1)).map(|_| ()),
        Err(Error::AccessDenied)
    );
    put_handles(&mut k, a_frame, &[d], &[(READ | MAP) as u16]);
    let blocker = k.sys_call(&root, 0, &a, ep, msg(info(0, 1), 1)).unwrap();
    k.thread_block(0, a, blocker);
    let got = u64::from(k.r(b_frame + basalte_abi::BUFFER_HANDLES) as u32);
    assert_eq!(
        k.lookup(&root, got).unwrap().rights,
        Rights::READ | Rights::MAP
    );
    assert_eq!(k.sys_memory_revoke(&root, got), Err(Error::AccessDenied));
    k.put(root);
}

/// Une poignée en file dans un appel pas encore livré : révoquée, l'appel
/// échoue à la livraison, rien n'arrive au receveur.
#[test]
fn a_handle_waiting_in_a_call_dies_with_the_revocation() {
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let d = k
        .sys_memory_derive(&root, m, 0, 2, LENT | REVOKE, 0)
        .unwrap();
    let sent = k.sys_handle_duplicate(&root, d, LENT, 0, 0).unwrap();
    let (ep, _) = endpoint(&mut k, &root);
    let (a, a_frame) = buffered(&mut k, &root, ME);
    let (b, b_frame) = buffered(&mut k, &root, ME);
    put_handles(&mut k, a_frame, &[sent], &[0]);
    let blocker = k.sys_call(&root, 0, &a, ep, msg(info(0, 1), 1)).unwrap();
    k.thread_block(0, a, blocker);
    revoke(&mut k, &root, d);
    accept(&mut k, b_frame, 1);
    let handles = k.handle_count(&root);
    let _ = k.sys_receive(&root, 0, &b, ep, NO_DEADLINE);
    assert_eq!(k.handle_count(&root), handles, "aucune poignée livrée");
    let a = k.thread_pick(0).unwrap();
    assert_eq!(
        k.thread_take_result(&a).map(|r| r.0),
        Some(Error::InvalidHandle.code())
    );
    k.thread_finished(a);
    k.thread_finished(b);
    k.put(root);
}

/// Deux révocations de la même mémoire : l'une finit, l'autre lit
/// `InvalidHandle`, qui veut dire « déjà faite » ; de même quand celle
/// d'un ancêtre passe devant.
#[test]
fn a_second_revocation_finds_a_dead_handle() {
    let mut k = kernel_with_arena(4096);
    let start = before(&mut k);
    let s = scene(&mut k);
    let d = blob(&mut k, &s, 0, 8);
    let c = give(&mut k, &s.driver, d, &s.client);
    let c2 = k
        .sys_memory_derive(&s.client, c, 0, 8, LENT | REVOKE, 0)
        .unwrap();
    for i in 0..MANY {
        map(&mut k, &s.client, c2, VA + i * (4 << 20), 8);
    }
    assert_eq!(k.sys_memory_revoke(&s.driver, d), Err(Error::WouldBlock));
    // Le client révoque la sienne au même moment : les deux avancent.
    assert_eq!(k.sys_memory_revoke(&s.client, c2), Err(Error::WouldBlock));
    // Une poignée sans `REVOKE` ne dit jamais « déjà fait » tant qu'il en
    // reste : c'est le droit qui manque.
    assert!(k.map_count(s.client.0) > 0);
    assert_eq!(k.sys_memory_revoke(&s.client, c), Err(Error::AccessDenied));
    revoke(&mut k, &s.driver, d);
    assert_eq!(k.map_count(s.client.0), 0);
    assert_eq!(
        k.sys_memory_revoke(&s.client, c2),
        Err(Error::InvalidHandle)
    );
    assert_eq!(k.sys_memory_revoke(&s.driver, d), Err(Error::InvalidHandle));
    undo(k, s, start);
}

/// La mort de l'auteur révoque avant d'être signalée, que la poignée soit
/// encore là, fermée, ou la révocation à moitié faite ; ce qu'il a dérivé
/// sans `REVOKE`, et la fenêtre, restent à ceux qui les tiennent.
#[test]
fn the_death_of_the_author_revokes_before_it_is_announced() {
    for case in 0..3 {
        let mut k = kernel_with_arena(4096);
        let start = before(&mut k);
        let s = scene(&mut k);
        let d = blob(&mut k, &s, 0, 8);
        let c = give(&mut k, &s.driver, d, &s.client);
        for i in 0..MANY {
            map(&mut k, &s.client, c, VA + i * (4 << 20), 8);
        }
        let c2 = k.sys_memory_derive(&s.client, c, 0, 2, LENT, 0).unwrap();
        let o = give(&mut k, &s.client, c2, &s.other);
        map(&mut k, &s.other, o, VA, 2);
        let plain = k
            .sys_memory_derive(&s.driver, s.window, 0, 1, LENT, 0)
            .unwrap();
        let kept = give(&mut k, &s.driver, plain, &s.other);
        k.sys_memory_map(&s.other, ME, kept, 1 << 40, 0, 1, R)
            .unwrap();
        k.user_fault(&s.other, 1 << 40, R).unwrap();
        match case {
            0 => {}
            1 => k.sys_handle_close(&s.driver, d).unwrap(),
            _ => assert_eq!(k.sys_memory_revoke(&s.driver, d), Err(Error::WouldBlock)),
        }
        k.sys_process_kill(&s.root, s.driver_h).unwrap();
        while k.sys_wait(&s.root, s.ended, 0) == Err(Error::WouldBlock) {
            assert_ne!(k.state(s.driver.0), PROCESS_DEAD);
            k.reap(0, 1);
        }
        assert_eq!(k.map_count(s.client.0), 0, "cas {case}");
        assert_eq!(k.user_fault(&s.client, VA, R), Err(Error::BadAddress));
        assert_eq!(k.translate(&s.other, VA), None);
        assert!(k.translate(&s.other, 1 << 40).is_some(), "sans REVOKE");
        assert!(k.lookup(&s.root, s.source).is_ok());
        settle(&mut k);
        undo(k, s, start);
    }
}

/// Le noyau n'écrit ni ne laisse un périphérique écrire dans une mémoire
/// qu'on peut reprendre : ni tampon de messages, ni épingle ; et personne
/// ne détruit la poignée de l'auteur sous lui.
#[test]
fn a_revocable_memory_is_no_message_buffer_no_pin_and_is_not_destroyed() {
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let all = LENT | REVOKE | u64::from(Rights::MANAGE.bits());
    let d = k.sys_memory_derive(&root, m, 0, 2, all, 0).unwrap();
    let sub = k
        .sys_memory_derive(&root, d, 0, 1, all & !REVOKE, 0)
        .unwrap();
    let account = k.account(&root);
    for h in [d, sub] {
        let with = basalte_abi::ThreadSpec {
            handles: h,
            message_page: 0,
            ..spec(VA, VA + 16 * PAGE)
        };
        assert_eq!(
            k.sys_thread_create(&root, ME, &with, 64).map(|_| ()),
            Err(Error::AccessDenied)
        );
        assert_eq!(
            k.sys_memory_pin(&root, ARENA_H, h),
            Err(Error::AccessDenied)
        );
        assert_eq!(k.sys_object_destroy(&root, h), Err(Error::AccessDenied));
    }
    assert_eq!(k.account(&root), account);
    k.put(root);
}

/// Une plage de l'arène attachée à une fonction PCI : révoquée, elle sort
/// de son domaine avant le retour, et se tire de nouveau de la racine.
#[test]
fn a_revoked_dma_range_leaves_its_device_first() {
    const CONFIG: u64 = 0xB000_0000 + (2 << 15);
    let mut k = kernel_with_arena(2048);
    k.install_device_root(40, [(0x10_0000, 0x800_0000)])
        .unwrap();
    let root = k.root();
    let device = k
        .sys_memory_derive(&root, DEVICE_ROOT, CONFIG / PAGE, 1, READ | WRITE, 0)
        .unwrap();
    let rights = LENT | DMA | REVOKE;
    let d = k
        .sys_memory_derive(&root, ARENA_H, 3, 2, rights, 0)
        .unwrap();
    k.sys_memory_attach(&root, d, device).unwrap();
    assert_eq!(k.machine.domains.values().map(|d| d.pages).sum::<u64>(), 2);
    assert_eq!(
        k.sys_memory_derive(&root, ARENA_H, 3, 2, rights, 0),
        Err(Error::Busy)
    );
    revoke(&mut k, &root, d);
    assert_eq!(k.machine.domains.values().map(|d| d.pages).sum::<u64>(), 0);
    assert!(k.sys_memory_derive(&root, ARENA_H, 3, 2, rights, 0).is_ok());
    k.put(root);
}

/// Une révocable que plus rien ne tient, encore en attente de sa fin quand
/// le démontage de son auteur la cherche : elle finit d'abord, et rien
/// n'est écrit dans son enregistrement rendu.
#[test]
fn a_revocable_memory_already_ending_is_not_touched_by_its_authors_teardown() {
    let mut k = kernel_with_arena(2048);
    let start = before(&mut k);
    let s = scene(&mut k);
    let d = blob(&mut k, &s, 0, 4);
    let c = give(&mut k, &s.driver, d, &s.client);
    k.sys_handle_close(&s.driver, d).unwrap();
    let mem = k.lookup(&s.client, c).unwrap().object;
    let slot = k.r(mem + HANDLES);
    k.remove_slot(slot);
    assert_eq!(k.r(s.driver.0 + P_REVOCABLE), mem, "encore en attente");
    assert!(k.reap_revocable(s.driver.0), "plus rien à reprendre");
    assert_eq!(k.r(s.driver.0 + P_REVOCABLE), 0);
    undo(k, s, start);
}

/// Une passe compte les pages d'une dérivée de l'arène qui finit : un
/// client qui en dérive beaucoup ne la rallonge pas.
#[test]
fn ending_arena_ranges_are_paid_by_the_page() {
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    let rights = LENT | DMA | REVOKE;
    let d = k
        .sys_memory_derive(&root, ARENA_H, 0, 256, rights, 0)
        .unwrap();
    for _ in 0..16 {
        k.sys_memory_derive(&root, d, 0, 256, LENT, 0).unwrap();
    }
    // 1 + 256 / 8 unités par dérivée finie, 64 par passe : deux par passe.
    assert!(revoke(&mut k, &root, d) >= 8);
    k.put(root);
}

/// Profondeur bornée : elle borne la remontée faite à chaque emploi d'une
/// poignée et la descente de chaque passe.
#[test]
fn a_chain_of_revocable_derivations_is_bounded() {
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let first = k
        .sys_memory_derive(&root, m, 0, 4, LENT | REVOKE, 0)
        .unwrap();
    let mut chain = Vec::from([first]);
    for _ in 1..MAX_DERIVE_DEPTH {
        let h = *chain.last().unwrap();
        chain.push(k.sys_memory_derive(&root, h, 0, 4, LENT, 0).unwrap());
    }
    let last = *chain.last().unwrap();
    let account = k.account(&root);
    assert_eq!(
        k.sys_memory_derive(&root, last, 0, 4, LENT, 0),
        Err(Error::Exhausted)
    );
    assert_eq!(k.account(&root), account);
    revoke(&mut k, &root, first);
    for h in chain {
        assert_eq!(k.lookup(&root, h), Err(Error::InvalidHandle));
    }
    k.put(root);
}

/// Faute de quota, quel que soit le point où la place manque (un compte
/// d'une page de plus à chaque tour) : rien n'est pris de plus, les listes
/// se tiennent, et tout se rend.
#[test]
fn a_derivation_or_projection_refused_for_quota_leaves_nothing() {
    let mut points = BTreeSet::new();
    // Sous Miri, deux comptes suffisent à passer par un refus.
    let quotas = if cfg!(miri) { 9..11 } else { 5..20 };
    for quota in quotas {
        let mut k = kernel_with_arena(1024);
        let start = before(&mut k);
        let root = k.root();
        let h = k.sys_process_create(&root, quota, 1, 0, 0).unwrap();
        k.sys_process_start(&root, 0, h).unwrap();
        let p = k.process_of(&root, h).unwrap();
        let mut refused = None;
        for i in 0..20 {
            let Ok(m) = k.sys_memory_create(&p, 1, 0, 0) else {
                refused = Some("create");
                break;
            };
            let Ok(d) = k.sys_memory_derive(&p, m, 0, 1, LENT | REVOKE, 0) else {
                refused = Some("derive");
                break;
            };
            let at = VA + i * (4 << 20);
            if k.sys_memory_map(&p, ME, d, at, 0, 1, R | W | Y).is_err() {
                refused = Some("map");
                break;
            }
        }
        points.insert(refused.expect("quota never reached"));
        check_tracked(&k, &[&p]);
        check(&k, &[&root, &p]);
        k.put(p);
        k.sys_process_kill(&root, h).unwrap();
        settle(&mut k);
        k.sys_handle_close(&root, h).unwrap();
        settle(&mut k);
        assert_eq!((k.account(&root), k.machine.free_frames()), start);
        k.put(root);
        assert_eq!(k.outstanding(), 0);
    }
    assert!(
        points.contains("derive") || points.contains("map"),
        "{points:?}"
    );
}

/// Une mémoire ordinaire ne coûte pas un octet de plus qu'avant.
#[test]
fn an_ordinary_memory_and_its_projections_keep_their_size() {
    assert_eq!((M_SIZE, MAP_SIZE), (128, 64));
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let w = k.sys_memory_derive(&root, m, 0, 2, LENT, 0).unwrap();
    assert!(!k.tracked(k.lookup(&root, w).unwrap().object));
    k.put(root);
}

/// Au hasard : dérivations, dons, projections, retraits, révocations par
/// pas et morts mêlés ; après chaque geste les listes se tiennent, et ce
/// qui vient d'une mémoire révoquée n'est plus atteint par personne.
#[test]
fn random_revocations_leave_no_projection_behind() {
    let seeds = if cfg!(miri) { 1 } else { 60 };
    let steps = if cfg!(miri) { 30 } else { 300 };
    // Projections reprises par `memory_revoke`, toutes graines ensemble :
    // l'essai ne passe pas à vide.
    let mut fell = 0;
    for seed in 1..=seeds {
        let mut rng = Rng(seed * 0x9E37_79B9);
        let mut k = kernel_with_arena(4096);
        let start = before(&mut k);
        let s = scene(&mut k);
        let mut held: Vec<(usize, u64)> = Vec::new();
        for _ in 0..steps {
            let people = [&s.driver, &s.client, &s.other];
            let who = (rng.next() % 3) as usize;
            let mine: Vec<u64> = held.iter().filter(|h| h.0 == who).map(|h| h.1).collect();
            let pick = |r: u64| mine.get(r as usize % mine.len().max(1)).copied();
            let va = VA + (rng.next() % 32) * 3 * PAGE;
            // Rarement, un des trois meurt, son démontage à moitié fait.
            if rng.next().is_multiple_of(900) {
                let h = [s.driver_h, s.client_h, s.other_h][who];
                k.sys_process_kill(&s.root, h).unwrap();
                k.reap(0, rng.next() % 40);
            }
            match rng.next() % 10 {
                0 => {
                    let right = LENT | [0, REVOKE][(rng.next() % 2) as usize];
                    if let Ok(h) =
                        k.sys_memory_derive(&s.driver, s.window, rng.next() % 60, 4, right, 0)
                    {
                        held.push((0, h));
                    }
                }
                1 | 2 => {
                    if let Some(h) = pick(rng.next()) {
                        let right = LENT | [0, REVOKE][(rng.next() % 2) as usize];
                        if let Ok(h) = k.sys_memory_derive(people[who], h, 0, 3, right, 0) {
                            held.push((who, h));
                        }
                    }
                }
                3 | 4 => {
                    if let Some(h) = pick(rng.next()) {
                        let to = (rng.next() % 3) as usize;
                        if let Ok(h) = k.copy_handle(people[who], h, people[to], LENT) {
                            held.push((to, u64::from(h.raw())));
                        }
                    }
                }
                5 | 6 => {
                    if let Some(h) = pick(rng.next())
                        && k.sys_memory_map(people[who], ME, h, va, 0, 3, R | W | Y)
                            .is_ok()
                    {
                        k.user_fault(people[who], va + PAGE, R | W).unwrap();
                    }
                }
                7 => {
                    let _ = k.sys_memory_unmap(people[who], ME, va + PAGE, 4);
                }
                8 => {
                    if let Some(h) = pick(rng.next()) {
                        let _ = k.sys_handle_close(people[who], h);
                    }
                }
                _ => {
                    if let Some(h) = pick(rng.next())
                        && let Ok(cap) = k.lookup(people[who], h)
                        && cap.rights.contains(Rights::REVOKE)
                    {
                        let maps = |k: &Kernel<TestMachine>| {
                            people.iter().map(|p| k.map_count(p.0)).sum::<u64>()
                        };
                        let n = maps(&k);
                        // Une fois sur deux, une seule passe : le reste
                        // attend, les autres gestes se glissent entre.
                        if rng.next().is_multiple_of(2) {
                            let _ = k.sys_memory_revoke(people[who], h);
                        } else {
                            revoke(&mut k, people[who], h);
                        }
                        assert_eq!(k.lookup(people[who], h), Err(Error::InvalidHandle));
                        fell += n - maps(&k);
                    }
                }
            }
            // `check` ne compte pas les projections d'un démontage en cours.
            if people.iter().all(|p| k.state(p.0) != PROCESS_DYING) {
                check(&k, &[&s.root, &s.driver, &s.client, &s.other]);
            }
            check_tracked(&k, &[&s.driver, &s.client, &s.other]);
        }
        // Le pilote meurt : rien de ce qui lui était révocable ne reste
        // projeté, nulle part.
        k.sys_process_kill(&s.root, s.driver_h).unwrap();
        settle(&mut k);
        for p in [&s.client, &s.other] {
            for i in 0..k.map_count(p.0) {
                let mut m = k.r(k.map_at(p.0, i) + MAP_MEM);
                while k.tracked(m) {
                    let his = k.r(m + OWNER) == s.driver.0;
                    let revocable = k.flags(m) & FLAG_REVOCABLE != 0;
                    assert!(!(his && revocable), "graine {seed}");
                    m = match k.r(m + V_PARENT) {
                        0 => break,
                        parent => parent,
                    };
                }
            }
        }
        undo(k, s, start);
    }
    assert!(cfg!(miri) || fell > seeds, "{fell} projections reprises");
}
