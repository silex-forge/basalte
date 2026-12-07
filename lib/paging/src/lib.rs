//! Adresses typées et construction des tables de pages x86_64 à 4 niveaux.
#![no_std]
#![forbid(unsafe_code)]

mod addr;
mod mapper;
mod physmap;

pub use addr::{NonCanonical, PhysAddr, VirtAddr};
pub use mapper::{
    CR4_LA57, FrameAllocator, LOWER_HALF_ENTRIES, MapError, Mapper, PageFlags, PageSize, Table,
    TableAccess, clear_lower_half, lower_half_is_clear, root_from_cr3, uses_five_level_paging,
    visit_tables,
};
pub use physmap::{KernelRange, PhysmapPage, physmap_page};

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
