//! Fin d'un prêteur (0.10.2, constat d'Ardoise 0.13.0) : un processus qui
//! meurt alors qu'un autre tient encore une mémoire qu'il lui a confiée
//! est mort et signalé aussitôt ; les pages prêtées restent débitées au
//! mort, ni rendues ni réutilisées tant que l'emprunteur les projette ;
//! tout nouvel usage de la poignée prêtée est refusé (`PeerClosed`) ; la
//! dernière poignée fermée, tout revient.

use super::messages::{buffered, endpoint, info, msg, put_handles, receive_blocks};
use super::*;

const ME: u64 = basalte_abi::INIT_SELF as u64;
const NOTIFIED: u64 = 0b10;
const LIMIT: u64 = 64;

/// Comment le prêteur finit.
#[derive(Clone, Copy, Debug)]
enum Death {
    Killed,
    Exited(u64),
    /// Quota épuisé, puis sortie (la panique d'un service sans mémoire).
    OverQuota,
    Fault,
}

const DEATHS: [Death; 5] = [
    Death::Killed,
    Death::Exited(0),
    Death::Exited(basalte_abi::EXIT_PANIC),
    Death::OverQuota,
    Death::Fault,
];

/// Prêteur démarré par la racine avec une notification de fin : il crée
/// une mémoire de deux pages, la racine en reçoit une poignée
/// (`READ | MAP | DUPLICATE | TRANSFER`) et la projette à `VA`. Rend
/// (poignée du prêteur, prêteur, son fil, notification, poignée prêtée,
/// trames des deux pages). La poignée du fil est fermée : la racine ne
/// tient du prêteur que la mémoire prêtée.
fn lent(
    k: &mut Kernel<TestMachine>,
    root: &ProcessRef,
) -> (u64, ProcessRef, ThreadRef, u64, u64, [u64; 2]) {
    let n = k.sys_notification_create(root).unwrap();
    let h = k.sys_process_create(root, LIMIT, 1, n, NOTIFIED).unwrap();
    let lender = k.process_of(root, h).unwrap();
    let (th, t) = k
        .sys_thread_create(root, h, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.sys_handle_close(root, th).unwrap();
    k.sys_process_start(root, 0, h).unwrap();
    let m = k.sys_memory_create(&lender, 2, 0, 0).unwrap();
    let rights = READ | MAP | DUP | TRANSFER;
    let here = u64::from(k.copy_handle(&lender, m, root, rights).unwrap().raw());
    k.sys_memory_map(root, ME, here, VA, 0, 2, R).unwrap();
    let frames = [0, 1].map(|j| k.back_page(root, here, j).unwrap());
    (h, lender, t, n, here, frames)
}

/// Le prêteur finit par `death`.
fn end(
    k: &mut Kernel<TestMachine>,
    root: &ProcessRef,
    h: u64,
    lender: &ProcessRef,
    t: ThreadRef,
    death: Death,
) {
    match death {
        Death::Killed => k.sys_process_kill(root, h).unwrap(),
        Death::Exited(code) => k.thread_process_ends(&t, End::Exited(code)),
        Death::OverQuota => {
            while k.sys_memory_create(lender, 1, 0, 0).is_ok() {}
            assert_eq!(
                k.sys_memory_create(lender, 1, 0, 0),
                Err(Error::QuotaExceeded)
            );
            k.thread_process_ends(&t, End::Exited(basalte_abi::EXIT_PANIC));
        }
        Death::Fault => k.thread_process_ends(
            &t,
            End::Fault {
                vector: 14,
                error: 6,
                address: 0,
                rip: VA,
            },
        ),
    }
    // Le fil, courant sur son cœur, voit la fin de son processus.
    assert!(k.thread_finished(t));
}

#[test]
fn a_lender_whose_memory_is_held_is_dead_and_notified_at_once() {
    for death in DEATHS {
        let mut k = kernel(512);
        let root = k.root();
        let start = (k.account(&root), k.machine.free_frames());
        let (h, lender, t, n, here, frames) = lent(&mut k, &root);
        let l = lender.0;
        end(&mut k, &root, h, &lender, t, death);
        k.put(lender);
        settle(&mut k);
        assert_eq!(k.state(l), PROCESS_DEAD, "{death:?}");
        assert_eq!(
            k.sys_wait(&root, n, 0),
            Ok(Waited::Bits(NOTIFIED)),
            "{death:?} : notification de fin signalée"
        );
        // Seul reste au mort ce que la racine tient : la mémoire prêtée
        // (pages, nœuds, enregistrement) ; le reste de sa limite est rendu.
        let left = k.account_of(l);
        assert!(left.used > 0 && left.reserved == 0, "{death:?}");
        assert_eq!(left.limit, left.used, "{death:?} : limite réduite au reste");
        assert_eq!(k.account(&root).reserved, left.used, "{death:?}");
        check(&k, &[&root]);
        // L'emprunteur survit : la mémoire qu'il projette garde les mêmes
        // trames.
        let obj = k.lookup(&root, here).unwrap().object;
        for (j, &f) in frames.iter().enumerate() {
            assert_eq!(page_frame(&k, obj, j as u64), Some(f), "{death:?}");
        }
        // Tout nouvel usage est refusé, décrire et fermer restent permis.
        assert_eq!(
            k.sys_memory_map(&root, ME, here, VA + 4 * PAGE, 0, 1, R),
            Err(Error::PeerClosed)
        );
        assert_eq!(
            k.sys_handle_duplicate(&root, here, READ, 0, 0),
            Err(Error::PeerClosed)
        );
        assert_eq!(
            k.sys_memory_derive(&root, here, 0, 1, READ, 0),
            Err(Error::PeerClosed)
        );
        assert_eq!(k.back_page(&root, here, 0), Err(Error::PeerClosed));
        let other = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
        assert_eq!(
            k.sys_process_grant(&root, other, here, READ),
            Err(Error::PeerClosed),
            "aucun tiers ne la reçoit"
        );
        assert!(k.sys_handle_info(&root, here, 0).is_ok());
        // La dernière projection retirée, la dernière poignée fermée : tout
        // revient, l'enregistrement du mort compris.
        k.sys_memory_unmap(&root, ME, VA, 2).unwrap();
        assert_eq!(k.state(l), PROCESS_DEAD);
        k.sys_handle_close(&root, here).unwrap();
        settle(&mut k);
        for x in [h, n, other] {
            k.sys_handle_close(&root, x).unwrap();
        }
        settle(&mut k);
        assert_eq!(
            (k.account(&root), k.machine.free_frames()),
            start,
            "{death:?}"
        );
        k.put(root);
        assert_eq!(k.outstanding(), 0, "{death:?}");
    }
}

/// Le reste revient aussi quand l'enregistrement du mort est déjà
/// injoignable : la racine ferme la poignée du prêteur avant la mémoire.
#[test]
fn the_record_of_a_dead_lender_is_freed_with_its_last_lent_page() {
    let mut k = kernel(512);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let (h, lender, t, n, here, _) = lent(&mut k, &root);
    end(&mut k, &root, h, &lender, t, Death::Exited(0));
    k.put(lender);
    settle(&mut k);
    k.sys_handle_close(&root, h).unwrap();
    k.sys_handle_close(&root, n).unwrap();
    settle(&mut k);
    assert_eq!(k.outstanding(), 1, "la racine seule est tenue");
    k.sys_handle_close(&root, here).unwrap();
    settle(&mut k);
    assert!(
        k.account(&root).reserved > 0,
        "la projection tient la mémoire"
    );
    k.sys_memory_unmap(&root, ME, VA, 2).unwrap();
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

/// Une fenêtre tirée par l'emprunteur d'une mémoire prêtée, avant la mort
/// du prêteur, est refusée elle aussi : sa source vient d'un mort.
#[test]
fn a_window_of_a_dead_lender_memory_is_refused_too() {
    let mut k = kernel(512);
    let root = k.root();
    let (h, lender, t, _, here, _) = lent(&mut k, &root);
    let w = k
        .sys_memory_derive(&root, here, 1, 1, READ | MAP | DUP, 0)
        .unwrap();
    end(&mut k, &root, h, &lender, t, Death::Killed);
    k.put(lender);
    settle(&mut k);
    assert_eq!(
        k.sys_memory_map(&root, ME, w, VA + 8 * PAGE, 0, 1, R),
        Err(Error::PeerClosed)
    );
    assert_eq!(
        k.sys_handle_duplicate(&root, w, READ, 0, 0),
        Err(Error::PeerClosed)
    );
}

/// Une poignée prêtée par un mort ne part dans aucun message.
#[test]
fn a_lent_handle_of_a_dead_lender_is_not_sent() {
    let mut k = kernel(1024);
    let root = k.root();
    let (h, lender, t, _, here, _) = lent(&mut k, &root);
    end(&mut k, &root, h, &lender, t, Death::Exited(0));
    k.put(lender);
    settle(&mut k);
    let (ep, _) = endpoint(&mut k, &root);
    let (server, _) = buffered(&mut k, &root, ME);
    receive_blocks(&mut k, &root, server, ep, NO_DEADLINE);
    let (caller, cbuf) = buffered(&mut k, &root, ME);
    put_handles(&mut k, cbuf, &[here], &[0]);
    assert_eq!(
        k.sys_call(&root, 0, &caller, ep, msg(info(0, 1), 0))
            .map(|_| ()),
        Err(Error::PeerClosed)
    );
    assert!(k.lookup(&root, here).is_ok(), "la poignée reste");
}

/// Ce qui ne tient rien d'un mort ne change pas : une mémoire de la
/// racine projetée chez l'enfant n'empêche pas sa fin, et une grosse
/// mémoire à lui, plus longue à rendre que son démontage, est rendue avant
/// la notification, qui trouve toute sa limite revenue.
#[test]
fn a_dead_process_holding_nothing_lent_returns_its_whole_limit_before_its_notification() {
    const BIG: u64 = 700;
    let mut k = kernel(2048);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let h = k.sys_process_create(&root, 1024, 1, n, NOTIFIED).unwrap();
    let m = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    k.sys_memory_map(&root, h, m, VA, 0, 1, R).unwrap();
    let mine = k.process_of(&root, h).unwrap();
    let big = k.sys_memory_create(&mine, BIG, 0, 0).unwrap();
    for j in 0..BIG {
        k.back_page(&mine, big, j).unwrap();
    }
    k.put(mine);
    k.sys_process_kill(&root, h).unwrap();
    // Pas à pas : la notification seulement limite entière revenue.
    let mut steps = 0;
    while k.reap(0, 1) {
        steps += 1;
        if k.sys_wait(&root, n, 0).is_ok() {
            assert_eq!(
                k.account(&root).reserved,
                0,
                "limite entière avant la notification"
            );
            assert!(steps > BIG, "notifiée après la mémoire rendue");
            return;
        }
    }
    assert_eq!(k.sys_wait(&root, n, 0), Ok(Waited::Bits(NOTIFIED)));
    assert_eq!(k.account(&root).reserved, 0);
}

/// Un enfant mourant n'est pas un reste tenu ailleurs : tué par le
/// démontage de son créateur, il finit avant que celui-ci soit mort, et la
/// notification trouve toute la limite revenue (sonde `orphan:` du noyau).
#[test]
fn a_dying_child_ends_before_its_killed_creator_is_notified() {
    let mut k = kernel(2048);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let a = k.sys_process_create(&root, 1024, 1, n, NOTIFIED).unwrap();
    let ap = k.process_of(&root, a).unwrap();
    let b = k.sys_process_create(&ap, 512, 1, 0, 0).unwrap();
    let bp = k.process_of(&ap, b).unwrap();
    // Un démontage long pour l'enfant : des centaines de poignées.
    for _ in 0..300 {
        k.sys_notification_create(&bp).unwrap();
    }
    k.put(bp);
    k.put(ap);
    k.sys_process_kill(&root, a).unwrap();
    while k.reap(0, 1) {
        if k.sys_wait(&root, n, 0).is_ok() {
            assert_eq!(
                k.account(&root).reserved,
                0,
                "notifié avant la fin de son enfant"
            );
            return;
        }
    }
    assert_eq!(k.sys_wait(&root, n, 0), Ok(Waited::Bits(NOTIFIED)));
    assert_eq!(k.account(&root).reserved, 0);
}
