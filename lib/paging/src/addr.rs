//! Adresses physiques et virtuelles typées.

/// Adresse physique.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct PhysAddr(u64);

/// Adresse virtuelle canonique (bits 48..=63 égaux au bit 47).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct VirtAddr(u64);

/// Erreur : l'adresse virtuelle n'est pas canonique.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct NonCanonical;

impl PhysAddr {
    /// Enveloppe une adresse physique.
    pub const fn new(a: u64) -> Self {
        Self(a)
    }

    /// Valeur brute.
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl VirtAddr {
    /// Enveloppe une adresse virtuelle ; refuse les adresses non canoniques.
    pub fn new(a: u64) -> Result<Self, NonCanonical> {
        // Extension de signe depuis le bit 47 : doit redonner l'adresse.
        if (((a << 16) as i64) >> 16) as u64 == a {
            Ok(Self(a))
        } else {
            Err(NonCanonical)
        }
    }

    /// Valeur brute.
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}
