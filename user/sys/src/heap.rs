//! Tas d'un processus (fonctionnalité `alloc`, demande B-2 de l'assemblage
//! du premier bureau) : un `GlobalAlloc` prêt, dont le programme déclare
//! la borne.
//!
//! ```ignore
//! extern crate alloc;
//! use basalte_sys::heap::{ProcessHeap, heap_words};
//!
//! #[global_allocator]
//! static HEAP: ProcessHeap<{ heap_words(64 << 20) }> = ProcessHeap::new();
//! ```
//!
//! La région du tas commence à [`HEAP_BASE`] et ne dépasse jamais la borne
//! déclarée. Rien n'en est projeté au départ : le tas grandit par tranches
//! de [`CHUNK_BYTES`] (2 Mio), chacune une `Memory` anonyme créée par
//! `memory_create` — donc débitée au compte du processus à ce moment-là —
//! et projetée par `memory_map`. Un compte épuisé refuse la tranche :
//! l'allocation rend nul (`try_reserve` échoue, `Box::new` panique et le
//! processus finit en `EXIT_PANIC`), le tas reste utilisable. Les tranches
//! obtenues ne sont jamais rendues au noyau ; un bloc libéré ressert.
//!
//! La logique (classes de taille, pages, tranches) est celle de
//! `basalte-heap`, sans `unsafe` et éprouvée sur l'hôte et sous Miri. Ce
//! module n'y ajoute que ce qui touche la machine, et tout l'`unsafe` du
//! tas y est : la lecture et l'écriture d'un lien dans un bloc libre,
//! l'accès exclusif à l'état sous le verrou, et l'engagement de
//! `GlobalAlloc`.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr;
use core::sync::atomic::AtomicU32;

use basalte_abi::{ACCESS_READ, ACCESS_WRITE, INIT_SELF, MAX_MAP_PAGES};
use basalte_heap::{ChunkMemory, Chunked, PAGE, SizedHeap};
use basalte_uspace::lock::{Futex, FutexLock, Wait};

use basalte_abi::Error;

use crate::{futex_wait, futex_wake, handle_close, memory_create, memory_map};

/// Le futex du noyau, pour le verrou du tas.
struct KernelFutex;

impl Futex for KernelFutex {
    fn wait(&self, word: &AtomicU32, value: u32) -> Wait {
        // Réveillé (le noyau rend `Ok` au fil qu'un `futex_wake` a tiré du
        // sommeil), ou le mot a changé (`WouldBlock`). Toute autre erreur
        // est un refus (la page des futex du processus n'a pas pu être
        // prise sur son compte, voir `basalte_cap::futex`) : le verrou
        // recule avant de redemander.
        match futex_wait(word, value, u64::MAX) {
            Ok(()) => Wait::Woken,
            Err(Error::WouldBlock | Error::TimedOut) => Wait::Changed,
            Err(_) => Wait::Refused,
        }
    }
    fn wake_one(&self, word: &AtomicU32) -> bool {
        matches!(futex_wake(word, 1), Ok(1..))
    }
}

/// Début de la région du tas : 512 Gio, loin au-dessus des images
/// (4 à 64 Gio) et des piles (64 à 128 Gio) que place `init`.
pub const HEAP_BASE: u64 = 512 << 30;

/// Pages d'une tranche : ce qu'un `memory_map` projette au plus.
pub const CHUNK_PAGES: usize = MAX_MAP_PAGES as usize;

/// Octets d'une tranche (2 Mio) : le pas de croissance du tas, et de sa
/// borne.
pub const CHUNK_BYTES: usize = CHUNK_PAGES * PAGE;

/// Plus grande borne déclarable : 4 Gio.
pub const MAX_HEAP_BYTES: usize = 4 << 30;

/// Pages que décrit un mot de la table du tas.
const WORD_PAGES: usize = u64::BITS as usize;

/// Paramètre de [`ProcessHeap`] pour une borne de `bytes` octets : un
/// nombre entier de tranches de 2 Mio, de [`CHUNK_BYTES`] à
/// [`MAX_HEAP_BYTES`], sinon la compilation échoue.
pub const fn heap_words(bytes: usize) -> usize {
    assert!(
        bytes != 0 && bytes.is_multiple_of(CHUNK_BYTES),
        "heap bound must be a whole number of 2 MiB chunks"
    );
    assert!(bytes <= MAX_HEAP_BYTES, "heap bound above 4 GiB");
    bytes / (WORD_PAGES * PAGE)
}

/// Les tranches, demandées au noyau.
struct Kernel;

impl ChunkMemory for Kernel {
    fn map_chunk(&mut self, addr: u64, pages: usize) -> bool {
        let Ok(memory) = memory_create(pages as u64) else {
            return false;
        };
        let mapped = memory_map(
            u64::from(INIT_SELF),
            memory,
            addr,
            0,
            pages as u64,
            ACCESS_READ | ACCESS_WRITE,
        )
        .is_ok();
        // La projection tient les pages : la poignée ne sert plus. Après
        // un refus de projeter, la fermer rend la mémoire et son débit.
        let _ = handle_close(memory);
        mapped
    }

    fn read_link(&mut self, addr: u64) -> u64 {
        // SAFETY: `basalte_heap` ne lit un lien que dans un bloc libre
        // d'une classe (16 octets au moins, aligné sur sa taille, donc sur
        // 8), dans une page qu'il a obtenue par `map_page` : `Chunked` ne
        // l'accorde qu'après que `map_chunk` a projeté sa tranche en
        // lecture et écriture, et aucune tranche n'est jamais retirée. Le
        // bloc est libre : personne d'autre ne le lit ni ne l'écrit, et
        // l'état du tas n'est touché que sous le verrou. Le lien y a été
        // écrit par `write_link`.
        unsafe { (addr as *const u64).read() }
    }

    fn write_link(&mut self, addr: u64, value: u64) {
        // SAFETY: comme `read_link` : bloc libre, aligné sur 8, d'une
        // tranche projetée inscriptible et jamais retirée, à personne
        // d'autre.
        unsafe { (addr as *mut u64).write(value) }
    }
}

/// L'état du tas, tenu sous le verrou.
struct State<const WORDS: usize> {
    heap: SizedHeap<WORDS>,
    memory: Chunked<Kernel>,
}

/// Tas d'un processus, borné à `64 × 4096 × WORDS` octets (voir
/// [`heap_words`]), à déclarer `#[global_allocator]`.
pub struct ProcessHeap<const WORDS: usize> {
    /// Verrou de l'état : attente active bornée puis sommeil sur son mot
    /// (0.33.1 ; jusque-là, `thread_yield` en boucle, voir
    /// `basalte_uspace::lock`).
    lock: FutexLock,
    state: UnsafeCell<State<WORDS>>,
}

// SAFETY: `state` n'est emprunté que dans `with`, entre la prise et le
// rendu du verrou `lock` : jamais par deux fils à la fois. `State` ne
// contient que des entiers.
unsafe impl<const WORDS: usize> Sync for ProcessHeap<WORDS> {}

impl<const WORDS: usize> ProcessHeap<WORDS> {
    /// Octets de la borne déclarée.
    pub const BYTES: usize = WORDS * WORD_PAGES * PAGE;

    /// Tas vide, aucune tranche projetée. La compilation échoue si la
    /// borne n'est pas un nombre entier de tranches (voir [`heap_words`]).
    pub const fn new() -> Self {
        let _ = heap_words(Self::BYTES);
        Self {
            lock: FutexLock::new(),
            state: UnsafeCell::new(State {
                heap: SizedHeap::new(HEAP_BASE, WORDS * WORD_PAGES),
                memory: Chunked::new(HEAP_BASE, CHUNK_PAGES, Kernel),
            }),
        }
    }

    /// Octets obtenus du noyau jusqu'ici (tranches projetées, débitées au
    /// compte du processus) : de 0 à [`Self::BYTES`], jamais décroissant.
    pub fn reserved_bytes(&self) -> usize {
        self.with(|state| state.memory.chunks() * CHUNK_BYTES)
    }

    /// Octets des pages en service (blocs de pages vivants et pages
    /// découpées en petits blocs).
    pub fn used_bytes(&self) -> usize {
        self.with(|state| state.heap.mapped_pages() * PAGE)
    }

    /// Essais (fonctionnalité `test-hooks`, 0.33.1) : exécute `f` en
    /// tenant le verrou du tas, pour forcer la contention. `f` ne doit pas
    /// allouer (le fil attendrait son propre verrou pour toujours).
    #[cfg(feature = "test-hooks")]
    pub fn hold<R>(&self, f: impl FnOnce() -> R) -> R {
        self.with(|_| f())
    }

    /// Exécute `f` avec l'état, seul à le tenir. Un fil qui trouve le
    /// verrou pris attend un peu, puis dort sur le mot du verrou jusqu'à
    /// ce que le détenteur le rende : aucun appel au noyau sans
    /// contention, aucun en boucle avec.
    ///
    /// Le verrou ne connaît pas son détenteur et n'est jamais forcé : un
    /// gestionnaire de faute (`fault_handler`, pile de secours) qui
    /// interrompt un fil pendant une opération du tas ne doit pas allouer
    /// (il attendrait ce verrou pour toujours) ; s'il ne peut pas reprendre
    /// le fil interrompu, il termine le processus (`process_exit`) plutôt
    /// que le fil seul, qui laisserait le verrou pris et l'état du tas à
    /// moitié écrit. Remettre le verrou à zéro sans savoir où en était
    /// l'état le corromprait.
    fn with<R>(&self, f: impl FnOnce(&mut State<WORDS>) -> R) -> R {
        self.lock.lock(&KernelFutex);
        // SAFETY: le verrou est pris par ce fil et par lui seul ; aucune
        // autre référence à `state` n'existe jusqu'à son rendu ci-dessous
        // (`f` ne peut pas rappeler `with` : elle ne reçoit que l'état, et
        // `basalte_heap` n'alloue pas).
        let result = f(unsafe { &mut *self.state.get() });
        self.lock.unlock(&KernelFutex);
        result
    }
}

impl<const WORDS: usize> Default for ProcessHeap<WORDS> {
    fn default() -> Self {
        Self::new()
    }
}

// SAFETY: `alloc` rend nul ou un bloc d'au moins `layout.size()` octets,
// aligné sur `layout.align()`, dans une tranche projetée en lecture et
// écriture, disjoint de tout bloc vivant (`basalte_heap::SizedHeap`,
// éprouvé par ses tests : blocs alignés, dans la région, sans
// chevauchement) ; `dealloc` rend au même tas un bloc venu de `alloc` avec
// le même `layout`. Aucune des deux ne déroule : le programme est
// construit en `panic = "abort"`.
unsafe impl<const WORDS: usize> GlobalAlloc for ProcessHeap<WORDS> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with(|state| {
            state
                .heap
                .allocate(&mut state.memory, layout.size(), layout.align())
        })
        .map_or(ptr::null_mut(), |addr| addr as *mut u8)
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        self.with(|state| {
            state.heap.deallocate(
                &mut state.memory,
                block as u64,
                layout.size(),
                layout.align(),
            );
        });
    }
}
