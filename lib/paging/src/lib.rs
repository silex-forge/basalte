//! Adresses typées et construction des tables de pages x86_64 à 4 niveaux.
#![no_std]
#![forbid(unsafe_code)]

mod addr;
mod mapper;

pub use addr::{NonCanonical, PhysAddr, VirtAddr};
pub use mapper::{
    CR4_LA57, FrameAllocator, MapError, Mapper, PageFlags, PageSize, Table, TableAccess,
    uses_five_level_paging,
};

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
