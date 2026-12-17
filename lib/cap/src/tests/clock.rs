use super::*;

use basalte_abi::{CLOCK_PAGE, CLOCK_TSC, CLOCK_WORDS, clock_read, clock_words};

const HZ: u64 = 3_000_000_000;

fn with_clock() -> (Kernel<TestMachine>, ProcessRef, u64) {
    let mut k = kernel(256);
    let root = k.root();
    let frame = k.machine.alloc_frame().unwrap();
    k.install_clock(frame, 7_000, HZ, true).unwrap();
    (k, root, frame)
}

/// A24 (0.15.0) : la page est posée une fois, dans une trame alignée ;
/// elle porte les mots de `clock_words`, rien d'autre.
#[test]
fn the_clock_page_is_published_once() {
    let mut k = kernel(256);
    let frame = k.machine.alloc_frame().unwrap();
    assert_eq!(
        k.install_clock(0, 1, HZ, false),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.install_clock(frame + 8, 1, HZ, false),
        Err(Error::InvalidArgument)
    );
    assert_eq!(k.clock_frame(), 0);
    k.install_clock(frame, 7_000, HZ, true).unwrap();
    assert_eq!(k.install_clock(frame, 1, HZ, false), Err(Error::Busy));
    let words: [u64; CLOCK_WORDS] = core::array::from_fn(|i| k.r(frame + 8 * i as u64));
    assert_eq!(words, clock_words(2, 7_000, HZ, true));
    assert_ne!(words[1] & CLOCK_TSC, 0);
    assert!((CLOCK_WORDS as u64..PAGE / 8).all(|i| k.r(frame + 8 * i) == 0));
    // Ce que lit un processus : l'horloge du noyau, au même TSC.
    let now = 7_000 + 5 * HZ;
    assert_eq!(
        clock_read(|i| words[i], || now),
        Some(basalte_sched::TscScale::new(HZ).ns(now - 7_000))
    );
}

/// La page se projette à sa première lecture, en lecture seule et jamais
/// exécutable, dans tout espace ; écrire ou exécuter, ou fauter encore
/// sur la page présente, est refusé ; rien ne la projette ni ne la retire
/// par `memory_map`, `memory_protect` ou `memory_unmap`. Avant la pose :
/// hors de l'espace, comme avant 0.15.0.
#[test]
fn the_clock_page_is_mapped_read_only_on_first_read() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    assert_eq!(k.user_fault(&cp, CLOCK_PAGE, R), Err(Error::BadAddress));
    let frame = k.machine.alloc_frame().unwrap();
    k.install_clock(frame, 7_000, HZ, false).unwrap();
    for access in [R | W, R | X, W] {
        assert_eq!(
            k.user_fault(&cp, CLOCK_PAGE + 8, access),
            Err(Error::AccessDenied)
        );
    }
    assert!(!k.clock_mapped(&cp));
    k.user_fault(&cp, CLOCK_PAGE + 24, R).unwrap();
    assert!(k.clock_mapped(&cp));
    let e = k.translate(&cp, CLOCK_PAGE).unwrap();
    assert_eq!(e & PTE_ADDRESS, frame);
    assert_eq!(e & 2, 0, "inscriptible");
    assert_ne!(e & 4, 0, "pas pour l'anneau 3");
    assert_ne!(e & (1 << 63), 0, "exécutable");
    // Déjà là : la faute d'un fil devancé par un autre cœur (0.16.0)
    // reprend ; écrire ou exécuter reste refusé.
    k.user_fault(&cp, CLOCK_PAGE, R).unwrap();
    assert_eq!(k.translate(&cp, CLOCK_PAGE), Some(e));
    for access in [R | W, R | X] {
        assert_eq!(
            k.user_fault(&cp, CLOCK_PAGE, access),
            Err(Error::AccessDenied)
        );
    }
    // Le processus racine aussi, sa propre page.
    k.user_fault(&root, CLOCK_PAGE, R).unwrap();
    assert_eq!(k.translate(&root, CLOCK_PAGE).unwrap() & PTE_ADDRESS, frame);
    // Hors de ce qu'un processus projette.
    let m = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    assert!(
        k.sys_memory_map(&root, child, m, CLOCK_PAGE, 0, 1, R)
            .is_err()
    );
    assert!(k.sys_memory_unmap(&root, child, CLOCK_PAGE, 1).is_err());
    assert!(
        k.sys_memory_protect(&root, child, CLOCK_PAGE, 1, R | W)
            .is_err()
    );
    assert!(k.clock_mapped(&cp));
    // Juste sous la page : une projection ordinaire, qui ne la touche pas.
    let below = CLOCK_PAGE - PAGE;
    k.sys_memory_map(&root, child, m, below, 0, 1, R | W)
        .unwrap();
    k.user_fault(&cp, below, R | W).unwrap();
    k.sys_memory_unmap(&root, child, below, 1).unwrap();
    assert!(k.clock_mapped(&cp));
    check(&k, &[&root, &cp]);
}

/// Un processus qui a lu l'horloge meurt : ses tables reviennent toutes,
/// la trame de l'horloge jamais (gardée par le noyau, toujours publiée).
#[test]
fn a_dying_reader_returns_its_tables_and_never_the_clock_frame() {
    let (mut k, root, frame) = with_clock();
    let start = (k.account(&root), k.machine.free_frames());
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    k.user_fault(&cp, CLOCK_PAGE, R).unwrap();
    let m = k.sys_memory_create(&root, 2, 0, child).unwrap();
    k.sys_memory_map(&root, child, m, CLOCK_PAGE - 2 * PAGE, 0, 2, R)
        .unwrap();
    k.sys_handle_close(&root, m).unwrap();
    k.put(cp);
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    assert!(k.machine.is_taken(frame));
    assert_eq!(k.r(frame + 8), clock_words(2, 7_000, HZ, true)[1]);
}
