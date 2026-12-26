//! Échéances plus fines que le battement (0.39.0, demande B-BATTEMENT de
//! l'assemblage), et les écritures en battements des essais plus anciens.
use super::*;
use basalte_sched::{FINE_NS, TICK_NS};

/// Le service au début du battement `tick`, pour les essais qui ne
/// comptent qu'en battements.
impl Kernel<TestMachine> {
    pub(super) fn thread_tick(&mut self, cpu: usize, tick: u64) -> bool {
        self.serve_deadlines(cpu, tick * TICK_NS)
    }
    pub(super) fn served_at_tick(&mut self, cpu: usize, tick: u64) -> bool {
        self.serve_tick(cpu, tick * TICK_NS)
    }
    pub(super) fn idle_at_tick(&mut self, cpu: usize, tick: u64) -> bool {
        self.serve_idle(cpu, tick * TICK_NS)
    }
    pub(super) fn present_at_tick(&mut self, cpu: usize, tick: u64) -> &mut Self {
        self.set_present(cpu, tick * TICK_NS)
    }
}

/// Fils échus rendus prêts, finis et comptés.
fn woken(k: &mut Kernel<TestMachine>) -> usize {
    let mut n = 0;
    while let Some(t) = k.thread_pick(0) {
        assert_eq!(k.thread_take_result(&t), Some((Error::TimedOut.code(), 0)));
        k.thread_finished(t);
        n += 1;
    }
    n
}

fn close(mut k: Kernel<TestMachine>, root: ProcessRef, handles: &[u64]) {
    for &h in handles {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Le défaut mesuré par l'assemblage : une attente bornée à 5 ms rendait la
/// main au battement suivant. Elle finit à son échéance, arrondie
/// au-dessus à 10 µs ; jamais avant ; et [`Kernel::next_event`] dit quand.
#[test]
fn a_deadline_is_served_at_its_time_not_at_the_next_tick() {
    // Dans le battement présent, le suivant, l'étage proche de la roue et
    // l'étage lointain.
    for deadline in [5 * MS, 5 * MS + 1, 13 * MS + 7, 57 * MS, 4_321 * MS + 999] {
        let mut k = kernel(4096);
        let root = k.root();
        k.serve_deadlines(0, 1);
        let n = k.sys_notification_create(&root).unwrap();
        let (child, _) = waiting_child(&mut k, &root, n, 1, deadline);
        let due = deadline.div_ceil(FINE_NS) * FINE_NS;
        // Les battements d'un cœur, à une phase quelconque de l'horloge.
        let mut at = 3 * MS + 123;
        while at < deadline {
            assert!(!k.serve_deadlines(0, at));
            assert_eq!(woken(&mut k), 0, "{deadline} servie à {at}");
            let next = k.next_event();
            assert!(next.is_none_or(|e| e == due), "{next:?} pour {due}");
            assert!(
                next.is_some() || due > at + TICK_NS,
                "{due} : aucun battement avant, et minuterie non armée"
            );
            at += TICK_NS;
        }
        k.serve_deadlines(0, deadline - 1);
        assert_eq!(woken(&mut k), 0, "{deadline} servie en avance");
        assert_eq!(k.next_event(), Some(due));
        k.serve_deadlines(0, due);
        assert_eq!(woken(&mut k), 1, "{deadline} pas servie à l'heure");
        assert_eq!(k.next_event(), None);
        close(k, root, &[child, n]);
    }
}

/// Une attente finie avant son échéance n'en laisse rien : ni fil, ni
/// prochaine échéance.
#[test]
fn a_wait_ended_early_leaves_no_event() {
    let mut k = kernel(4096);
    let root = k.root();
    k.serve_deadlines(0, 1);
    let n = k.sys_notification_create(&root).unwrap();
    let (child, _) = waiting_child(&mut k, &root, n, 1, 5 * MS);
    assert!(k.deadlines_armed());
    assert_eq!(k.next_event(), Some(5 * MS));
    k.sys_notify(&root, 0, n, 1).unwrap();
    assert_eq!(k.next_event(), None);
    assert!(!k.deadlines_armed());
    let t = k.thread_pick(0).unwrap();
    assert_eq!(k.thread_take_result(&t), Some((basalte_abi::SUCCESS, 1)));
    k.thread_finished(t);
    k.serve_deadlines(0, 6 * MS);
    assert_eq!(k.thread_pick(0), None);
    close(k, root, &[child, n]);
}

/// Une foule échue à la fois : au plus `WAKE_STEP` réveils par service, le
/// reste dû aussitôt ; l'horloge des budgets avance quand même.
#[test]
fn a_crowd_due_at_once_is_served_by_steps_and_stays_due() {
    for deadline in [5 * MS, 35 * MS] {
        let mut k = kernel(8192);
        let root = k.root();
        k.serve_deadlines(0, 1);
        let n = k.sys_notification_create(&root).unwrap();
        let count = 2 * WAKE_STEP as usize + 5;
        let (child, _) = waiting_child(&mut k, &root, n, count, deadline);
        let at = deadline + 3;
        assert!(k.serve_deadlines(0, at));
        assert_eq!(woken(&mut k), WAKE_STEP as usize);
        assert!(k.next_event().unwrap() <= at, "le reste est dû");
        assert_eq!(k.ticks, at / TICK_NS);
        assert!(k.serve_deadlines(0, at));
        assert_eq!(woken(&mut k), WAKE_STEP as usize);
        assert!(!k.serve_deadlines(0, at));
        assert_eq!(woken(&mut k), 5);
        assert_eq!(k.next_event(), None);
        close(k, root, &[child, n]);
    }
}

/// Le passage direct ne saute aucune échéance passée : il est refusé dès
/// qu'une est due, même dans un battement déjà servi.
#[test]
fn the_fast_path_waits_for_a_deadline_due_within_the_tick() {
    let mut k = kernel(4096);
    let root = k.root();
    k.serve_tick(0, 1);
    k.set_present(0, 6 * MS);
    let n = k.sys_notification_create(&root).unwrap();
    let (child, _) = waiting_child(&mut k, &root, n, 1, 5 * MS);
    k.set_present(0, 5 * MS - 1);
    assert!(k.tick_quiet(0), "rien n'est dû");
    k.set_present(0, 5 * MS);
    assert!(!k.tick_quiet(0), "une échéance passée attend son service");
    k.serve_tick(0, 5 * MS);
    assert!(k.tick_quiet(0));
    assert_eq!(woken(&mut k), 1);
    close(k, root, &[child, n]);
}

/// Le service dit de combien la plus ancienne était en retard : le noyau y
/// voit une échéance que nul cœur n'attendait. Une foule servie par pas
/// n'en est pas une.
#[test]
fn a_service_tells_how_late_it_came() {
    let mut k = kernel(8192);
    let root = k.root();
    k.serve_deadlines(0, 1);
    let n = k.sys_notification_create(&root).unwrap();
    let (a, _) = waiting_child(&mut k, &root, n, 1, 5 * MS);
    let (b, _) = waiting_child(&mut k, &root, n, 1, 6 * MS);
    k.serve_deadlines(0, 4 * MS);
    assert_eq!(k.overdue(), 0);
    k.serve_deadlines(0, 9 * MS);
    assert_eq!(k.overdue(), 4 * MS);
    k.serve_deadlines(0, 9 * MS);
    assert_eq!(k.overdue(), 0, "un service qui n'a rien servi");
    assert_eq!(woken(&mut k), 2);
    // Encore dans la roue quand l'horloge la dépasse d'un coup.
    let (c, _) = waiting_child(&mut k, &root, n, 1, 100 * MS);
    k.next_event();
    k.serve_deadlines(0, 103 * MS);
    assert_eq!((woken(&mut k), k.overdue()), (1, 3 * MS));
    let count = WAKE_STEP as usize + 1;
    let (d, _) = waiting_child(&mut k, &root, n, count, 110 * MS);
    assert!(k.serve_deadlines(0, 110 * MS));
    assert!(!k.serve_deadlines(0, 115 * MS));
    assert_eq!(k.overdue(), 0, "la fin d'une foule");
    assert_eq!(woken(&mut k), count);
    close(k, root, &[a, b, c, d, n]);
}

/// Un battement sans aucun service ne laisse pas une échéance dans la
/// roue : elle est passée à l'étage fin deux battements d'avance.
#[test]
fn a_tick_without_service_still_hands_over_its_deadlines() {
    let mut k = kernel(4096);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let due = 40 * MS + 10_000;
    let (child, _) = waiting_child(&mut k, &root, n, 1, due);
    // Le battement 2 est servi, le 3 ne l'est pas.
    k.serve_deadlines(0, 20 * MS);
    assert_eq!(k.next_event(), Some(due));
    k.serve_deadlines(0, due);
    assert_eq!((woken(&mut k), k.overdue()), (1, 0));
    close(k, root, &[child, n]);
}

/// Seconde relecture de 0.39.0 : une échéance déjà passée quand elle est
/// demandée, servie par ce même appel, n'est en retard pour personne ; une
/// fois confiée à une minuterie, elle l'est.
#[test]
fn a_deadline_asked_for_too_late_is_no_lost_deadline() {
    let mut k = kernel(4096);
    let root = k.root();
    k.serve_deadlines(0, 1);
    let n = k.sys_notification_create(&root).unwrap();
    let (a, _) = waiting_child(&mut k, &root, n, 1, 5 * MS);
    k.serve_deadlines(0, 9 * MS);
    assert_eq!((woken(&mut k), k.overdue()), (1, 0), "jamais confiée");
    let (b, _) = waiting_child(&mut k, &root, n, 1, 12 * MS);
    assert_eq!(k.next_event(), Some(12 * MS));
    k.serve_deadlines(0, 15 * MS);
    assert_eq!((woken(&mut k), k.overdue()), (1, 3 * MS), "confiée");
    // Celle d'un autre reste comptée.
    let (c, _) = waiting_child(&mut k, &root, n, 1, 22 * MS);
    k.next_event();
    let (d, _) = waiting_child(&mut k, &root, n, 1, 21 * MS);
    k.serve_deadlines(0, 25 * MS);
    assert_eq!((woken(&mut k), k.overdue()), (2, 3 * MS));
    close(k, root, &[a, b, c, d, n]);
}
