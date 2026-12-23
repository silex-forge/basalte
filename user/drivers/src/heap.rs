//! Sonde du tas d'un processus (scénario `heap-probe`, demande B-2 de
//! l'assemblage du premier bureau) : un service déclare un tas borné à
//! 64 Mio (`basalte_sys::heap::ProcessHeap`) et s'en sert par `alloc`.
//! Son manifeste lui donne un compte de 32 Mio : la borne déclarée et le
//! compte refusent chacun à leur tour, sans casser le tas.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;
use core::hint::black_box;
use core::sync::atomic::{AtomicU64, Ordering};

use basalte_sys::heap::{CHUNK_BYTES, HEAP_BASE, ProcessHeap, heap_words};
use basalte_sys::{
    INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, debug_write, notification_create, process_exit,
    thread_create, thread_exit, wait,
};

#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: heap-probe";

const MIB: usize = 1 << 20;

/// Borne déclarée du tas.
const BOUND: usize = 64 * MIB;

#[global_allocator]
static HEAP: ProcessHeap<{ heap_words(BOUND) }> = ProcessHeap::new();

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"heap: FAILED ");
    say(why);
    say(b"\n");
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn need<T>(value: Option<T>, why: &[u8]) -> T {
    value.unwrap_or_else(|| fail(why))
}

/// Vecteur de `len` octets d'un seul tenant, ou `None` si le tas refuse.
fn block(len: usize) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).ok()?;
    Some(v)
}

/// Écrit un octet par page de `v` (toute sa capacité), puis les relit.
fn touch(v: &mut Vec<u8>) -> bool {
    v.resize(v.capacity(), 0);
    for (i, byte) in v.iter_mut().step_by(4096).enumerate() {
        *byte = i as u8;
    }
    v.iter()
        .step_by(4096)
        .enumerate()
        .all(|(i, b)| *b == i as u8)
}

/// Tours de chaque fil sur les petits blocs, puis sur les blocs de pages.
const ROUNDS: u64 = 1_000_000;
const WIDE_ROUNDS: u64 = 200_000;
/// Blocs corrompus vus par les deux fils.
static CORRUPT: AtomicU64 = AtomicU64::new(0);
/// Tours faits par les deux fils.
static DONE: AtomicU64 = AtomicU64::new(0);

/// Petits blocs, et blocs de pages, que chaque fil garde vivants.
const RING: usize = 64;
const WIDE_RING: usize = 8;
/// Pages d'un bloc de pages.
const WIDE_PAGES: usize = 64;

/// Une page de mots.
type Page = [u64; 512];

/// Bloc de [`WIDE_PAGES`] pages dont la première est marquée `mark`, ou
/// `None` si le tas refuse.
fn wide_block(mark: u64) -> Option<Vec<Page>> {
    let mut wide = Vec::new();
    wide.try_reserve_exact(WIDE_PAGES).ok()?;
    wide.push([mark; 512]);
    Some(wide)
}

/// Deux boucles serrées sur le tas, où le fil passe presque tout son
/// temps : un battement qui le coupe là laisse l'autre fil y entrer.
/// Chaque fil tient un anneau de blocs marqués de son numéro et en
/// remplace un par tour ; la marque d'un bloc est relue quand il sort de
/// l'anneau, bien après son écriture. Petits blocs : [`RING`] blocs d'un
/// mot. Blocs de pages : [`WIDE_RING`] blocs de [`WIDE_PAGES`] pages. Sans
/// verrou, le fil coupé entre la recherche d'un trou et son inscription
/// reprendrait le bloc que l'autre a pris entre-temps et tient dans son
/// anneau : chacun y écrirait sa marque.
fn churn(seed: u64) {
    let mark = |round: u64| seed << 32 | round & 0xFFFF_FFFF;
    let mine = |word: u64| word >> 32 == seed;
    let mut ring: Vec<Box<u64>> = (0..RING as u64).map(|i| Box::new(mark(i))).collect();
    for round in 0..ROUNDS {
        // `black_box` : sans lui, le compilateur peut supprimer une
        // allocation dont il voit tout l'usage.
        let new = black_box(Box::new(mark(round)));
        let old = core::mem::replace(&mut ring[round as usize % RING], new);
        if !mine(*old) {
            CORRUPT.fetch_add(1, Ordering::Relaxed);
        }
    }
    if !ring.iter().all(|b| mine(**b)) {
        CORRUPT.fetch_add(1, Ordering::Relaxed);
    }
    let sound = |wide: &Vec<Page>| mine(wide[0][0]) && wide[0].iter().all(|w| *w == wide[0][0]);
    let mut wides: Vec<Vec<Page>> = Vec::new();
    for round in 0..WIDE_ROUNDS {
        let Some(new) = wide_block(mark(round)) else {
            CORRUPT.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        if wides.len() < WIDE_RING {
            wides.push(new);
            continue;
        }
        let old = core::mem::replace(&mut wides[round as usize % WIDE_RING], black_box(new));
        if !sound(&old) {
            CORRUPT.fetch_add(1, Ordering::Relaxed);
        }
    }
    if !wides.iter().all(sound) {
        CORRUPT.fetch_add(1, Ordering::Relaxed);
    }
    DONE.fetch_add(ROUNDS + WIDE_ROUNDS, Ordering::Relaxed);
}

basalte_sys::thread_entry!(second_thread_entry => second_thread);
extern "C" fn second_thread(seed: u64) -> ! {
    churn(seed);
    thread_exit()
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_word: u64) -> ! {
    // Rien n'est demandé au noyau avant la première allocation.
    check(
        HEAP.reserved_bytes() == 0,
        b"reserved before any allocation",
    );
    let first = Box::new(0x5EED_u64);
    let at = core::ptr::from_ref(&*first) as u64;
    check(
        *first == 0x5EED && at >= HEAP_BASE && at < HEAP_BASE + CHUNK_BYTES as u64,
        b"first block",
    );
    check(HEAP.reserved_bytes() == CHUNK_BYTES, b"first chunk");
    say(format!(
        "heap: first block in the region, {} MiB reserved of {} declared\n",
        HEAP.reserved_bytes() / MIB,
        BOUND / MIB
    )
    .as_bytes());

    // Croissance : 17 Mio d'un seul tenant, plus que les 16 Mio d'un tas
    // du noyau, chaque page écrite et relue.
    let mut large = need(block(17 * MIB), b"17 MiB refused");
    check(touch(&mut large), b"17 MiB not readable");
    let grown = HEAP.reserved_bytes();
    check((17 * MIB..=20 * MIB).contains(&grown), b"growth by chunks");
    say(format!(
        "heap: 17 MiB in one block, written, {} MiB reserved\n",
        grown / MIB
    )
    .as_bytes());

    // La borne déclarée refuse sans rien demander au noyau.
    check(block(BOUND + 1).is_none(), b"beyond the bound granted");
    check(
        block(BOUND - 16 * MIB).is_none(),
        b"beyond what is left granted",
    );
    check(
        HEAP.reserved_bytes() == grown,
        b"bound refusal reserved chunks",
    );
    say(b"heap: refused beyond the declared bound, nothing reserved\n");

    // Le compte du processus (32 Mio) refuse avant la borne : 24 Mio de
    // plus tiendraient dans la région, pas dans le compte.
    check(block(24 * MIB).is_none(), b"beyond the quota granted");
    let after_refusal = HEAP.reserved_bytes();
    check(
        after_refusal > grown && after_refusal < 32 * MIB,
        b"quota refusal",
    );
    // Le tas sert encore, dans ce qu'il a obtenu.
    let mut small = need(block(MIB), b"heap unusable after a refusal");
    check(touch(&mut small), b"1 MiB not readable");
    say(format!(
        "heap: 24 MiB refused by the quota at {} MiB reserved, still serving\n",
        after_refusal / MIB
    )
    .as_bytes());

    // Un bloc rendu ressert : 17 Mio de nouveau, sans tranche de plus.
    drop(large);
    let mut again = need(block(17 * MIB), b"freed block not reused");
    check(touch(&mut again), b"reused block not readable");
    check(
        HEAP.reserved_bytes() == after_refusal,
        b"reuse reserved chunks",
    );
    drop(again);
    drop(small);
    say(b"heap: freed block reused, nothing more reserved\n");

    // Deux fils sur le même tas ; la pile du second en vient.
    let stack: &'static mut [u64] = Vec::leak(alloc::vec![0u64; 8192]);
    let top = stack.as_mut_ptr_range().end as u64;
    let done = need(notification_create().ok(), b"notification");
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: second_thread_entry as *const () as u64,
        stack: top,
        arg: 2,
        handles: done << 32,
        end_bits: 1,
        ..ThreadSpec::default()
    };
    check(
        thread_create(u64::from(INIT_SELF), &spec).is_ok(),
        b"thread_create",
    );
    churn(1);
    check(wait(done, u64::MAX) == Ok(1), b"second thread");
    check(
        DONE.load(Ordering::Relaxed) == 2 * (ROUNDS + WIDE_ROUNDS),
        b"rounds of two threads",
    );
    check(CORRUPT.load(Ordering::Relaxed) == 0, b"corrupted block");
    check(*first == 0x5EED, b"first block overwritten");
    say(format!(
        "heap: two threads, {} rounds each, no block given twice\n",
        ROUNDS + WIDE_ROUNDS
    )
    .as_bytes());
    process_exit(0)
}
