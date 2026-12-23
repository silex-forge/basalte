//! Sondes de 0.16.0 : les fils des processus servis par tous les cœurs
//! démarrés. Chaque ligne commence par `smp:` ; sur un seul cœur, elles
//! passent aussi (rien n'y suppose plusieurs cœurs ; l'accélération y est
//! d'environ 100 centièmes).

use super::*;

/// Nombre de cœurs qui servent des fils, et fils lancés par contrôle
/// (au plus [`WORKERS`]).
fn cpus() -> u64 {
    basalte_sys::cpu_count().unwrap_or_else(|_| fail(b"smp: FAILED (cpu_count)\n"))
}

/// Échéance d'une attente de ces contrôles : soixante secondes depuis
/// 0.17.3 (vingt avant ; le calcul mesuré est lent sans KVM, et les
/// 20 000 passages de main de la page de l'horloge ont dépassé vingt
/// secondes sous un hôte trois fois surchargé).
fn deadline() -> u64 {
    clock_now(0).unwrap_or(0) + 60_000_000_000
}

/// Fil `slot` qui exécute `entry(arg)`, sa pile et son tampon à
/// `worker_va(slot)` ; sa fin lève le bit `1 << slot` de `done`.
fn spawn(slot: usize, entry: basalte_sys::ThreadEntry, arg: u64, done: u64) -> [u64; 2] {
    let bad = || -> ! { fail(b"smp: FAILED (thread setup)\n") };
    let (me, rw) = (u64::from(INIT_SELF), ACCESS_READ | ACCESS_WRITE);
    let buffer = memory_create(1).unwrap_or_else(|_| bad());
    let stack = memory_create(MSG_STACK_PAGES).unwrap_or_else(|_| bad());
    let va = worker_va(slot);
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: entry as *const () as u64,
        stack: va + (1 + MSG_STACK_PAGES) * 4096,
        arg,
        handles: buffer | done << 32,
        end_bits: 1 << slot,
        ..ThreadSpec::default()
    };
    if memory_map(me, buffer, va, 0, 1, rw).is_err()
        || memory_map(me, stack, va + 4096, 0, MSG_STACK_PAGES, rw).is_err()
        || thread_create(me, &spec).is_err()
    {
        bad();
    }
    [buffer, stack]
}

/// Lance `n` fils (`entry(arg(slot))`) et attend leur fin ; rend le temps
/// écoulé (ns), du premier lancement à la dernière fin.
fn run_threads(n: usize, entry: basalte_sys::ThreadEntry, arg: impl Fn(usize) -> u64) -> u64 {
    let done = notification_create().unwrap_or_else(|_| fail(b"smp: FAILED (notification)\n"));
    let start = clock_now(0).unwrap_or(0);
    let mut owned = [[0u64; 2]; WORKERS];
    for (slot, o) in owned.iter_mut().enumerate().take(n) {
        *o = spawn(slot, entry, arg(slot), done);
    }
    let (all, end) = ((1u64 << n) - 1, deadline());
    let mut got = 0;
    while got != all {
        got |= wait(done, end).unwrap_or_else(|_| fail(b"smp: FAILED (threads never ended)\n"));
    }
    let elapsed = clock_now(0).unwrap_or(0) - start;
    for (slot, mems) in owned.iter().enumerate().take(n) {
        unmap_all(
            worker_va(slot),
            1 + MSG_STACK_PAGES,
            b"smp: FAILED (unmap)\n",
        );
        close_owned(mems);
    }
    let _ = handle_close(done);
    elapsed
}

// ---- Accélération d'un calcul ----

/// Pas de calcul de la mesure d'accélération, partagés entre les fils.
const SPIN_STEPS: u64 = 40_000_000;
static SPIN_OUT: [AtomicU64; WORKERS] = [const { AtomicU64::new(0) }; WORKERS];

basalte_sys::thread_entry!(spin_worker_entry => spin_worker);
/// Fil de calcul : `arg` = place (8 bits) et pas ; une suite de
/// décalages-xor, chaque pas dépend du précédent (rien à paralléliser
/// dans le fil, rien de partagé entre fils).
extern "C" fn spin_worker(arg: u64) -> ! {
    let (slot, steps) = ((arg & 0xFF) as usize, arg >> 8);
    let mut x = 0x9E37_79B9_7F4A_7C15 ^ slot as u64;
    for _ in 0..steps {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    SPIN_OUT[slot].store(core::hint::black_box(x), Ordering::SeqCst);
    thread_exit()
}

/// Le même calcul sur un fil, puis partagé entre `n` fils : rend
/// l'accélération en centièmes, la meilleure de [`SPEEDUP_TRIES`] mesures
/// (un processeur virtuel peut partager un moment son cœur de l'hôte avec
/// un autre programme : vu, sur deux processeurs, 115 à 125 au lieu de
/// 200 une fois sur deux).
fn speedup(n: usize) -> u64 {
    let steps = SPIN_STEPS;
    let share = steps / n as u64;
    (0..SPEEDUP_TRIES)
        .map(|_| {
            let one = run_threads(1, spin_worker_entry, |slot| slot as u64 | steps << 8);
            let many = run_threads(n, spin_worker_entry, |slot| slot as u64 | share << 8);
            say_numbers(
                &[
                    (b"smp: one thread ", one / 1000),
                    (b" us, shared ", many / 1000),
                ],
                b" us\n",
            );
            one * 100 / many.max(1)
        })
        .max()
        .unwrap_or(0)
}

/// Mesures de l'accélération, la meilleure retenue.
const SPEEDUP_TRIES: usize = 3;

// ---- Course sur un compteur protégé ----

/// Passes, fils et incréments de chaque fil par passe.
const RACE_PASSES: u64 = 20;
const RACE_INCREMENTS: u64 = 20_000;

/// Verrou à attente par adresse : 0 libre, 1 pris, 2 pris avec des
/// attendants (Drepper, « Futexes are tricky », mutex 2).
static RACE_LOCK: AtomicU32 = AtomicU32::new(0);
/// Compteur protégé : lu puis écrit en deux temps (une course le
/// perdrait).
static RACE_COUNTER: AtomicU64 = AtomicU64::new(0);
/// Attentes faites sur le verrou (contention réelle).
static RACE_WAITS: AtomicU64 = AtomicU64::new(0);

fn race_lock() {
    if RACE_LOCK
        .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
        .is_ok()
    {
        return;
    }
    while RACE_LOCK.swap(2, Ordering::Acquire) != 0 {
        RACE_WAITS.fetch_add(1, Ordering::Relaxed);
        let _ = futex_wait(&RACE_LOCK, 2, u64::MAX);
    }
}

fn race_unlock() {
    if RACE_LOCK.swap(0, Ordering::Release) == 2 {
        let _ = futex_wake(&RACE_LOCK, 1);
    }
}

basalte_sys::thread_entry!(race_worker_entry => race_worker);
extern "C" fn race_worker(_: u64) -> ! {
    for _ in 0..RACE_INCREMENTS {
        race_lock();
        let v = RACE_COUNTER.load(Ordering::Relaxed);
        core::hint::spin_loop();
        RACE_COUNTER.store(v + 1, Ordering::Relaxed);
        race_unlock();
    }
    thread_exit()
}

// ---- Page de l'horloge entre deux cœurs ----

const CLOCK_HANDOFFS: u64 = 5_000;
/// Tour : pair, au fil 0 ; impair, au fil 1.
static CLOCK_TURN: AtomicU64 = AtomicU64::new(0);
/// Dernière lecture de la page, publiée par le fil qui a la main.
static CLOCK_LAST: AtomicU64 = AtomicU64::new(0);
static CLOCK_BACKWARDS: AtomicU64 = AtomicU64::new(0);

basalte_sys::thread_entry!(clock_worker_entry => clock_worker);
/// Fil `arg` (0 ou 1) : à son tour, lit la page de l'horloge, compare à
/// la lecture publiée par l'autre (jamais en deçà), publie, passe la main.
extern "C" fn clock_worker(arg: u64) -> ! {
    for i in 0..CLOCK_HANDOFFS {
        let turn = 2 * i + arg;
        while CLOCK_TURN.load(Ordering::Acquire) != turn {
            thread_yield();
        }
        let now = basalte_sys::clock_monotonic();
        if now < CLOCK_LAST.load(Ordering::Acquire) {
            CLOCK_BACKWARDS.fetch_add(1, Ordering::Relaxed);
        }
        CLOCK_LAST.store(now, Ordering::Release);
        CLOCK_TURN.store(turn + 1, Ordering::Release);
    }
    thread_exit()
}

// ---- Retrait d'une page pendant qu'un autre cœur la lit ----

/// Page lue par l'enfant, page partagée où il compte ses lectures.
const READ_VA: u64 = 349 << 30;
const COUNT_VA: u64 = 350 << 30;
const READ_PATTERN: u64 = 0x5EED_0000_CAFE_0016;
const END_READER: u64 = 1 << 14;
const END_SPINNERS: u64 = 1 << 15;
/// Pages neuves remplies d'un autre motif après le retrait : une trame
/// rendue reprise ici serait vue par une traduction périmée.
const REFILL_PAGES: u64 = 64;

basalte_sys::thread_entry!(page_reader_entry => page_reader);
/// Enfant : lit sa page sans fin ; une valeur autre que le motif (trame
/// rendue lue par une traduction périmée) le fait sortir avec le code 2.
/// Le retrait doit le tuer d'une faute à l'adresse lue.
extern "C" fn page_reader(_: u64) -> ! {
    let page = READ_VA as *const u64;
    // SAFETY: pages projetées par le parent avant le démarrage (lecture
    // seule pour la première, lecture et écriture pour le compte).
    let count = unsafe { &*(COUNT_VA as *const AtomicU64) };
    loop {
        // SAFETY: comme ci-dessus ; la lecture faute une fois la page
        // retirée, ce que le contrôle attend.
        if unsafe { page.read_volatile() } != READ_PATTERN {
            process_exit(2)
        }
        count.fetch_add(1, Ordering::Relaxed);
    }
}

basalte_sys::thread_entry!(counting_spinner_entry => counting_spinner);
/// Enfant : chaque fil compte sans fin dans sa case de la page partagée.
extern "C" fn counting_spinner(arg: u64) -> ! {
    let slot = (arg >> 32) as usize;
    // SAFETY: page partagée projetée lecture et écriture par le parent.
    let count = unsafe { &*((COUNT_VA + 8 * slot as u64) as *const AtomicU64) };
    loop {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// Enfant de `entry` (fils `threads`, bande 0) avec, en plus de l'image,
/// `extra` (page lue, page des comptes) ; rend lui et ses poignées.
fn child_with(
    image: &[Segment],
    ended: u64,
    bit: u64,
    entry: basalte_sys::ThreadEntry,
    threads: u64,
    extra: &[Segment],
) -> (u64, [u64; CHILD_OWNED]) {
    let mut all = [Segment::default(); 6];
    let n = image.len() + extra.len();
    if n > all.len() {
        fail(b"smp: FAILED (segments)\n");
    }
    all[..image.len()].copy_from_slice(image);
    all[image.len()..n].copy_from_slice(extra);
    let ep = endpoint_create().unwrap_or_else(|_| fail(b"smp: FAILED (endpoint)\n"));
    let run = ChildRun {
        entry,
        band: 0,
        ep,
        rights: Rights::RECEIVE,
        threads,
    };
    let child = message_child(&all[..n], ended, bit, run);
    let _ = handle_close(ep);
    child
}

/// Page partagée des comptes, projetée ici à `COUNT_VA` ; rend sa
/// poignée.
fn count_page() -> u64 {
    let mem = memory_create(1).unwrap_or_else(|_| fail(b"smp: FAILED (count page)\n"));
    if memory_map(
        u64::from(INIT_SELF),
        mem,
        COUNT_VA,
        0,
        1,
        ACCESS_READ | ACCESS_WRITE,
    )
    .is_err()
    {
        fail(b"smp: FAILED (count map)\n");
    }
    mem
}

/// Compte `slot` de la page partagée.
fn count(slot: u64) -> u64 {
    // SAFETY: page projetée à `COUNT_VA` par `count_page`.
    unsafe { &*((COUNT_VA + 8 * slot) as *const AtomicU64) }.load(Ordering::Relaxed)
}

/// Attend la fin `bit` d'un enfant (`ended`).
fn child_end_bit(ended: u64, bit: u64, failed: &[u8]) {
    let end = deadline();
    while wait(ended, end).unwrap_or_else(|_| fail(failed)) & bit == 0 {}
}

/// Retrait pendant une lecture : l'enfant lit sa page sur un autre cœur ;
/// elle lui est retirée, sa trame rendue, et des pages neuves sont
/// remplies d'un autre motif. L'enfant doit mourir d'une faute à
/// l'adresse lue, jamais lire autre chose que le motif.
fn unmap_check(image: &[Segment], ended: u64) {
    let bad = |why: &[u8]| -> ! {
        say(b"smp: unmap ");
        fail(why)
    };
    let page = memory_create(1).unwrap_or_else(|_| bad(b"(page) FAILED\n"));
    let me = u64::from(INIT_SELF);
    if memory_map(me, page, COPY_VA, 0, 1, ACCESS_READ | ACCESS_WRITE).is_err() {
        bad(b"(map) FAILED\n");
    }
    // SAFETY: page projetée lecture et écriture à `COPY_VA` juste au-dessus.
    unsafe { (COPY_VA as *mut u64).write_volatile(READ_PATTERN) };
    unmap_all(COPY_VA, 1, b"smp: unmap (copy) FAILED\n");
    let counts = count_page();
    let extra = [
        Segment {
            mem: page,
            va: READ_VA,
            pages: 1,
            access: ACCESS_READ,
        },
        Segment {
            mem: counts,
            va: COUNT_VA,
            pages: 1,
            access: ACCESS_READ | ACCESS_WRITE,
        },
    ];
    let (child, owned) = child_with(image, ended, END_READER, page_reader_entry, 1, &extra);
    // L'enfant lit (sur un autre cœur s'il y en a ; sinon, il tourne à son
    // tour de tourniquet).
    let end = deadline();
    while count(0) < 1000 {
        if clock_now(0).unwrap_or(u64::MAX) >= end {
            bad(b"(reader never ran) FAILED\n");
        }
        thread_yield();
    }
    if memory_unmap(child, READ_VA, 1) != Ok(1) || handle_close(page).is_err() {
        bad(b"(unmap) FAILED\n");
    }
    // La trame rendue est reprise ici, remplie d'un autre motif.
    let refill = memory_create(REFILL_PAGES).unwrap_or_else(|_| bad(b"(refill) FAILED\n"));
    if memory_map(
        me,
        refill,
        COPY_VA,
        0,
        REFILL_PAGES,
        ACCESS_READ | ACCESS_WRITE,
    )
    .is_err()
    {
        bad(b"(refill map) FAILED\n");
    }
    for i in 0..REFILL_PAGES * 512 {
        // SAFETY: `REFILL_PAGES` pages projetées lecture et écriture.
        unsafe { ((COPY_VA + 8 * i) as *mut u64).write_volatile(!READ_PATTERN) };
    }
    child_end_bit(ended, END_READER, b"smp: unmap (reader end) FAILED\n");
    match process_status(child) {
        Ok(s) if s.state == page_fault(4) && s.code == READ_VA => {}
        Ok(s) if s.state == PROCESS_DEAD | CAUSE_EXITED << 8 && s.code == 2 => {
            bad(b"(a returned page was read through a stale translation) FAILED\n")
        }
        _ => bad(b"(reader status) FAILED\n"),
    }
    unmap_all(COPY_VA, REFILL_PAGES, b"smp: unmap (refill unmap) FAILED\n");
    let _ = handle_close(refill);
    unmap_all(COUNT_VA, 1, b"smp: unmap (count unmap) FAILED\n");
    let _ = handle_close(counts);
    close_owned(&owned);
    say(b"smp: page unmapped while another thread read it: clean fault at its address, no stale read\n");
}

/// Mort pendant le calcul : un enfant dont chaque fil compte sans fin
/// (au moins un compte vu de chacun : ils tournent) est tué ; sa fin est
/// signalée, cause « tué ». Rend son nombre de fils.
fn kill_check(image: &[Segment], ended: u64) -> u64 {
    let threads = cpus().saturating_sub(1).clamp(1, CHILD_THREADS);
    let counts = count_page();
    let extra = [Segment {
        mem: counts,
        va: COUNT_VA,
        pages: 1,
        access: ACCESS_READ | ACCESS_WRITE,
    }];
    let (child, owned) = child_with(
        image,
        ended,
        END_SPINNERS,
        counting_spinner_entry,
        threads,
        &extra,
    );
    let end = deadline();
    while (0..threads).any(|slot| count(slot) == 0) {
        if clock_now(0).unwrap_or(u64::MAX) >= end {
            fail(b"smp: kill FAILED (spinners never ran)\n");
        }
        thread_yield();
    }
    if process_kill(child).is_err() {
        fail(b"smp: kill FAILED\n");
    }
    child_end_bit(ended, END_SPINNERS, b"smp: kill FAILED (end)\n");
    match process_status(child) {
        Ok(s) if s.state == PROCESS_DEAD | CAUSE_KILLED << 8 && s.code == EXIT_KILLED => {}
        _ => fail(b"smp: kill FAILED (status)\n"),
    }
    unmap_all(COUNT_VA, 1, b"smp: kill FAILED (count unmap)\n");
    let _ = handle_close(counts);
    close_owned(&owned);
    threads
}

/// Contrôles `smp:` (0.16.0).
pub(crate) fn smp_check(image: &[Segment], ended: u64) {
    let cpus = cpus();
    say_numbers(&[(b"smp: ", cpus)], b" cpus serve threads\n");
    // Sur un seul cœur, la mesure est faite aussi (un fil : 100).
    let n = (cpus as usize).min(WORKERS);
    say_numbers(
        &[
            (b"speedup: ", n as u64),
            (b" threads ran a computation ", speedup(n)),
        ],
        b" hundredths as fast as one\n",
    );
    // Course : chaque passe, `n` fils (au moins deux) sous un même verrou.
    let racers = n.max(2);
    for pass in 0..RACE_PASSES {
        RACE_COUNTER.store(0, Ordering::SeqCst);
        run_threads(racers, race_worker_entry, |_| 0);
        let total = RACE_COUNTER.load(Ordering::SeqCst);
        if total != racers as u64 * RACE_INCREMENTS {
            say_numbers(&[(b"smp: race pass ", pass), (b" counted ", total)], b"");
            fail(b" FAILED (increments lost)\n");
        }
    }
    say_numbers(
        &[
            (b"smp: ", RACE_PASSES),
            (b" passes of ", racers as u64),
            (b" threads x ", RACE_INCREMENTS),
            (
                b" increments under a futex lock, none lost (",
                RACE_WAITS.load(Ordering::SeqCst),
            ),
        ],
        b" waits)\n",
    );
    CLOCK_TURN.store(0, Ordering::SeqCst);
    run_threads(2, clock_worker_entry, |slot| slot as u64);
    if CLOCK_BACKWARDS.load(Ordering::SeqCst) != 0 {
        fail(b"smp: FAILED (the clock page went backwards between threads)\n");
    }
    say_numbers(
        &[(b"smp: clock page never backwards over ", 2 * CLOCK_HANDOFFS)],
        b" handoffs between two threads\n",
    );
    unmap_check(image, ended);
    let killed = kill_check(image, ended);
    say_numbers(
        &[(b"smp: a process killed while its ", killed)],
        b" threads computed ended, killed\n",
    );
}
