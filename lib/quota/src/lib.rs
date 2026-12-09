//! Comptes de pages du noyau Basalte. Unité : la page de 4 Kio. Un compte a
//! une limite, des pages débitées (`used` : pages prises **et** pages
//! promises à une `Memory` pas encore touchée) et des pages réservées à ses
//! comptes enfants (`reserved`). Invariant de chaque compte :
//! `used + reserved ≤ limit`. Conception d'ensemble, 4.2 (quotas).
//!
//! L'arbre lui-même (qui est le parent de qui) est tenu par le noyau, dans
//! ses objets `Process` ; cette crate ne garde que l'arithmétique, vérifiée
//! sans dépassement.
#![no_std]
#![forbid(unsafe_code)]

pub use basalte_abi::Error;

/// Compte de pages d'un processus (ou le compte racine).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Account {
    /// Pages que le compte peut tenir, lui et ses enfants.
    pub limit: u64,
    /// Pages débitées à ce compte.
    pub used: u64,
    /// Somme des limites de ses comptes enfants vivants.
    pub reserved: u64,
}

impl Account {
    /// Compte vide de limite `limit`.
    pub const fn new(limit: u64) -> Self {
        Self {
            limit,
            used: 0,
            reserved: 0,
        }
    }

    /// Pages encore libres : ni débitées, ni réservées.
    pub const fn free(&self) -> u64 {
        self.limit - self.used - self.reserved
    }

    /// Vrai si l'invariant `used + reserved ≤ limit` tient.
    pub const fn is_consistent(&self) -> bool {
        match self.used.checked_add(self.reserved) {
            Some(total) => total <= self.limit,
            None => false,
        }
    }

    /// Débite `pages` ; `QuotaExceeded` (rien changé) au-delà de la part
    /// libre.
    pub fn charge(&mut self, pages: u64) -> Result<(), Error> {
        if pages > self.free() {
            return Err(Error::QuotaExceeded);
        }
        self.used += pages;
        Ok(())
    }

    /// Rembourse `pages` débitées. En rembourser plus que débité est une
    /// faute du noyau, jamais d'un processus : panique.
    pub fn refund(&mut self, pages: u64) {
        assert!(pages <= self.used, "quota: refund beyond the charge");
        self.used -= pages;
    }

    /// Réserve `limit` pages pour un compte enfant ; `QuotaExceeded` (rien
    /// changé) au-delà de la part libre.
    pub fn reserve_child(&mut self, limit: u64) -> Result<(), Error> {
        if limit > self.free() {
            return Err(Error::QuotaExceeded);
        }
        self.reserved += limit;
        Ok(())
    }

    /// Rend la limite `limit` d'un enfant mort. Faute du noyau au-delà de
    /// la réserve : panique.
    pub fn release_child(&mut self, limit: u64) {
        assert!(limit <= self.reserved, "quota: release beyond the reserve");
        self.reserved -= limit;
    }
}

/// Pages gardées par le noyau hors du compte racine : une par tranche de
/// 2 Mio de la projection physique (`managed_pages` pages de mémoire vive,
/// découpables en pages de 4 Kio au jalon 1.5), 16 pour l'arbre commun des
/// vues utilisateur de l'isolation des tables du noyau (1.5), et 18 par
/// processeur annoncé (pile, piles de secours, GDT et TSS, page d'entrée,
/// jalon 1.8). Saturé, jamais de dépassement.
pub const fn kernel_reserve(managed_pages: u64, cpus: u64) -> u64 {
    managed_pages
        .div_ceil(512)
        .saturating_add(16)
        .saturating_add(cpus.saturating_mul(18))
}

/// Limite du compte racine : les trames libres moins la réserve du noyau.
pub const fn root_limit(free_frames: u64, reserve: u64) -> u64 {
    free_frames.saturating_sub(reserve)
}

#[cfg(test)]
mod tests;
