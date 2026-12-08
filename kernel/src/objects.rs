//! Objets du noyau et capacités (jalon 1.4) : le [`Kernel`] de `silex-cap`
//! derrière un seul verrou, sur la projection physique et l'allocateur de
//! trames. Toute la logique (tables de poignées, comptes, appels système)
//! est dans `silex-cap`, testée sur l'hôte et sous Miri ; ce module ne
//! fournit que la machine.

use silex_boot_info::{MemoryRegion, PHYS_OFFSET};
use silex_cap::{FrameSource, Kernel, Machine, PhysMem};
use silex_paging::{PhysAddr, VirtAddr};

use crate::sync::SpinLock;
use crate::{frames, takeover, vmm};

/// La machine vue par `silex-cap` : mémoire physique par la projection
/// physique, trames de l'allocateur.
pub struct KernelMachine;

impl PhysMem for KernelMachine {
    fn read(&self, addr: u64) -> u64 {
        // SAFETY: `silex-cap` ne lit que des trames qu'il a prises par
        // `alloc_frame` (pages de slab, tables de poignées, objets), toutes
        // de la mémoire vive `Usable` projetée inscriptible à
        // `PHYS_OFFSET + addr` (voir `frames::alloc_zeroed`) ; l'adresse
        // est alignée sur 8 (décalages de mots). Ses tests sur la machine
        // simulée paniquent à tout accès hors d'une trame prise. Lecture
        // volatile : la mémoire est partagée avec ce que le noyau projette.
        unsafe { core::ptr::read_volatile((PHYS_OFFSET + addr) as *const u64) }
    }

    fn write(&mut self, addr: u64, value: u64) {
        // SAFETY: mêmes trames que pour `read` ; `&mut self` vient du verrou
        // `KERNEL`, seul chemin vers ces objets : aucune autre référence
        // vers ce mot n'existe pendant l'écriture.
        unsafe { core::ptr::write_volatile((PHYS_OFFSET + addr) as *mut u64, value) }
    }
}

impl FrameSource for KernelMachine {
    fn alloc_frame(&mut self) -> Option<u64> {
        frames::alloc_zeroed(0).map(|f| f.as_u64())
    }

    fn free_frame(&mut self, frame: u64) {
        frames::free(PhysAddr::new(frame), 0);
    }
}

impl Machine for KernelMachine {
    fn invalidate(&mut self, root: u64, va: u64) {
        // Un espace inactif n'a rien dans la TLB : seul l'espace actif est
        // concerné (un seul cœur jusqu'au jalon 1.8, qui ajoutera
        // l'invalidation sur les autres cœurs).
        if takeover::active_root().as_u64() == root
            && let Ok(va) = VirtAddr::new(va)
        {
            vmm::invalidate(va);
        }
    }
}

/// Le noyau des objets ; `None` avant [`init`].
pub static KERNEL: SpinLock<Option<Kernel<KernelMachine>>> = SpinLock::new(None);

/// Crée le processus racine : son compte reçoit les trames libres moins
/// la réserve du noyau (une page par tranche de 2 Mio de mémoire vive,
/// 16 pages, 18 par processeur annoncé). Panique décrite sans trame.
pub fn init(regions: &[MemoryRegion], processors: u32) {
    let arena = frames::arena();
    let ram: u64 = regions
        .iter()
        .filter(|r| r.kind.is_ram_like())
        .map(|r| r.page_count)
        .sum();
    let reserve = silex_quota::kernel_reserve(ram, u64::from(processors));
    let kernel_root = takeover::active_root().as_u64();
    let mut kernel = Kernel::new(KernelMachine, reserve, kernel_root, |_| frames::counts().0)
        .unwrap_or_else(|e| panic!("caps: no frame for the root process ({e:?})"));
    if let Some(arena) = arena {
        kernel
            .install_arena(arena.start, arena.pages)
            .unwrap_or_else(|e| panic!("caps: DMA arena not installed ({e:?})"));
    }
    *KERNEL.lock() = Some(kernel);
}

/// Autotest `caps: ok`, à chaque démarrage : les appels système du jalon
/// tournent au nom d'un processus de test sans fil (quota de 64 pages) ;
/// à la fin tout est détruit, et le compte racine comme les trames libres
/// reviennent exactement à leur valeur de départ. Panique décrite au
/// premier écart.
pub fn self_test() {
    let mut guard = KERNEL.lock();
    let k = guard.as_mut().expect("caps: kernel not initialised");
    let root = k.root();
    let start = (k.account(root), frames::counts().0);
    let test = k
        .sys_process_create(root, 64, 1, 0, 0)
        .unwrap_or_else(|e| panic!("caps: process_create: {e:?}"));
    let proc = k.lookup(root, test).map(|c| c.object).unwrap_or(0);
    handles(k, root, proc);
    projections(k, root, test, proc);
    memory(k, root, proc);
    if k.sys_object_destroy(root, test).is_err() || k.lookup(root, test).is_ok() {
        panic!("caps: test process not destroyed");
    }
    if (k.account(root), frames::counts().0) != start {
        panic!("caps: root account or free frames not restored");
    }
}

/// Exige `cond`, sinon panique en nommant la vérification.
fn expect(cond: bool, what: &str) {
    if !cond {
        panic!("caps: {what}");
    }
}

/// Poignées : duplication réduite puis élargissement refusé, poignée
/// fermée refusée, `Endpoint` détenue dans deux tables détruite.
fn handles(k: &mut Kernel<KernelMachine>, root: u64, proc: u64) {
    use silex_abi::{Error, Rights};
    let send = u64::from(Rights::SEND.bits());
    let dup = u64::from(Rights::DUPLICATE.bits());
    let e = k.sys_endpoint_create(proc);
    expect(e.is_ok(), "endpoint_create");
    let e = e.unwrap_or(0);
    let reduced = k.sys_handle_duplicate(proc, e, send | dup, 0, 0);
    expect(reduced.is_ok(), "reduced duplicate");
    let reduced = reduced.unwrap_or(0);
    let wider = u64::from((Rights::SEND | Rights::RECEIVE).bits());
    expect(
        k.sys_handle_duplicate(proc, reduced, wider, 0, 0) == Err(Error::AccessDenied),
        "widening not refused",
    );
    expect(k.sys_handle_close(proc, reduced).is_ok(), "handle_close");
    expect(
        k.sys_handle_close(proc, reduced) == Err(Error::InvalidHandle),
        "closed handle accepted",
    );
    let there = k.copy_handle(proc, e, root, send);
    expect(there.is_ok(), "copy to a second table");
    let there = there.map_or(0, |h| u64::from(h.raw()));
    expect(k.sys_object_destroy(proc, e).is_ok(), "object_destroy");
    expect(
        k.lookup(proc, e) == Err(Error::InvalidHandle)
            && k.lookup(root, there) == Err(Error::InvalidHandle),
        "handle survived object_destroy",
    );
}

/// Projections (N9) : une `Memory` projetée dans l'espace du processus de
/// test, détruite, reste lisible par ses tables ; ses trames reviennent au
/// `memory_unmap`. `process_status` rend le compte du processus.
fn projections(k: &mut Kernel<KernelMachine>, root: u64, test: u64, proc: u64) {
    use silex_abi::{ACCESS_READ, ACCESS_WRITE, INIT_SELF};
    const VA: u64 = 0x40_0000;
    const PATTERN: u64 = 0x5113_C0DE_0000_0009;
    let me = u64::from(INIT_SELF);
    let m = k.sys_memory_create(proc, 2, 0, 0).unwrap_or(0);
    expect(
        k.sys_memory_map(proc, me, m, VA, 0, 2, ACCESS_READ | ACCESS_WRITE)
            .is_ok(),
        "memory_map",
    );
    let frame = k.translate(proc, VA + 4096).map(silex_memobj::frame_of);
    expect(frame.is_some(), "projection not in the tables");
    let frame = frame.unwrap_or(0);
    k.machine.write(frame, PATTERN);
    expect(
        k.sys_object_destroy(proc, m).is_ok(),
        "object_destroy of a memory",
    );
    expect(
        k.translate(proc, VA + 4096).map(silex_memobj::frame_of) == Some(frame)
            && k.machine.read(frame) == PATTERN,
        "projection lost with the handles",
    );
    let before = frames::counts().0;
    expect(k.sys_memory_unmap(proc, me, VA, 2).is_ok(), "memory_unmap");
    expect(
        k.translate(proc, VA).is_none() && frames::counts().0 >= before + 3,
        "frames not returned at the last unmap",
    );
    let status = k.sys_process_status(root, test);
    let a = k.account(proc);
    expect(
        status.is_ok_and(|s| (s.used, s.limit) == (a.used, a.limit)),
        "process_status",
    );
}

/// Mémoire : pages prises puis rendues, quota épuisé par `memory_create`,
/// arène dérivée sans `DMA` refusée à `memory_physical`, avec `DMA` rendue
/// dans l'arène.
fn memory(k: &mut Kernel<KernelMachine>, root: u64, proc: u64) {
    use silex_abi::{Error, INIT_DMA_ARENA, Rights};
    let m = k.sys_memory_create(proc, 8, 0, 0);
    expect(m.is_ok(), "memory_create");
    let obj = k
        .lookup(proc, m.unwrap_or(0))
        .map(|c| c.object)
        .unwrap_or(0);
    expect(
        (0..8).all(|i| k.back_page(obj, i).is_ok()),
        "pages of an anonymous memory not backed",
    );
    let mut refused = Ok(0);
    for _ in 0..64 {
        refused = k.sys_memory_create(proc, 8, 0, 0);
        if refused.is_err() {
            break;
        }
    }
    expect(
        refused == Err(Error::QuotaExceeded),
        "quota not exhausted by memory_create",
    );
    // Sans arène (carte réduite), rien de plus à vérifier.
    let Some(arena) = frames::arena() else {
        return;
    };
    let rights = |r: Rights| u64::from(r.bits());
    let all = rights(Rights::READ | Rights::WRITE | Rights::MAP | Rights::DMA | Rights::DUPLICATE);
    let here = k.copy_handle(root, u64::from(INIT_DMA_ARENA), proc, all);
    expect(here.is_ok(), "arena copied to the test process");
    let here = here.map_or(0, |h| u64::from(h.raw()));
    let plain = k.sys_memory_derive(
        root,
        u64::from(INIT_DMA_ARENA),
        0,
        1,
        rights(Rights::READ),
        0,
    );
    expect(
        plain.is_ok_and(|h| k.sys_memory_physical(root, h) == Err(Error::AccessDenied)),
        "memory_physical without DMA",
    );
    if let Ok(h) = plain {
        let _ = k.sys_handle_close(root, h);
    }
    let _ = k.sys_handle_close(proc, here);
    let dma = k.sys_memory_derive(
        root,
        u64::from(INIT_DMA_ARENA),
        4,
        1,
        rights(Rights::DMA),
        0,
    );
    let address = dma.and_then(|h| k.sys_memory_physical(root, h));
    expect(
        address == Ok(arena.start + 4 * 4096),
        "memory_physical in the arena",
    );
    if let Ok(h) = dma {
        let _ = k.sys_handle_close(root, h);
    }
}
