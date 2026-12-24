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
    // Dernière case de chaque étage : toute la roue est lue.
    for deadline in [WHEEL_SLOTS - 1, 128 * 127 + 5] {
        w.insert(&mut l, 1, deadline);
        assert!(!w.is_empty());
        assert_eq!(w.heads().filter(|&h| h != 0).collect::<Vec<_>>(), [1]);
        w.remove(&mut l, 1);
        assert!(w.is_empty());
    }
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

/// Générateur pseudo-aléatoire déterministe (xorshift64*).
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// La conversion par réciproque rend exactement la division sur 128 bits.
fn same_as_division(hz: u64, cycles: u64) {
    assert_eq!(
        TscScale::new(hz).ns(cycles),
        elapsed_ns(0, cycles, hz),
        "hz {hz}, cycles {cycles}"
    );
}

#[test]
fn the_reciprocal_conversion_equals_the_division_on_the_whole_range() {
    // Bornes : fréquence nulle, 1, puissances de deux et voisines, extrêmes ;
    // cycles nuls, extrêmes, et autour du seuil de saturation.
    let mut hzs = std::vec![
        0,
        1,
        2,
        3,
        999_999_999,
        1_000_000_000,
        1_000_000_001,
        u64::MAX
    ];
    hzs.extend((0..64).flat_map(|b| [1u64 << b, (1u64 << b).wrapping_sub(1), (1 << b) + 1]));
    for &hz in &hzs {
        for c in [0, 1, 2, u64::MAX, u64::MAX - 1, 1 << 63] {
            same_as_division(hz, c);
        }
        if hz != 0 {
            // Plus grand nombre de cycles qui ne sature pas, et le suivant.
            let edge = (u128::from(hz) * (1u128 << 64)).div_ceil(1_000_000_000);
            for c in [edge.saturating_sub(1), edge, edge + 1] {
                if let Ok(c) = u64::try_from(c) {
                    same_as_division(hz, c);
                }
            }
        }
    }
    let rounds = if cfg!(miri) { 2_000 } else { 2_000_000 };
    let mut rng = Xorshift(0x005E_ED0F_CAFE);
    for i in 0..rounds {
        // Fréquences de toute la plage, et souvent plausibles (1 MHz à 10 GHz).
        let hz = match i % 3 {
            0 => rng.next(),
            1 => 1_000_000 + rng.next() % 10_000_000_000,
            _ => rng.next() >> (rng.next() % 64),
        };
        // Cycles de toute la plage, petits, et juste autour d'un multiple :
        // là où l'arrondi à l'inférieur change.
        let r = rng.next();
        let cycles = match i % 4 {
            0 => r,
            1 => r >> (rng.next() % 64),
            _ if hz != 0 => {
                let q = u128::from(rng.next() >> (rng.next() % 64));
                let at = (q * u128::from(hz)).div_ceil(1_000_000_000);
                u64::try_from(at)
                    .unwrap_or(r)
                    .wrapping_add(rng.next() % 3)
                    .wrapping_sub(1)
            }
            _ => r,
        };
        same_as_division(hz, cycles);
    }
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

/// Liens qui comptent les lectures de `wheel_next` (un maillon parcouru).
#[derive(Default)]
struct Counted {
    words: Words,
    read: core::cell::Cell<u64>,
}

impl WheelLinks for Counted {
    fn wheel_prev(&self, t: u64) -> u64 {
        self.words.wheel_prev(t)
    }
    fn set_wheel_prev(&mut self, t: u64, prev: u64) {
        self.words.set_wheel_prev(t, prev);
    }
    fn wheel_next(&self, t: u64) -> u64 {
        self.read.set(self.read.get() + 1);
        self.words.wheel_next(t)
    }
    fn set_wheel_next(&mut self, t: u64, next: u64) {
        self.words.set_wheel_next(t, next);
    }
    fn deadline(&self, t: u64) -> u64 {
        self.words.deadline(t)
    }
    fn set_deadline(&mut self, t: u64, tick: u64) {
        self.words.set_deadline(t, tick);
    }
}

/// C3 de l'audit (0.36.0) : N échéances lointaines d'une même case ne
/// coûtent rien aux battements qui ne les servent pas, et le travail d'un
/// battement ne dépend pas de N. Le voisin à échéance proche est à l'heure.
#[test]
fn far_deadlines_in_one_slot_never_lengthen_a_tick() {
    // Sous Miri, moins de tours et de fils, toujours plus que `FAR_STEP`.
    let (turns, many) = if cfg!(miri) { (3, 400) } else { (40, 10_000) };
    let far = turns * WHEEL_SLOTS + 7;
    for n in [200u64, many] {
        let mut l = Counted::default();
        let mut w = Wheel::new();
        for t in 1..=n {
            w.insert(&mut l, t, far);
        }
        let mut served = 0;
        let mut worst = 0;
        for tick in 1..=far + n / 64 + 1 {
            // Le témoin se rendort pour deux battements, sans fin.
            if tick % 3 == 1 {
                w.insert(&mut l, n + 1, tick + 2);
            }
            l.read.set(0);
            let mut witness = false;
            w.advance(&mut l, tick, 64, |_, t| match t == n + 1 {
                true => witness = true,
                false => served += 1,
            });
            worst = worst.max(l.read.get());
            assert!(tick > far || witness == (tick % 3 == 0), "témoin, {tick}");
            assert!(tick >= far || served == 0, "en avance, {tick}");
        }
        assert_eq!(served, n);
        // Lecture, puis deux au plus par retrait (celui de l'étage lointain,
        // celui de l'échu).
        assert!(worst <= 2 * FAR_STEP + 2 * 65, "{worst} lectures pour {n}");
    }
}

/// La roue contre un modèle trié : inscriptions, retraits, battements
/// sautés et bornes au hasard ; personne en avance, personne perdu, et à
/// l'heure quand aucune borne n'a arrêté le service.
#[test]
fn the_wheel_agrees_with_a_sorted_model() {
    for seed in 1..=if cfg!(miri) { 2u64 } else { 60 } {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rand = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let mut l = Words::default();
        let mut w = Wheel::new();
        let mut model: BTreeMap<u64, u64> = BTreeMap::new();
        let (mut tick, mut next) = (0, 1);
        for _ in 0..if cfg!(miri) { 300 } else { 6_000 } {
            match rand(8) {
                0..=3 => {
                    let range = [3, 300, 5_000, 60_000][rand(4) as usize];
                    let deadline = tick + rand(range);
                    w.insert(&mut l, next, deadline);
                    model.insert(next, deadline.max(w.now() + 1));
                    next += 1;
                }
                4 if !model.is_empty() => {
                    let i = rand(model.len() as u64) as usize;
                    let t = *model.keys().nth(i).unwrap();
                    w.remove(&mut l, t);
                    model.remove(&t);
                }
                _ => {
                    tick += match rand(200) {
                        0 => rand(40_000),
                        1..=5 => rand(700),
                        _ => 1,
                    };
                    let limit = 1 + rand(6);
                    let mut woken = Vec::new();
                    let more = w.advance(&mut l, tick, limit, |_, t| woken.push(t));
                    assert!(woken.len() as u64 <= limit);
                    for t in woken {
                        let d = model.remove(&t).expect("deux fois");
                        assert!(d <= tick, "graine {seed} : {t} en avance");
                    }
                    let late = model.values().filter(|&&d| d <= tick).count();
                    assert!(more || late == 0, "graine {seed} : {late} oubliés à {tick}");
                }
            }
            assert_eq!(w.is_empty(), model.is_empty());
        }
        // Tout le monde finit par sortir.
        while !model.is_empty() {
            tick += 1;
            w.advance(&mut l, tick, 64, |_, t| {
                assert!(model.remove(&t).unwrap() <= tick);
            });
        }
        assert!(w.is_empty());
    }
}

/// Relecture de la 0.36.0 (M1) : 129 fils d'une même case lointaine, dont
/// le plus ancien est retiré puis réinscrit un tour lointain plus loin à
/// chaque battement. Le retrait vide la fin de la case, où est le curseur :
/// la lecture doit finir là, pas recommencer, sinon aucune période suivante
/// n'est vidée et les échéances lointaines des autres ne viennent jamais.
#[test]
fn a_thread_rearmed_at_every_tick_never_holds_back_far_deadlines() {
    let turn = PERIOD * FAR_SLOTS;
    let crowd = FAR_STEP + 1;
    let witness = crowd + 1;
    let due = 20 * PERIOD + 5;
    let mut l = Words::default();
    let mut w = Wheel::new();
    w.insert(&mut l, witness, due);
    // La foule, dans la première case que la roue relit : la plus ancienne
    // est au bout de la chaîne.
    for t in 1..=crowd {
        w.insert(&mut l, t, turn + 2 * PERIOD);
    }
    let mut served = None;
    for tick in 1..=due + WHEEL_SLOTS {
        w.advance(&mut l, tick, 64, |_, t| {
            assert_eq!(t, witness, "la foule n'est pas due");
            served = Some(tick);
        });
        let oldest = (tick - 1) % crowd + 1;
        w.remove(&mut l, oldest);
        w.insert(&mut l, oldest, turn + 2 * PERIOD);
    }
    assert_eq!(served, Some(due));
}

/// Propriété de la roue : quels que soient les retraits, et d'abord ceux
/// des fils sous le curseur de lecture, une échéance est servie à son
/// battement (moins de `FAR_STEP * PERIOD` fils par case, borne de service
/// jamais atteinte), donc jamais en retard, encore moins d'un tour.
#[test]
fn no_order_of_removals_makes_a_deadline_late() {
    let turn = PERIOD * FAR_SLOTS;
    for seed in 1..=if cfg!(miri) { 1u64 } else { 40 } {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rand = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let mut l = Words::default();
        let mut w = Wheel::new();
        let mut model: BTreeMap<u64, u64> = BTreeMap::new();
        // La foule : plus de `FAR_STEP` fils dans une même case, dus un
        // tour lointain après la période où la roue la relit.
        let crowd = FAR_STEP + 1 + rand(300);
        let slot = turn + (2 + rand(4)) * PERIOD;
        for t in 1..=crowd {
            let at = slot + rand(PERIOD);
            w.insert(&mut l, t, at);
            model.insert(t, at);
        }
        let (mut next, mut cut) = (crowd + 1, 0);
        for tick in 1..=if cfg!(miri) { 900 } else { 3_000 } {
            // Les témoins : une centaine, à échéance proche ou lointaine.
            while (model.len() as u64) < crowd + 100 {
                let at = tick + rand(8 * PERIOD);
                w.insert(&mut l, next, at);
                model.insert(next, at);
                next += 1;
            }
            w.advance(&mut l, tick, FAR_STEP, |_, t| {
                assert_eq!(model.remove(&t), Some(tick), "graine {seed}, fil {t}");
            });
            let late = model.values().filter(|&&d| d <= tick).count();
            assert_eq!(late, 0, "graine {seed} : oubliés au battement {tick}");
            // Les fils sous le curseur, un à un, toujours jusqu'au bout de
            // la case (graine impaire) ou au hasard, puis un fil
            // quelconque ; tous réinscrits dans leur case.
            let aimed = if seed % 2 == 1 { crowd } else { rand(FAR_STEP) };
            for _ in 0..aimed {
                if w.cursor == 0 {
                    break;
                }
                let t = w.cursor;
                rearm(&mut w, &mut l, &mut model, t, tick);
                cut += 1;
            }
            let any = *model.keys().nth(rand(model.len() as u64) as usize).unwrap();
            rearm(&mut w, &mut l, &mut model, any, tick);
        }
        assert!(cut > 0, "graine {seed} : le curseur n'a jamais été visé");
    }
}

/// Retire `t` et le réinscrit dans la même case lointaine : à la même
/// échéance si elle est à un tour lointain ou presque, sinon un tour après.
fn rearm(w: &mut Wheel, l: &mut Words, model: &mut BTreeMap<u64, u64>, t: u64, tick: u64) {
    let turn = PERIOD * FAR_SLOTS;
    let mut at = model[&t];
    if at < tick + turn / 2 {
        at += turn;
    }
    w.remove(l, t);
    w.insert(l, t, at);
    model.insert(t, at);
}
