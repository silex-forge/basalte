//! APIC local, sans accès au matériel : registres (décalages xAPIC et MSR
//! x2APIC), choix du mode, valeurs à écrire, registre IRR, entrée de la PAT
//! des pages non cachables. Le noyau fait les accès.
//!
//! Références : Intel SDM vol. 3A (253668-093), 13.4.4 et figure 13-5
//! (`IA32_APIC_BASE`), tableau 13-1 (registres xAPIC), 13.12.1, figure
//! 13-26 et tableau 13-6 (x2APIC), 13.12.5 (transitions d'état), figure
//! 13-8 (LVT), 13.8.4 (IRR), 13.9 et figure 13-23 (registre du vecteur
//! parasite), 14.12.3 et 14.12.4, tableaux 14-11 et 14-12 (PAT) ; vol. 2A,
//! `CPUID` feuille 01H.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

/// Décalages des registres de l'APIC local dans sa page (mode xAPIC).
pub mod reg {
    /// Identifiant de l'APIC local.
    pub const ID: u32 = 0x20;
    /// Priorité des tâches (TPR).
    pub const TPR: u32 = 0x80;
    /// Fin d'interruption (EOI), en écriture seule.
    pub const EOI: u32 = 0xB0;
    /// Vecteur parasite et activation logicielle (SVR).
    pub const SVR: u32 = 0xF0;
    /// Entrée de la minuterie dans la table des vecteurs locaux (LVT).
    pub const LVT_TIMER: u32 = 0x320;
    /// Entrée de la broche LINT0.
    pub const LVT_LINT0: u32 = 0x350;
    /// Compte initial de la minuterie.
    pub const INITIAL_COUNT: u32 = 0x380;
    /// Compte courant de la minuterie, en lecture seule.
    pub const CURRENT_COUNT: u32 = 0x390;
    /// Diviseur de la minuterie.
    pub const DIVIDE_CONFIG: u32 = 0x3E0;
}

/// MSR du registre de décalage xAPIC `offset` en mode x2APIC :
/// `0x800 + offset / 16`.
pub const fn x2apic_msr(offset: u32) -> u32 {
    0x800 + (offset >> 4)
}

/// MSR `IA32_APIC_BASE`.
pub const IA32_APIC_BASE: u32 = 0x1B;
/// Bit 10 d'`IA32_APIC_BASE` : mode x2APIC (EXTD).
const APIC_BASE_EXTD: u64 = 1 << 10;
/// Bit 11 d'`IA32_APIC_BASE` : APIC activé (EN).
const APIC_BASE_ENABLE: u64 = 1 << 11;
/// Bits 12 à 51 d'`IA32_APIC_BASE` : adresse physique de la page des
/// registres (au plus 52 bits d'adresse physique).
const APIC_BASE_ADDRESS: u64 = 0x000F_FFFF_FFFF_F000;

/// Bit d'`ECX` de la feuille 1 de `CPUID` : x2APIC.
const CPUID_ECX_X2APIC: u32 = 1 << 21;
/// Bit d'`EDX` de la feuille 1 de `CPUID` : APIC local présent.
const CPUID_EDX_APIC: u32 = 1 << 9;

/// Mode d'accès à l'APIC local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApicMode {
    /// Registres atteints par `rdmsr`/`wrmsr`.
    X2Apic,
    /// Registres projetés en mémoire (page de 4 Kio).
    XApic,
}

impl fmt::Display for ApicMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::X2Apic => "x2apic",
            Self::XApic => "xapic",
        })
    }
}

/// Mode retenu d'après la feuille 1 de `CPUID` (`ecx`, `edx`) : x2APIC
/// s'il est offert, sinon xAPIC ; `None` sans APIC local.
pub fn choose_mode(leaf1_ecx: u32, leaf1_edx: u32) -> Option<ApicMode> {
    if leaf1_edx & CPUID_EDX_APIC == 0 {
        None
    } else if leaf1_ecx & CPUID_ECX_X2APIC != 0 {
        Some(ApicMode::X2Apic)
    } else {
        Some(ApicMode::XApic)
    }
}

/// Adresse physique de la page des registres, lue dans `IA32_APIC_BASE`.
pub fn apic_base_address(msr: u64) -> u64 {
    msr & APIC_BASE_ADDRESS
}

/// Vrai si `IA32_APIC_BASE` dit l'APIC activé (EN).
pub fn apic_enabled(msr: u64) -> bool {
    msr & APIC_BASE_ENABLE != 0
}

/// `IA32_APIC_BASE` passé en mode x2APIC : EN et EXTD à 1, le reste
/// gardé. Passer de xAPIC (EN = 1, EXTD = 0) à x2APIC est permis ; le
/// retour ne l'est pas sans désactiver l'APIC (SDM vol. 3A, 13.12.5).
pub fn with_x2apic(msr: u64) -> u64 {
    msr | APIC_BASE_ENABLE | APIC_BASE_EXTD
}

/// Bit 8 du SVR : APIC activé par le logiciel.
const SVR_ENABLE: u32 = 1 << 8;

/// Valeur du SVR : APIC activé, interruptions parasites sur `vector`.
pub fn spurious_register(vector: u8) -> u32 {
    SVR_ENABLE | u32::from(vector)
}

/// Bit 16 d'une entrée de la LVT : masquée.
pub const LVT_MASKED: u32 = 1 << 16;
/// Décalage du registre IRR qui porte le vecteur `vector` et masque de
/// son bit : 32 vecteurs par registre, de 0x200 (vecteurs 0 à 31) à 0x270
/// (224 à 255). Un bit à 1 : interruption acceptée par l'APIC, pas encore
/// servie (SDM vol. 3A, 13.8.4).
pub fn irr_bit(vector: u8) -> (u32, u32) {
    let v = u32::from(vector);
    (0x200 + 0x10 * (v / 32), 1 << (v % 32))
}

/// MSR `IA32_PAT` : huit types de mémoire, un par octet (3 bits).
pub const IA32_PAT: u32 = 0x277;
/// Entrée de la PAT que choisit une page avec `PCD = PWT = 1` (et le bit
/// PAT à 0) : PAT3 (SDM vol. 3A, tableau 14-11) ; UC après la réinitialisation
/// (tableau 14-12).
pub const UNCACHED_PAT_INDEX: u32 = 3;
/// Type de mémoire « non cachable » (UC) dans une entrée de la PAT.
pub const PAT_UC: u8 = 0x00;

/// Type de mémoire de l'entrée `index` (0 à 7) de la PAT `pat`.
pub fn pat_entry(pat: u64, index: u32) -> u8 {
    ((pat >> (8 * index)) & 0x7) as u8
}

#[cfg(test)]
mod tests;
