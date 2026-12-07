//! Projection de la mémoire physique : choix de la taille et des droits de
//! chaque page, pour que l'alias d'une trame du noyau n'ait jamais plus de
//! droits que le segment qui la contient.

use crate::addr::{PhysAddr, VirtAddr};
use crate::mapper::{PageSize, TableAccess, translate};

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
    // Toutes les plages qui contiennent la trame comptent, pas seulement la
    // première : avec des plages qui se chevauchent, une seule plage en
    // lecture seule suffit à retirer l'écriture.
    let writable = kernel
        .iter()
        .all(|r| !r.overlaps(frame, PageSize::Size4K.bytes()) || r.writable);
    PhysmapPage {
        size: PageSize::Size4K,
        writable,
    }
}

/// Défaut de l'alias, dans la projection physique, d'une adresse du noyau.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AliasError {
    /// L'adresse contrôlée n'est elle-même pas projetée.
    Unmapped,
    /// `phys_offset + trame` déborde ou n'est pas canonique.
    AliasOutOfRange,
    /// L'alias n'est pas projeté.
    AliasUnmapped,
    /// L'alias désigne une autre trame que l'adresse contrôlée.
    AliasFrame,
    /// L'alias est une page plus grande que 4 Kio.
    AliasPageSize(PageSize),
    /// Droits de l'alias autres que ceux attendus (toujours NX ; écriture
    /// seulement si `expected_writable`).
    AliasRights {
        writable: bool,
        executable: bool,
        expected_writable: bool,
    },
}

impl core::fmt::Display for AliasError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Unmapped => f.write_str("address not mapped"),
            Self::AliasOutOfRange => f.write_str("alias outside the address space"),
            Self::AliasUnmapped => f.write_str("alias not mapped"),
            Self::AliasFrame => f.write_str("alias maps another frame"),
            Self::AliasPageSize(size) => {
                write!(f, "alias is a {} page, expected 4 KiB", size_text(*size))
            }
            Self::AliasRights {
                writable,
                executable,
                expected_writable,
            } => write!(
                f,
                "alias has W={} NX={}, expected W={} NX=1",
                u8::from(*writable),
                u8::from(!*executable),
                u8::from(*expected_writable),
            ),
        }
    }
}

fn size_text(size: PageSize) -> &'static str {
    match size {
        PageSize::Size4K => "4 KiB",
        PageSize::Size2M => "2 MiB",
    }
}

/// Contrôle, dans les tables de racine `root`, l'alias de `virt` dans la
/// projection physique (qui commence à `phys_offset`) : `virt` est traduite
/// en sa trame, puis `phys_offset + trame` doit être une feuille de 4 Kio
/// sur cette même trame, jamais exécutable, inscriptible si et seulement si
/// `writable`.
pub fn check_physmap_alias<T: TableAccess>(
    access: &mut T,
    root: PhysAddr,
    phys_offset: u64,
    virt: VirtAddr,
    writable: bool,
) -> Result<(), AliasError> {
    let page_4k = PageSize::Size4K.bytes();
    let frame = translate(access, root, virt)
        .ok_or(AliasError::Unmapped)?
        .phys
        .as_u64()
        & !(page_4k - 1);
    let alias_virt = phys_offset
        .checked_add(frame)
        .and_then(|a| VirtAddr::new(a).ok())
        .ok_or(AliasError::AliasOutOfRange)?;
    let alias = translate(access, root, alias_virt).ok_or(AliasError::AliasUnmapped)?;
    if alias.size != PageSize::Size4K {
        return Err(AliasError::AliasPageSize(alias.size));
    }
    if alias.phys.as_u64() != frame {
        return Err(AliasError::AliasFrame);
    }
    if alias.flags.writable != writable || alias.flags.executable {
        return Err(AliasError::AliasRights {
            writable: alias.flags.writable,
            executable: alias.flags.executable,
            expected_writable: writable,
        });
    }
    Ok(())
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
    fn a_range_ending_on_a_2m_boundary_leaves_the_next_chunk_whole() {
        let kernel = [range(4 * MIB - 0x2000, 0x2000, false)];
        assert_eq!(page(4 * MIB - 0x1000, &kernel), (PageSize::Size4K, false));
        assert_eq!(page(4 * MIB, &kernel), (PageSize::Size2M, true));
        // Et symétriquement : une plage qui commence sur la frontière ne
        // découpe pas le bloc d'avant.
        let kernel = [range(4 * MIB, 0x1000, false)];
        assert_eq!(page(2 * MIB, &kernel), (PageSize::Size2M, true));
    }

    #[test]
    fn overlapping_ranges_keep_a_frame_read_only_if_any_range_is() {
        let writable_first = [
            range(8 * MIB, 0x2000, true),
            range(8 * MIB + 0x1000, 0x1000, false),
        ];
        let read_only_first = [writable_first[1], writable_first[0]];
        for kernel in [writable_first, read_only_first] {
            assert_eq!(page(8 * MIB, &kernel), (PageSize::Size4K, true));
            assert_eq!(page(8 * MIB + 0x1000, &kernel), (PageSize::Size4K, false));
        }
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
