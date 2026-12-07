//! Contrat de démarrage entre le chargeur UEFI et le noyau.
#![no_std]
#![forbid(unsafe_code)]

/// Signature de `BootInfo` : « SILEX_BI ».
pub const BOOT_INFO_MAGIC: u64 = 0x5349_4C45_585F_4249;
/// Version du format de `BootInfo`.
pub const BOOT_INFO_VERSION: u32 = 1;
/// Adresse virtuelle de base du noyau.
pub const KERNEL_BASE: u64 = 0xFFFF_FFFF_8000_0000;
/// Début de la projection de toute la mémoire physique.
pub const PHYS_OFFSET: u64 = 0xFFFF_8000_0000_0000;
/// Sommet (exclu) de la pile du noyau.
pub const KERNEL_STACK_TOP: u64 = 0xFFFF_FFFF_C000_0000;
/// Taille de la pile du noyau en pages : 64 Kio, page de garde en dessous.
pub const KERNEL_STACK_PAGES: u64 = 16;
/// Taille d'une page.
pub const PAGE_SIZE: u64 = 4096;

/// Nature d'une région de mémoire physique.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryKind {
    /// Mémoire libre.
    Usable = 0,
    /// Réservée (firmware, MMIO...).
    Reserved = 1,
    /// Tables ACPI, récupérables après lecture.
    AcpiReclaimable = 2,
    /// Mémoire non volatile ACPI.
    AcpiNvs = 3,
    /// Tout ce que le chargeur a alloué et dont le noyau a encore besoin
    /// (tables de pages, `BootInfo`, régions).
    Loader = 4,
    /// Segments et pile du noyau.
    Kernel = 5,
}

/// Plage de pages physiques contiguës de même nature.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRegion {
    /// Adresse physique de début.
    pub start: u64,
    /// Nombre de pages de `PAGE_SIZE` octets.
    pub page_count: u64,
    pub kind: MemoryKind,
}

impl MemoryRegion {
    /// Taille en octets, saturée à `u64::MAX`.
    fn len_bytes(&self) -> u64 {
        self.page_count.saturating_mul(PAGE_SIZE)
    }

    /// Adresse physique de fin (exclue), saturée à `u64::MAX`.
    fn end(&self) -> u64 {
        self.start.saturating_add(self.len_bytes())
    }
}

/// Ordre des composantes d'un pixel du framebuffer.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb = 0,
    Bgr = 1,
}

/// Description du framebuffer graphique.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramebufferInfo {
    /// Adresse physique.
    pub addr: u64,
    pub width: u32,
    pub height: u32,
    /// Pixels par ligne.
    pub stride: u32,
    pub format: PixelFormat,
}

/// Structure transmise par le chargeur au noyau.
#[repr(C)]
pub struct BootInfo {
    pub magic: u64,
    pub version: u32,
    /// Début de la projection physique (`PHYS_OFFSET`).
    pub phys_offset: u64,
    /// Tableau de régions, à une adresse de la projection physique. Jamais
    /// déréférencé ici : le noyau construit lui-même la tranche.
    pub regions_ptr: *const MemoryRegion,
    pub regions_len: u64,
    pub framebuffer: FramebufferInfo,
    /// Adresse physique de la RSDP ; 0 = absente.
    pub rsdp: u64,
}

impl BootInfo {
    /// Vrai si la signature et la version sont celles attendues.
    pub fn is_valid(&self) -> bool {
        self.magic == BOOT_INFO_MAGIC && self.version == BOOT_INFO_VERSION
    }
}

/// Total des octets de mémoire `Usable` (saturé à `u64::MAX`).
pub fn usable_bytes(regions: &[MemoryRegion]) -> u64 {
    regions
        .iter()
        .filter(|r| r.kind == MemoryKind::Usable)
        .fold(0u64, |acc, r| acc.saturating_add(r.len_bytes()))
}

/// Normalise une carte mémoire (typiquement fournie par le firmware) :
/// supprime les entrées vides (`page_count == 0`), trie par
/// `(start, kind)`, puis fusionne les régions exactement adjacentes et de
/// même nature. Renvoie la nouvelle longueur ; le reste de la tranche est
/// sans signification.
///
/// Les régions qui se chevauchent sont laissées telles quelles, sans
/// fusion ni troncature : détecter les chevauchements est l'affaire de
/// l'appelant.
pub fn normalize(regions: &mut [MemoryRegion]) -> usize {
    // Compactage des entrées non vides.
    let mut len = 0;
    for i in 0..regions.len() {
        if regions[i].page_count != 0 {
            regions[len] = regions[i];
            len += 1;
        }
    }
    if len == 0 {
        return 0;
    }
    regions[..len].sort_unstable_by_key(|r| (r.start, r.kind as u32));
    let mut last = 0;
    for i in 1..len {
        let next = regions[i];
        let current = &mut regions[last];
        if current.kind == next.kind && current.end() == next.start {
            current.page_count = current.page_count.saturating_add(next.page_count);
        } else {
            last += 1;
            regions[last] = next;
        }
    }
    last + 1
}

/// Fin (exclue) de la région la plus haute ; 0 si la liste est vide.
pub fn highest_address(regions: &[MemoryRegion]) -> u64 {
    regions.iter().map(MemoryRegion::end).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::MemoryKind::*;
    use super::*;

    fn region(start: u64, page_count: u64, kind: MemoryKind) -> MemoryRegion {
        MemoryRegion {
            start,
            page_count,
            kind,
        }
    }

    fn info(magic: u64, version: u32) -> BootInfo {
        BootInfo {
            magic,
            version,
            phys_offset: PHYS_OFFSET,
            regions_ptr: core::ptr::null(),
            regions_len: 0,
            framebuffer: FramebufferInfo {
                addr: 0,
                width: 0,
                height: 0,
                stride: 0,
                format: PixelFormat::Rgb,
            },
            rsdp: 0,
        }
    }

    #[test]
    fn usable_bytes_counts_only_usable() {
        let r = [
            region(0, 16, Usable),
            region(0x10000, 4, Reserved),
            region(0x14000, 240, Usable),
        ];
        assert_eq!(usable_bytes(&r), 256 * 4096);
    }

    #[test]
    fn usable_bytes_saturates_instead_of_overflowing() {
        let r = [region(0, u64::MAX, Usable), region(0x1000, 1, Usable)];
        assert_eq!(usable_bytes(&r), u64::MAX);
    }

    #[test]
    fn normalize_sorts_and_merges_adjacent_same_kind() {
        let mut r = [
            region(0x3000, 1, Usable),
            region(0x0, 1, Usable),
            region(0x1000, 2, Usable),
            region(0x4000, 1, Reserved),
        ];
        let n = normalize(&mut r);
        assert_eq!(
            &r[..n],
            &[region(0x0, 4, Usable), region(0x4000, 1, Reserved)]
        );
    }

    #[test]
    fn normalize_keeps_a_gap_unmerged() {
        let mut r = [region(0x2000, 1, Usable), region(0x0, 1, Usable)];
        let n = normalize(&mut r);
        assert_eq!(
            &r[..n],
            &[region(0x0, 1, Usable), region(0x2000, 1, Usable)]
        );
    }

    #[test]
    fn normalize_keeps_adjacent_regions_of_different_kinds() {
        let mut r = [region(0x0, 1, Usable), region(0x1000, 1, Loader)];
        let n = normalize(&mut r);
        assert_eq!(
            &r[..n],
            &[region(0x0, 1, Usable), region(0x1000, 1, Loader)]
        );
    }

    #[test]
    fn normalize_of_empty_is_zero() {
        assert_eq!(normalize(&mut []), 0);
    }

    #[test]
    fn highest_address_is_end_of_last_region() {
        let r = [region(0x10000, 4, Reserved), region(0x0, 16, Usable)];
        assert_eq!(highest_address(&r), 0x10000 + 4 * 4096);
        assert_eq!(highest_address(&[]), 0);
    }

    #[test]
    fn highest_address_saturates_instead_of_overflowing() {
        let r = [region(u64::MAX - 0x1000, 4, Reserved)];
        assert_eq!(highest_address(&r), u64::MAX);
    }

    #[test]
    fn is_valid_rejects_wrong_magic_and_version() {
        assert!(info(BOOT_INFO_MAGIC, BOOT_INFO_VERSION).is_valid());
        assert!(!info(BOOT_INFO_MAGIC ^ 1, BOOT_INFO_VERSION).is_valid());
        assert!(!info(BOOT_INFO_MAGIC, BOOT_INFO_VERSION + 1).is_valid());
    }

    #[test]
    fn normalize_drops_zero_length_entries_and_merges_across_them() {
        let mut r = [
            region(0x0, 1, Usable),
            region(0x1000, 0, Reserved),
            region(0x1000, 1, Usable),
            region(0x9000, 0, Usable),
        ];
        let n = normalize(&mut r);
        assert_eq!(&r[..n], &[region(0x0, 2, Usable)]);
    }

    #[test]
    fn normalize_leaves_overlapping_regions_unmerged() {
        let mut r = [region(0x0, 4, Usable), region(0x2000, 4, Usable)];
        let n = normalize(&mut r);
        assert_eq!(
            &r[..n],
            &[region(0x0, 4, Usable), region(0x2000, 4, Usable)]
        );
    }

    #[test]
    fn normalize_orders_same_start_by_kind() {
        let mut r = [region(0x0, 1, Kernel), region(0x0, 1, Usable)];
        let n = normalize(&mut r);
        assert_eq!(&r[..n], &[region(0x0, 1, Usable), region(0x0, 1, Kernel)]);
    }

    #[test]
    fn shared_layout_is_pinned() {
        assert_eq!(core::mem::size_of::<FramebufferInfo>(), 24);
        assert_eq!(core::mem::size_of::<BootInfo>(), 72);
        assert_eq!(MemoryKind::Kernel as u32, 5);
        assert_eq!(PixelFormat::Bgr as u32, 1);
        assert_eq!(BOOT_INFO_MAGIC.to_be_bytes(), *b"SILEX_BI");
    }

    #[test]
    fn layout_is_stable() {
        assert_eq!(core::mem::size_of::<MemoryRegion>(), 24);
    }
}
