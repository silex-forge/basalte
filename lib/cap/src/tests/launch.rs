//! Ce qu'un processus lancé apprend du noyau (0.12.0, exigences A19 et
//! « bloc de démarrage » de Pyrite) : son identifiant, donné par le noyau
//! et jamais réutilisé, lu par lui-même et par son parent ; le relais de
//! sa propre faute, une fois, vers l'entrée qu'un de ses fils a choisie.

use super::*;

const ME: u64 = basalte_abi::INIT_SELF as u64;

#[test]
fn every_process_has_an_id_from_the_kernel_never_reused() {
    let mut k = kernel(512);
    let root = k.root();
    assert_eq!(k.sys_process_status(&root, ME).unwrap().id, 1, "init : 1");
    let a = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    let b = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    let ia = k.sys_process_status(&root, a).unwrap().id;
    let ib = k.sys_process_status(&root, b).unwrap().id;
    assert!(ia > 1 && ib > ia, "{ia} {ib}");
    // L'enfant lit le même identifiant par sa poignée sur lui-même : le
    // lanceur ne peut pas lui en faire croire un autre.
    let child = k.process_of(&root, a).unwrap();
    assert_eq!(k.sys_process_status(&child, ME).unwrap().id, ia);
    k.put(child);
    // Mort et démonté : le suivant ne reprend pas son identifiant.
    k.sys_process_kill(&root, a).unwrap();
    k.sys_handle_close(&root, a).unwrap();
    settle(&mut k);
    let c = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    assert!(k.sys_process_status(&root, c).unwrap().id > ib);
    k.put(root);
}

#[test]
fn a_fault_handler_is_taken_once_and_only_with_user_addresses() {
    let mut k = kernel(512);
    let root = k.root();
    let h = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let (_, t) = k
        .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    assert_eq!(k.thread_take_fault_handler(&t), None, "aucun par défaut");
    // Adresses hors de la moitié basse canonique : refusées, rien posé.
    for (entry, stack) in [
        (1 << 47, VA),
        (VA, 1 << 47),
        (u64::MAX, VA),
        (VA, 0),
        (VA, 15),
    ] {
        assert_eq!(
            k.thread_set_fault_handler(&t, entry, stack),
            Err(Error::InvalidArgument)
        );
    }
    assert_eq!(k.thread_take_fault_handler(&t), None);
    k.thread_set_fault_handler(&t, VA + 8, VA + 4 * PAGE)
        .unwrap();
    assert_eq!(
        k.thread_take_fault_handler(&t),
        Some((VA + 8, VA + 4 * PAGE))
    );
    // Une seule fois : la faute suivante tue le processus comme avant.
    assert_eq!(k.thread_take_fault_handler(&t), None);
    // Entrée nulle : retire le relais.
    k.thread_set_fault_handler(&t, VA + 8, VA + 4 * PAGE)
        .unwrap();
    k.thread_set_fault_handler(&t, 0, 0).unwrap();
    assert_eq!(k.thread_take_fault_handler(&t), None);
    k.put_thread(t);
    k.put(root);
}

/// Audit 0.28.0, constat C3 : le relais de faute a les bornes de
/// `thread_create` (de `USER_START` à `USER_END`), pas seulement la
/// moitié basse canonique : sous la première page ou dans la page de
/// l'horloge, refusé.
#[test]
fn audit_c3_a_fault_handler_has_the_bounds_of_a_thread() {
    let mut k = kernel(512);
    let root = k.root();
    let h = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let (_, t) = k
        .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    for (entry, stack) in [
        (0x1000, VA),
        (VA, 16),
        (basalte_abi::CLOCK_PAGE, VA),
        (VA, (1 << 47) - 8),
    ] {
        assert_eq!(
            k.thread_set_fault_handler(&t, entry, stack),
            Err(Error::InvalidArgument),
            "{entry:#x} {stack:#x}"
        );
    }
    assert_eq!(k.thread_take_fault_handler(&t), None);
    k.put_thread(t);
}

/// Audit 0.28.0, constat C1 : le relais de faute d'un fil dont le
/// processus meurt (tué par un autre cœur entre la faute et le relais)
/// n'est pas pris : le fil n'est plus jamais repris.
#[test]
fn audit_c1_no_fault_handler_once_the_process_is_dying() {
    let mut k = kernel(512);
    let root = k.root();
    let h = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let (_, t) = k
        .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_set_fault_handler(&t, VA + 8, VA + 4 * PAGE)
        .unwrap();
    k.sys_process_kill(&root, h).unwrap();
    assert!(k.thread_must_end(&t));
    assert_eq!(k.thread_take_fault_handler(&t), None);
    k.put_thread(t);
}
