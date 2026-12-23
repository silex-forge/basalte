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
    BACKOFF_MAX, CONTENDED, Futex, FutexLock, LOCKED, REFUSED_BACKOFF_MAX, SPINS, UNLOCKED,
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
    fn wait(&self, word: &AtomicU32, value: u32) -> bool {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let mut q = self.queue.lock().unwrap();
        if word.load(Ordering::SeqCst) == value {
            self.waits.fetch_add(1, Ordering::Relaxed);
            q.asleep += 1;
            while q.tickets == 0 {
                q = self.ready.wait(q).unwrap();
            }
            q.tickets -= 1;
            q.asleep -= 1;
            self.woken.fetch_add(1, Ordering::Relaxed);
        }
        true
    }
    fn wake_one(&self, _word: &AtomicU32) {
        let mut q = self.queue.lock().unwrap();
        self.wakes.fetch_add(1, Ordering::Relaxed);
        if q.asleep > q.tickets {
            q.tickets += 1;
            self.ready.notify_all();
        }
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
}

impl Futex for RefusingFutex {
    fn wait(&self, word: &AtomicU32, _value: u32) -> bool {
        if self.calls.fetch_add(1, Ordering::Relaxed) + 1 == self.release {
            word.store(UNLOCKED, Ordering::Release);
        }
        false
    }
    fn wake_one(&self, _word: &AtomicU32) {}
    fn back_off(&self, spins: u32) {
        self.backoffs.lock().unwrap().push(spins);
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
    // Pas de réveil sans dormeur possible qui n'ait d'abord marqué le mot.
    assert!(futex.wakes.load(Ordering::Relaxed) <= THREADS * rounds);
}

#[test]
fn the_states_and_the_spin_bound_are_those_documented() {
    assert_eq!((UNLOCKED, LOCKED, CONTENDED), (0, 1, 2));
    assert_eq!(
        (SPINS, BACKOFF_MAX, REFUSED_BACKOFF_MAX),
        (11, 1024, 1 << 16)
    );
}

/// Relecture de 0.33.1 : un noyau qui refuse toujours le sommeil (quota
/// épuisé à la première prise de la page des futex) ne fait pas tourner
/// l'attendant en boucle d'appels : après chaque refus, un recul qui
/// double de `BACKOFF_MAX` à `REFUSED_BACKOFF_MAX` `spin_loop`, même
/// quand le mot vaut déjà 2. Le verrou rendu, il est pris.
#[test]
fn a_persistent_refusal_backs_off_and_the_lock_is_still_taken() {
    let futex = RefusingFutex {
        release: 12,
        calls: AtomicU64::new(0),
        backoffs: Mutex::new(Vec::new()),
    };
    let lock = FutexLock::new();
    // Le « détenteur » : le mot à 2, comme si un autre attendait déjà.
    lock.lock(&futex);
    lock.state_for_tests().store(CONTENDED, Ordering::Relaxed);
    lock.lock(&futex);
    assert!(lock.is_locked());
    assert_eq!(futex.calls.load(Ordering::Relaxed), 12);
    let want: Vec<u32> = [1024, 2048, 4096, 8192, 16384, 32768]
        .into_iter()
        .chain(core::iter::repeat_n(REFUSED_BACKOFF_MAX, 6))
        .collect();
    assert_eq!(*futex.backoffs.lock().unwrap(), want);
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
        fn wait(&self, word: &AtomicU32, _value: u32) -> bool {
            let n = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
            if n == 6 {
                word.store(UNLOCKED, Ordering::Release);
            }
            // Refus, refus, sommeil, refus, refus, sommeil.
            n.is_multiple_of(3)
        }
        fn wake_one(&self, _word: &AtomicU32) {}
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
    // Deux mises en file au moins (une par dormeur), autant de réveils
    // reçus que de mises en file, jamais plus de réveils reçus que
    // demandés : aucun double réveil, aucun dormeur oublié.
    assert!(waits >= 2 && calls >= waits, "calls {calls} waits {waits}");
    assert_eq!(woken, waits, "every queued sleeper woke exactly once");
    assert!(wakes >= 2 && woken <= wakes, "wakes {wakes} woken {woken}");
    assert_eq!(futex.queue.lock().unwrap().asleep, 0);
    assert!(!lock.is_locked());
}

// ---- Modèle exhaustif du protocole et du futex du noyau ----

/// Mots : le verrou, le verrou du noyau, la file des dormeurs (un bit par
/// fil), le compteur protégé, puis un drapeau de réveil par fil.
const STATE: usize = 0;
const KLOCK: usize = 1;
const QUEUE: usize = 2;
const COUNT: usize = 3;
const WOKEN: usize = 4;

/// Variantes : le protocole tel quel, et deux fautes classiques qu'il
/// doit rejeter (réveil perdu, donc fil endormi pour toujours).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    Lock,
    /// Le noyau endort sans relire le mot sous son verrou.
    SleepWithoutRecheck,
    /// Le rendu lit le mot puis écrit 0 en deux temps : un attendant qui
    /// marque 2 entre les deux n'est pas réveillé.
    UnlockInTwoSteps,
    /// Le noyau réveille sans retirer le dormeur de sa file : un second
    /// rendu le réveille encore (double réveil).
    WakeWithoutPop,
}

struct LockModel {
    threads: usize,
    /// Tours d'attente active modélisés (0 : dormir aussitôt).
    spins: u8,
    variant: Variant,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Local {
    pc: u8,
    seen: u64,
    left: u8,
    /// L'attente active est celle d'après un sommeil (retour en tête de
    /// boucle) plutôt que la première (essai de prise d'abord).
    after_wait: bool,
}

// Compteurs de programme.
const TRY: u8 = 0;
const SPIN: u8 = 1;
const RETRY: u8 = 2;
const HEAD: u8 = 3;
const K_ENTER: u8 = 4;
const K_CHECK: u8 = 5;
const K_LEAVE_AWAKE: u8 = 6;
const K_QUEUE: u8 = 7;
const K_LEAVE_ASLEEP: u8 = 8;
const SLEEP: u8 = 9;
const WOKE: u8 = 10;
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

impl LockModel {
    fn to_spin(&self, l: &mut Local, after_wait: bool) -> u8 {
        l.left = 0;
        l.after_wait = after_wait;
        SPIN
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
            after_wait: false,
        }
    }
    fn op(&self, i: usize, l: &Local) -> Op {
        let (unlocked, locked, contended) = (UNLOCKED.into(), LOCKED.into(), CONTENDED.into());
        match l.pc {
            TRY => Op::Cas(STATE, unlocked, locked),
            SPIN => Op::Load(STATE),
            RETRY => Op::Cas(STATE, unlocked, locked),
            HEAD => Op::Swap(STATE, contended),
            K_ENTER | W_ENTER => Op::Cas(KLOCK, 0, 1),
            K_CHECK => Op::Load(STATE),
            K_LEAVE_AWAKE | K_LEAVE_ASLEEP | W_LEAVE => Op::Store(KLOCK, 0),
            K_QUEUE => Op::FetchOr(QUEUE, 1 << i),
            SLEEP => Op::AwaitNonZero(WOKEN + i),
            WOKE => Op::Store(WOKEN + i, 0),
            CS_READ => Op::Load(COUNT),
            CS_WRITE => Op::Store(COUNT, l.seen + 1),
            UNLOCK if self.variant == Variant::UnlockInTwoSteps => Op::Load(STATE),
            UNLOCK => Op::Swap(STATE, unlocked),
            UNLOCK_STORE => Op::Store(STATE, unlocked),
            W_QUEUE => Op::Load(QUEUE),
            W_POP => Op::Store(QUEUE, l.seen & (l.seen - 1)),
            // Ajout, et non écriture de 1 : un double réveil laisse 2,
            // que l'invariant voit.
            W_WAKE => Op::FetchAdd(WOKEN + l.seen.trailing_zeros() as usize, 1),
            _ => Op::Done,
        }
    }
    fn advance(&self, _: usize, l: &mut Local, value: u64) {
        let (unlocked, locked, contended) =
            (u64::from(UNLOCKED), u64::from(LOCKED), u64::from(CONTENDED));
        l.pc = match l.pc {
            TRY if value == unlocked => CS_READ,
            TRY => self.to_spin(l, false),
            SPIN if value == locked && l.left < self.spins => {
                l.left += 1;
                SPIN
            }
            SPIN => {
                l.seen = value;
                match (l.after_wait, value == unlocked) {
                    (false, true) => RETRY,
                    _ if value == contended => K_ENTER,
                    _ => HEAD,
                }
            }
            // L'essai d'après l'attente active : l'état gardé est celui
            // de l'attente (0), comme dans le code.
            RETRY if value == unlocked => CS_READ,
            RETRY => HEAD,
            HEAD if value == unlocked => CS_READ,
            HEAD => K_ENTER,
            K_ENTER if value != 0 => K_ENTER,
            K_ENTER if self.variant == Variant::SleepWithoutRecheck => K_QUEUE,
            K_ENTER => K_CHECK,
            K_CHECK if value == contended => K_QUEUE,
            K_CHECK => K_LEAVE_AWAKE,
            K_LEAVE_AWAKE => self.to_spin(l, true),
            K_QUEUE => K_LEAVE_ASLEEP,
            K_LEAVE_ASLEEP => SLEEP,
            SLEEP => WOKE,
            WOKE => self.to_spin(l, true),
            CS_READ => {
                l.seen = value;
                CS_WRITE
            }
            CS_WRITE => UNLOCK,
            UNLOCK if self.variant == Variant::UnlockInTwoSteps => {
                l.seen = value;
                UNLOCK_STORE
            }
            UNLOCK_STORE | UNLOCK => {
                let old = if l.pc == UNLOCK { value } else { l.seen };
                if old == contended { W_ENTER } else { DONE }
            }
            W_ENTER if value != 0 => W_ENTER,
            W_ENTER => W_QUEUE,
            W_QUEUE if value == 0 => W_LEAVE,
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
            W_LEAVE => DONE,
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
        Ok(())
    }
    fn at_end(&self, m: &[u64], _: &[Local]) -> Result<(), String> {
        let n = self.threads as u64;
        if m[COUNT] != n || m[STATE] != 0 || m[QUEUE] != 0 || m[WOKEN..].iter().any(|w| *w != 0) {
            return Err(std::format!("end: {m:?}"));
        }
        Ok(())
    }
}

/// Le protocole : exclusion mutuelle à chaque état, et dans chaque fin
/// chaque fil est passé (aucun réveil perdu : un dormeur oublié est un
/// interblocage), la file vide et aucun réveil en trop resté levé. Deux et
/// trois fils, sans attente active et avec un tour.
#[test]
fn the_lock_excludes_and_loses_no_wakeup_in_every_interleaving() {
    let threads: &[usize] = if cfg!(miri) { &[2] } else { &[2, 3] };
    for &threads in threads {
        for spins in [0, 1] {
            for memory in [Memory::Sc, Memory::Tso] {
                let model = LockModel {
                    threads,
                    spins,
                    variant: Variant::Lock,
                };
                explore(&model, memory, 5_000_000)
                    .unwrap_or_else(|f| panic!("{threads} {spins} {memory:?}: {f:?}"));
            }
        }
    }
}

/// Un noyau qui réveille deux fois le même dormeur est trouvé : le
/// réveil est compté par ajout, l'invariant voit 2 (ou la fin voit un
/// réveil resté levé).
#[test]
fn a_wake_that_leaves_the_sleeper_queued_is_a_double_wakeup() {
    let threads = if cfg!(miri) { 2 } else { 3 };
    for memory in [Memory::Sc, Memory::Tso] {
        let model = LockModel {
            threads,
            spins: 0,
            variant: Variant::WakeWithoutPop,
        };
        let err = explore(&model, memory, 5_000_000).unwrap_err();
        assert!(
            matches!(&err.what, Fault::Invariant(why) if why.contains("woken twice"))
                || matches!(err.what, Fault::End(_)),
            "{memory:?} {err:?}"
        );
    }
}

/// Les deux fautes sont trouvées : un fil endormi pour toujours.
#[test]
fn a_sleep_without_recheck_or_a_two_step_unlock_loses_a_wakeup() {
    for variant in [Variant::SleepWithoutRecheck, Variant::UnlockInTwoSteps] {
        for memory in [Memory::Sc, Memory::Tso] {
            let model = LockModel {
                threads: 2,
                spins: 0,
                variant,
            };
            let err = explore(&model, memory, 5_000_000).unwrap_err();
            assert!(
                matches!(err.what, Fault::Deadlock(_)),
                "{variant:?} {memory:?} {err:?}"
            );
        }
    }
}
