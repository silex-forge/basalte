//! Passage à l'échelle du tas d'un processus (scénario `heap-scale`,
//! 0.33.1, défaut mesuré par Pyrite) : quatre fils qui allouent et
//! libèrent sur le même `ProcessHeap` ne vont pas beaucoup plus lentement
//! ensemble que l'un après l'autre. Jusqu'en 0.33.0, un fil qui trouvait
//! le verrou du tas pris bouclait sur `thread_yield`, un appel au noyau
//! par tour, et chaque appel prenait le verrou global du noyau.
//!
//! La mesure est un rapport pris sur la même machine (même nombre de
//! cœurs, avec ou sans KVM) : le temps des quatre fils lancés ensemble,
//! sur celui des mêmes fils lancés l'un après l'autre, sans contention.
//! Le tas a un seul verrou : ensemble, ses sections restent en série, et
//! seul le travail hors du tas (remplir les blocs) se fait en parallèle.
//! Le programme dit aussi le temps de processeur dépensé ensemble, sur
//! celui de la série : ce que les fils en attente brûlent.
//!
//! D'abord, un essai déterministe (relecture de 0.33.1) : le fil
//! principal tient le verrou du tas (`ProcessHeap::hold`, fonctionnalité
//! `test-hooks`) pendant 50 ms et lance deux fils qui allouent ; ils
//! doivent dormir sur le futex du verrou, sans un seul `thread_yield`, et
//! finir quand il le rend. Les appels au noyau sont comptés par
//! `basalte_sys::syscall_count`. L'ancienne attente (`thread_yield` en
//! boucle) le fait échouer à coup sûr, quel que soit l'hôte.
//!
//! Depuis 0.34.0 (caches communs devant le tas central), la sonde mesure
//! aussi, en alternance dans la même machine, le tas de 0.29.0 à 0.33.0
//! (`YieldHeap` : un verrou attendu par `thread_yield`, sans cache), et
//! compare les deux essai par essai : la médiane des rapports ne doit le
//! dire plus lent ni seul (série), ni ensemble.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::hint::black_box;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_sys::heap::{ProcessHeap, YieldHeap, busy_shards, heap_words};
use basalte_sys::start::{Cap, StartWord, start_block};
use basalte_sys::{
    Error, INIT_SELF, STATS_NEXT, STATS_PROCESS_BYTES, STATS_PROCESSES, STATS_REWIND, Syscall,
    THREAD_SPEC_VERSION, ThreadSpec, clock_now, debug_write, handle_close, notification_create,
    process_exit, stats_read, syscall_count, syscall_total, thread_create, thread_exit, wait,
};

#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: heap-scale";

static HEAP: ProcessHeap<{ heap_words(16 << 20) }> = ProcessHeap::new();

/// Le tas de référence, à 768 Gio : hors de celui du processus (512 Gio)
/// et des images et piles que place `init`.
static REFERENCE: YieldHeap<{ heap_words(16 << 20) }> = YieldHeap::new(768 << 30);

/// Vrai pendant les mesures du tas de référence : les allocations y vont ;
/// chaque bloc est rendu au tas de sa région.
static ON_REFERENCE: AtomicBool = AtomicBool::new(false);

/// L'allocateur du programme : `HEAP`, ou `REFERENCE` pendant ses mesures.
struct Switch;

// SAFETY: chaque demande va entière à un des deux tas, qui tiennent le
// contrat de `GlobalAlloc` ; un bloc est rendu au tas dont la région le
// contient, celui qui l'a donné (régions disjointes).
unsafe impl GlobalAlloc for Switch {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ON_REFERENCE.load(Ordering::Relaxed) {
            // SAFETY: contrat de `GlobalAlloc`, transmis.
            unsafe { REFERENCE.alloc(layout) }
        } else {
            // SAFETY: idem.
            unsafe { HEAP.alloc(layout) }
        }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if REFERENCE.contains(block as u64) {
            // SAFETY: bloc donné par `REFERENCE` avec ce `layout`.
            unsafe { REFERENCE.dealloc(block, layout) }
        } else {
            // SAFETY: bloc donné par `HEAP` avec ce `layout`.
            unsafe { HEAP.dealloc(block, layout) }
        }
    }
}

#[global_allocator]
static ALLOCATOR: Switch = Switch;

/// Fils, et tours de chacun.
const THREADS: usize = 4;
const TURNS: u64 = 400_000;
/// Mesures (série puis ensemble) de chaque tas, en alternance ; le
/// meilleur rapport et les médianes sont retenus : un processeur virtuel
/// peut perdre un moment son cœur de l'hôte. Onze depuis la relecture de
/// 0.34.0 : avec cinq, le contrôle refusait le tas de 5c86716 lui-même une
/// fois sur dix sous KVM sur 4 processeurs (seconde machine au repos) ;
/// avec onze, 0 sur 10, et 0 sur 30 pour 0.34.0. Sans KVM, 42 s au plus.
const TRIES: usize = 11;

/// Marge, en centièmes, sur le tas de référence : la médiane des rapports
/// pris essai par essai est d'au plus `100 + MARGIN`, seul (série) et
/// ensemble. Jusqu'en 0.37.0, le rapport des deux médianes : quand l'hôte
/// changeait de cadence au milieu des essais (les deux tas deux fois plus
/// lents ensuite), elles tombaient de part et d'autre du changement, et le
/// scénario refusait un tas plus rapide dans chaque paire. Mesuré sur des cœurs
/// libres (seconde machine, onze mesures, quinze lancements sous KVM sur
/// 4 processeurs et cinq dans chaque autre colonne), le rapport des
/// médianes d'un lancement est d'au plus 1,05. Sur un hôte chargé, la
/// mesure ne dit que l'hôte : la porte se lance sur des cœurs libres.
const MARGIN: u64 = 10;
/// Rapport le plus grand admis, en centièmes (le meilleur de [`TRIES`]).
/// Jusqu'en 0.33.2, un seul verrou : le rapport suivait la charge de
/// l'hôte (de 112 à 290 avec KVM sur 4 processeurs simulés par 3 cœurs
/// chargés), et le seuil, porté à 400 en 0.33.2, n'arrêtait plus que
/// l'effondrement. Avec les caches devant le tas central (0.34.0), les
/// fils ne se disputent plus le tas : chaque mesure, sur une seconde
/// machine (sous KVM et sans), de 22 à 128. Le seuil redevient serré : un
/// verrou qui sérialiserait de nouveau les fils le dépasse.
const MAX_RATIO: u64 = 150;

/// Réveils permis dans la phase « ensemble » : deux par sommeil, plus
/// cette marge. Un réveil qui trouve un dormeur répond à un sommeil ; un
/// réveil vide (l'inscrit n'a pas encore atteint le noyau) est refait
/// jusqu'à ce que l'inscrit dorme ou se retire, sans borne fixe : après
/// quatre de suite, le rendu cède le processeur avant chaque nouvel essai
/// (0.34.0). Le seuil dit ce qui a été mesuré, pas une borne prouvée. La 0.33.1 (c948fbe) réveillait à
/// chaque rendu tant que la contention durait : sous KVM sur 4
/// processeurs, 124 280 à 188 687 `futex_wake` pour 53 186 à 92 889
/// `futex_wait` par mesure, l'essai échoue à chaque passe (18 sur 18) ;
/// c'est ce que le rapport ensemble / série ne voyait pas. Mesuré en
/// 0.33.2 : autant de réveils que de sommeils à 20 % près (médiane sous
/// KVM sur 4 processeurs : 40 308 pour 38 550).
const WAKE_SLACK: u64 = 64;

/// Tours faits, et blocs dont le contenu a changé.
static DONE: AtomicU64 = AtomicU64::new(0);
static CORRUPT: AtomicU64 = AtomicU64::new(0);

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &str) -> ! {
    say(format!("heap-scale: FAILED ({why})\n").as_bytes());
    process_exit(1)
}

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail("clock"))
}

/// Marque d'un bloc : le fil (deux bits hauts) et le tour (six bits).
/// Deux fils n'écrivent jamais la même : un bloc donné à deux fils à la
/// fois porte la marque de l'autre.
fn mark(seed: u64, turn: u64) -> u8 {
    ((seed & 3) << 6 | turn & 63) as u8
}

/// La charge du reproducteur de Pyrite : blocs de 16 à 2 047 octets,
/// huit gardés vivants, l'un remplacé à chaque tour ; chaque bloc sorti
/// est vérifié contre la marque qu'il devait porter.
fn churn(seed: u64, turns: u64) {
    let mut kept: Vec<(Vec<u8>, u8)> = Vec::with_capacity(8);
    for turn in 0..turns {
        let size = 16 + (turn.wrapping_mul(2_654_435_761).wrapping_add(seed) % 2032) as usize;
        let want = mark(seed, turn);
        let block = alloc::vec![want; size];
        if kept.len() == 8 {
            // Premier et dernier octets seulement : relire tout le bloc
            // dominerait le tour (sous émulation surtout), et le tas ne
            // serait plus disputé.
            let (old, want) = kept.swap_remove(turn as usize % 8);
            if old[0] != want || old[old.len() - 1] != want {
                CORRUPT.fetch_add(1, Ordering::Relaxed);
            }
        }
        kept.push((black_box(block), want));
    }
    DONE.fetch_add(turns, Ordering::Relaxed);
}

/// Charge de l'essai forcé : des blocs d'une page, que le tas central
/// sert toujours (0.34.0 : les petits blocs passent par les caches, qui
/// peuvent avoir de quoi servir sans lui).
fn churn_pages(seed: u64, turns: u64) {
    let mut kept: Vec<(Vec<u8>, u8)> = Vec::with_capacity(8);
    for turn in 0..turns {
        let want = mark(seed, turn);
        if kept.len() == 8 {
            let (old, want) = kept.swap_remove(turn as usize % 8);
            if old[0] != want || old[old.len() - 1] != want {
                CORRUPT.fetch_add(1, Ordering::Relaxed);
            }
        }
        kept.push((black_box(alloc::vec![want; 4096]), want));
    }
    DONE.fetch_add(turns, Ordering::Relaxed);
}

basalte_sys::thread_entry!(worker_entry => worker);
/// Fil de mesure : `arg` = graine (2 bits) et tours. La pile reçue est
/// vérifiée : dans le corps d'une fonction qui en appelle d'autres, `rsp`
/// est aligné sur 16 si l'entrée suivait la convention (`rsp + 8` aligné,
/// comme après un `call`) ; une entrée directe le laisse décalé de 8.
extern "C" fn worker(arg: u64) -> ! {
    let rsp: u64;
    // SAFETY: lit `rsp`, sans rien écrire.
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack)) };
    if !rsp.is_multiple_of(16) {
        fail("thread stack misaligned");
    }
    let turns = arg >> 2;
    if turns == FORCED_TURNS {
        churn_pages(arg & 3, turns);
    } else {
        churn(arg & 3, turns);
    }
    thread_exit()
}

/// Piles des fils, prises une fois au tas.
fn stacks() -> Vec<u64> {
    (0..THREADS)
        .map(|_| {
            let stack: &'static mut [u64] = Vec::leak(alloc::vec![0u64; 4096]);
            stack.as_mut_ptr_range().end as u64
        })
        .collect()
}

/// Lance les fils `first..first + count`, `turns` tours chacun, sans
/// attendre. N'alloue pas (appelé verrou du tas tenu) : l'échec est rendu.
fn start(
    stacks: &[u64],
    first: usize,
    count: usize,
    turns: u64,
    done: u64,
) -> Result<(), &'static str> {
    for (slot, &stack) in stacks.iter().enumerate().skip(first).take(count) {
        let spec = ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: worker_entry as *const () as u64,
            stack,
            arg: slot as u64 | turns << 2,
            handles: done << 32,
            end_bits: 1 << slot,
            ..ThreadSpec::default()
        };
        // La poignée ne sert pas : la notification dit la fin.
        let thread = thread_create(u64::from(INIT_SELF), &spec).map_err(|_| "thread_create")?;
        handle_close(thread).map_err(|_| "thread handle")?;
    }
    Ok(())
}

/// Lance les fils `first..first + count` ensemble et attend leur fin.
fn run(stacks: &[u64], first: usize, count: usize, done: u64) {
    start(stacks, first, count, TURNS, done).unwrap_or_else(|why| fail(why));
    finish(first, count, done);
}

/// Attend la fin des fils `first..first + count`.
fn finish(first: usize, count: usize, done: u64) {
    let all = ((1u64 << count) - 1) << first;
    let mut got = 0;
    let deadline = now() + 300_000_000_000;
    while got & all != all {
        got |= wait(done, deadline).unwrap_or_else(|_| fail("threads never ended"));
    }
}

/// Le mot `i` du tampon de messages de ce fil.
fn word(buffer: u64, i: u64) -> u64 {
    // SAFETY: tampon de messages du fil principal (256 octets), écrit par
    // le noyau ; `i` reste sous 32.
    unsafe { core::ptr::read_volatile((buffer + 8 * i) as *const u64) }
}

/// Temps de processeur de ce processus jusqu'ici, en nanosecondes (sa
/// fiche de `stats_read`, 0.32.0) : le temps de ses fils, appels au noyau
/// compris, compté au changement de fil et au battement.
fn cpu_ns(stats: u64, buffer: u64) -> u64 {
    let mut arg = STATS_REWIND;
    loop {
        let (n, more) =
            stats_read(stats, STATS_PROCESSES, arg).unwrap_or_else(|_| fail("stats_read"));
        for e in 0..n {
            let base = e * STATS_PROCESS_BYTES / 8;
            // Longueur 10, puis « heap-sc » : le nom donné par `init`.
            if word(buffer, base + 7).to_le_bytes() == *b"\x0aheap-sc" {
                return word(buffer, base + 3);
            }
        }
        if !more {
            fail("own entry not listed");
        }
        arg = STATS_NEXT;
    }
}

/// Tours de chaque fil de l'essai forcé, et durée du verrou tenu.
const FORCED_TURNS: u64 = 1000;
const FORCED_HOLD_NS: u64 = 50_000_000;

/// L'essai déterministe : le verrou du tas central tenu par ce fil, deux
/// fils qui allouent des blocs d'une page (servis par lui seul) dorment
/// sur son futex sans appeler `thread_yield`, puis finissent quand il est
/// rendu.
fn forced(stacks: &[u64], done: u64) -> Result<(), &'static str> {
    let nap = notification_create().unwrap_or_else(|_| fail("notification"));
    let before = DONE.load(Ordering::Relaxed);
    let yields = syscall_count(Syscall::ThreadYield);
    let sleeps = syscall_count(Syscall::FutexWait);
    let wakes = syscall_count(Syscall::FutexWake);
    let held = HEAP.hold(|| {
        // Rien n'est alloué ici (`fail` allouerait : il attendrait ce
        // verrou) : les piles sont prises, `ThreadSpec` est sur la pile,
        // `wait` n'alloue pas ; un échec est rendu, dit après le rendu.
        start(stacks, 0, 2, FORCED_TURNS, done)?;
        let clock = || clock_now(0).map_err(|_| "clock");
        let until = clock()? + FORCED_HOLD_NS;
        while clock()? < until {
            if !matches!(wait(nap, until), Err(Error::TimedOut) | Ok(_)) {
                return Err("nap");
            }
        }
        Ok((
            DONE.load(Ordering::Relaxed) == before,
            syscall_count(Syscall::FutexWait) - sleeps,
        ))
    });
    let (still, slept) = held.unwrap_or_else(|why| fail(why));
    finish(0, 2, done);
    let _ = handle_close(nap);
    let yields = syscall_count(Syscall::ThreadYield) - yields;
    let wakes = syscall_count(Syscall::FutexWake) - wakes;
    say(format!(
        "heap-scale: heap lock held 50 ms: {slept} futex sleeps, {yields} thread_yield calls, {wakes} futex wakes, both waiters done after\n"
    )
    .as_bytes());
    if !still {
        return Err("a thread allocated while the heap lock was held");
    }
    if yields != 0 {
        return Err("waiting on the heap lock called thread_yield");
    }
    if slept < 2 || wakes < 1 {
        return Err("the waiters did not sleep on the futex");
    }
    if DONE.load(Ordering::Relaxed) != before + 2 * FORCED_TURNS {
        return Err("the waiters did not finish after the lock was released");
    }
    Ok(())
}

/// Une mesure : temps et temps de processeur en série et ensemble, appels
/// au noyau de la phase « ensemble ».
struct Measure {
    serial: u64,
    serial_cpu: u64,
    together: u64,
    together_cpu: u64,
    calls: [u64; 3],
    /// Caches trouvés pris pendant la phase « ensemble ».
    busy: u64,
    /// Appels au noyau de la phase « série », tous numéros : ceux des
    /// fils (création, fin, attente) et, s'il y en a, ceux du tas.
    serial_calls: u64,
}

/// Les fils l'un après l'autre, puis ensemble.
fn measure(stacks: &[u64], done: u64, stats: u64, buffer: u64) -> Measure {
    let (start, cpu) = (now(), cpu_ns(stats, buffer));
    let before = syscall_total();
    for slot in 0..THREADS {
        run(stacks, slot, 1, done);
    }
    let serial_calls = syscall_total() - before;
    let (serial, serial_cpu) = (now() - start, cpu_ns(stats, buffer) - cpu);
    let (start, cpu) = (now(), cpu_ns(stats, buffer));
    let calls = futex_calls();
    let busy = busy_shards();
    run(stacks, 0, THREADS, done);
    let busy = busy_shards() - busy;
    let (together, together_cpu) = (now() - start, cpu_ns(stats, buffer) - cpu);
    let after = futex_calls();
    Measure {
        serial,
        serial_cpu,
        together,
        together_cpu,
        calls: [0, 1, 2].map(|i| after[i] - calls[i]),
        busy,
        serial_calls,
    }
}

/// Appels `futex_wait`, `futex_wake` et `thread_yield` faits jusqu'ici.
fn futex_calls() -> [u64; 3] {
    [
        syscall_count(Syscall::FutexWait),
        syscall_count(Syscall::FutexWake),
        syscall_count(Syscall::ThreadYield),
    ]
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word0: u64) -> ! {
    let buffer = StartWord::decode(word0).messages;
    // SAFETY: service lancé par `init`, `word0` est son mot de départ.
    let block = unsafe { start_block(word0) }.unwrap_or_else(|_| fail("start block"));
    let stats = u64::from(block.handle(Cap::Stats).unwrap_or_else(|| fail("stats")));
    let stacks = stacks();
    let done = notification_create().unwrap_or_else(|_| fail("notification"));
    // Le verdict de l'essai forcé est dit après les mesures : une variante
    // de mesure qui l'échoue (l'ancienne attente) est mesurée quand même.
    let forced_verdict = forced(&stacks, done);
    let forced_turns = DONE.load(Ordering::Relaxed);
    let mut best = u64::MAX;
    let mut wakes_over = None;
    let (mut mine, mut reference) = (Vec::new(), Vec::new());
    for attempt in 0..TRIES {
        // Ordre alterné : chaque tas passe autant de fois le premier.
        for on_reference in [attempt % 2 == 1, attempt % 2 == 0] {
            ON_REFERENCE.store(on_reference, Ordering::Relaxed);
            let m = measure(&stacks, done, stats, buffer);
            ON_REFERENCE.store(false, Ordering::Relaxed);
            if on_reference {
                say(format!(
                    "heap-scale: reference thread_yield heap, serial {} us, together {} us, together {} thread_yield, serial {} system calls\n",
                    m.serial / 1000,
                    m.together / 1000,
                    m.calls[2],
                    m.serial_calls,
                )
                .as_bytes());
                reference.push((m.serial, m.together));
                continue;
            }
            let ratio = m.together * 100 / m.serial.max(1);
            let spent = m.together_cpu * 100 / m.serial_cpu.max(1);
            say(format!(
                "heap-scale: {THREADS} threads, {TURNS} turns each, serial {} us, together {} us, ratio {ratio} hundredths, processor time together {spent} hundredths of serial, together {} futex_wait {} futex_wake {} thread_yield, {} busy caches, serial {} system calls\n",
                m.serial / 1000,
                m.together / 1000,
                m.calls[0],
                m.calls[1],
                m.calls[2],
                m.busy,
                m.serial_calls,
            )
            .as_bytes());
            best = best.min(ratio);
            if m.calls[1] > 2 * m.calls[0] + WAKE_SLACK {
                wakes_over = Some((m.calls[1], m.calls[0]));
            }
            mine.push((m.serial, m.together));
        }
    }
    if DONE.load(Ordering::Relaxed) != forced_turns + 4 * TRIES as u64 * THREADS as u64 * TURNS {
        fail("rounds");
    }
    if CORRUPT.load(Ordering::Relaxed) != 0 {
        fail("corrupted block");
    }
    if let Err(why) = forced_verdict {
        fail(why);
    }
    if let Some((wakes, waits)) = wakes_over {
        fail(&format!(
            "{wakes} futex_wake for {waits} futex_wait, above twice plus {WAKE_SLACK}"
        ));
    }
    let median = |v: &mut Vec<(u64, u64)>, pick: fn(&(u64, u64)) -> u64| {
        let mut x: Vec<u64> = v.iter().map(pick).collect();
        x.sort_unstable();
        x[x.len() / 2]
    };
    let (serial, together) = (median(&mut mine, |m| m.0), median(&mut mine, |m| m.1));
    let (ref_serial, ref_together) = (
        median(&mut reference, |m| m.0),
        median(&mut reference, |m| m.1),
    );
    say(format!(
        "heap-scale: medians of {TRIES}: serial {} us (thread_yield heap {} us), together {} us (thread_yield heap {} us)\n",
        serial / 1000,
        ref_serial / 1000,
        together / 1000,
        ref_together / 1000,
    )
    .as_bytes());
    // Le jugement se fait paire par paire (0.38.0) : les deux mesures d'un
    // essai se suivent, sous la même cadence de l'hôte.
    let mut pairs: Vec<(u64, u64)> = mine
        .iter()
        .zip(&reference)
        .map(|(m, r)| (m.0 * 100 / r.0.max(1), m.1 * 100 / r.1.max(1)))
        .collect();
    let (alone, crowded) = (median(&mut pairs, |p| p.0), median(&mut pairs, |p| p.1));
    say(format!(
        "heap-scale: median of the {TRIES} ratios to the thread_yield heap: serial {alone} hundredths, together {crowded} hundredths\n"
    )
    .as_bytes());
    if alone.max(crowded) > 100 + MARGIN {
        fail(&format!(
            "slower than the thread_yield heap by more than {MARGIN} %"
        ));
    }
    if best > MAX_RATIO {
        fail(&format!("best ratio {best} above {MAX_RATIO}"));
    }
    say(format!(
        "heap-scale: together at most 1.5 times as slow as serial (best ratio {best} <= {MAX_RATIO}), futex_wake at most twice futex_wait plus {WAKE_SLACK}, not slower than the thread_yield heap (margin {MARGIN} %)\n"
    )
    .as_bytes());
    process_exit(0)
}
