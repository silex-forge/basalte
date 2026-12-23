//! Caches de petits blocs devant un tas central (0.34.0) : l'algorithme,
//! sans `unsafe`. L'appelant tient les caches et leurs drapeaux
//! ([`Shards`]) et le verrou du tas central ([`Central`]) ; le tas d'un
//! processus (`basalte_sys::heap::ProcessHeap`) en est le seul usage, les
//! essais de l'hôte en sont d'autres.
//!
//! Les caches sont **communs à tous les fils** : un fil prend celui que
//! désigne l'appelant (`home`, tiré de l'adresse de sa pile), et rien ne
//! lui appartient. Un cache pris par un autre fil n'est jamais attendu :
//! le fil essaie les [`PROBES`] − 1 suivants, puis va au tas central. Ordre
//! des verrous : un cache, puis le tas central ; jamais deux caches.

use crate::{Cache, HeapMemory, Links, SizedHeap};

/// Caches essayés, sans attendre, avant le tas central.
pub const PROBES: usize = 4;

/// Les caches, tenus par l'appelant.
pub trait Shards {
    /// Nombre de caches (au moins un).
    fn count(&self) -> usize;

    /// `f` avec le cache `index` (`< count()`) s'il est libre ; `None`
    /// s'il est pris, sans attendre.
    fn try_with<R>(&self, index: usize, f: impl FnOnce(&mut Cache) -> R) -> Option<R>;

    /// Attente d'un cache pris, au tour `round` depuis 0 : seul le vidage
    /// attend un cache. Par défaut, `spin_loop` ; l'appelant cède le
    /// processeur après quelques tours.
    fn wait(&self, round: u32) {
        let _ = round;
        core::hint::spin_loop();
    }
}

/// Le tas central sous son verrou.
pub trait Central<const W: usize> {
    /// Mémoire du tas central.
    type Memory: HeapMemory;

    /// `f` avec le tas central et sa mémoire, seul à les tenir.
    fn with<R>(&self, f: impl FnOnce(&mut SizedHeap<W>, &mut Self::Memory) -> R) -> R;
}

/// Un bloc de la classe `class` : du cache `home`, rempli d'un lot du tas
/// central s'il est vide ; cache pris, d'un des suivants libres, sinon du
/// tas central. Tas central à court : voir [`drain_then_alloc`].
///
/// `links` lit et écrit les liens des blocs libres hors du verrou du tas
/// central (un bloc d'un cache n'est touché que sous son drapeau).
#[inline]
pub fn alloc<const W: usize>(
    shards: &impl Shards,
    central: &impl Central<W>,
    links: &mut impl Links,
    home: usize,
    class: usize,
) -> Option<u64> {
    match shards.try_with(home, |cache| {
        cache
            .pop(links, class)
            .or_else(|| refill(central, links, cache, class))
    }) {
        Some(Some(block)) => Some(block),
        Some(None) => drain_then_alloc(shards, central, class),
        None => alloc_elsewhere(shards, central, links, home, class),
    }
}

#[cold]
#[inline(never)]
fn alloc_elsewhere<const W: usize>(
    shards: &impl Shards,
    central: &impl Central<W>,
    links: &mut impl Links,
    home: usize,
    class: usize,
) -> Option<u64> {
    let count = shards.count();
    for probe in 1..PROBES.min(count) {
        if let Some(got) = shards.try_with((home + probe) % count, |cache| {
            cache
                .pop(links, class)
                .or_else(|| refill(central, links, cache, class))
        }) {
            return got.or_else(|| drain_then_alloc(shards, central, class));
        }
    }
    central
        .with(|heap, memory| heap.allocate_class(memory, class))
        .or_else(|| drain_then_alloc(shards, central, class))
}

/// Cache vide : un lot du tas central, puis un bloc.
#[cold]
#[inline(never)]
fn refill<const W: usize>(
    central: &impl Central<W>,
    links: &mut impl Links,
    cache: &mut Cache,
    class: usize,
) -> Option<u64> {
    central
        .with(|heap, memory| cache.refill(memory, heap, class))
        .then(|| cache.pop(links, class))
        .flatten()
}

/// Rend le bloc `block` de la classe `class` au cache `home` (qui rend au
/// tas central ce qui dépasse sa borne) ; cache pris, à un des suivants
/// libres, sinon au tas central.
#[inline]
pub fn dealloc<const W: usize>(
    shards: &impl Shards,
    central: &impl Central<W>,
    links: &mut impl Links,
    home: usize,
    class: usize,
    block: u64,
) {
    if shards
        .try_with(home, |cache| keep(central, links, cache, class, block))
        .is_none()
    {
        dealloc_elsewhere(shards, central, links, home, class, block);
    }
}

#[cold]
#[inline(never)]
fn dealloc_elsewhere<const W: usize>(
    shards: &impl Shards,
    central: &impl Central<W>,
    links: &mut impl Links,
    home: usize,
    class: usize,
    block: u64,
) {
    let count = shards.count();
    for probe in 1..PROBES.min(count) {
        if shards
            .try_with((home + probe) % count, |cache| {
                keep(central, links, cache, class, block);
            })
            .is_some()
        {
            return;
        }
    }
    central.with(|heap, memory| heap.deallocate_class(memory, class, block));
}

/// Garde le bloc dans `cache` ; borne dépassée, rend le surplus.
#[inline]
fn keep<const W: usize>(
    central: &impl Central<W>,
    links: &mut impl Links,
    cache: &mut Cache,
    class: usize,
    block: u64,
) {
    if cache.push(links, class, block) {
        spill(central, cache, class);
    }
}

#[cold]
#[inline(never)]
fn spill<const W: usize>(central: &impl Central<W>, cache: &mut Cache, class: usize) {
    central.with(|heap, memory| cache.spill(memory, heap, class));
}

/// Passages au plus du vidage ([`drain_then_alloc`]).
pub const DRAIN_PASSES: u32 = 3;

/// Tas central à court pour la classe `class` : chaque cache lui rend
/// ses blocs (en attendant qu'il soit libre, voir [`Shards::wait`]), et la
/// demande est refaite **dans le même passage au tas central** que chaque
/// vidage. Refaite seulement après le dernier (relecture de 0.34.0, M1),
/// un autre fil pouvait reprendre entre-temps les blocs rendus, et la
/// demande échouait alors qu'il en restait.
///
/// Pendant un passage, d'autres fils peuvent faire passer des blocs d'un
/// cache pas encore vidé, par le tas central, dans un cache déjà vidé
/// (relecture de f7c47dc, m-a). Le tas central compte les blocs qu'on lui
/// rend ([`SizedHeap::returns`]) : si d'autres que ce vidage lui en ont
/// rendu pendant le passage, un nouveau passage est fait, au plus
/// [`DRAIN_PASSES`]. Un bloc gardé par un cache pendant tout l'appel est
/// trouvé ; l'échec n'est rendu que si aucun bloc n'a été rendu au tas
/// central par un autre fil pendant le dernier passage, ou après
/// [`DRAIN_PASSES`] passages traversés chacun par de tels rendus (borne du
/// travail, pas une garantie). Entre deux caches, seul un bloc déjà libre
/// est pris ([`SizedHeap::take_listed`]) ; une page neuve n'est demandée
/// qu'à la fin d'un passage (relecture de 54f2558, m3).
#[cold]
#[inline(never)]
pub fn drain_then_alloc<const W: usize>(
    shards: &impl Shards,
    central: &impl Central<W>,
    class: usize,
) -> Option<u64> {
    let mut pass = 0;
    loop {
        // Relevé au début du passage, et rendus de ce vidage lui-même.
        let start = central.with(|heap, _| heap.returns());
        let mut own = 0u64;
        for index in 0..shards.count() {
            let mut round = 0;
            loop {
                let got = shards.try_with(index, |cache| {
                    central.with(|heap, memory| {
                        let before = heap.returns();
                        cache.drain(memory, heap);
                        own = own.wrapping_add(heap.returns().wrapping_sub(before));
                        heap.take_listed(memory, class)
                    })
                });
                match got {
                    Some(Some(block)) => return Some(block),
                    Some(None) => break,
                    None => {
                        shards.wait(round);
                        round = round.saturating_add(1);
                    }
                }
            }
        }
        let (block, foreign) = central.with(|heap, memory| {
            let foreign = heap.returns().wrapping_sub(start).wrapping_sub(own);
            (heap.allocate_class(memory, class), foreign)
        });
        pass += 1;
        if block.is_some() || foreign == 0 || pass == DRAIN_PASSES {
            return block;
        }
    }
}

/// Rend au tas central les blocs de tous les caches.
pub fn drain_all<const W: usize>(shards: &impl Shards, central: &impl Central<W>) {
    for index in 0..shards.count() {
        let mut round = 0;
        while shards
            .try_with(index, |cache| {
                central.with(|heap, memory| cache.drain(memory, heap));
            })
            .is_none()
        {
            shards.wait(round);
            round = round.saturating_add(1);
        }
    }
}
