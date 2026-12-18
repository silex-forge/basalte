//! Pile du cœur 0 (0.17.2) : projetée par le noyau sous sa garde, prise
//! à la place de celle du chargeur, et sa profondeur mesurée.
//!
//! La pile est peinte d'un motif ([`basalte_trap::STACK_PAINT`]) avant
//! d'être prise ; la profondeur atteinte se lit ensuite en
//! cherchant le plus bas mot qui n'est plus le motif. Mesure, pas
//! garantie : un cadre réservé mais jamais écrit n'est pas compté.

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_arch::PAGE_SIZE;
use basalte_boot_info::{KERNEL_STACK_PAGES, KERNEL_STACK_TOP};
use basalte_paging::VirtAddr;
use basalte_trap::{STACK_PAINT, stack_depth};

use crate::layout::{BSP_STACK_GUARD, BSP_STACK_PAGES, BSP_STACK_TOP};
use crate::{frames, physmap, takeover, vmm};

/// Bas de la pile du cœur 0.
pub const BOTTOM: u64 = BSP_STACK_GUARD + PAGE_SIZE;

/// Bas de la pile du chargeur.
const LOADER_BOTTOM: u64 = KERNEL_STACK_TOP - KERNEL_STACK_PAGES * PAGE_SIZE;

/// Octets laissés intacts sous le pointeur de pile au moment de peindre
/// la pile du chargeur : le cadre de [`paint_loader_stack`].
const PAINT_MARGIN: u64 = 512;

/// Profondeur atteinte sur la pile du chargeur, lue au départ de celle-ci.
static LOADER_USED: AtomicU64 = AtomicU64::new(0);

/// Peint la partie libre de la pile du chargeur, sous le pointeur de pile
/// courant (à l'entrée du noyau) : [`switch`] en lit la profondeur.
pub fn paint_loader_stack() {
    let rsp: u64;
    // SAFETY: lecture du registre, sans effet.
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags))
    };
    paint_range(LOADER_BOTTOM, rsp.saturating_sub(PAINT_MARGIN) & !7);
}

/// Projette la pile du cœur 0 (trames neuves, garde laissée vide), la
/// peint entière, puis y continue par `next(a, b)`, sans retour : rien
/// de la pile du chargeur n'est plus employé.
pub fn switch(next: extern "sysv64" fn(u64, u64) -> !, a: u64, b: u64) -> ! {
    for page in 0..BSP_STACK_PAGES {
        let frame =
            frames::alloc_zeroed(0).unwrap_or_else(|| panic!("stack: no frame for the boot stack"));
        let virt = VirtAddr::new(BOTTOM + page * PAGE_SIZE)
            .unwrap_or_else(|_| panic!("stack: non-canonical boot stack"));
        vmm::map(virt, frame, vmm::KERNEL_DATA)
            .unwrap_or_else(|e| panic!("stack: cannot map the boot stack: {e}"));
    }
    if physmap::is_mapped(takeover::active_root(), BSP_STACK_GUARD, PAGE_SIZE) {
        panic!("stack: boot stack guard mapped at {BSP_STACK_GUARD:#x}");
    }
    paint_range(BOTTOM, BSP_STACK_TOP);
    LOADER_USED.store(depth(LOADER_BOTTOM, KERNEL_STACK_TOP), Ordering::Relaxed);
    // SAFETY: la pile neuve est projetée, inscriptible, alignée sur 16 ;
    // `next` ne revient jamais, rien de la pile quittée n'est relu. `call`
    // empile l'adresse de retour : à l'entrée de `next`, `rsp + 8` est
    // aligné sur 16, comme l'ABI le veut.
    unsafe {
        core::arch::asm!(
            "mov rsp, {top}",
            "xor ebp, ebp",
            "call {next}",
            "ud2",
            top = in(reg) BSP_STACK_TOP,
            next = in(reg) next,
            in("rdi") a,
            in("rsi") b,
            options(noreturn),
        )
    }
}

/// Octets de la pile du cœur 0 atteints depuis [`switch`].
pub fn used() -> u64 {
    depth(BOTTOM, BSP_STACK_TOP)
}

/// Octets de la pile du chargeur atteints avant [`switch`].
pub fn loader_used() -> u64 {
    LOADER_USED.load(Ordering::Relaxed)
}

/// Taille de la pile du chargeur.
pub const LOADER_SIZE: u64 = KERNEL_STACK_PAGES * PAGE_SIZE;

/// Taille de la pile du cœur 0.
pub const SIZE: u64 = BSP_STACK_PAGES * PAGE_SIZE;

/// Peint `[bottom, top)` (partie de pile projetée que rien n'emploie).
fn paint_range(bottom: u64, top: u64) {
    let mut at = bottom;
    while at < top {
        // SAFETY: partie de pile projetée, inscriptible, que rien n'emploie.
        unsafe { (at as *mut u64).write_volatile(STACK_PAINT) };
        at += 8;
    }
}

/// Octets de la pile `[bottom, top)` atteints depuis sa peinture.
fn depth(bottom: u64, top: u64) -> u64 {
    // SAFETY: la pile entière est projetée en lecture et alignée sur 8 ;
    // seul ce cœur s'en sert. Une interruption pendant la lecture écrirait
    // sous le cadre courant des mots lus comme `u64` sans invariant : la
    // mesure en serait plus profonde, jamais fausse au point de nuire.
    let words =
        unsafe { core::slice::from_raw_parts(bottom as *const u64, ((top - bottom) / 8) as usize) };
    stack_depth(words) as u64
}
