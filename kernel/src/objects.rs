//! Objets du noyau et capacités (jalon 1.4) : le [`Kernel`] de `silex-cap`
//! derrière un seul verrou, sur la projection physique et l'allocateur de
//! trames. Toute la logique (tables de poignées, comptes, appels système)
//! est dans `silex-cap`, testée sur l'hôte et sous Miri ; ce module ne
//! fournit que la machine.

use silex_boot_info::{MemoryRegion, PHYS_OFFSET};
use silex_cap::{FrameSource, Kernel, PhysMem};
use silex_paging::PhysAddr;

use crate::frames;
use crate::sync::SpinLock;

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

/// Le noyau des objets ; `None` avant [`init`].
pub static KERNEL: SpinLock<Option<Kernel<KernelMachine>>> = SpinLock::new(None);

/// Crée le processus racine : son compte reçoit les trames libres moins
/// la réserve du noyau (une page par tranche de 2 Mio de mémoire vive,
/// 16 pages, 18 par processeur annoncé). Panique décrite sans trame.
pub fn init(regions: &[MemoryRegion], processors: u32) {
    let ram: u64 = regions
        .iter()
        .filter(|r| r.kind.is_ram_like())
        .map(|r| r.page_count)
        .sum();
    let reserve = silex_quota::kernel_reserve(ram, u64::from(processors));
    let kernel = Kernel::new(KernelMachine, reserve, |_| frames::counts().0)
        .unwrap_or_else(|e| panic!("caps: no frame for the root process ({e:?})"));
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
