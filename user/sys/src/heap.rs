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
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use basalte_abi::{ACCESS_READ, ACCESS_WRITE, INIT_SELF, MAX_MAP_PAGES};
use basalte_heap::{Cache, ChunkMemory, Chunked, Links, PAGE, Size, SizedHeap, size_class};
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
        // prise sur son compte, voir `basalte_cap::futex`, ou une erreur
        // durable, `BadAddress`) : le verrou recule avant de redemander,
        // et au recul le plus long cède le processeur après chaque recul
        // (`thread_yield`, relecture de f7c47dc, m-f) : l'attente reste sans
        // borne tant que le détenteur ne rend pas le verrou, mais n'est
        // plus seulement active.
        match futex_wait(word, value, u64::MAX) {
            Ok(()) => Wait::Woken,
            Err(Error::WouldBlock | Error::TimedOut) => Wait::Changed,
            Err(_) => Wait::Refused,
        }
    }
    fn wake_one(&self, word: &AtomicU32) -> bool {
        matches!(futex_wake(word, 1), Ok(1..))
    }
    fn yield_now(&self) {
        // Seulement après plusieurs réveils vides de suite (l'inscrit
        // attendu a perdu son cœur) : jamais dans l'attente du verrou.
        crate::thread_yield();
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
}

impl Links for Kernel {
    fn read_link(&mut self, addr: u64) -> u64 {
        // SAFETY: `basalte_heap` ne lit un lien que dans un bloc libre
        // d'une classe (16 octets au moins, aligné sur sa taille, donc sur
        // 8), dans une page qu'il a obtenue par `map_page` : `Chunked` ne
        // l'accorde qu'après que `map_chunk` a projeté sa tranche en
        // lecture et écriture, et aucune tranche n'est jamais retirée. Le
        // bloc est libre : personne d'autre ne le lit ni ne l'écrit (il est
        // dans une liste du tas central, sous son verrou, ou dans celle
        // d'un cache, que seul tient le fil qui a pris ce cache). Le lien y
        // a été écrit par `write_link`.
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

/// Caches devant le tas central (0.34.0) : une puissance de deux. Chacun
/// garde au plus [`basalte_heap::CACHE_HELD_BYTES`] (192 Kio) du tas
/// central, découpés en petits blocs pour de bon : 12 Mio au pire pour les
/// 64 (limite dite au CHANGELOG, remède dans la note de conception).
///
/// L'algorithme est écrit ici, et non par `basalte_heap::shards` : passer
/// par ses deux traits coûtait 2 à 7 % sous KVM sur 4 processeurs (mesuré
/// par bissection), et les essais de l'hôte de `shards` ne couvrent donc
/// pas ce code-ci, qui le suit pas à pas.
pub const SHARDS: usize = 64;

/// Caches essayés, sans attendre, avant le tas central.
const PROBES: usize = basalte_heap::shards::PROBES;

/// Tours d'attente active d'un cache pris, pendant un vidage, avant de
/// céder le processeur (relecture de 0.34.0, m3).
const DRAIN_SPINS: u32 = 64;

/// Passages au plus d'un vidage, comme `basalte_heap::shards`.
const DRAIN_PASSES: u32 = basalte_heap::shards::DRAIN_PASSES;

/// Sur sa ligne de cache (128 octets : deux lignes de 64, que le
/// préchargeur adjacent tire ensemble).
#[repr(align(128))]
struct Line<T>(T);

/// Un cache et son drapeau. Jamais attendu : un fil qui le trouve pris en
/// essaie un autre, puis va au tas central. Le drapeau est donc rendu par
/// une simple écriture, sans compter d'attendants (le rendu atomique d'un
/// verrou qui dort coûtait 3,7 ns par prise, mesuré en 0.33.2).
struct Shard {
    busy: AtomicBool,
    cache: UnsafeCell<Cache>,
}

impl Shard {
    const fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            cache: UnsafeCell::new(Cache::new()),
        }
    }

    /// Exécute `f` avec le cache s'il est libre ; `None` s'il est pris.
    #[inline]
    fn try_with<R>(&self, f: impl FnOnce(&mut Cache) -> R) -> Option<R> {
        if self.busy.load(Ordering::Relaxed)
            || self
                .busy
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
        {
            #[cfg(feature = "test-hooks")]
            BUSY.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        // SAFETY: le drapeau est pris par ce fil et par lui seul ; aucune
        // autre référence au cache n'existe jusqu'à son rendu ci-dessous.
        let result = f(unsafe { &mut *self.cache.get() });
        self.busy.store(false, Ordering::Release);
        Some(result)
    }
}

/// Essais (fonctionnalité `test-hooks`) : cache trouvé pris, depuis le
/// lancement (tous les tas du processus).
#[cfg(feature = "test-hooks")]
static BUSY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Essais (fonctionnalité `test-hooks`) : nombre de fois qu'un fil a
/// trouvé un cache pris (sondes et attentes des vidages comprises).
#[cfg(feature = "test-hooks")]
pub fn busy_shards() -> u64 {
    BUSY.load(Ordering::Relaxed)
}

/// Essais (fonctionnalité `test-hooks`) : vidages des caches, tas central
/// à court (tous les tas du processus).
#[cfg(feature = "test-hooks")]
static DRAINS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Essais (fonctionnalité `test-hooks`, relecture de f7c47dc, m-e) :
/// nombre de fois qu'une demande a vidé les caches, tas central à court.
#[cfg(feature = "test-hooks")]
pub fn cache_drains() -> u64 {
    DRAINS.load(Ordering::Relaxed)
}

/// Cache désigné par la pile du fil : les piles des fils sont disjointes.
/// La tranche de 16 Kio de `rsp` est mêlée (hachage de Fibonacci) : des
/// piles alignées sur une même puissance de deux ne tombent pas sur le
/// même cache.
///
/// Relecture de f7c47dc (M-A) : jusque-là, la page de `rsp` (4 Kio). Un
/// fil seul qui allouait à une profondeur et rendait à une autre
/// remplissait un cache par page de pile traversée. Rien ne donne au fil
/// un identifiant stable sans appel au noyau (la base de `FS` n'est posée
/// que par les programmes qui ont des variables de fil, et `rdfsbase` est
/// interdit). Limite : un fil remplit au moins un cache par tranche de
/// 16 Kio de pile que traversent ses allocations et ses rendus, plus ceux
/// des sondes (`PROBES`, si son cache désigné est pris) — une pile de
/// 64 Kio touche 5 tranches au plus (960 Kio gardés au pire par leurs
/// caches désignés), une pile de 2 Mio peut toucher les 64 caches (12 Mio,
/// la borne de l'ensemble, vraie avec les sondes) ; deux fils peuvent
/// partager un cache désigné, si leurs piles tombent dans la même tranche
/// ou par collision du hachage (le second prend le suivant libre s'il est
/// pris). Mesuré : la tranche de
/// 64 Kio faisait partager un cache aux piles de 32 Kio voisines et
/// refusait le contrôle de vitesse sous KVM sur 4 processeurs ; le
/// processeur courant (`rdpid`) coûtait 2 à 14 % sous KVM sur 1.
#[inline]
fn home_shard() -> usize {
    let rsp: u64;
    // SAFETY: lit `rsp`, sans rien écrire.
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags))
    };
    ((rsp >> 14).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - SHARDS.trailing_zeros())) as usize
}

/// Tas d'un processus, borné à `64 × 4096 × WORDS` octets (voir
/// [`heap_words`]), à déclarer `#[global_allocator]`.
///
/// Depuis 0.34.0, [`SHARDS`] caches de petits blocs (au plus 2 Kio),
/// communs à tous les fils, sont devant le tas central : un fil prend le
/// cache que désigne l'adresse de sa pile, ou
/// l'un des suivants s'il est pris, et n'attend que le tas central (lots
/// de la moitié de la borne d'un cache, gros blocs, ou tous les caches
/// pris). Ordre des verrous : un cache, puis le tas central ; jamais deux
/// caches à la fois.
pub struct ProcessHeap<const WORDS: usize> {
    /// Verrou du tas central : attente active bornée puis sommeil sur son
    /// mot (0.33.1 ; jusque-là, `thread_yield` en boucle, voir
    /// `basalte_uspace::lock`).
    lock: FutexLock,
    state: UnsafeCell<State<WORDS>>,
    shards: [Line<Shard>; SHARDS],
}

// SAFETY: `state` n'est emprunté que dans `with`, entre la prise et le
// rendu du verrou `lock` : jamais par deux fils à la fois ; un cache que
// dans `Shard::try_with`, drapeau pris. `State` et
// `Cache` ne contiennent que des entiers.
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
            shards: [const { Line(Shard::new()) }; SHARDS],
        }
    }

    /// Un bloc de la classe `class` : du cache de ce fil, rempli d'un lot
    /// du tas central s'il est vide ; cache pris, voir
    /// [`Self::alloc_elsewhere`]. Tas central à court : tous les caches
    /// lui sont rendus, puis la demande est refaite une fois.
    ///
    /// Le chemin court (cache libre, non vide) reste dans l'appelant ; tout
    /// le reste est à part (`#[cold]`) : sur un seul processeur, il ne
    /// coûte pas plus que le tas à un seul verrou.
    #[inline]
    fn alloc_class(&self, class: usize) -> Option<u64> {
        let home = home_shard();
        match self.shards[home].0.try_with(|cache| {
            cache
                .pop(&mut Kernel, class)
                .or_else(|| self.refill(cache, class))
        }) {
            Some(Some(block)) => Some(block),
            Some(None) => self.after_drain(class),
            None => self.alloc_elsewhere(home, class),
        }
    }

    /// Le cache de ce fil est pris : un des suivants libres, sinon le tas
    /// central.
    #[cold]
    #[inline(never)]
    fn alloc_elsewhere(&self, home: usize, class: usize) -> Option<u64> {
        for probe in 1..PROBES {
            if let Some(got) = self.shards[(home + probe) % SHARDS].0.try_with(|cache| {
                cache
                    .pop(&mut Kernel, class)
                    .or_else(|| self.refill(cache, class))
            }) {
                return got.or_else(|| self.after_drain(class));
            }
        }
        self.with(|state| state.heap.allocate_class(&mut state.memory, class))
            .or_else(|| self.after_drain(class))
    }

    /// Cache vide : un lot du tas central, puis un bloc.
    #[cold]
    #[inline(never)]
    fn refill(&self, cache: &mut Cache, class: usize) -> Option<u64> {
        self.with(|state| cache.refill(&mut state.memory, &mut state.heap, class))
            .then(|| cache.pop(&mut Kernel, class))
            .flatten()
    }

    /// Rend le bloc `block` de la classe `class` au cache de ce fil, qui
    /// rend au tas central ce qui dépasse sa borne ; cache pris, à un des
    /// suivants libres, sinon au tas central.
    #[inline]
    fn dealloc_class(&self, class: usize, block: u64) {
        let home = home_shard();
        if self.shards[home]
            .0
            .try_with(|cache| self.keep(cache, class, block))
            .is_none()
        {
            self.dealloc_elsewhere(home, class, block);
        }
    }

    #[cold]
    #[inline(never)]
    fn dealloc_elsewhere(&self, home: usize, class: usize, block: u64) {
        for probe in 1..PROBES {
            if self.shards[(home + probe) % SHARDS]
                .0
                .try_with(|cache| self.keep(cache, class, block))
                .is_some()
            {
                return;
            }
        }
        self.with(|state| state.heap.deallocate_class(&mut state.memory, class, block));
    }

    /// Garde le bloc dans `cache` ; borne dépassée, rend le surplus.
    #[inline]
    fn keep(&self, cache: &mut Cache, class: usize, block: u64) {
        if cache.push(&mut Kernel, class, block) {
            self.spill(cache, class);
        }
    }

    #[cold]
    #[inline(never)]
    fn spill(&self, cache: &mut Cache, class: usize) {
        self.with(|state| cache.spill(&mut state.memory, &mut state.heap, class));
    }

    /// Tas central à court : chaque cache lui rend ses blocs, un à la fois,
    /// et la demande est refaite dans le même passage au tas central que
    /// chaque vidage (relecture de 0.34.0, M1 : refaite une seule fois après
    /// le dernier, un autre fil pouvait reprendre entre-temps les blocs
    /// rendus). Si d'autres fils ont rendu des blocs au tas central pendant
    /// le passage (relecture de f7c47dc, m-a : un bloc passé d'un cache pas
    /// encore vidé à un cache déjà vidé), un nouveau passage, au plus
    /// [`DRAIN_PASSES`]. Un cache pris est attendu ([`DRAIN_SPINS`] tours
    /// actifs, puis le processeur cédé à chaque tour, m3) : son détenteur ne
    /// fait qu'un pas borné, au plus en attendant le tas central, que ce fil
    /// ne tient pas. Même algorithme que
    /// `basalte_heap::shards::drain_then_alloc`.
    #[cold]
    #[inline(never)]
    fn after_drain(&self, class: usize) -> Option<u64> {
        #[cfg(feature = "test-hooks")]
        DRAINS.fetch_add(1, Ordering::Relaxed);
        let mut pass = 0;
        loop {
            // Relevé au début du passage, et rendus de ce vidage lui-même.
            let start = self.with(|state| state.heap.returns());
            let mut own = 0u64;
            for shard in &self.shards {
                let mut round = 0u32;
                loop {
                    match shard.0.try_with(|cache| {
                        self.with(|state| {
                            let before = state.heap.returns();
                            cache.drain(&mut state.memory, &mut state.heap);
                            own = own.wrapping_add(state.heap.returns().wrapping_sub(before));
                            // Un bloc déjà libre seulement : une page neuve
                            // n'est demandée qu'à la fin du passage (m3).
                            state.heap.take_listed(&mut state.memory, class)
                        })
                    }) {
                        Some(Some(block)) => return Some(block),
                        Some(None) => break,
                        None => {
                            if round < DRAIN_SPINS {
                                core::hint::spin_loop();
                            } else {
                                crate::thread_yield();
                            }
                            round = round.saturating_add(1);
                        }
                    }
                }
            }
            let (block, foreign) = self.with(|state| {
                let foreign = state.heap.returns().wrapping_sub(start).wrapping_sub(own);
                (state.heap.allocate_class(&mut state.memory, class), foreign)
            });
            pass += 1;
            if block.is_some() || foreign == 0 || pass == DRAIN_PASSES {
                return block;
            }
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

    /// Essais (fonctionnalité `test-hooks`) : ce qui pourrait encore
    /// servir une demande de `layout` (une classe) : blocs libres du tas
    /// central, blocs gardés par les caches, caches trouvés pris (non
    /// comptés) et pages jamais prises. Un refus juste les voit tous à 0.
    #[cfg(feature = "test-hooks")]
    pub fn free_for(&self, layout: Layout) -> [usize; 4] {
        let Some(Size::Class(class)) = size_class(layout.size(), layout.align()) else {
            return [0; 4];
        };
        let (mut cached, mut taken) = (0, 0);
        for shard in &self.shards {
            match shard.0.try_with(|cache| cache.count(class) as usize) {
                Some(n) => cached += n,
                None => taken += 1,
            }
        }
        let (central, pages) = self.with(|state| {
            (
                state.heap.listed(&mut Kernel, class),
                state.heap.free_pages(),
            )
        });
        [central, cached, taken, pages]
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
        match size_class(layout.size(), layout.align()) {
            Some(Size::Class(class)) => self.alloc_class(class),
            _ => self.with(|state| {
                state
                    .heap
                    .allocate(&mut state.memory, layout.size(), layout.align())
            }),
        }
        .map_or(ptr::null_mut(), |addr| addr as *mut u8)
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        match size_class(layout.size(), layout.align()) {
            Some(Size::Class(class)) => self.dealloc_class(class, block as u64),
            _ => self.with(|state| {
                state.heap.deallocate(
                    &mut state.memory,
                    block as u64,
                    layout.size(),
                    layout.align(),
                );
            }),
        }
    }
}

/// Tas de référence des mesures (fonctionnalité `test-hooks`, 0.34.0) : le
/// tas de 0.29.0 à 0.33.0, la dernière version publiée, tel quel — un seul verrou, pris par
/// compare-échange et attendu par `thread_yield` en boucle, sans cache —
/// sur sa propre région, qui commence à `base`. La sonde `heap-scale` le
/// mesure en alternance avec [`ProcessHeap`], dans la même machine, pour
/// comparer leurs médianes.
#[cfg(feature = "test-hooks")]
pub struct YieldHeap<const WORDS: usize> {
    base: u64,
    locked: AtomicBool,
    state: UnsafeCell<State<WORDS>>,
}

// SAFETY: comme `ProcessHeap` : `state` n'est emprunté que sous `locked`.
#[cfg(feature = "test-hooks")]
unsafe impl<const WORDS: usize> Sync for YieldHeap<WORDS> {}

#[cfg(feature = "test-hooks")]
impl<const WORDS: usize> YieldHeap<WORDS> {
    /// Tas vide sur la région de `base` (alignée sur une tranche), hors de
    /// celle de `ProcessHeap` et des images et piles que place `init`.
    pub const fn new(base: u64) -> Self {
        let _ = heap_words(WORDS * WORD_PAGES * PAGE);
        assert!(
            base.is_multiple_of(CHUNK_BYTES as u64),
            "heap base not chunk-aligned"
        );
        Self {
            base,
            locked: AtomicBool::new(false),
            state: UnsafeCell::new(State {
                heap: SizedHeap::new(base, WORDS * WORD_PAGES),
                memory: Chunked::new(base, CHUNK_PAGES, Kernel),
            }),
        }
    }

    /// Vrai si `addr` est dans la région de ce tas.
    pub fn contains(&self, addr: u64) -> bool {
        addr >= self.base && addr - self.base < (WORDS * WORD_PAGES * PAGE) as u64
    }

    fn with<R>(&self, f: impl FnOnce(&mut State<WORDS>) -> R) -> R {
        while self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            crate::thread_yield();
        }
        // SAFETY: le verrou est pris par ce fil et par lui seul.
        let result = f(unsafe { &mut *self.state.get() });
        self.locked.store(false, Ordering::Release);
        result
    }
}

// SAFETY: comme `ProcessHeap` : blocs de `basalte_heap::SizedHeap`, dans
// des tranches projetées en lecture et écriture.
#[cfg(feature = "test-hooks")]
unsafe impl<const WORDS: usize> GlobalAlloc for YieldHeap<WORDS> {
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
