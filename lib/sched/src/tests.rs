use std::collections::BTreeMap;
use std::vec::Vec;

use super::*;

/// Mots de liaison simulés : (suivant, précédent de roue, suivant de roue,
/// échéance, précédent en file) par fil.
#[derive(Default)]
struct Words(BTreeMap<u64, [u64; 5]>);

impl Words {
    fn get(&self, t: u64, i: usize) -> u64 {
        assert_ne!(t, 0, "fil nul suivi");
        self.0.get(&t).map_or(0, |w| w[i])
    }
    fn set(&mut self, t: u64, i: usize, v: u64) {
        assert_ne!(t, 0, "fil nul écrit");
        self.0.entry(t).or_default()[i] = v;
    }
}

impl Links for Words {
    fn next(&self, t: u64) -> u64 {
        self.get(t, 0)
    }
    fn set_next(&mut self, t: u64, next: u64) {
        self.set(t, 0, next);
    }
    fn prev(&self, t: u64) -> u64 {
        self.get(t, 4)
    }
    fn set_prev(&mut self, t: u64, prev: u64) {
        self.set(t, 4, prev);
    }
}

impl WheelLinks for Words {
    fn wheel_prev(&self, t: u64) -> u64 {
        self.get(t, 1)
    }
    fn set_wheel_prev(&mut self, t: u64, prev: u64) {
        self.set(t, 1, prev);
    }
    fn wheel_next(&self, t: u64) -> u64 {
        self.get(t, 2)
    }
    fn set_wheel_next(&mut self, t: u64, next: u64) {
        self.set(t, 2, next);
    }
    fn deadline(&self, t: u64) -> u64 {
        self.get(t, 3)
    }
    fn set_deadline(&mut self, t: u64, tick: u64) {
        self.set(t, 3, tick);
    }
}

fn band(n: u64) -> Band {
    Band::new(n).unwrap()
}

#[test]
fn bands_are_numbered_zero_to_three() {
    assert_eq!(Band::new(3).map(Band::number), Some(3));
    assert_eq!(Band::new(4), None);
    assert_eq!(Band::new(u64::MAX), None);
}

#[test]
fn the_most_urgent_band_wins_and_each_band_is_first_in_first_out() {
    let mut l = Words::default();
    let mut q = RunQueues::new();
    assert_eq!(q.pop(&mut l), None);
    q.push(&mut l, 30, band(3));
    q.push(&mut l, 10, band(1));
    q.push(&mut l, 31, band(3));
    q.push(&mut l, 11, band(1));
    q.push(&mut l, 20, band(2));
    let order: Vec<u64> = core::iter::from_fn(|| q.pop(&mut l).map(|(t, _)| t)).collect();
    assert_eq!(order, [10, 11, 20, 30, 31]);
    assert_eq!(q.best(), None);
    // La file vidée resservit (queue remise à zéro).
    q.push(&mut l, 40, band(0));
    assert_eq!(q.pop(&mut l), Some((40, band(0))));
}

#[test]
fn a_thread_leaves_its_queue_from_any_position() {
    let mut l = Words::default();
    let mut q = RunQueues::new();
    for t in [1, 2, 3, 4] {
        q.push(&mut l, t, band(2));
    }
    q.remove(&mut l, 2, band(2)); // milieu
    q.remove(&mut l, 1, band(2)); // tête
    q.remove(&mut l, 4, band(2)); // queue
    q.push(&mut l, 5, band(2));
    let order: Vec<u64> = core::iter::from_fn(|| q.pop(&mut l).map(|(t, _)| t)).collect();
    assert_eq!(order, [3, 5]);
    for t in 1..=5 {
        assert_eq!((l.next(t), l.prev(t)), (0, 0), "liens de {t} effacés");
    }
    q.push(&mut l, 6, band(1));
    q.remove(&mut l, 6, band(1)); // seul
    assert_eq!(q.best(), None);
}

#[test]
fn round_robin_preempts_at_equal_band_never_for_a_less_urgent_one() {
    let mut l = Words::default();
    let mut q = RunQueues::new();
    assert!(!q.preempt_at_tick(Some(band(2))), "rien de prêt");
    assert!(!q.preempt_at_tick(None));
    q.push(&mut l, 7, band(3));
    assert!(!q.preempt_at_tick(Some(band(2))), "moins prioritaire");
    assert!(q.preempt_at_tick(None), "repos");
    q.push(&mut l, 8, band(2));
    assert!(q.preempt_at_tick(Some(band(2))), "tourniquet à bande égale");
    assert!(q.preempt_at_tick(Some(band(3))));
    // Deux fils qui ne cèdent jamais alternent à chaque battement.
    let mut current = (5, band(2));
    let mut ran = Vec::new();
    for _ in 0..4 {
        if q.preempt_at_tick(Some(current.1)) {
            q.push(&mut l, current.0, current.1);
            current = q.pop(&mut l).unwrap();
        }
        ran.push(current.0);
    }
    assert_eq!(ran, [8, 5, 8, 5]);
}

#[test]
fn a_wake_preempts_only_for_a_strictly_more_urgent_band() {
    assert!(preempt_on_wake(band(1), Some(band(2))));
    assert!(!preempt_on_wake(band(2), Some(band(2))));
    assert!(!preempt_on_wake(band(3), Some(band(2))));
    assert!(preempt_on_wake(band(3), None));
}

#[test]
fn deadlines_round_up_to_the_next_tick() {
    assert_eq!(tick_at_or_after(0), 0);
    assert_eq!(tick_at_or_after(1), 1);
    assert_eq!(tick_at_or_after(TICK_NS), 1);
    assert_eq!(tick_at_or_after(TICK_NS + 1), 2);
    assert_eq!(tick_at_or_after(u64::MAX), u64::MAX.div_ceil(TICK_NS));
}

/// Avance la roue battement par battement jusqu'à `last` ; rend, pour
/// chaque fil réveillé, le battement de son réveil.
fn run(w: &mut Wheel, l: &mut Words, last: u64) -> BTreeMap<u64, u64> {
    let mut woken = BTreeMap::new();
    for tick in w.now() + 1..=last {
        w.advance(l, tick, u64::MAX, |_, t| {
            assert!(woken.insert(t, tick).is_none(), "{t} deux fois")
        });
    }
    woken
}

#[test]
fn the_wheel_never_wakes_early_nor_late_even_beyond_one_turn() {
    let mut l = Words::default();
    let mut w = Wheel::new();
    // Échéances dans la même case (modulo 256) à des tours différents.
    let deadlines = [1, 2, 255, 256, 257, 513, 1000, 1 + 3 * WHEEL_SLOTS];
    for (i, &d) in deadlines.iter().enumerate() {
        w.insert(&mut l, 100 + i as u64, d);
    }
    let woken = run(&mut w, &mut l, 2000);
    for (i, &d) in deadlines.iter().enumerate() {
        assert_eq!(woken.get(&(100 + i as u64)), Some(&d), "échéance {d}");
    }
}

#[test]
fn a_jump_of_many_ticks_wakes_every_due_thread_and_only_those() {
    let mut l = Words::default();
    let mut w = Wheel::new();
    for t in 1..=600 {
        w.insert(&mut l, t, t);
    }
    let mut woken = Vec::new();
    w.advance(&mut l, 450, u64::MAX, |_, t| woken.push(t));
    woken.sort_unstable();
    assert_eq!(woken, (1..=450).collect::<Vec<_>>());
    let mut rest = Vec::new();
    w.advance(&mut l, 10_000, u64::MAX, |_, t| rest.push(t));
    rest.sort_unstable();
    assert_eq!(rest, (451..=600).collect::<Vec<_>>());
}

/// Défaut de 0.4.53 (relecture, I3) : tous les échus d'un battement
/// étaient servis d'un coup. Au plus `limit` par appel ; le reste aux
/// appels suivants, sans perte, en reprenant la case arrêtée.
#[test]
fn expirations_are_bounded_per_call_and_the_rest_follows() {
    let mut l = Words::default();
    let mut w = Wheel::new();
    for t in 1..=200 {
        w.insert(&mut l, t, 7);
    }
    // Un échu plus tard dans la roue, et un non échu dans la même case.
    w.insert(&mut l, 500, 9);
    w.insert(&mut l, 501, 7 + WHEEL_SLOTS);
    let mut woken = Vec::new();
    let mut calls = 0;
    let mut tick = 10;
    while w.advance(&mut l, tick, 64, |_, t| woken.push(t)) {
        calls += 1;
        assert!(woken.len() <= 64 * calls);
        tick += 1;
    }
    assert_eq!(calls, 3, "200 + 1 échus servis par tranches de 64");
    woken.sort_unstable();
    let mut want: Vec<u64> = (1..=200).collect();
    want.push(500);
    assert_eq!(woken, want);
    // Le non échu attend son tour de roue.
    let mut later = Vec::new();
    w.advance(&mut l, 7 + WHEEL_SLOTS, 64, |_, t| later.push(t));
    assert_eq!(later, [501]);
}

#[test]
fn a_removed_thread_is_never_woken_and_its_neighbours_are() {
    let mut l = Words::default();
    let mut w = Wheel::new();
    // Trois fils dans la même case : retrait en tête, au milieu, en queue.
    for (head, middle, tail) in [(1, 2, 3), (4, 5, 6), (7, 8, 9)] {
        for t in [tail, middle, head] {
            w.insert(&mut l, t, 40);
        }
    }
    w.remove(&mut l, 9);
    w.remove(&mut l, 5);
    w.remove(&mut l, 1);
    let woken = run(&mut w, &mut l, 60);
    let mut got: Vec<u64> = woken.keys().copied().collect();
    got.sort_unstable();
    assert_eq!(got, [2, 3, 4, 6, 7, 8]);
    assert!(woken.values().all(|&t| t == 40));
}

#[test]
fn a_wheel_is_empty_only_without_any_inscribed_thread() {
    let mut l = Words::default();
    let mut w = Wheel::new();
    assert!(w.is_empty());
    // Dernière case : toute la roue est lue.
    w.insert(&mut l, 1, WHEEL_SLOTS - 1);
    assert!(!w.is_empty());
    assert_eq!(w.head(WHEEL_SLOTS - 1), 1);
    assert_eq!(w.head(2 * WHEEL_SLOTS - 1), 1, "case modulo la taille");
    assert_eq!(w.head(0), 0);
    w.remove(&mut l, 1);
    assert_eq!(w.head(WHEEL_SLOTS - 1), 0);
    assert!(w.is_empty());
    w.insert(&mut l, 2, 3);
    run(&mut w, &mut l, 3);
    assert!(w.is_empty(), "échu, donc sorti");
}

#[test]
fn a_deadline_already_served_fires_at_the_next_tick() {
    let mut l = Words::default();
    let mut w = Wheel::new();
    w.advance(&mut l, 50, u64::MAX, |_, _| panic!("roue vide"));
    w.insert(&mut l, 1, 10);
    let mut woken = Vec::new();
    w.advance(&mut l, 51, u64::MAX, |_, t| woken.push(t));
    assert_eq!(woken, [1]);
}

#[test]
fn time_is_computed_on_128_bits_and_never_goes_back() {
    let hz = 3_000_000_000;
    assert_eq!(elapsed_ns(0, hz, hz), 1_000_000_000);
    // Dix ans à 3 GHz : le produit dépasse 64 bits.
    let ten_years = 10 * 365 * 86_400 * hz;
    assert_eq!(
        elapsed_ns(0, ten_years, hz),
        10 * 365 * 86_400 * 1_000_000_000
    );
    assert_eq!(elapsed_ns(5, 4, hz), 0);
    assert_eq!(elapsed_ns(0, u64::MAX, 1), u64::MAX);
    assert_eq!(elapsed_ns(0, 10, 0), 0);
    assert_eq!(utc_ns(7, 100, 100 + hz, hz), 7 + 1_000_000_000);
    assert_eq!(utc_ns(u64::MAX, 0, hz, hz), u64::MAX);
}

#[test]
fn queues_stored_as_words_and_read_back_are_the_same_lists() {
    let mut l = Words::default();
    let mut aside = RunQueues::new();
    aside.push(&mut l, 2, band(2));
    aside.push(&mut l, 3, band(2));
    aside.push(&mut l, 4, band(0));
    // Mots rangés ailleurs (liste de fils mis de côté d'un groupe), puis
    // relus : même liste, liens arrière justes (un fil sort du milieu).
    let (head, tail) = aside.parts();
    let mut q = RunQueues::from_parts(head, tail);
    q.remove(&mut l, 3, band(2));
    q.push(&mut l, 5, band(2));
    let order: Vec<u64> = core::iter::from_fn(|| q.pop(&mut l).map(|(t, _)| t)).collect();
    assert_eq!(order, [4, 2, 5]);
    assert_eq!(q.parts(), ([0; BANDS], [0; BANDS]));
}

const MS: u64 = 1_000_000;

#[test]
fn a_budget_is_bounded_in_time_and_period() {
    assert!(Budget::new(10 * MS, 100 * MS, 0).is_some());
    assert!(Budget::new(64 * 10_000 * MS, 10_000 * MS, 0).is_some());
    for (time, period) in [
        (10 * MS, 100 * MS - 1),
        (10 * MS, 10_000 * MS + 1),
        (10 * MS - 1, 100 * MS),
        (64 * 100 * MS + 1, 100 * MS),
        (0, 0),
        (u64::MAX, u64::MAX),
        (u64::MAX, 100 * MS),
    ] {
        assert_eq!(Budget::new(time, period, 0), None, "{time} par {period}");
    }
    // Période en battements entiers (précision : un battement).
    let b = Budget::new(20 * MS, 105 * MS, 7).unwrap();
    assert_eq!((b.period_ticks, b.end_tick, b.used_ns), (10, 17, 0));
}

#[test]
fn a_budget_runs_out_then_refills_at_the_next_period() {
    let mut b = Budget::new(20 * MS, 100 * MS, 0).unwrap();
    b.charge(10 * MS);
    b.roll(5);
    assert!(!b.exhausted());
    b.charge(10 * MS);
    assert!(b.exhausted());
    b.roll(9);
    assert!(b.exhausted(), "pas de recharge avant la fin de la période");
    b.roll(10);
    assert!(!b.exhausted());
    assert_eq!((b.used_ns, b.end_tick), (0, 20));
}

#[test]
fn an_overrun_is_paid_in_the_next_period_but_never_more_than_one() {
    let mut b = Budget::new(20 * MS, 100 * MS, 0).unwrap();
    b.charge(25 * MS);
    b.roll(10);
    assert_eq!(b.used_ns, 5 * MS);
    // Une dette énorme (battements perdus) ne coûte qu'une période.
    b.charge(u64::MAX);
    assert_eq!(b.used_ns, u64::MAX);
    b.roll(20);
    assert_eq!(b.used_ns, 20 * MS);
    assert!(b.exhausted());
    b.roll(30);
    assert!(!b.exhausted());
}

#[test]
fn a_long_pause_rolls_every_missed_period_at_once() {
    let mut b = Budget::new(20 * MS, 100 * MS, 0).unwrap();
    b.charge(20 * MS);
    b.roll(1_005);
    assert_eq!((b.used_ns, b.end_tick), (0, 1_010));
    // Bornes extrêmes : rien ne déborde.
    b.roll(u64::MAX);
    assert_eq!(b.used_ns, 0);
    assert!(b.end_tick > u64::MAX - 1_000 || b.end_tick == u64::MAX);
    b.roll(u64::MAX);
    assert!(!b.exhausted());
}
