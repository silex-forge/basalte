//! Adresses typées et construction des tables de pages x86_64 à 4 niveaux.
#![no_std]
#![forbid(unsafe_code)]

mod addr;
mod mapper;

pub use addr::{NonCanonical, PhysAddr, VirtAddr};
pub use mapper::{FrameAllocator, MapError, Mapper, PageFlags, PageSize, Table, TableAccess};

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
