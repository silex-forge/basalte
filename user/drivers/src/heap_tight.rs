//! Le vrai tas d'un processus à petite borne (scénario `heap-tight`,
//! relecture de f7c47dc, M-A et m-e) : un tas borné à 2 Mio, la taille
//! d'un pilote.
//!
//! 1. Un fil seul alloue des blocs de 2 Kio à une profondeur de pile et
//!    les rend à une autre, sur huit profondeurs écartées de plus de
//!    4 Kio. Jusqu'à la relecture, le cache était choisi par la page de
//!    `rsp` : chaque profondeur en remplissait un, les blocs dormaient dans
//!    l'un pendant qu'un autre découpait des pages neuves, et le tas
//!    gardait plusieurs fois ce que garde un cache. Le fil ne doit pas
//!    découper plus que ce que gardent trois caches pleins de blocs de
//!    2 Kio (16 pages chacun), et un bloc de 1,5 Mio doit encore tenir.
//!    Depuis la relecture, le cache est choisi par la tranche de 16 Kio de
//!    `rsp`.
//! 2. Même fil, blocs de 1 Kio (une classe que rien n'a découpée avant),
//!    quatre profondeurs voisines (moins de 16 Kio entre la première et la
//!    dernière) dans chacune de trois régions éloignées : le surplus est
//!    mesuré contre la limite écrite, un cache par tranche de 16 Kio de
//!    pile traversée, 8 pages de blocs de 1 Kio chacun, plus une marge
//!    nommée. Choisi par la page de `rsp` (f7c47dc), chaque
//!    profondeur aurait son cache : rouge.
//! 3. Trois fils allouent ensemble des blocs de 2 Kio jusqu'au refus : le
//!    tas central à court, chacun vide les caches des autres
//!    (`ProcessHeap::after_drain`, que rien n'atteignait). Chaque refus
//!    est jugé, pas seulement le dernier : au refus d'un fil, les fils
//!    tiennent déjà presque tout ce qu'un fil seul obtient ensuite (qui
//!    voit tout bloc libre), au plus une recharge en cours par autre fil
//!    près. À la fin, autant de blocs que le fil seul, aucun donné deux
//!    fois. Le coût d'un refus au tas plein est mesuré (relecture de
//!    54f2558, m3).
#![no_std]
#![no_main]

extern crate alloc;

use alloc::alloc::{alloc, dealloc};
use alloc::format;
use core::alloc::Layout;
use core::hint::black_box;
use core::sync::atomic::{AtomicU64, Ordering};

use basalte_sys::heap::{ProcessHeap, busy_shards, cache_drains, heap_words};
use basalte_sys::{
    INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, debug_write, handle_close, notification_create,
    process_exit, thread_create, thread_exit, wait,
};

#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: heap-tight";

const KIB: usize = 1 << 10;
const PAGE: usize = 4 * KIB;

/// Borne déclarée du tas : une tranche.
const BOUND: usize = 2048 * KIB;

#[global_allocator]
static HEAP: ProcessHeap<{ heap_words(BOUND) }> = ProcessHeap::new();

/// Un petit bloc : 2 Kio, deux par page.
const SMALL: Layout = match Layout::from_size_align(2 * KIB, 8) {
    Ok(l) => l,
    Err(_) => panic!(),
};
/// Un bloc moyen : 1 Kio, quatre par page. La phase 2 s'en sert : aucune
/// classe de 1 Kio n'a été découpée avant elle, ses pages découpées ne
/// viennent donc que d'elle (les blocs de 2 Kio laissés libres par la
/// phase 1 ne la nourrissent pas).
const MEDIUM: Layout = match Layout::from_size_align(KIB, 8) {
    Ok(l) => l,
    Err(_) => panic!(),
};
/// Blocs vivants à chaque tour des deux premières phases.
const LIVE: usize = 48;
/// Profondeurs de pile, et tours.
const DEPTHS: usize = 8;
const ROUNDS: usize = 64;
/// Ce que garde au plus un cache de blocs de 2 Kio, en pages : 32 blocs
/// (une recharge n'a lieu que si la classe y est vide).
const ONE_CACHE_PAGES: usize = 32 / 2;
/// Ce que garde au plus un cache de blocs de 1 Kio, en pages : 32 blocs.
const ONE_CACHE_MEDIUM_PAGES: usize = 32 / 4;
/// Borne de la phase 1, au-delà des blocs vivants : trois caches pleins
/// (relecture de 54f2558, m1 ; huit profondeurs de 4,2 Kio touchent 2 à
/// 4 tranches selon les cadres, mesuré 23 à 35 pages au-delà).
const THREE_CACHES_PAGES: usize = 3 * ONE_CACHE_PAGES;
/// Pages découpées pour d'autres classes (textes dits, tableaux de
/// `format!`) que les blocs de 2 Kio ne peuvent pas prendre.
const OTHER_CLASSES_PAGES: usize = 4;
/// Profondeurs de la deuxième phase, en cadres de plus de 4 Kio : quatre
/// voisines (12,6 Kio de la première à la dernière, une ou deux tranches)
/// dans chacune de trois régions à plus de 16 Kio l'une de l'autre.
const FAR: [usize; 12] = [0, 1, 2, 3, 8, 9, 10, 11, 16, 17, 18, 19];
/// Profondeur de l'allocateur sous le cadre qui note sa tranche : ses
/// cadres tiennent dans 1 Kio, la tranche de `rsp - 1 Kio` est notée aussi
/// (relecture de 54f2558, m2).
const BELOW: u64 = 1024;

/// Tranches de 16 Kio de pile (`rsp >> 14`) où ce fil a alloué ou rendu.
static mut WINDOWS: [u64; 32] = [0; 32];
static mut WINDOW_COUNT: usize = 0;

/// Note la tranche de 16 Kio de `rsp` (fil principal seul).
#[inline(never)]
fn note_window() {
    let rsp: u64;
    // SAFETY: lit `rsp`, sans rien écrire.
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack)) };
    for window in [rsp >> 14, (rsp - BELOW) >> 14] {
        // SAFETY: seul le fil principal y touche, hors de toute autre
        // référence.
        unsafe {
            let windows = &mut *core::ptr::addr_of_mut!(WINDOWS);
            let count = &mut *core::ptr::addr_of_mut!(WINDOW_COUNT);
            if !windows[..*count].contains(&window) && *count < windows.len() {
                windows[*count] = window;
                *count += 1;
            }
        }
    }
}

fn windows_seen() -> usize {
    // SAFETY: lu par le fil principal seul.
    unsafe { *core::ptr::addr_of!(WINDOW_COUNT) }
}

/// Oublie les tranches notées (fil principal seul).
fn forget_windows() {
    // SAFETY: seul le fil principal y touche.
    unsafe { *core::ptr::addr_of_mut!(WINDOW_COUNT) = 0 };
}

/// Compteur de temps du processeur.
fn cycles() -> u64 {
    // SAFETY: `rdtsc` ne lit qu'un compteur.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Blocs les plus nombreux qu'un fil peut tenir : toute la borne.
const MAX_BLOCKS: usize = BOUND / (2 * KIB);
const THREADS: usize = 3;

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &str) -> ! {
    say(b"heap-tight: FAILED (");
    say(why.as_bytes());
    say(b")\n");
    process_exit(1)
}

/// Appelle `f` sous `depth` cadres de plus de 4 Kio chacun.
#[inline(never)]
fn at_depth(depth: usize, f: &mut dyn FnMut()) {
    if depth == 0 {
        f();
        return;
    }
    let pad = black_box([0u8; 4200]);
    at_depth(depth - 1, f);
    black_box(&pad);
}

/// Pages du tas en service.
fn used_pages() -> usize {
    HEAP.used_bytes() / PAGE
}

/// `ROUNDS` tours : `LIVE` blocs de `size` alloués à la profondeur
/// `depth(tour)`, rendus à la profondeur `depth(tour + shift)`.
fn churn_at(size: Layout, depth: impl Fn(usize) -> usize, shift: usize) {
    let mut live = [0usize; LIVE];
    for round in 0..ROUNDS {
        at_depth(depth(round), &mut || {
            note_window();
            for slot in live.iter_mut() {
                // SAFETY: `size` n'est pas de taille nulle.
                let block = unsafe { alloc(size) };
                if block.is_null() {
                    fail("small block refused");
                }
                *slot = block as usize;
            }
        });
        at_depth(depth(round + shift), &mut || {
            note_window();
            for &block in &live {
                // SAFETY: bloc donné par `alloc(size)` ci-dessus.
                unsafe { dealloc(block as *mut u8, size) };
            }
        });
    }
}

/// Phase 1 : un fil, huit profondeurs.
fn one_thread_many_depths() {
    churn_at(SMALL, |r| r % DEPTHS, DEPTHS / 2);
    let pages = used_pages();
    let allowed = LIVE / 2 + THREE_CACHES_PAGES;
    say(format!(
        "heap-tight: one thread, {DEPTHS} stack depths, {ROUNDS} rounds of {LIVE} blocks of 2 KiB: {pages} pages split (at most {allowed})\n"
    )
    .as_bytes());
    if pages > allowed {
        fail("one thread split more than three caches hold");
    }
    let large = Layout::from_size_align(1536 * KIB, PAGE).unwrap_or_else(|_| fail("layout"));
    // SAFETY: `large` n'est pas de taille nulle.
    let block = unsafe { alloc(large) };
    if block.is_null() {
        fail("1.5 MiB refused after small blocks");
    }
    // SAFETY: bloc donné par `alloc(large)`.
    unsafe { dealloc(block, large) };
    say(b"heap-tight: 1.5 MiB granted after the small blocks\n");
}

/// Phase 2 : un fil, trois régions de quatre profondeurs voisines, blocs
/// de 1 Kio. La limite écrite (un cache par tranche de 16 Kio de pile
/// traversée) est mesurée : au plus `ONE_CACHE_MEDIUM_PAGES` pages par
/// tranche vue, plus les blocs vivants et `OTHER_CLASSES_PAGES`, au-delà
/// des pages découpées avant (`before`), les tranches de la phase 1
/// oubliées.
fn one_thread_far_depths() -> usize {
    let before = used_pages();
    forget_windows();
    churn_at(MEDIUM, |r| FAR[r % FAR.len()], FAR.len() / 2);
    let pages = used_pages();
    let windows = windows_seen();
    let allowed = before + LIVE / 4 + windows * ONE_CACHE_MEDIUM_PAGES + OTHER_CLASSES_PAGES;
    say(format!(
        "heap-tight: one thread, three regions of four near depths, blocks of 1 KiB: {pages} pages split ({before} before), {windows} stack windows of 16 KiB, at most {allowed} announced\n"
    )
    .as_bytes());
    if pages > allowed {
        fail("one thread split more than its stack windows announce");
    }
    pages - before
}

/// Blocs tenus par chaque fil de la phase 3.
static mut HELD: [[u64; MAX_BLOCKS]; THREADS] = [[0; MAX_BLOCKS]; THREADS];
static COUNTS: [AtomicU64; THREADS] = [const { AtomicU64::new(0) }; THREADS];
/// Blocs que tiennent déjà tous les fils au refus de chacun (m5), et
/// cycles de son appel refusé (m3).
static SEEN_AT_REFUSAL: [AtomicU64; THREADS] = [const { AtomicU64::new(0) }; THREADS];
static REFUSAL_CYCLES: [AtomicU64; THREADS] = [const { AtomicU64::new(0) }; THREADS];
/// Blocs libres qu'un refus juste peut laisser à un autre fil : un bloc
/// obtenu pas encore compté, et une recharge de 16 prise au tas central
/// après le vidage de son cache (le refus est alors rendu, ces blocs vont
/// à ce fil).
const IN_FLIGHT: usize = 1 + 16;

/// Piles des fils de la phase 3 : une tranche de 64 Kio chacune, pour
/// qu'ils désignent des caches différents.
#[repr(C, align(65536))]
struct Stack([u8; 65536]);
static mut STACKS: [Stack; THREADS] = [const { Stack([0; 65536]) }; THREADS];

basalte_sys::thread_entry!(filler_entry => filler);
/// Fil de la phase 3 : alloue des blocs de 2 Kio jusqu'au refus, gardés
/// dans sa ligne de `HELD`.
extern "C" fn filler(slot: u64) -> ! {
    let slot = slot as usize;
    let mut n = 0;
    while n < MAX_BLOCKS {
        let start = cycles();
        // SAFETY: `SMALL` n'est pas de taille nulle.
        let block = unsafe { alloc(SMALL) };
        if block.is_null() {
            REFUSAL_CYCLES[slot].store(cycles() - start, Ordering::Relaxed);
            // Ce que tiennent tous les fils à ce refus.
            let seen: u64 = COUNTS.iter().map(|c| c.load(Ordering::Acquire)).sum();
            SEEN_AT_REFUSAL[slot].store(seen, Ordering::Relaxed);
            break;
        }
        // SAFETY: seule ce fil écrit sa ligne, lue après sa fin.
        unsafe { (*core::ptr::addr_of_mut!(HELD))[slot][n] = block as u64 };
        n += 1;
        // Compte à jour à chaque bloc : lu par les autres à leur refus.
        COUNTS[slot].store(n as u64, Ordering::Release);
    }
    COUNTS[slot].store(n as u64, Ordering::Release);
    thread_exit()
}

/// Phase 3 : trois fils jusqu'au refus ; `medium` pages découpées en
/// blocs de 1 Kio par la phase 2, qui ne donnent pas de blocs de 2 Kio.
fn threads_to_the_bound(medium: usize) {
    let done = notification_create().unwrap_or_else(|_| fail("notification"));
    let drains = cache_drains();
    // Piles réservées à ces fils, jamais touchées par ce fil.
    let stacks = core::ptr::addr_of_mut!(STACKS).cast::<Stack>();
    for slot in 0..THREADS {
        // SAFETY: `slot < THREADS` : le haut de la pile `slot`, dans le tableau.
        let top = unsafe { stacks.add(slot + 1) } as u64;
        let spec = ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: filler_entry as *const () as u64,
            stack: top,
            arg: slot as u64,
            handles: done << 32,
            end_bits: 1 << slot,
            ..ThreadSpec::default()
        };
        let thread =
            thread_create(u64::from(INIT_SELF), &spec).unwrap_or_else(|_| fail("thread_create"));
        let _ = handle_close(thread);
    }
    let all = (1u64 << THREADS) - 1;
    let mut got = 0;
    while got & all != all {
        got |= wait(done, u64::MAX).unwrap_or_else(|_| fail("wait"));
    }
    let drains = cache_drains() - drains;
    // SAFETY: les fils sont finis ; leurs lignes ne changent plus.
    let held = unsafe { &mut *core::ptr::addr_of_mut!(HELD) };
    let mut total = 0;
    for (slot, count) in COUNTS.iter().enumerate() {
        let n = count.load(Ordering::Acquire) as usize;
        held[slot][..n].sort_unstable();
        total += n;
    }
    let pages = used_pages();
    // Le tas est plein : rien n'est alloué (ni dit) avant que tout soit
    // rendu.
    let full = pages == BOUND / PAGE;
    // Aucun bloc donné deux fois : chaque ligne est triée, on les fusionne.
    let mut twice = false;
    let mut seen = 0u64;
    let mut heads = [0usize; THREADS];
    for _ in 0..total {
        let (slot, block) = (0..THREADS)
            .filter(|&s| heads[s] < COUNTS[s].load(Ordering::Relaxed) as usize)
            .map(|s| (s, held[s][heads[s]]))
            .min_by_key(|&(_, b)| b)
            .unwrap_or_else(|| fail("merge"));
        twice |= block <= seen;
        seen = block;
        heads[slot] += 1;
    }
    for (slot, count) in COUNTS.iter().enumerate() {
        for &block in &held[slot][..count.load(Ordering::Relaxed) as usize] {
            // SAFETY: bloc donné par `alloc(SMALL)` dans `filler`.
            unsafe { dealloc(block as *mut u8, SMALL) };
        }
    }
    // Ce fil seul, jusqu'au refus : il vide tout cache et voit tout bloc de
    // 2 Kio libre. Les fils ensemble ne doivent pas en avoir eu moins (un
    // bloc oublié dans un cache au refus de l'un d'eux).
    let mut alone = 0;
    let drains_alone = cache_drains();
    let busy_alone = busy_shards();
    while alone < MAX_BLOCKS {
        // SAFETY: `SMALL` n'est pas de taille nulle.
        let block = unsafe { alloc(SMALL) };
        if block.is_null() {
            break;
        }
        held[0][alone] = block as u64;
        alone += 1;
    }
    // Relevés au refus, pour dire ce qui a changé si un bloc vient après :
    // un refus juste ne laisse rien de libre pour 2 Kio (tas central,
    // caches, pages neuves).
    let (drains_refused, busy_refused) = (cache_drains(), busy_shards());
    let free_refused = HEAP.free_for(SMALL);
    let pages_refused = used_pages();
    if free_refused != [0; 4] {
        say(format!(
            "heap-tight: refused after {alone} blocks with {free_refused:?} still free (central, cached, caches taken, pages), {pages_refused} pages split\n"
        )
        .as_bytes());
        fail("a refusal with a block of 2 KiB still free");
    }
    // Aucun bloc donné deux fois au fil seul non plus.
    held[0][..alone].sort_unstable();
    if held[0][..alone].windows(2).any(|w| w[0] == w[1]) {
        fail("a block given twice to one thread");
    }
    // Coût d'un refus au tas plein, un fil seul (m3) : moyenne de 16.
    let start = cycles();
    for again in 0..16 {
        // SAFETY: `SMALL` n'est pas de taille nulle.
        let extra = unsafe { alloc(SMALL) } as u64;
        if extra != 0 {
            let given = held[0][..alone].contains(&extra);
            say(format!(
                "heap-tight: refused after {alone} blocks, then granted at try {again} ({extra:#x}, already given: {given}), {pages_refused} then {} pages split, free at the refusal {free_refused:?} (central, cached, caches taken, pages), drains {} then {}, caches found taken {} then {}\n",
                used_pages(),
                drains_refused - drains_alone,
                cache_drains() - drains_alone,
                busy_refused - busy_alone,
                busy_shards() - busy_alone
            )
            .as_bytes());
            fail("a block granted after the refusal");
        }
    }
    let alone_refusal = (cycles() - start) / 16;
    let refusal = REFUSAL_CYCLES
        .iter()
        .map(|c| c.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    let seen = SEEN_AT_REFUSAL
        .iter()
        .map(|c| c.load(Ordering::Relaxed) as usize)
        .min()
        .unwrap_or(0);
    for &block in &held[0][..alone] {
        // SAFETY: bloc donné par `alloc(SMALL)` ci-dessus.
        unsafe { dealloc(block as *mut u8, SMALL) };
    }
    say(format!(
        "heap-tight: {THREADS} threads to the bound: {total} blocks of 2 KiB held ({alone} by one thread alone, at least {seen} at each refusal), {pages} pages split, {drains} cache drains\n"
    )
    .as_bytes());
    say(format!(
        "heap-tight: a refusal at the bound: {alone_refusal} cycles for one thread alone, {refusal} at most among the threads\n"
    )
    .as_bytes());
    if drains == 0 {
        fail("no cache drained at the bound");
    }
    if !full {
        fail("the bound was not reached");
    }
    // Chaque refus (m5), avant le compte final : les fils tenaient déjà
    // presque tout.
    if seen + (THREADS - 1) * IN_FLIGHT < alone {
        fail("a thread refused while free blocks were left");
    }
    // Les pages découpées pour d'autres classes (blocs de 1 Kio de la
    // phase 2, textes dits plus haut) ne donnent pas de blocs de 2 Kio :
    // celles de la phase 2, plus quelques-unes.
    if total != alone || total + 2 * (medium + OTHER_CLASSES_PAGES) < 2 * pages {
        fail("blocks forgotten in a cache at the bound");
    }
    if twice {
        fail("a block given twice");
    }
    say(b"heap-tight: the threads held every free block, no block given twice\n");
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_word: u64) -> ! {
    one_thread_many_depths();
    let medium = one_thread_far_depths();
    threads_to_the_bound(medium);
    process_exit(0)
}
