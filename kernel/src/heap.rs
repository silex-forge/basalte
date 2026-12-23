//! Tas du noyau : enveloppe `GlobalAlloc` autour de `basalte_heap::Heap`,
//! sur la région `[KERNEL_HEAP_BASE, KERNEL_HEAP_BASE + KERNEL_HEAP_MAX)`,
//! agrandie à la demande par pages de 4 Kio prises dans l'allocateur de
//! trames et projetées par `vmm`.
//!
//! Une allocation impossible renvoie nul ; `alloc` traite ce nul avec son
//! gestionnaire par défaut, qui panique avec un message (`memory
//! allocation of <n> bytes failed`).

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicBool, Ordering};
// L'autotest fait passer chaque pointeur rendu par `alloc` par `black_box` :
// sans cela, le compilateur peut supprimer une allocation dont il voit tout
// l'usage et la tenir pour réussie sans appeler le tas.
use core::hint::black_box;
use core::ptr;

use basalte_heap::{Heap, HeapMemory, Links, PAGE};
use basalte_paging::{MapError, VirtAddr};

use crate::frames;
use crate::layout::{KERNEL_HEAP_BASE, KERNEL_HEAP_MAX};
use crate::sync::SpinLock;
use crate::vmm;

/// Pages de la région du tas.
const KERNEL_HEAP_PAGES: usize = (KERNEL_HEAP_MAX / PAGE as u64) as usize;

/// L'état du tas. Ordre des verrous : celui-ci, puis les tables (`vmm`),
/// puis les trames.
static HEAP: SpinLock<Heap> = SpinLock::new(Heap::new(KERNEL_HEAP_BASE, KERNEL_HEAP_PAGES));

/// Adresse virtuelle d'une page du tas ; panique si elle n'est pas
/// canonique (impossible : la région est dans la moitié haute).
fn virt(addr: u64) -> VirtAddr {
    VirtAddr::new(addr).unwrap_or_else(|_| panic!("heap: non-canonical address {addr:#x}"))
}

/// Vrai après [`freeze`] : le tas ne prend plus de trame.
static FROZEN: AtomicBool = AtomicBool::new(false);

/// La mémoire du tas : pages projetées par `vmm`, trames mises à zéro par
/// l'allocateur de trames, liens lus et écrits dans les blocs libres.
struct KernelHeapMemory;

impl HeapMemory for KernelHeapMemory {
    fn map_page(&mut self, addr: u64) -> bool {
        if FROZEN.load(Ordering::Relaxed) {
            return false;
        }
        let Some(frame) = frames::alloc_zeroed(0) else {
            return false;
        };
        match vmm::map(virt(addr), frame, vmm::KERNEL_DATA) {
            Ok(()) => true,
            Err(vmm::VmmError::Map(MapError::OutOfFrames)) => {
                frames::free(frame, 0);
                false
            }
            Err(e) => panic!("heap: map {addr:#x}: {e}"),
        }
    }

    fn unmap_page(&mut self, addr: u64) {
        match vmm::unmap(virt(addr)) {
            Ok(frame) => frames::free(frame, 0),
            Err(e) => panic!("heap: unmap {addr:#x}: {e}"),
        }
    }
}

impl Links for KernelHeapMemory {
    fn read_link(&mut self, addr: u64) -> u64 {
        // SAFETY: `basalte_heap::Heap` ne passe ici que l'adresse d'un bloc
        // libre d'une classe (au moins 16 octets, aligné sur sa taille, donc
        // sur 8), dans une page du tas qu'il a projetée en lecture et
        // écriture (`map_page`) et pas encore retirée ; ce bloc n'est à
        // personne d'autre. Le lien y a été écrit par `write_link`.
        unsafe { (addr as *const u64).read() }
    }

    fn write_link(&mut self, addr: u64, value: u64) {
        // SAFETY: comme `read_link` : bloc libre, aligné, d'une page du tas
        // projetée inscriptible, à personne d'autre.
        unsafe { (addr as *mut u64).write(value) }
    }
}

/// L'allocateur global du noyau.
struct KernelAllocator;

// SAFETY: `alloc` rend nul ou un bloc d'au moins `layout.size()` octets
// aligné sur `layout.align()` (décision de `basalte_heap::size_class`,
// testée sur l'hôte), projeté en lecture et écriture, qu'aucun autre bloc
// vivant ne chevauche (listes libres et table des pages de `Heap`, testées
// sur l'hôte) ; `dealloc` reçoit, par contrat de `GlobalAlloc`, un bloc
// rendu par `alloc` avec le même `layout`. Le verrou rend chaque appel
// exclusif. Une demande qui ne peut pas être satisfaite (taille,
// alignement, région pleine, plus de trame) rend nul ; une panique — dans
// `map_page`, `unmap_page` ou `frames::free` — signale une incohérence du
// tas ou des tables de pages, donc un bogue du noyau. Paniquer dans
// `GlobalAlloc` n'est acceptable que parce que le noyau est compilé avec
// `panic = "abort"` (profils du `Cargo.toml` racine) : aucun déroulement
// ne repasse par l'allocateur.
unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HEAP.lock()
            .allocate(&mut KernelHeapMemory, layout.size(), layout.align())
            .map_or(ptr::null_mut(), |addr| addr as *mut u8)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        HEAP.lock().deallocate(
            &mut KernelHeapMemory,
            ptr as u64,
            layout.size(),
            layout.align(),
        );
    }
}

#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator;

/// Vérifie, avant tout usage de la région du tas (contrôle des
/// projections compris), que l'entrée de niveau 4 qui couvre sa première
/// et sa dernière page existe : `vmm` refuse d'en créer une dans la moitié
/// haute (elles sont figées à la fin du démarrage). Panique sinon.
pub fn check_top_level() {
    for addr in [
        KERNEL_HEAP_BASE,
        KERNEL_HEAP_BASE + KERNEL_HEAP_MAX - PAGE as u64,
    ] {
        if !vmm::top_level_present(virt(addr)) {
            panic!("heap: no level-4 entry for {addr:#x}");
        }
    }
}

/// Prépare le tas : crée les tables de pages qui couvrent toute la région
/// (une table de niveau 1 par tranche de 2 Mio), en projetant puis
/// retirant une page de chaque tranche. Ensuite, agrandir ou réduire le tas
/// ne prend ni ne rend jamais de trame de table : les trames que le tas
/// tient sont exactement ses pages projetées.
pub fn init() {
    let mut chunk = KERNEL_HEAP_BASE;
    while chunk < KERNEL_HEAP_BASE + KERNEL_HEAP_MAX {
        let Some(frame) = frames::alloc_zeroed(0) else {
            panic!("heap: no frame to prepare the page tables");
        };
        if let Err(e) = vmm::map(virt(chunk), frame, vmm::KERNEL_DATA) {
            panic!("heap: prepare {chunk:#x}: {e}");
        }
        match vmm::unmap(virt(chunk)) {
            Ok(f) if f == frame => frames::free(frame, 0),
            other => panic!("heap: prepare {chunk:#x}: unmap gave {other:?}"),
        }
        chunk += basalte_arch::LARGE_PAGE_SIZE;
    }
}

/// Fige le tas avant que les comptes ne se partagent la mémoire
/// (`objects::init`) : il garde ses pages projetées, n'en prend plus
/// aucune (une allocation qui en demanderait rend nul, donc la panique
/// `memory allocation … failed`) ; la réserve du noyau n'a pas à couvrir
/// sa croissance. Vérifie aussitôt qu'un bloc d'une page est refusé.
pub fn freeze() {
    FROZEN.store(true, Ordering::Relaxed);
    let layout =
        Layout::from_size_align(PAGE, PAGE).unwrap_or_else(|_| panic!("heap: bad freeze layout"));
    // SAFETY: `layout` a une taille non nulle.
    let p = black_box(unsafe { alloc::alloc::alloc(layout) });
    if !p.is_null() {
        // SAFETY: bloc rendu par `alloc` avec ce `layout`, rendu une fois.
        unsafe { alloc::alloc::dealloc(p, layout) };
        panic!("heap: grew after the freeze");
    }
}

/// Pages du tas actuellement projetées.
pub fn mapped_pages() -> usize {
    HEAP.lock().mapped_pages()
}

/// Taille du bloc de plusieurs pages de l'autotest.
const SELF_TEST_PAGES: usize = 5;

/// Autotest du tas, fait à chaque démarrage : allouer trois blocs de chaque
/// classe (16 octets à 2 Kio) et un bloc de `SELF_TEST_PAGES` pages aligné
/// sur 4 Kio, les remplir chacun d'un motif propre puis les relire (aucun
/// chevauchement), faire grandir un `Vec` de 1 000 entiers (contenu relu,
/// pages de son tampon retirées à sa destruction), tout rendre ;
/// vérifier que les pages du gros bloc ont été retirées et que les trames
/// libres sont revenues à leur valeur de départ moins les pages que le tas
/// garde (pages des classes). Panique en nommant l'écart.
pub fn self_test() {
    const CLASS_BLOCKS: usize = 3 * basalte_heap::CLASSES;
    let (free_before, _) = frames::counts();
    let mapped_before = mapped_pages();
    let mut blocks = [(ptr::null_mut::<u8>(), Layout::new::<u8>()); CLASS_BLOCKS + 1];
    for (i, block) in blocks.iter_mut().enumerate() {
        let layout = if i < CLASS_BLOCKS {
            Layout::from_size_align(basalte_heap::MIN_BLOCK << (i / 3), 8)
        } else {
            Layout::from_size_align(SELF_TEST_PAGES * PAGE, PAGE)
        }
        .unwrap_or_else(|_| panic!("heap: bad self-test layout"));
        // SAFETY: `layout` a une taille non nulle.
        let p = black_box(unsafe { alloc::alloc::alloc(layout) });
        if p.is_null() {
            panic!("heap: allocation of {} bytes refused", layout.size());
        }
        if !(p as usize).is_multiple_of(layout.align()) {
            panic!("heap: block {p:p} not aligned on {}", layout.align());
        }
        // SAFETY: `p` est un bloc vivant de `layout.size()` octets, à nous.
        unsafe { ptr::write_bytes(p, i as u8, layout.size()) };
        *block = (p, layout);
    }
    for (i, (p, layout)) in blocks.iter().enumerate() {
        // SAFETY: bloc vivant de `layout.size()` octets, entièrement écrit
        // ci-dessus ; lecture seule, tout octet est valide.
        let bytes = unsafe { core::slice::from_raw_parts(*p, layout.size()) };
        if bytes.iter().any(|b| *b != i as u8) {
            panic!("heap: block {p:p} overwritten by another block");
        }
    }
    // Le tampon du `Vec` passe par `black_box` à chaque ajout : le
    // compilateur ne peut ni supprimer ses allocations ni calculer la somme
    // d'avance, et chaque agrandissement (`realloc`) passe vraiment par le
    // tas. À pleine capacité (1 024 entiers, 8 Kio), le tampon est un bloc
    // de pages entières : son retrait se voit dans `mapped_pages`.
    let mut v = alloc::vec::Vec::new();
    for i in 0..1000u64 {
        v.push(i);
        black_box(v.as_ptr());
    }
    if black_box(&v).iter().sum::<u64>() != 999 * 1000 / 2 {
        panic!("heap: vector contents lost while growing");
    }
    let vec_pages = (v.capacity() * size_of::<u64>()).div_ceil(PAGE);
    let mapped_with_vec = mapped_pages();
    drop(v);
    if mapped_with_vec - mapped_pages() != vec_pages {
        panic!("heap: pages of the grown vector not unmapped on drop");
    }
    let mapped_with_large = mapped_pages();
    for (p, layout) in blocks {
        // SAFETY: chaque bloc a été rendu par `alloc` avec ce `layout`, et
        // n'est rendu qu'une fois.
        unsafe { alloc::alloc::dealloc(p, layout) };
    }
    if mapped_with_large - mapped_pages() != SELF_TEST_PAGES {
        panic!("heap: pages of a large block not unmapped on free");
    }
    let kept = (mapped_pages() - mapped_before) as u64;
    let used = free_before - frames::counts().0;
    if used != kept {
        panic!("heap: {used} frames used for {kept} pages kept by the heap");
    }
}
