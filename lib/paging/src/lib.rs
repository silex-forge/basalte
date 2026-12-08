//! Adresses typées et construction des tables de pages x86_64 à 4 niveaux.
#![no_std]
#![forbid(unsafe_code)]

mod addr;
mod mapper;
mod physmap;
mod segment;

pub use addr::{NonCanonical, PhysAddr, VirtAddr};
pub use mapper::{
    CPUID_EXTENDED_FEATURES, CPUID_NX, CR4_LA57, FrameAllocator, KernelMapRefusal,
    LOWER_HALF_ENTRIES, MapError, Mapper, PageFlags, PageSize, ProtectError, Table, TableAccess,
    Translation, UnmapError, clear_lower_half, kernel_map_refusal, lower_half_is_clear,
    range_is_mapped, range_is_writable, root_from_cr3, set_page_writable, split_large_page,
    supports_no_execute, top_level_entry_present, translate, unmap, uses_five_level_paging,
    visit_leaves, visit_tables,
};
pub use physmap::{
    AliasError, KernelRange, MAX_RAM_RANGES, PhysicalMemory, PhysmapPage, PhysmapPages, RamRange,
    RamRanges, check_physmap_alias, check_physmap_aliases, check_reachable_by_kernel,
    pages_touching, physmap_page,
};
pub use segment::{
    KernelRanges, MAX_KERNEL_RANGES, MapFailure, SegmentPages, check_stack_guard, plan_segment,
};

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
