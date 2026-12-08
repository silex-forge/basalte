//! Disposition de la moitié haute propre au noyau, au-delà de ce que le
//! chargeur y pose (`silex_boot_info` : projection physique, noyau, pile).

use silex_arch::{LARGE_PAGE_SIZE, PAGE_SIZE};
use silex_boot_info::KERNEL_STACK_TOP;

/// Début de la région virtuelle du tas du noyau : 256 Mio au-dessus du
/// sommet de la pile, dans la dernière entrée de la racine, hors de la
/// projection physique (qui s'arrête à `KERNEL_BASE`), du noyau et de sa
/// pile. Aligné sur 2 Mio : une table de pages couvre exactement 2 Mio du
/// tas.
pub const KERNEL_HEAP_BASE: u64 = 0xFFFF_FFFF_D000_0000;

/// Taille maximale du tas : 16 Mio, agrandi à la demande par pages de
/// 4 Kio. Multiple de 2 Mio : la région est couverte par des tables de
/// niveau 1 entières.
pub const KERNEL_HEAP_MAX: u64 = 16 * 1024 * 1024;

const _: () = assert!(KERNEL_HEAP_BASE > KERNEL_STACK_TOP);
const _: () = assert!(KERNEL_HEAP_MAX.is_multiple_of(LARGE_PAGE_SIZE));
// La région tient dans l'espace d'adressage, sans déborder 2^64.
const _: () = assert!(KERNEL_HEAP_BASE.checked_add(KERNEL_HEAP_MAX).is_some());
const _: () = assert!(KERNEL_HEAP_BASE.is_multiple_of(LARGE_PAGE_SIZE));

/// Début de la région des piles de secours (IST) : 256 Mio au-dessus du
/// tas, dans la dernière entrée de la racine. Chaque pile occupe
/// `IST_STRIDE` octets : une page de garde jamais projetée, puis
/// `IST_STACK_PAGES` pages ; la première pile commence à la base.
pub const IST_REGION_BASE: u64 = 0xFFFF_FFFF_E000_0000;

/// Pages de chaque pile de secours : 16 Kio, de quoi décrire une faute et
/// paniquer (formatage, UART) sans toucher la garde.
pub const IST_STACK_PAGES: u64 = 4;

/// Pas entre deux piles de secours : la garde puis la pile.
pub const IST_STRIDE: u64 = (IST_STACK_PAGES + 1) * PAGE_SIZE;

const _: () = assert!(IST_REGION_BASE >= KERNEL_HEAP_BASE + KERNEL_HEAP_MAX);
// Les trois piles tiennent dans l'espace d'adressage.
const _: () = assert!(
    IST_REGION_BASE
        .checked_add(silex_trap::IST_STACKS as u64 * IST_STRIDE)
        .is_some()
);

/// Page des registres de l'APIC local en mode xAPIC : 256 Mio au-dessus des
/// piles de secours, dans la dernière entrée de la racine, hors de la
/// projection physique (qui ne couvre que la mémoire vive). Projetée non
/// cachable et non exécutable par `apic::init`, seulement si x2APIC manque.
pub const XAPIC_BASE: u64 = 0xFFFF_FFFF_F000_0000;

const _: () = assert!(XAPIC_BASE >= IST_REGION_BASE + silex_trap::IST_STACKS as u64 * IST_STRIDE);
const _: () = assert!(XAPIC_BASE.is_multiple_of(PAGE_SIZE));

/// Fenêtre d'une page où le noyau projette, le temps d'une lecture, une
/// page de table ACPI hors de la projection physique : en lecture seule,
/// non exécutable, non cachable, retirée aussitôt (`apic::TableWindow`).
pub const ACPI_WINDOW: u64 = XAPIC_BASE + PAGE_SIZE;

const _: () = assert!(ACPI_WINDOW.is_multiple_of(PAGE_SIZE));

/// Fenêtre d'une page où le noyau projette, le temps de masquer ses
/// broches, la page des registres d'un IOAPIC : inscriptible, non
/// exécutable, non cachable, non globale, retirée aussitôt
/// (`apic::mask_ioapics`).
pub const IOAPIC_WINDOW: u64 = ACPI_WINDOW + PAGE_SIZE;

const _: () = assert!(IOAPIC_WINDOW.is_multiple_of(PAGE_SIZE));
