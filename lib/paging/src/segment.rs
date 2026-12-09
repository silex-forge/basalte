//! Décisions du chargeur avant de projeter un segment du noyau : refus
//! motivés (`MapFailure`), plage de pages à allouer, plages physiques
//! retenues pour la projection physique.

use crate::addr::VirtAddr;
use crate::mapper::{FrameAllocator, MapError, Mapper, PageSize, TableAccess};
use crate::physmap::KernelRange;

/// Raison pour laquelle le noyau ne peut pas être projeté ; le chargeur
/// l'affiche après `cannot map kernel: `.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapFailure {
    /// Refus du `Mapper`.
    Map(MapError),
    /// Segment sous la base du noyau : il tomberait dans la moitié basse,
    /// recopiée du firmware, où le `Mapper` parcourrait ses tables.
    BelowKernelBase,
    /// Segment à la fois inscriptible et exécutable.
    WritableExecutable,
    /// Adresse ou fin de plage qui déborde ou n'est pas canonique.
    BadAddress,
    /// Plus de `MAX_KERNEL_RANGES` plages (segments et pile).
    TooManySegments,
    /// La carte mémoire ne contient aucune mémoire vive à projeter.
    NoUsableMemory,
    /// Plus de `MAX_RAM_RANGES` plages de mémoire vive à projeter.
    TooManyRamRanges,
    /// Une page du `BootInfo` ou des régions n'est pas dans la projection
    /// physique : le noyau ne pourrait pas les lire.
    HandoffUnmapped,
    /// Segment qui touche la pile du noyau ou sa page de garde.
    OverlapsKernelStack,
    /// Une fois tout projeté, la page de garde de la pile l'est aussi.
    StackGuardMapped,
    /// Une table de pages du noyau, ou une plage de ses segments ou de sa
    /// pile, n'est pas dans la projection physique : le noyau ne pourrait
    /// pas l'atteindre (voir `check_reachable_by_kernel`).
    OutsidePhysicalMapping,
}

impl From<MapError> for MapFailure {
    fn from(err: MapError) -> Self {
        Self::Map(err)
    }
}

impl core::fmt::Display for MapFailure {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Map(err) => err.fmt(f),
            Self::BelowKernelBase => f.write_str("segment below kernel base"),
            Self::WritableExecutable => f.write_str("writable and executable segment"),
            Self::BadAddress => f.write_str("address overflow or non-canonical address"),
            Self::TooManySegments => f.write_str("too many kernel segments"),
            Self::NoUsableMemory => f.write_str("no usable memory"),
            Self::TooManyRamRanges => f.write_str("too many memory ranges"),
            Self::HandoffUnmapped => f.write_str("boot info outside the physical mapping"),
            Self::OverlapsKernelStack => f.write_str("segment overlaps the kernel stack"),
            Self::StackGuardMapped => f.write_str("kernel stack guard page mapped"),
            Self::OutsidePhysicalMapping => {
                f.write_str("kernel memory outside the physical mapping")
            }
        }
    }
}

/// Pages virtuelles d'un segment : début et longueur (multiple de 4 Kio).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentPages {
    pub virt: VirtAddr,
    pub len: u64,
}

/// Contrôles d'un segment `PT_LOAD` (adresse `virt_addr`, taille en mémoire
/// `mem_size`, droits) avant toute allocation pour lui, dans cet ordre :
/// segment vide → `Ok(None)` (rien à projeter) ; sous `kernel_base` →
/// `BelowKernelBase` ; inscriptible et exécutable → `WritableExecutable` ;
/// taille arrondie à 4 Kio qui déborde, début ou dernière page non
/// canonique → `BadAddress` ; une de ses pages dans `stack` (la pile du
/// noyau et sa page de garde) → `OverlapsKernelStack`. Sinon, les pages à
/// allouer et projeter.
pub fn plan_segment(
    virt_addr: u64,
    mem_size: u64,
    writable: bool,
    executable: bool,
    kernel_base: u64,
    stack: core::ops::Range<u64>,
) -> Result<Option<SegmentPages>, MapFailure> {
    if mem_size == 0 {
        return Ok(None);
    }
    if virt_addr < kernel_base {
        return Err(MapFailure::BelowKernelBase);
    }
    if writable && executable {
        return Err(MapFailure::WritableExecutable);
    }
    let page = PageSize::Size4K.bytes();
    let len = mem_size
        .checked_next_multiple_of(page)
        .ok_or(MapFailure::BadAddress)?;
    // `len >= page` : le segment n'est pas vide.
    let last_page = virt_addr
        .checked_add(len - page)
        .ok_or(MapFailure::BadAddress)?;
    VirtAddr::new(last_page).map_err(|_| MapFailure::BadAddress)?;
    let virt = VirtAddr::new(virt_addr).map_err(|_| MapFailure::BadAddress)?;
    // Pages `[virt_addr, last_page + page)` ; la fin, saturée, ne déborde
    // que si la dernière page est celle de l'espace d'adressage, où elle
    // reste au-delà de tout début de pile.
    if virt_addr < stack.end && last_page.saturating_add(page) > stack.start {
        return Err(MapFailure::OverlapsKernelStack);
    }
    Ok(Some(SegmentPages { virt, len }))
}

/// Contrôle final du chargeur, une fois tout projeté : aucune entrée des
/// tables de `mapper` ne couvre la page de garde de la pile, qui commence
/// à `guard` (page de 4 Kio, de 2 Mio ou de 1 Gio, voir `is_covered`) ;
/// sinon `StackGuardMapped`.
pub fn check_stack_guard<A: FrameAllocator, T: TableAccess>(
    mapper: &mut Mapper<'_, A, T>,
    guard: VirtAddr,
) -> Result<(), MapFailure> {
    if mapper.is_covered(guard) {
        Err(MapFailure::StackGuardMapped)
    } else {
        Ok(())
    }
}

/// Plus grand nombre de plages du noyau (segments non vides et pile).
pub const MAX_KERNEL_RANGES: usize = 16;

/// Plages physiques du noyau retenues par le chargeur, au plus
/// `MAX_KERNEL_RANGES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelRanges {
    ranges: [KernelRange; MAX_KERNEL_RANGES],
    len: usize,
}

impl Default for KernelRanges {
    fn default() -> Self {
        Self::new()
    }
}

impl KernelRanges {
    pub const fn new() -> Self {
        Self {
            ranges: [KernelRange {
                start: crate::addr::PhysAddr::new(0),
                len: 0,
                writable: false,
            }; MAX_KERNEL_RANGES],
            len: 0,
        }
    }

    /// `TooManySegments` si une plage de plus ne tiendrait pas : à vérifier
    /// avant d'allouer les pages de cette plage.
    pub fn check_room(&self) -> Result<(), MapFailure> {
        if self.len < MAX_KERNEL_RANGES {
            Ok(())
        } else {
            Err(MapFailure::TooManySegments)
        }
    }

    /// Ajoute `range` ; `TooManySegments` (sans rien changer) si c'est plein.
    pub fn push(&mut self, range: KernelRange) -> Result<(), MapFailure> {
        let slot = self
            .ranges
            .get_mut(self.len)
            .ok_or(MapFailure::TooManySegments)?;
        *slot = range;
        self.len += 1;
        Ok(())
    }

    /// Plages retenues, dans l'ordre d'ajout.
    pub fn as_slice(&self) -> &[KernelRange] {
        &self.ranges[..self.len]
    }
}

#[cfg(test)]
mod tests {
    use std::string::ToString;

    use super::*;

    const BASE: u64 = basalte_boot_info::KERNEL_BASE;
    const GUARD: u64 = basalte_boot_info::KERNEL_STACK_GUARD;
    const TOP: u64 = basalte_boot_info::KERNEL_STACK_TOP;
    const STACK: core::ops::Range<u64> = GUARD..TOP;

    fn plan(virt: u64, mem_size: u64, write: bool, execute: bool) -> PlanResult {
        plan_segment(virt, mem_size, write, execute, BASE, STACK)
    }

    type PlanResult = Result<Option<SegmentPages>, MapFailure>;

    #[test]
    fn a_segment_is_rounded_up_to_whole_pages() {
        assert_eq!(
            plan(BASE + 0x1000, 0x1801, false, true),
            Ok(Some(SegmentPages {
                virt: VirtAddr::new(BASE + 0x1000).unwrap(),
                len: 0x2000,
            }))
        );
        assert_eq!(
            plan(BASE, 0x1000, true, false).map(|p| p.map(|p| p.len)),
            Ok(Some(0x1000))
        );
    }

    #[test]
    fn an_empty_segment_needs_no_pages() {
        // Même sous la base ou W+X : rien n'est projeté.
        assert_eq!(plan(0x1000, 0, true, true), Ok(None));
    }

    #[test]
    fn a_segment_below_the_kernel_base_is_refused() {
        assert_eq!(
            plan(0x40_0000, 0x1000, false, false),
            Err(MapFailure::BelowKernelBase)
        );
        assert_eq!(
            plan(BASE - 0x1000, 0x1000, false, false),
            Err(MapFailure::BelowKernelBase)
        );
    }

    #[test]
    fn a_writable_and_executable_segment_is_refused() {
        assert_eq!(
            plan(BASE, 0x1000, true, true),
            Err(MapFailure::WritableExecutable)
        );
    }

    #[test]
    fn a_segment_that_overflows_is_a_bad_address() {
        // Arrondi de la taille impossible.
        assert_eq!(
            plan(BASE, u64::MAX, false, false),
            Err(MapFailure::BadAddress)
        );
        // Fin au-delà de 2^64.
        assert_eq!(
            plan(u64::MAX - 0xFFF, 0x2000, false, false),
            Err(MapFailure::BadAddress)
        );
    }

    #[test]
    fn a_non_canonical_segment_is_a_bad_address() {
        // Début dans le trou canonique.
        assert_eq!(
            plan_segment(0x0000_8000_0000_0000, 0x1000, false, false, 0, STACK),
            Err(MapFailure::BadAddress)
        );
        // Début canonique, dernière page dans le trou.
        assert_eq!(
            plan_segment(0x0000_7FFF_FFFF_F000, 0x2000, false, false, 0, STACK),
            Err(MapFailure::BadAddress)
        );
    }

    #[test]
    fn a_segment_touching_the_stack_or_its_guard_page_is_refused() {
        let refused = Err(MapFailure::OverlapsKernelStack);
        // Dernier octet dans la page de garde.
        assert_eq!(plan(GUARD - 0x1000, 0x1001, false, false), refused);
        // Page de garde seule, puis une page de la pile.
        assert_eq!(plan(GUARD, 0x1000, true, false), refused);
        assert_eq!(plan(TOP - 0x1000, 0x1000, false, false), refused);
        // Segment qui contient toute la pile, ou qui y est contenu.
        assert_eq!(
            plan(GUARD - 0x1000, TOP - GUARD + 0x2000, true, false),
            refused
        );
        assert_eq!(plan(GUARD + 0x2000, 0x10, false, true), refused);
        // Taille non multiple de 4 Kio : c'est la page entière qui compte.
        assert_eq!(
            plan(GUARD - 0x1000, 0x801, false, false).map(|p| p.is_some()),
            Ok(true)
        );
        assert_eq!(plan(TOP - 0x1000, 1, false, false), refused);
    }

    #[test]
    fn a_segment_just_beside_the_stack_is_accepted() {
        // Juste sous la page de garde, puis juste au-dessus du sommet.
        assert_eq!(
            plan(GUARD - 0x2000, 0x2000, false, false).map(|p| p.map(|p| p.len)),
            Ok(Some(0x2000))
        );
        assert_eq!(
            plan(TOP, 0x1000, true, false).map(|p| p.map(|p| p.virt.as_u64())),
            Ok(Some(TOP))
        );
        // Dernière page de l'espace d'adressage : aucun débordement.
        assert_eq!(
            plan(u64::MAX - 0xFFF, 0x1000, false, false).map(|p| p.is_some()),
            Ok(true)
        );
    }

    #[test]
    fn kernel_ranges_refuse_more_than_their_capacity() {
        let mut ranges = KernelRanges::new();
        for i in 0..MAX_KERNEL_RANGES as u64 {
            assert_eq!(ranges.check_room(), Ok(()));
            let range = KernelRange {
                start: crate::PhysAddr::new(i * 0x1000),
                len: 0x1000,
                writable: i % 2 == 0,
            };
            assert_eq!(ranges.push(range), Ok(()));
        }
        assert_eq!(ranges.as_slice().len(), MAX_KERNEL_RANGES);
        assert!(ranges.as_slice()[0].writable && !ranges.as_slice()[1].writable);
        assert_eq!(ranges.check_room(), Err(MapFailure::TooManySegments));
        let extra = ranges.as_slice()[0];
        assert_eq!(ranges.push(extra), Err(MapFailure::TooManySegments));
        assert_eq!(ranges.as_slice().len(), MAX_KERNEL_RANGES);
        assert!(KernelRanges::new().as_slice().is_empty());
    }

    #[test]
    fn map_failures_have_short_english_texts() {
        let cases = [
            (
                MapFailure::Map(MapError::OutOfFrames),
                "out of page-table frames",
            ),
            (MapFailure::BelowKernelBase, "segment below kernel base"),
            (
                MapFailure::WritableExecutable,
                "writable and executable segment",
            ),
            (
                MapFailure::BadAddress,
                "address overflow or non-canonical address",
            ),
            (MapFailure::TooManySegments, "too many kernel segments"),
            (MapFailure::NoUsableMemory, "no usable memory"),
            (MapFailure::TooManyRamRanges, "too many memory ranges"),
            (
                MapFailure::HandoffUnmapped,
                "boot info outside the physical mapping",
            ),
            (
                MapFailure::OverlapsKernelStack,
                "segment overlaps the kernel stack",
            ),
            (
                MapFailure::StackGuardMapped,
                "kernel stack guard page mapped",
            ),
            (
                MapFailure::OutsidePhysicalMapping,
                "kernel memory outside the physical mapping",
            ),
        ];
        for (failure, text) in cases {
            assert_eq!(failure.to_string(), text);
        }
        assert_eq!(
            MapFailure::from(MapError::AlreadyMapped),
            MapFailure::Map(MapError::AlreadyMapped)
        );
    }
}
