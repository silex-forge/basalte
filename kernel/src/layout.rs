//! Disposition de la moitié haute propre au noyau, au-delà de ce que le
//! chargeur y pose (`silex_boot_info` : projection physique, noyau, pile).

use silex_arch::LARGE_PAGE_SIZE;
use silex_boot_info::KERNEL_STACK_TOP;

/// Début de la région virtuelle du tas du noyau : 256 Mio au-dessus du
/// sommet de la pile, dans la dernière entrée de la racine, hors de la
/// projection physique (qui s'arrête à `KERNEL_BASE`), du noyau et de sa
/// pile. Aligné sur 2 Mio : une table de pages couvre exactement 2 Mio du
/// tas.
pub const KERNEL_HEAP_BASE: u64 = 0xFFFF_FFFF_D000_0000;

const _: () = assert!(KERNEL_HEAP_BASE > KERNEL_STACK_TOP);
const _: () = assert!(KERNEL_HEAP_BASE.is_multiple_of(LARGE_PAGE_SIZE));
