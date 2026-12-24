//! Disposition de la moitié haute propre au noyau, au-delà de ce que le
//! chargeur y pose (`basalte_boot_info` : projection physique, noyau, pile).

use basalte_arch::{LARGE_PAGE_SIZE, PAGE_SIZE};
use basalte_boot_info::KERNEL_STACK_TOP;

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

/// Pile du cœur 0 (0.17.2) : le noyau quitte la pile du chargeur
/// (`KERNEL_STACK_PAGES`, 64 Kio, contrat de `basalte_boot_info`) dès que
/// ses trames et ses tables le permettent, pour celle-ci, à lui, de
/// `BSP_STACK_PAGES` pages au-dessus d'une page de garde jamais projetée.
/// Mesure au démarrage, noyau habituel (LLVM) : environ 34 Kio sur la
/// pile du chargeur avant 0.17.2, à peu près la moitié ; la ligne
/// `stack: boot <n> bytes used of <taille>` dit la mesure de chaque
/// démarrage. Marge voulue : un compilateur aux cadres plusieurs fois
/// plus gros (Cranelift, pour Pyrite) doit encore tenir ; la garde
/// change tout débordement en panique nommée
/// (`kernel stack overflow (cr2 …)`), jamais en écriture silencieuse.
pub const BSP_STACK_PAGES: u64 = 64;
/// Page de garde de la pile du cœur 0, entre la pile du chargeur et le
/// tas ; la pile commence juste au-dessus.
pub const BSP_STACK_GUARD: u64 = 0xFFFF_FFFF_C800_0000;
/// Sommet (exclu) de la pile du cœur 0.
pub const BSP_STACK_TOP: u64 = BSP_STACK_GUARD + (BSP_STACK_PAGES + 1) * PAGE_SIZE;

const _: () = assert!(BSP_STACK_GUARD >= KERNEL_STACK_TOP);
const _: () = assert!(BSP_STACK_TOP <= KERNEL_HEAP_BASE);

/// Début de la région des piles de secours (IST) : 256 Mio au-dessus du
/// tas, dans la dernière entrée de la racine. Chaque pile occupe
/// `IST_STRIDE` octets : une page de garde jamais projetée, puis
/// `IST_STACK_PAGES` pages ; la première pile commence à la base.
pub const IST_REGION_BASE: u64 = 0xFFFF_FFFF_E000_0000;

/// Pages de chaque pile de secours : 64 Kio (16 Kio jusqu'à 0.24.0), de
/// quoi décrire une faute et paniquer (formatage, UART) sans toucher la
/// garde, même avec les cadres de Cranelift, quatre fois ceux de LLVM
/// (noyau construit par Pyrite).
pub const IST_STACK_PAGES: u64 = 16;

/// Pages du haut de chaque pile de secours projetées dans la vue
/// utilisateur : le processeur y pose son cadre avant que l'entrée ne passe
/// à la vue du noyau, puis tout le reste va dessous.
pub const IST_VIEW_PAGES: u64 = 1;

/// Sommet de la pile de secours des NMI du cœur `slot`.
pub const fn nmi_stack_top(slot: u64) -> u64 {
    let index = basalte_trap::ist_index(basalte_trap::NMI) as u64;
    IST_REGION_BASE + (slot * basalte_trap::IST_STACKS as u64 + index) * IST_STRIDE
}

/// Pas entre deux piles de secours : la garde puis la pile.
pub const IST_STRIDE: u64 = (IST_STACK_PAGES + 1) * PAGE_SIZE;

const _: () = assert!(IST_REGION_BASE >= KERNEL_HEAP_BASE + KERNEL_HEAP_MAX);
// Les trois piles tiennent dans l'espace d'adressage.
const _: () = assert!(
    IST_REGION_BASE
        .checked_add(basalte_trap::IST_STACKS as u64 * IST_STRIDE)
        .is_some()
);

/// Page des registres de l'APIC local en mode xAPIC : 256 Mio au-dessus des
/// piles de secours, dans la dernière entrée de la racine, hors de la
/// projection physique (qui ne couvre que la mémoire vive). Projetée non
/// cachable et non exécutable par `apic::init`, seulement si x2APIC manque.
pub const XAPIC_BASE: u64 = 0xFFFF_FFFF_F000_0000;

const _: () = assert!(XAPIC_BASE >= IST_REGION_BASE + basalte_trap::IST_STACKS as u64 * IST_STRIDE);
const _: () = assert!(XAPIC_BASE.is_multiple_of(PAGE_SIZE));

/// Fenêtre d'une page où le noyau projette, le temps d'une lecture, une
/// page de table ACPI hors de la projection physique : en lecture seule,
/// non exécutable, non cachable, retirée aussitôt (`apic::TableWindow`).
pub const ACPI_WINDOW: u64 = XAPIC_BASE + PAGE_SIZE;

const _: () = assert!(ACPI_WINDOW.is_multiple_of(PAGE_SIZE));

/// Une page de registres par IOAPIC, inscriptible, non exécutable,
/// non cachable et réservée au noyau.
pub const IOAPIC_WINDOW: u64 = ACPI_WINDOW + PAGE_SIZE;

const _: () = assert!(IOAPIC_WINDOW.is_multiple_of(PAGE_SIZE));

/// Une page de registres par unité de remappage DMA (0.18.0), après
/// celles des IOAPIC : inscriptible, non exécutable, non cachable,
/// réservée au noyau (`iommu::init`).
pub const IOMMU_WINDOW: u64 = IOAPIC_WINDOW + basalte_acpi::MAX_IOAPICS as u64 * PAGE_SIZE;

const _: () = assert!(
    IOMMU_WINDOW + basalte_acpi::dmar::MAX_UNITS as u64 * PAGE_SIZE <= 0xFFFF_FFFF_F100_0000
);

/// Zone d'entrée des cœurs (jalon 1.5) : 64 Mio au-dessus des piles de
/// secours, dans la dernière entrée de la racine. Page 0 : paramètres
/// d'entrée (`ENTRY_PARAMS`), en lecture seule. Cœur `i` à
/// `cpu_entry(i)` : page 0 GDT et TSS (lecture seule), page 1 page
/// d'entrée (pile d'entrée depuis le bloc d'entrée sous `GS`, à la fin de
/// la page, vers son début ; un débordement faute sur la page 0), pages 2
/// et 3 jamais projetées (gardes).
pub const CPU_ENTRY_BASE: u64 = 0xFFFF_FFFF_E400_0000;

/// Pas entre les zones de deux cœurs.
pub const CPU_ENTRY_STRIDE: u64 = 4 * PAGE_SIZE;

/// Page des paramètres d'entrée.
pub const ENTRY_PARAMS: u64 = CPU_ENTRY_BASE;

/// Page de l'IDT, seule dans sa page, en lecture seule une fois écrite.
pub const ENTRY_IDT: u64 = CPU_ENTRY_BASE + PAGE_SIZE;

/// Début de la zone d'entrée du cœur `cpu`.
pub const fn cpu_entry(cpu: u64) -> u64 {
    CPU_ENTRY_BASE + (cpu + 1) * CPU_ENTRY_STRIDE
}

/// Page d'entrée du cœur `cpu` (base de `GS` dans le noyau).
pub const fn entry_page(cpu: u64) -> u64 {
    cpu_entry(cpu) + PAGE_SIZE
}

const _: () =
    assert!(CPU_ENTRY_BASE >= IST_REGION_BASE + basalte_trap::IST_STACKS as u64 * IST_STRIDE);
// Zones de 256 cœurs au plus, sous la page de l'APIC local.
const _: () = assert!(cpu_entry(256) <= XAPIC_BASE);

/// Pages de la pile du noyau de chacun des autres cœurs (0.25.0) : comme
/// celle du cœur 0 (`BSP_STACK_PAGES`). Jusqu'à 0.24.0, quatre pages
/// (16 Kio), que le noyau construit par Pyrite (Cranelift, cadres quatre
/// fois ceux de LLVM ; 4 104 octets pour `refill_groups` seul) dépassait
/// sur le chemin du minuteur. Relevé sous `boot-smp4` et `boot-smp8`
/// (noyau de LLVM) : voir la ligne `stack: cpu …`.
pub const CPU_STACK_PAGES: u64 = 64;

/// Pas entre les piles des autres cœurs : une page de garde jamais
/// projetée, puis la pile.
pub const CPU_STACK_STRIDE: u64 = (CPU_STACK_PAGES + 1) * PAGE_SIZE;

/// Région des piles des autres cœurs : celle du cœur `slot` a sa garde à
/// `cpu_stack_guard(slot)` (le cœur 0 garde sa pile de démarrage, sa
/// place reste vide).
pub const CPU_STACKS_BASE: u64 = 0xFFFF_FFFF_E800_0000;

/// Page de garde de la pile du cœur `slot`.
pub const fn cpu_stack_guard(slot: u64) -> u64 {
    CPU_STACKS_BASE + slot * CPU_STACK_STRIDE
}

/// Sommet de la pile du cœur `slot`.
pub const fn stack_top(slot: u64) -> u64 {
    cpu_stack_guard(slot) + CPU_STACK_STRIDE
}
const _: () = assert!(cpu_entry(basalte_smp::MAX_CPUS as u64) <= CPU_STACKS_BASE);
const _: () = assert!(stack_top(basalte_smp::MAX_CPUS as u64) <= XAPIC_BASE);
const _: () = assert!(
    IST_REGION_BASE + basalte_smp::MAX_CPUS as u64 * basalte_trap::IST_STACKS as u64 * IST_STRIDE
        <= CPU_ENTRY_BASE
);
