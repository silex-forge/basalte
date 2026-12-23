//! Essais du verrou à attente par adresse (0.33.1) : avec de vrais fils
//! (aussi sous Miri) et un futex simulé, puis par exploration exhaustive
//! des entrelacements du protocole avec un modèle du futex du noyau
//! (cohérence séquentielle et x86-TSO).

extern crate std;

use std::string::String;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use std::vec;
use std::vec::Vec;

use basalte_interleave::{Fault, Memory, Model, Op, explore};

use crate::lock::{
    CONTENDED, EMPTY_WAKE_PAUSE_MAX, EMPTY_WAKE_PAUSE_MIN, EMPTY_WAKES_BEFORE_YIELD, Futex,
    FutexLock, HELD, LOCKED, REFUSED_BACKOFF_MAX, REFUSED_BACKOFF_MIN, SLEEPER, SPIN_MAX, SPIN_MIN,
    UNLOCKED, WAKING, Wait, budget, learned,
};

/// Futex simulé : un mutex et une condition de l'hôte. Le mot est relu
/// sous le mutex, que `wake_one` prend aussi : comme le noyau, aucun
/// réveil n'est perdu entre la relecture et le sommeil.
/// Compteurs séparés : appels de `wait`, mises en file (le mot valait
/// encore la valeur), réveils demandés, dormeurs réellement réveillés.
#[derive(Default)]
struct HostFutex {
    queue: Mutex<Sleepers>,
    ready: Condvar,
    calls: AtomicU64,
    waits: AtomicU64,
    wakes: AtomicU64,
    woken: AtomicU64,
}

/// Dormeurs en file, et réveils donnés pas encore pris (un réveil ne sort
/// qu'un dormeur : `Condvar` seul peut en sortir plusieurs ou aucun).
#[derive(Default)]
struct Sleepers {
    asleep: u64,
    tickets: u64,
}

impl Futex for HostFutex {
    fn wait(&self, word: &AtomicU32, value: u32) -> Wait {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let mut q = self.queue.lock().unwrap();
        if word.load(Ordering::SeqCst) != value {
            return Wait::Changed;
        }
        self.waits.fetch_add(1, Ordering::Relaxed);
        SLEPT.with(|n| n.set(n.get() + 1));
        q.asleep += 1;
        while q.tickets == 0 {
            q = self.ready.wait(q).unwrap();
        }
        q.tickets -= 1;
        q.asleep -= 1;
        self.woken.fetch_add(1, Ordering::Relaxed);
        Wait::Woken
    }
    fn wake_one(&self, _word: &AtomicU32) -> bool {
        let mut q = self.queue.lock().unwrap();
        self.wakes.fetch_add(1, Ordering::Relaxed);
        if q.asleep > q.tickets {
            q.tickets += 1;
            self.ready.notify_all();
            true
        } else {
            false
        }
    }
    /// Cède le processeur, comme `KernelFutex` (`thread_yield`) : sans
    /// cela, un rendu dont l'inscrit est préempté refait ses réveils vides
    /// en boucle serrée, ce que le verrou réel ne fait pas.
    fn yield_now(&self) {
        std::thread::yield_now();
    }
}

/// Futex qui refuse toujours d'endormir (page des futex non prise : quota
/// épuisé), comme `futex_wait` rendant `QuotaExceeded` à chaque appel.
/// Il relève chaque recul, et joue le détenteur : à la demande `release`,
/// il rend le verrou (le mot passe à 0).
struct RefusingFutex {
    release: u64,
    calls: AtomicU64,
    backoffs: Mutex<Vec<u32>>,
    /// Appels refusés à la suite desquels le processeur a été cédé.
    yields: Mutex<Vec<u64>>,
}

impl Futex for RefusingFutex {
    fn wait(&self, word: &AtomicU32, _value: u32) -> Wait {
        if self.calls.fetch_add(1, Ordering::Relaxed) + 1 == self.release {
            // Le bit « pris » seul : le compte des dormeurs reste.
            word.fetch_and(!HELD, Ordering::Release);
        }
        Wait::Refused
    }
    fn wake_one(&self, _word: &AtomicU32) -> bool {
        false
    }
    fn back_off(&self, spins: u32) {
        self.backoffs.lock().unwrap().push(spins);
    }
    fn yield_now(&self) {
        self.yields
            .lock()
            .unwrap()
            .push(self.calls.load(Ordering::Relaxed));
    }
}

#[test]
fn without_contention_the_kernel_is_never_called() {
    let futex = HostFutex::default();
    let lock = FutexLock::new();
    for _ in 0..1000 {
        lock.lock(&futex);
        assert!(lock.is_locked());
        lock.unlock(&futex);
    }
    assert!(!lock.is_locked());
    assert_eq!(futex.waits.load(Ordering::Relaxed), 0);
    assert_eq!(futex.wakes.load(Ordering::Relaxed), 0);
    assert!(lock.try_lock());
    assert!(!lock.try_lock());
    lock.unlock(&futex);
}

/// Quatre fils incrémentent un compteur en deux temps (lecture puis
/// écriture) sous le verrou : aucune mise à jour perdue, et chacun finit
/// (aucun réveil perdu : un fil endormi pour toujours bloquerait
/// `join`).
#[test]
fn four_threads_lose_no_update_and_all_finish() {
    const THREADS: u64 = 4;
    let rounds: u64 = if cfg!(miri) { 60 } else { 50_000 };
    let shared = Arc::new((FutexLock::new(), HostFutex::default(), AtomicU64::new(0)));
    let workers: Vec<_> = (0..THREADS)
        .map(|_| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                let (lock, futex, counter) = &*shared;
                for _ in 0..rounds {
                    lock.lock(futex);
                    let v = counter.load(Ordering::Relaxed);
                    std::hint::black_box(());
                    counter.store(v + 1, Ordering::Relaxed);
                    lock.unlock(futex);
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    let (lock, futex, counter) = &*shared;
    assert_eq!(counter.load(Ordering::Relaxed), THREADS * rounds);
    assert!(!lock.is_locked());
    assert_eq!(lock.state_for_tests().load(Ordering::Relaxed), UNLOCKED);
    // 0.33.2 : un réveil demande un dormeur inscrit et aucun réveil en
    // route ; le bit n'est baissé que par un fil qui dort ensuite, revient
    // d'un sommeil, ou prend le verrou après s'être inscrit. Les réveils
    // restent donc du même ordre que les demandes de sommeil. Mesuré avant
    // la correction (un réveil à chaque rendu tant qu'un dormeur restait
    // inscrit) : 23 825 réveils pour 349 demandes ; après : 13 pour 13.
    let (calls, wakes) = (
        futex.calls.load(Ordering::Relaxed),
        futex.wakes.load(Ordering::Relaxed),
    );
    // Réveils utiles (un dormeur réellement réveillé) et vides, séparés.
    let woken = futex.woken.load(Ordering::Relaxed);
    assert!(
        wakes <= 2 * calls + THREADS,
        "wakes {wakes} calls {calls} (utiles {woken}, vides {})",
        wakes - woken
    );
}

std::thread_local! {
    /// Sommeils de ce fil (essai de famine).
    static SLEPT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Relecture de 0.33.2 : un arrivant peut devancer le fil réveillé, qui se
/// rendort. Mesuré ici, quatre fils de l'hôte qui se disputent le verrou
/// sans répit : le plus de sommeils pour une seule prise, et la plus
/// longue attente d'une prise. Mesuré (0.34.0, trois passes) : 534 à 942
/// sommeils, 4,5 à 8,3 ms au plus pour une prise. Pas de famine sans fin,
/// mais aucune équité : le verrou n'a pas de réservation, il ne sert plus
/// qu'au tas central, que les caches par fil rendent rarement disputé.
/// L'essai garde la borne qui compte (aucune prise ne dure une seconde).
#[test]
fn a_woken_thread_is_not_beaten_forever() {
    const THREADS: u64 = 4;
    let rounds: u64 = if cfg!(miri) { 30 } else { 20_000 };
    let shared = Arc::new((FutexLock::new(), HostFutex::default()));
    let workers: Vec<_> = (0..THREADS)
        .map(|_| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                let (lock, futex) = &*shared;
                let (mut most_sleeps, mut longest) = (0, Duration::ZERO);
                for _ in 0..rounds {
                    let before = SLEPT.with(std::cell::Cell::get);
                    let start = Instant::now();
                    lock.lock(futex);
                    longest = longest.max(start.elapsed());
                    most_sleeps = most_sleeps.max(SLEPT.with(std::cell::Cell::get) - before);
                    for _ in 0..50 {
                        std::hint::spin_loop();
                    }
                    lock.unlock(futex);
                }
                (most_sleeps, longest)
            })
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let most_sleeps = results.iter().map(|r| r.0).max().unwrap();
    let longest = results.iter().map(|r| r.1).max().unwrap();
    std::eprintln!(
        "famine : {most_sleeps} sommeils au plus pour une prise, attente la plus longue {longest:?}"
    );
    assert!(
        longest < Duration::from_secs(1),
        "{longest:?} pour une prise"
    );
}

#[test]
fn the_states_and_the_spin_bound_are_those_documented() {
    assert_eq!((UNLOCKED, LOCKED, CONTENDED), (0, 1, 5));
    assert_eq!((HELD, WAKING, SLEEPER), (1, 2, 4));
    assert_eq!(
        (SPIN_MIN, SPIN_MAX, REFUSED_BACKOFF_MIN, REFUSED_BACKOFF_MAX),
        (4, 16, 1024, 1 << 16)
    );
}

/// L'attente active s'adapte, à partir de zéro et avec des observations
/// possibles : une attente réussie à la dernière relecture permise fait
/// monter le budget jusqu'à `SPIN_MAX` ; réussie dès la première, il
/// redescend ; vaine, l'estimation est divisée par deux et le budget
/// retombe à `SPIN_MIN`. Relecture de 0.33.2 : l'estimation entière
/// (`n / 8`) restait à zéro, le budget à 4 quoi qu'il arrive.
#[test]
fn the_spin_budget_grows_from_zero_with_reachable_successes() {
    let mut e = 0;
    assert_eq!(budget(e), SPIN_MIN);
    let mut budgets = vec![budget(e)];
    for _ in 0..200 {
        e = learned(e, Some(budget(e) - 1));
        budgets.push(budget(e));
    }
    assert!(budgets.windows(2).all(|w| w[0] <= w[1]), "{budgets:?}");
    assert_eq!(budget(e), SPIN_MAX, "{budgets:?}");
    // Réussites dès la première relecture : le budget redescend.
    for _ in 0..200 {
        e = learned(e, Some(0));
    }
    assert_eq!(budget(e), SPIN_MIN);
    // Vaines : moitié à chaque fois, jusqu'à zéro.
    let mut e = learned(0, Some(SPIN_MAX));
    assert!(budget(e) > SPIN_MIN);
    for _ in 0..16 {
        e = learned(e, None);
    }
    assert_eq!((e, budget(e)), (0, SPIN_MIN));
    assert_eq!(budget(u32::MAX), SPIN_MAX);
}

/// 0.33.2 : le dernier dormeur qui sort ramène le mot à « pris » sans
/// dormeur, et un rendu sans dormeur inscrit n'appelle pas `futex_wake`
/// (0.33.1 gardait le mot à 2 après tout sommeil et réveillait à chaque
/// rendu tant que la contention durait).
#[test]
fn the_contended_state_falls_back_when_no_sleeper_is_left() {
    /// Le dormeur inscrit à la main est censé dormir : chaque réveil le
    /// trouve.
    #[derive(Default)]
    struct Asleep {
        wakes: AtomicU64,
        calls: AtomicU64,
    }
    impl Futex for Asleep {
        fn wait(&self, _word: &AtomicU32, _value: u32) -> Wait {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Wait::Changed
        }
        fn wake_one(&self, _word: &AtomicU32) -> bool {
            self.wakes.fetch_add(1, Ordering::Relaxed);
            true
        }
    }
    let futex = Asleep::default();
    let lock = FutexLock::new();
    lock.lock(&futex);
    lock.state_for_tests().fetch_add(SLEEPER, Ordering::Relaxed);
    assert_eq!(lock.sleepers(), 1);
    // Un dormeur inscrit : le rendu réveille, et lève « réveil en route ».
    lock.unlock(&futex);
    assert_eq!(futex.wakes.load(Ordering::Relaxed), 1);
    assert_eq!(
        lock.state_for_tests().load(Ordering::Relaxed),
        SLEEPER | WAKING
    );
    // Tant que le fil réveillé n'est pas revenu, d'autres rendus ne
    // réveillent pas encore (0.33.1 réveillait à chacun).
    for _ in 0..100 {
        lock.lock(&futex);
        lock.unlock(&futex);
    }
    assert_eq!(futex.wakes.load(Ordering::Relaxed), 1);
    // Le réveillé revient : désinscrit, réveil en route baissé.
    lock.state_for_tests()
        .fetch_sub(SLEEPER | WAKING, Ordering::Relaxed);
    assert_eq!(lock.state_for_tests().load(Ordering::Relaxed), UNLOCKED);
    // Plus de dormeur : prise et rendu sans appel.
    for _ in 0..100 {
        lock.lock(&futex);
        lock.unlock(&futex);
    }
    assert_eq!(futex.wakes.load(Ordering::Relaxed), 1);
    assert_eq!(futex.calls.load(Ordering::Relaxed), 0);
}

/// 0.33.2 : un réveil qui ne trouve personne d'endormi (l'inscrit n'a pas
/// encore atteint le noyau) baisse « réveil en route » et recommence après
/// une pause, jusqu'à trouver le dormeur ; sans cela, l'inscrit qui
/// s'endort juste après ne serait réveillé par personne (le modèle le
/// montre, variante `WakeOnce`).
#[test]
fn an_empty_wake_is_retried_until_the_sleeper_is_found() {
    struct Late {
        wakes: AtomicU64,
        yields: AtomicU64,
    }
    impl Futex for Late {
        fn wait(&self, _word: &AtomicU32, _value: u32) -> Wait {
            unreachable!("le fil qui rend ne dort pas")
        }
        fn wake_one(&self, word: &AtomicU32) -> bool {
            // Le bit est levé pendant chaque réveil.
            assert_ne!(word.load(Ordering::Relaxed) & WAKING, 0);
            self.wakes.fetch_add(1, Ordering::Relaxed) >= 9
        }
        fn yield_now(&self) {
            self.yields.fetch_add(1, Ordering::Relaxed);
        }
    }
    let futex = Late {
        wakes: AtomicU64::new(0),
        yields: AtomicU64::new(0),
    };
    let lock = FutexLock::new();
    lock.lock(&futex);
    lock.state_for_tests().fetch_add(SLEEPER, Ordering::Relaxed);
    lock.unlock(&futex);
    assert_eq!(futex.wakes.load(Ordering::Relaxed), 10);
    // Neuf réveils vides : les trois premiers suivis d'une pause, les six
    // suivants d'un passage du processeur.
    assert_eq!(
        futex.yields.load(Ordering::Relaxed),
        u64::from(9 - (EMPTY_WAKES_BEFORE_YIELD - 1))
    );
    assert_eq!(
        lock.state_for_tests().load(Ordering::Relaxed),
        SLEEPER | WAKING
    );
    const { assert!(EMPTY_WAKE_PAUSE_MIN <= EMPTY_WAKE_PAUSE_MAX) };
}

/// Relecture de 0.34.0 (m1) : un `futex_wake` venu d'ailleurs sur le mot
/// (un autre fil du processus, par erreur) réveille un dormeur alors
/// qu'aucun réveil du verrou n'est en route. Le dormeur ne doit retirer
/// « réveil en route » que s'il est levé : sinon la soustraction emprunte
/// au compte des dormeurs et le mot est faux pour toujours.
#[test]
fn a_stray_wake_leaves_the_word_consistent() {
    struct Stray {
        waits: AtomicU64,
    }
    impl Futex for Stray {
        fn wait(&self, word: &AtomicU32, _value: u32) -> Wait {
            if self.waits.fetch_add(1, Ordering::Relaxed) == 0 {
                // Réveil étranger : personne n'a levé WAKING.
                assert_eq!(word.load(Ordering::Relaxed) & WAKING, 0);
                Wait::Woken
            } else {
                // Le détenteur rend le verrou pendant le second sommeil.
                word.fetch_sub(HELD, Ordering::Release);
                Wait::Changed
            }
        }
        fn wake_one(&self, _word: &AtomicU32) -> bool {
            false
        }
    }
    let futex = Stray {
        waits: AtomicU64::new(0),
    };
    let lock = FutexLock::new();
    // Tenu par un autre fil.
    lock.state_for_tests().store(HELD, Ordering::Relaxed);
    lock.lock(&futex);
    assert_eq!(lock.state_for_tests().load(Ordering::Relaxed), HELD);
    lock.unlock(&futex);
    assert_eq!(lock.state_for_tests().load(Ordering::Relaxed), 0);
}

/// Relecture de 0.33.1 : un noyau qui refuse toujours le sommeil (quota
/// épuisé à la première prise de la page des futex) ne fait pas tourner
/// l'attendant en boucle d'appels : après chaque refus, un recul qui
/// double de `REFUSED_BACKOFF_MIN` à `REFUSED_BACKOFF_MAX` `spin_loop`.
/// Le verrou rendu, il est pris, et le mot ne garde aucun dormeur.
#[test]
fn a_persistent_refusal_backs_off_and_the_lock_is_still_taken() {
    let futex = RefusingFutex {
        release: 12,
        calls: AtomicU64::new(0),
        backoffs: Mutex::new(Vec::new()),
        yields: Mutex::new(Vec::new()),
    };
    let lock = FutexLock::new();
    // Le « détenteur » : ce fil, puis le futex refusant qui rend le
    // verrou à sa douzième demande.
    lock.lock(&futex);
    lock.lock(&futex);
    assert!(lock.is_locked());
    assert_eq!(lock.sleepers(), 0);
    assert_eq!(futex.calls.load(Ordering::Relaxed), 12);
    let want: Vec<u32> = [1024, 2048, 4096, 8192, 16384, 32768]
        .into_iter()
        .chain(core::iter::repeat_n(REFUSED_BACKOFF_MAX, 6))
        .collect();
    assert_eq!(*futex.backoffs.lock().unwrap(), want);
    // Relecture de f7c47dc (m-f) : un refus qui dure (une erreur durable de
    // `futex_wait`, `BadAddress`) n'est plus une attente active sans fin :
    // au recul le plus long, le processeur est cédé après chaque recul.
    assert_eq!(*futex.yields.lock().unwrap(), [7, 8, 9, 10, 11, 12]);
}

/// Un vrai sommeil remet le recul à zéro : seuls les refus de suite
/// l'allongent.
#[test]
fn a_real_sleep_resets_the_backoff() {
    struct Flaky {
        calls: AtomicU64,
        backoffs: Mutex<Vec<u32>>,
    }
    impl Futex for Flaky {
        fn wait(&self, word: &AtomicU32, _value: u32) -> Wait {
            let n = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
            if n == 6 {
                // Le bit « pris » seul : le compte des dormeurs reste.
                word.fetch_and(!HELD, Ordering::Release);
            }
            // Refus, refus, retour sans refus, refus, refus, retour.
            if n.is_multiple_of(3) {
                Wait::Changed
            } else {
                Wait::Refused
            }
        }
        fn wake_one(&self, _word: &AtomicU32) -> bool {
            false
        }
        fn back_off(&self, spins: u32) {
            self.backoffs.lock().unwrap().push(spins);
        }
    }
    let futex = Flaky {
        calls: AtomicU64::new(0),
        backoffs: Mutex::new(Vec::new()),
    };
    let lock = FutexLock::new();
    lock.lock(&futex);
    lock.lock(&futex);
    assert_eq!(*futex.backoffs.lock().unwrap(), [1024, 2048, 1024, 2048]);
}

/// Un détenteur, deux dormeurs forcés : chacun dort sur le futex (le mot à
/// 2), le rendu en réveille un seul, qui prend le verrou, le rend et
/// réveille l'autre. Chaque compteur à part : appels, mises en file,
/// réveils demandés, réveils reçus, prises, et la plus longue attente.
#[test]
fn one_holder_and_two_sleepers_hand_the_lock_over_one_by_one() {
    if cfg!(miri) {
        return;
    }
    let shared = Arc::new((
        FutexLock::new(),
        HostFutex::default(),
        AtomicU64::new(0),
        Mutex::new(Vec::<(u64, Duration)>::new()),
    ));
    let (lock, futex, taken, _) = &*shared;
    lock.lock(futex);
    let started = Instant::now();
    let sleepers: Vec<_> = (1..=2)
        .map(|id| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                let (lock, futex, taken, order) = &*shared;
                lock.lock(futex);
                taken.fetch_add(1, Ordering::Relaxed);
                // Attente comptée depuis la prise du verrou par le
                // détenteur, avant le lancement des dormeurs.
                order.lock().unwrap().push((id, started.elapsed()));
                // Tenu un peu : l'autre doit rester endormi jusqu'au rendu.
                std::thread::sleep(Duration::from_millis(20));
                lock.unlock(futex);
            })
        })
        .collect();
    // Les deux dorment (mis en file), aucun n'a pris le verrou.
    let until = Instant::now() + Duration::from_secs(10);
    while futex.queue.lock().unwrap().asleep < 2 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        futex.queue.lock().unwrap().asleep,
        2,
        "both sleepers queued"
    );
    assert_eq!(taken.load(Ordering::Relaxed), 0);
    let held = started.elapsed();
    lock.unlock(futex);
    for s in sleepers {
        s.join().unwrap();
    }
    let order = shared.3.lock().unwrap().clone();
    let longest = order.iter().map(|(_, d)| *d).max().unwrap();
    assert_eq!(taken.load(Ordering::Relaxed), 2);
    assert_eq!(order.len(), 2);
    // Le second a attendu le premier : au moins sa tenue de 20 ms en plus
    // de celle du détenteur ; le premier, au moins celle du détenteur.
    let shortest = order.iter().map(|(_, d)| *d).min().unwrap();
    assert!(shortest >= held, "{shortest:?} {held:?}");
    assert!(
        longest >= held + Duration::from_millis(20),
        "{longest:?} {held:?}"
    );
    let (calls, waits, wakes, woken) = (
        futex.calls.load(Ordering::Relaxed),
        futex.waits.load(Ordering::Relaxed),
        futex.wakes.load(Ordering::Relaxed),
        futex.woken.load(Ordering::Relaxed),
    );
    // Exactement deux mises en file (une par dormeur), deux réveils
    // demandés (le détenteur réveille le premier, le premier le second),
    // et aucun au dernier rendu, sans dormeur (0.33.1 en faisait un
    // troisième) : chaque réveil a trouvé un dormeur.
    assert!(calls >= waits, "calls {calls} waits {waits}");
    assert_eq!((waits, wakes, woken), (2, 2, 2), "waits, wakes, woken");
    assert_eq!(futex.queue.lock().unwrap().asleep, 0);
    assert!(!lock.is_locked());
}

// ---- Modèle exhaustif du protocole et du futex du noyau ----
//
// Ce que le modèle est : une transcription à la main du protocole de
// `FutexLock` (inscription, décision du rendu, compare-échange du réveil,
// effacement du bit puis nouvelle décision, désinscription), pas le code
// lui-même, explorée dans tous les entrelacements (SC et TSO) par
// `basalte_interleave`. Ce qu'il prouve : exclusion mutuelle, aucun
// interblocage (un état d'où plus rien ne bouge alors qu'un fil n'a pas
// fini), aucun réveil double, et le rejet des fautes des variantes.
//
// Ce qu'il ne voit pas (relecture de 0.34.0, m6) :
// - **les boucles sans fin** : `explore` cherche les états bloqués, pas
//   les cycles ; un blocage actif (des fils qui tournent pour toujours sans
//   avancer, comme la boucle de réveil si un inscrit ne revenait jamais)
//   passerait ;
// - les pauses, `yield_now` et le recul des sommeils refusés (sans effet
//   sur l'ordre des opérations du mot, donc hors du modèle) ;
// - l'attente active réelle : bornée à quelques relectures, sans son
//   estimation adaptative ;
// - un `futex_wake` venu d'ailleurs (essai à part :
//   `a_stray_wake_leaves_the_word_consistent`) ;
// - l'ordre mémoire du matériel au-delà de TSO.

/// Mots : le verrou, le verrou du noyau, la file des dormeurs (dans
/// l'ordre d'arrivée, comme le noyau : deux bits par place, numéro du fil
/// plus un, la tête en bas), le compteur protégé, puis un drapeau de réveil
/// par fil.
const STATE: usize = 0;
const KLOCK: usize = 1;
const QUEUE: usize = 2;
const COUNT: usize = 3;
const WOKEN: usize = 4;

/// Variantes : le protocole tel quel, et des fautes qu'il doit rejeter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    Lock,
    /// Le rendu lit le mot puis écrit en deux temps : un dormeur inscrit
    /// entre les deux est effacé et jamais réveillé.
    UnlockInTwoSteps,
    /// Le noyau réveille sans retirer le dormeur de sa file : un second
    /// rendu le réveille encore (double réveil).
    WakeWithoutPop,
    /// Un réveil qui ne trouve personne d'endormi baisse « réveil en route »
    /// sans refaire la décision : l'inscrit qui s'endort ensuite n'est plus
    /// réveillé par personne.
    WakeOnce,
}

struct LockModel {
    threads: usize,
    /// Relectures modélisées de l'attente active (0 : s'inscrire aussitôt).
    spins: u8,
    /// Passages de chaque fil par la section critique.
    passes: u8,
    /// Le noyau refuse le premier sommeil de chaque passage (compte
    /// épuisé) : le fil se désinscrit et recommence.
    refuse: bool,
    variant: Variant,
}

impl LockModel {
    fn new(threads: usize, spins: u8, variant: Variant) -> Self {
        Self {
            threads,
            spins,
            passes: 1,
            refuse: false,
            variant,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Local {
    pc: u8,
    seen: u64,
    left: u8,
    pass: u8,
    refused: bool,
}

// Compteurs de programme.
const TRY: u8 = 0;
const SPIN: u8 = 1;
const SPIN_CAS: u8 = 2;
const REGISTER: u8 = 3;
const ACQUIRE: u8 = 4;
const K_ENTER: u8 = 5;
const K_CHECK: u8 = 6;
const K_LEAVE_AWAKE: u8 = 7;
const K_QUEUE: u8 = 8;
const K_LEAVE_ASLEEP: u8 = 9;
const K_QUEUE_STORE: u8 = 13;
const SLEEP: u8 = 10;
const WOKE: u8 = 11;
const UNREGISTER: u8 = 12;
const WAKE_LOAD: u8 = 14;
const WAKE_CAS: u8 = 15;
const W_LEAVE_EMPTY: u8 = 16;
const W_CLEAR: u8 = 17;
const UNREG_WOKEN: u8 = 18;
const CS_READ: u8 = 20;
const CS_WRITE: u8 = 21;
const UNLOCK: u8 = 22;
const UNLOCK_STORE: u8 = 23;
const W_ENTER: u8 = 24;
const W_QUEUE: u8 = 25;
const W_POP: u8 = 26;
const W_WAKE: u8 = 27;
const W_LEAVE: u8 = 28;
const DONE: u8 = 29;

/// Places occupées dans la file encodée `q`.
fn queued(q: u64) -> u32 {
    (64 - q.leading_zeros()).div_ceil(2)
}

const HELD_BIT: u64 = HELD as u64;
const WAKING_BIT: u64 = WAKING as u64;
const ONE_SLEEPER: u64 = SLEEPER as u64;

impl LockModel {
    /// Section critique finie : passage suivant, ou fin du fil.
    fn next_pass(&self, l: &mut Local) -> u8 {
        l.pass += 1;
        l.refused = false;
        if l.pass < self.passes { TRY } else { DONE }
    }
    fn to_spin(l: &mut Local) -> u8 {
        l.left = 0;
        SPIN
    }
    /// Après une lecture `value` du mot pendant l'inscription : le prendre
    /// s'il est libre, sinon demander le sommeil sur cette valeur.
    fn decide(l: &mut Local, value: u64) -> u8 {
        l.seen = value;
        if value & HELD_BIT == 0 {
            ACQUIRE
        } else {
            K_ENTER
        }
    }
    /// Au rendu, mot lu `value` : réveiller (lever « réveil en route »)
    /// seulement s'il reste un dormeur, sans réveil en route ni détenteur.
    fn wake_decide(&self, l: &mut Local, value: u64) -> u8 {
        l.seen = value;
        if value < ONE_SLEEPER || value & (WAKING_BIT | HELD_BIT) != 0 {
            self.next_pass(l)
        } else {
            WAKE_CAS
        }
    }
}

impl Model for LockModel {
    type Local = Local;
    fn threads(&self) -> usize {
        self.threads
    }
    fn memory(&self) -> Vec<u64> {
        vec![0; WOKEN + self.threads]
    }
    fn start(&self, _: usize) -> Local {
        Local {
            pc: TRY,
            seen: 0,
            left: 0,
            pass: 0,
            refused: false,
        }
    }
    fn op(&self, i: usize, l: &Local) -> Op {
        match l.pc {
            TRY => Op::Cas(STATE, 0, HELD_BIT),
            SPIN => Op::Load(STATE),
            SPIN_CAS => Op::Cas(STATE, l.seen, l.seen | HELD_BIT),
            REGISTER => Op::FetchAdd(STATE, ONE_SLEEPER),
            ACQUIRE => Op::Cas(STATE, l.seen, l.seen.wrapping_sub(ONE_SLEEPER) | HELD_BIT),
            K_ENTER | W_ENTER => Op::Cas(KLOCK, 0, 1),
            K_CHECK => Op::Load(STATE),
            K_LEAVE_AWAKE | K_LEAVE_ASLEEP | W_LEAVE => Op::Store(KLOCK, 0),
            K_QUEUE => Op::Load(QUEUE),
            // Sous le verrou du noyau : ajout en queue.
            K_QUEUE_STORE => Op::Store(QUEUE, l.seen | (i as u64 + 1) << (2 * queued(l.seen))),
            SLEEP => Op::AwaitNonZero(WOKEN + i),
            WOKE => Op::Store(WOKEN + i, 0),
            WAKE_LOAD => Op::Load(STATE),
            UNREGISTER => Op::FetchAdd(STATE, ONE_SLEEPER.wrapping_neg()),
            UNREG_WOKEN => Op::FetchAdd(STATE, (ONE_SLEEPER + WAKING_BIT).wrapping_neg()),
            WAKE_CAS => Op::Cas(STATE, l.seen, l.seen | WAKING_BIT),
            W_LEAVE_EMPTY => Op::Store(KLOCK, 0),
            W_CLEAR => Op::FetchAdd(STATE, WAKING_BIT.wrapping_neg()),
            CS_READ => Op::Load(COUNT),
            CS_WRITE => Op::Store(COUNT, l.seen + 1),
            UNLOCK if self.variant == Variant::UnlockInTwoSteps => Op::Load(STATE),
            UNLOCK => Op::FetchAdd(STATE, HELD_BIT.wrapping_neg()),
            UNLOCK_STORE => Op::Store(STATE, l.seen.wrapping_sub(HELD_BIT)),
            W_QUEUE => Op::Load(QUEUE),
            W_POP => Op::Store(QUEUE, l.seen >> 2),
            // Ajout, et non écriture de 1 : un double réveil laisse 2,
            // que l'invariant voit. La tête de la file.
            W_WAKE => Op::FetchAdd(WOKEN + (l.seen & 3) as usize - 1, 1),
            _ => Op::Done,
        }
    }
    fn advance(&self, _: usize, l: &mut Local, value: u64) {
        l.pc = match l.pc {
            TRY if value == 0 => CS_READ,
            TRY => Self::to_spin(l),
            SPIN if value & HELD_BIT == 0 => {
                l.seen = value;
                SPIN_CAS
            }
            SPIN if l.left < self.spins => {
                l.left += 1;
                SPIN
            }
            SPIN => REGISTER,
            SPIN_CAS if value == l.seen => CS_READ,
            SPIN_CAS if l.left < self.spins => {
                l.left += 1;
                SPIN
            }
            SPIN_CAS => REGISTER,
            REGISTER => Self::decide(l, value + ONE_SLEEPER),
            ACQUIRE if value == l.seen => CS_READ,
            ACQUIRE => Self::decide(l, value),
            K_ENTER if value != 0 => K_ENTER,
            K_ENTER => K_CHECK,
            K_CHECK if value == l.seen && self.refuse && !l.refused => {
                l.refused = true;
                K_LEAVE_AWAKE
            }
            K_CHECK if value == l.seen => K_QUEUE,
            K_CHECK => K_LEAVE_AWAKE,
            K_LEAVE_AWAKE => UNREGISTER,
            K_QUEUE => {
                l.seen = value;
                K_QUEUE_STORE
            }
            K_QUEUE_STORE => K_LEAVE_ASLEEP,
            K_LEAVE_ASLEEP => SLEEP,
            SLEEP => WOKE,
            WOKE => UNREG_WOKEN,
            UNREGISTER | UNREG_WOKEN => Self::to_spin(l),
            CS_READ => {
                l.seen = value;
                CS_WRITE
            }
            CS_WRITE => UNLOCK,
            UNLOCK if self.variant == Variant::UnlockInTwoSteps => {
                l.seen = value;
                UNLOCK_STORE
            }
            // Un dormeur inscrit, aucun réveil en route : tenter le réveil.
            UNLOCK_STORE if l.seen >= ONE_SLEEPER && l.seen & WAKING_BIT == 0 => WAKE_LOAD,
            UNLOCK if value >= ONE_SLEEPER && value & WAKING_BIT == 0 => WAKE_LOAD,
            UNLOCK | UNLOCK_STORE => self.next_pass(l),
            WAKE_LOAD => self.wake_decide(l, value),
            WAKE_CAS if value == l.seen => W_ENTER,
            WAKE_CAS => self.wake_decide(l, value),
            // Réveil sans dormeur : baisser le bit, puis (après la pause
            // du code) relire le mot et redécider.
            W_LEAVE_EMPTY => W_CLEAR,
            W_CLEAR if self.variant == Variant::WakeOnce => self.next_pass(l),
            W_CLEAR => WAKE_LOAD,
            W_ENTER if value != 0 => W_ENTER,
            W_ENTER => W_QUEUE,
            W_QUEUE if value == 0 => W_LEAVE_EMPTY,
            W_QUEUE if self.variant == Variant::WakeWithoutPop => {
                l.seen = value;
                W_WAKE
            }
            W_QUEUE => {
                l.seen = value;
                W_POP
            }
            W_POP => W_WAKE,
            W_WAKE => W_LEAVE,
            W_LEAVE => self.next_pass(l),
            pc => pc,
        };
    }
    fn invariant(&self, m: &[u64], locals: &[Local]) -> Result<(), String> {
        if let Some(i) = m[WOKEN..].iter().position(|w| *w > 1) {
            return Err(std::format!("thread {i} woken twice"));
        }
        let inside = locals
            .iter()
            .filter(|l| matches!(l.pc, CS_READ | CS_WRITE))
            .count();
        if inside > 1 {
            return Err(std::format!("{inside} threads inside the lock"));
        }
        // Le compte du mot est celui des fils inscrits (entre l'inscription
        // et la désinscription, ou la prise qui désinscrit).
        let registered = locals
            .iter()
            .filter(|l| {
                matches!(
                    l.pc,
                    ACQUIRE
                        | K_ENTER
                        | K_CHECK
                        | K_LEAVE_AWAKE
                        | K_QUEUE
                        | K_QUEUE_STORE
                        | K_LEAVE_ASLEEP
                        | SLEEP
                        | WOKE
                        | UNREGISTER
                        | UNREG_WOKEN
                )
            })
            .count() as u64;
        if self.variant == Variant::Lock && m[STATE] / ONE_SLEEPER != registered {
            return Err(std::format!(
                "word counts {} sleepers, {registered} registered",
                m[STATE] / ONE_SLEEPER
            ));
        }
        Ok(())
    }
    fn at_end(&self, m: &[u64], _: &[Local]) -> Result<(), String> {
        let n = self.threads as u64 * u64::from(self.passes);
        if m[COUNT] != n || m[STATE] != 0 || m[QUEUE] != 0 || m[WOKEN..].iter().any(|w| *w != 0) {
            return Err(std::format!("end: {m:?}"));
        }
        Ok(())
    }
}

/// Le protocole : exclusion mutuelle à chaque état, le compte du mot égal
/// aux fils inscrits, et dans chaque fin chaque fil est passé (aucun réveil
/// perdu : un dormeur oublié est un interblocage), la file vide, le mot à
/// 0 et aucun réveil resté levé. Deux et trois fils, sans attente active et
/// avec un tour.
#[test]
fn the_lock_excludes_and_loses_no_wakeup_in_every_interleaving() {
    let threads: &[usize] = if cfg!(miri) { &[2] } else { &[2, 3] };
    for &threads in threads {
        for spins in [0, 1] {
            for memory in [Memory::Sc, Memory::Tso] {
                let model = LockModel::new(threads, spins, Variant::Lock);
                explore(&model, memory, 20_000_000)
                    .unwrap_or_else(|f| panic!("{threads} {spins} {memory:?}: {f:?}"));
            }
        }
    }
}

/// Relecture de 0.33.2 : deux passages par fil (reprise immédiate après
/// un rendu, réveillé devancé puis rendormi), autant de relectures que le
/// budget minimal réel ([`SPIN_MIN`]), et des sommeils refusés par le
/// noyau (le fil se désinscrit et recommence). Mêmes garanties.
#[test]
fn the_lock_holds_over_two_passes_with_refusals_and_real_spins() {
    let real = SPIN_MIN as u8 - 1;
    // Trois fils, deux passages, avec refus : 5 millions d'états, plus de
    // cinq minutes sans optimisation ; gardé sans refus (1,3 million).
    let cases: &[(usize, u8, u8, &[bool])] = if cfg!(miri) {
        &[(2, 0, 2, &[true])]
    } else {
        &[
            (2, real, 2, &[false, true]),
            (3, 0, 2, &[false]),
            (3, real, 1, &[false, true]),
            (2, 0, 3, &[false, true]),
        ]
    };
    for &(threads, spins, passes, refusals) in cases {
        for &refuse in refusals {
            for memory in [Memory::Sc, Memory::Tso] {
                let model = LockModel {
                    passes,
                    refuse,
                    ..LockModel::new(threads, spins, Variant::Lock)
                };
                explore(&model, memory, 20_000_000).unwrap_or_else(|f| {
                    panic!("{threads} {spins} {passes} {refuse} {memory:?}: {f:?}")
                });
            }
        }
    }
}

/// Un noyau qui réveille deux fois le même dormeur est trouvé.
#[test]
fn a_wake_that_leaves_the_sleeper_queued_is_a_double_wakeup() {
    let threads = if cfg!(miri) { 2 } else { 3 };
    for memory in [Memory::Sc, Memory::Tso] {
        let model = LockModel::new(threads, 0, Variant::WakeWithoutPop);
        let err = explore(&model, memory, 20_000_000).unwrap_err();
        assert!(
            matches!(&err.what, Fault::Invariant(why) if why.contains("woken twice"))
                || matches!(err.what, Fault::End(_)),
            "{memory:?} {err:?}"
        );
    }
}

/// Les deux fautes sont trouvées : un rendu en deux temps efface une
/// inscription (le mot faux à la fin, ou un fil endormi pour toujours), un
/// réveil sans dormeur qui ne refait pas sa décision laisse un fil endormi
/// pour toujours (faute de la première écriture de la 0.33.2, trouvée par
/// le modèle). Un noyau qui endormirait sans relire le mot n'est plus une
/// faute de ce verrou : le rendu refait son réveil tant qu'un inscrit ne
/// dort pas et que le verrou reste libre ; le modèle l'accepte, l'essai
/// ne le demande plus.
#[test]
fn a_two_step_unlock_or_a_single_empty_wake_loses_a_wakeup() {
    for (variant, threads) in [(Variant::UnlockInTwoSteps, 2), (Variant::WakeOnce, 3)] {
        for memory in [Memory::Sc, Memory::Tso] {
            let model = LockModel::new(threads, 0, variant);
            let err = explore(&model, memory, 20_000_000)
                .err()
                .unwrap_or_else(|| panic!("{variant:?} {memory:?} accepté"));
            assert!(
                matches!(err.what, Fault::Deadlock(_))
                    || (variant == Variant::UnlockInTwoSteps && matches!(err.what, Fault::End(_))),
                "{variant:?} {memory:?} {err:?}"
            );
        }
    }
}
