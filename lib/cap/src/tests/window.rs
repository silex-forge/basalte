//! Fenêtres bornées (relecture du jalon 1.6, partie 1, C1) : aucune
//! opération sur une fenêtre n'atteint une trame hors de la fenêtre. Repris
//! des preuves de la relecture (`review.rs`), en tests de non-régression.

use super::messages::{buffered, endpoint, info, msg, receive_blocks};
use super::*;

const ME: u64 = basalte_abi::INIT_SELF as u64;

/// Enfant démarré de la racine, avec une poignée vers une fenêtre d'une
/// page (page 1) d'une mémoire de 4 pages de la racine, dont la page 3
/// porte un secret ; rend (poignée de l'enfant chez la racine, enfant,
/// fenêtre chez l'enfant, `Endpoint` chez l'enfant, trame du secret,
/// poignée de la source chez la racine).
fn child_with_window(
    k: &mut Kernel<TestMachine>,
    root: &ProcessRef,
) -> (u64, ProcessRef, u64, u64, u64, u64) {
    let m = k.sys_memory_create(root, 4, 0, 0).unwrap();
    let secret = k.back_page(root, m, 3).unwrap();
    k.w(secret, 0x5EC2_E75E_C2E7);
    let w = k
        .sys_memory_derive(root, m, 1, 1, READ | WRITE | MAP | TRANSFER | DUP, 0)
        .unwrap();
    let (ep, _) = endpoint(k, root);
    let h = k.sys_process_create(root, 64, 0, 0, 0).unwrap();
    let wq = k.sys_process_grant(root, h, w, READ | WRITE | MAP).unwrap();
    let epq = k.sys_process_grant(root, h, ep, SEND | RECEIVE).unwrap();
    k.sys_process_start(root, 0, h).unwrap();
    let child = k.process_of(root, h).unwrap();
    k.sys_handle_close(root, w).unwrap();
    k.sys_handle_close(root, ep).unwrap();
    (h, child, wq, epq, secret, m)
}

/// Défait l'enfant de [`child_with_window`] et la source.
fn undo(k: &mut Kernel<TestMachine>, root: ProcessRef, child: ProcessRef, h: u64, m: u64) {
    k.put(child);
    k.sys_process_kill(&root, h).unwrap();
    settle(k);
    k.sys_handle_close(&root, h).unwrap();
    k.sys_handle_close(&root, m).unwrap();
    settle(k);
    check(k, &[&root]);
    k.put(root);
}

/// C1 : le tampon de messages d'un fil, déclaré sur une fenêtre d'une page,
/// ne peut être que la page 0 de la fenêtre ; la page 2 (page 3 de la
/// source, hors fenêtre) et `u64::MAX` (dont la somme avec le décalage
/// débordait) sont refusées, sans panique et sans rien prendre.
#[test]
fn a_message_buffer_cannot_leave_its_window() {
    let mut k = kernel(2048);
    let root = k.root();
    let (h, child, wq, epq, secret, m) = child_with_window(&mut k, &root);
    for page in [1, 2, 3, 4, u64::MAX, u64::MAX - 1] {
        let spec_a = basalte_abi::ThreadSpec {
            handles: wq,
            message_page: page,
            ..spec(VA, VA + 16 * PAGE)
        };
        let before = k.account(&child);
        assert_eq!(
            k.sys_thread_create(&child, ME, &spec_a, 64).map(|_| ()),
            Err(Error::InvalidArgument),
            "page {page} d'une fenêtre d'une page"
        );
        assert_eq!(k.account(&child), before, "rien pris (page {page})");
    }
    // La page 0 de la fenêtre (page 1 de la source) reste permise ; un
    // échange par elle ne touche pas au secret.
    let spec_a = basalte_abi::ThreadSpec {
        handles: wq,
        message_page: 0,
        ..spec(VA, VA + 16 * PAGE)
    };
    let (ha, a) = k.sys_thread_create(&child, ME, &spec_a, 64).unwrap();
    k.sys_handle_close(&child, ha).unwrap();
    assert_ne!(k.r(a.0 + T_MSG_FRAME), secret);
    let (b, b_frame) = buffered(&mut k, &child, ME);
    receive_blocks(&mut k, &child, b, epq, NO_DEADLINE);
    let blocker = k.sys_call(&child, 0, &a, epq, msg(info(8, 0), 1)).unwrap();
    k.thread_block(0, a, blocker);
    let b = k.thread_pick(0).unwrap();
    k.thread_take_result(&b);
    assert_ne!(k.r(b_frame), 0x5EC2_E75E_C2E7, "secret non lu");
    k.w(b_frame, 0xBAD_BAD);
    k.sys_reply(&child, 0, &b, msg(info(8, 0), 2)).unwrap();
    assert_eq!(k.r(secret), 0x5EC2_E75E_C2E7, "secret intact");
    let a = k.thread_pick(0).unwrap();
    k.thread_finished(a);
    k.thread_finished(b);
    undo(&mut k, root, child, h, m);
}

/// C1, chemin commun : `back_frame` d'une fenêtre refuse tout indice hors
/// de la fenêtre (aussi par `back_page`, l'accès des autotests du noyau).
#[test]
fn a_window_gives_no_frame_beyond_its_last_page() {
    let mut k = kernel(256);
    let root = k.root();
    let m = k.sys_memory_create(&root, 8, 0, 0).unwrap();
    let w = k
        .sys_memory_derive(&root, m, 2, 3, READ | MAP | DUP, 0)
        .unwrap();
    let wo = k.lookup(&root, w).unwrap().object;
    let ww = k.sys_memory_derive(&root, w, 1, 1, READ | MAP, 0).unwrap();
    let wwo = k.lookup(&root, ww).unwrap().object;
    for i in 0..3 {
        assert_eq!(k.back_frame(wo, i), k.back_page(&root, m, 2 + i));
    }
    assert_eq!(k.back_frame(wwo, 0), k.back_page(&root, m, 3));
    for i in [3, 4, 5, 6, u64::MAX - 1, u64::MAX] {
        assert_eq!(k.back_frame(wo, i), Err(Error::InvalidArgument), "{i}");
        assert_eq!(k.back_page(&root, w, i), Err(Error::InvalidArgument), "{i}");
    }
    for i in [1, 2, u64::MAX] {
        assert_eq!(k.back_frame(wwo, i), Err(Error::InvalidArgument), "{i}");
    }
    for h in [ww, w, m] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    k.put(root);
}

/// Propriété (C1) : quelles que soient la fenêtre (fenêtre de fenêtre
/// comprise) et la page demandée, par `back_frame`, par la déclaration d'un
/// tampon de messages ou par une projection suivie d'une faute de page,
/// aucune trame hors de la fenêtre n'est atteinte.
#[test]
fn no_operation_on_a_window_reaches_a_frame_outside_it() {
    const PAGES: u64 = 8;
    let mut k = kernel(1024);
    let root = k.root();
    let m = k.sys_memory_create(&root, PAGES, 0, 0).unwrap();
    let frames: Vec<u64> = (0..PAGES)
        .map(|i| k.back_page(&root, m, i).unwrap())
        .collect();
    let mut rng = Rng(0x0C1_F3E7);
    let rounds = if cfg!(miri) { 12 } else { 300 };
    for round in 0..rounds {
        let offset = rng.next() % PAGES;
        let pages = 1 + rng.next() % (PAGES - offset);
        let w = k
            .sys_memory_derive(&root, m, offset, pages, READ | WRITE | MAP | DUP, 0)
            .unwrap();
        // Une fois sur deux, une fenêtre de cette fenêtre.
        let (h, offset, pages) = if rng.next().is_multiple_of(2) && pages > 1 {
            let o = rng.next() % pages;
            let p = 1 + rng.next() % (pages - o);
            let ww = k.sys_memory_derive(&root, w, o, p, READ | WRITE | MAP, 0);
            (ww.unwrap(), offset + o, p)
        } else {
            (w, offset, pages)
        };
        let inside = &frames[offset as usize..(offset + pages) as usize];
        let page = match rng.next() % 4 {
            0 => rng.next(),
            1 => u64::MAX - rng.next() % 4,
            _ => rng.next() % (PAGES + 2),
        };
        let obj = k.lookup(&root, h).unwrap().object;
        match k.back_frame(obj, page) {
            Ok(f) => assert!(page < pages && f == inside[page as usize], "{round}"),
            Err(e) => assert!(page >= pages && e == Error::InvalidArgument, "{round}"),
        }
        let spec_t = basalte_abi::ThreadSpec {
            handles: h,
            message_page: page,
            ..spec(VA, VA + 16 * PAGE)
        };
        match k.sys_thread_create(&root, ME, &spec_t, 64) {
            Ok((th, t)) => {
                assert!(page < pages, "{round}");
                assert_eq!(k.r(t.0 + T_MSG_FRAME), inside[page as usize]);
                k.sys_handle_close(&root, th).unwrap();
                k.thread_finished(t);
            }
            Err(e) => assert!(page >= pages && e == Error::InvalidArgument, "{round}"),
        }
        // Projection de toute la fenêtre, puis faute sur une page au hasard :
        // la page projetée est celle de la fenêtre.
        let at = rng.next() % pages;
        let va = 0x100_0000_0000;
        k.sys_memory_map(&root, ME, h, va, 0, pages, R).unwrap();
        k.user_fault(&root, va + at * PAGE, R).unwrap();
        assert_eq!(
            k.translate(&root, va + at * PAGE).unwrap() & PTE_ADDRESS,
            inside[at as usize],
            "{round}"
        );
        k.sys_memory_unmap(&root, ME, va, pages).unwrap();
        k.sys_handle_close(&root, h).unwrap();
        if h != w {
            k.sys_handle_close(&root, w).unwrap();
        }
        settle(&mut k);
    }
    k.sys_handle_close(&root, m).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}
