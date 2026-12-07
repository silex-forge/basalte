//! Projection de la mémoire physique : choix de la taille et des droits de
//! chaque page, pour que l'alias d'une trame du noyau n'ait jamais plus de
//! droits que le segment qui la contient.

use crate::addr::PhysAddr;
use crate::mapper::PageSize;

/// Plage physique occupée par le noyau (segment ou pile).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KernelRange {
    /// Début (aligné sur 4 Kio).
    pub start: PhysAddr,
    /// Longueur en octets (multiple de 4 Kio).
    pub len: u64,
    /// Le segment est inscriptible.
    pub writable: bool,
}

/// Page de la projection physique à poser à une adresse donnée ; jamais
/// exécutable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PhysmapPage {
    pub size: PageSize,
    pub writable: bool,
}

impl KernelRange {
    /// Vrai si la plage contient au moins un octet de `[start, start + len)`
    /// (bornes calculées sans débordement).
    fn overlaps(&self, start: u64, len: u64) -> bool {
        let (a, b) = (self.start.as_u64(), start);
        self.len != 0 && len != 0 && ((a >= b && a - b < len) || (b >= a && b - a < self.len))
    }
}

/// Page à poser à `addr` dans la projection physique (`addr` est le début
/// d'un bloc de 2 Mio, ou d'une trame de 4 Kio dans un bloc découpé) :
/// - un bloc de 2 Mio sans aucune trame du noyau reste une page de 2 Mio
///   inscriptible ;
/// - un bloc qui en contient est découpé en pages de 4 Kio : une trame du
///   noyau n'est inscriptible que si sa plage l'est, les autres le sont.
pub fn physmap_page(kernel: &[KernelRange], addr: PhysAddr) -> PhysmapPage {
    let size_2m = PageSize::Size2M.bytes();
    let chunk = addr.as_u64() & !(size_2m - 1);
    if !kernel.iter().any(|r| r.overlaps(chunk, size_2m)) {
        return PhysmapPage {
            size: PageSize::Size2M,
            writable: true,
        };
    }
    let frame = addr.as_u64() & !(PageSize::Size4K.bytes() - 1);
    let writable = kernel
        .iter()
        .find(|r| r.overlaps(frame, PageSize::Size4K.bytes()))
        .is_none_or(|r| r.writable);
    PhysmapPage {
        size: PageSize::Size4K,
        writable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    fn range(start: u64, len: u64, writable: bool) -> KernelRange {
        KernelRange {
            start: PhysAddr::new(start),
            len,
            writable,
        }
    }

    fn page(addr: u64, kernel: &[KernelRange]) -> (PageSize, bool) {
        let p = physmap_page(kernel, PhysAddr::new(addr));
        (p.size, p.writable)
    }

    #[test]
    fn chunk_without_kernel_frame_is_a_writable_2m_page() {
        let kernel = [range(4 * MIB, 0x3000, false)];
        assert_eq!(page(0, &kernel), (PageSize::Size2M, true));
        assert_eq!(page(2 * MIB, &kernel), (PageSize::Size2M, true));
        assert_eq!(page(6 * MIB, &kernel), (PageSize::Size2M, true));
        assert_eq!(page(0, &[]), (PageSize::Size2M, true));
    }

    #[test]
    fn read_only_kernel_frames_lose_write_in_a_split_chunk() {
        let kernel = [range(4 * MIB + 0x1000, 0x2000, false)];
        assert_eq!(page(4 * MIB, &kernel), (PageSize::Size4K, true));
        assert_eq!(page(4 * MIB + 0x1000, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(4 * MIB + 0x2000, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(4 * MIB + 0x3000, &kernel), (PageSize::Size4K, true));
        assert_eq!(page(6 * MIB - 0x1000, &kernel), (PageSize::Size4K, true));
    }

    #[test]
    fn writable_kernel_frames_stay_writable() {
        let kernel = [range(4 * MIB, 0x1000, true)];
        assert_eq!(page(4 * MIB, &kernel), (PageSize::Size4K, true));
    }

    #[test]
    fn a_range_crossing_a_2m_boundary_splits_both_chunks() {
        let kernel = [range(4 * MIB - 0x1000, 0x2000, false)];
        assert_eq!(page(4 * MIB - 0x1000, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(2 * MIB, &kernel), (PageSize::Size4K, true));
        assert_eq!(page(4 * MIB, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(4 * MIB + 0x1000, &kernel), (PageSize::Size4K, true));
    }

    #[test]
    fn several_ranges_each_keep_their_own_rights() {
        let kernel = [
            range(8 * MIB, 0x1000, false),
            range(8 * MIB + 0x1000, 0x1000, true),
            range(10 * MIB, 0x1000, false),
        ];
        assert_eq!(page(8 * MIB, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(8 * MIB + 0x1000, &kernel), (PageSize::Size4K, true));
        assert_eq!(page(10 * MIB, &kernel), (PageSize::Size4K, false));
    }

    #[test]
    fn empty_and_top_of_memory_ranges_do_not_overflow() {
        let kernel = [
            range(4 * MIB, 0, false),
            range(u64::MAX - 0xFFF, 0x1000, false),
        ];
        assert_eq!(page(4 * MIB, &kernel), (PageSize::Size2M, true));
        let top_chunk = u64::MAX - (2 * MIB - 1);
        assert_eq!(page(top_chunk, &kernel), (PageSize::Size4K, true));
        assert_eq!(page(u64::MAX - 0xFFF, &kernel), (PageSize::Size4K, false));
    }
}
