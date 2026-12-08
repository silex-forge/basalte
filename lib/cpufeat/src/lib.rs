//! Décodage de `CPUID` pour le noyau Silex, sans accès au matériel : ce que
//! le processeur offre, ce que Silex exige (SMEP, SMAP, XSAVE), l'état
//! étendu activé (`XCR0`). Le noyau lit les feuilles et les MSR ; tout
//! verdict est ici, testé sur l'hôte avec des jeux de valeurs.
//!
//! Positions des bits : Intel SDM vol. 2A, `CPUID` (feuilles 01H, 07H,
//! 0DH), vérifiées aussi dans Linux (`arch/x86/include/asm/cpufeatures.h` :
//! mot 4 = 01H `ECX`, mot 9 = 07H.0 `EBX`, mot 10 = 0DH.1 `EAX`, mot 16 =
//! 07H.0 `ECX`, mot 18 = 07H.0 `EDX`, mot 13 = 8000_0008H `EBX`, mot 20 =
//! 8000_0021H `EAX` ; `scattered.c` : `BHI_CTRL` = 07H.2 `EDX` bit 4).
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

/// Fabricant annoncé par la feuille 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Intel,
    Amd,
    Hygon,
    /// Tout autre (Centaur, Zhaoxin, inconnu).
    Other,
}

impl Vendor {
    /// Fabricant d'après `EBX`, `ECX`, `EDX` de la feuille 0 (chaîne de
    /// douze octets dans l'ordre `EBX`, `EDX`, `ECX`).
    pub fn from_leaf0(ebx: u32, ecx: u32, edx: u32) -> Self {
        let mut name = [0u8; 12];
        name[0..4].copy_from_slice(&ebx.to_le_bytes());
        name[4..8].copy_from_slice(&edx.to_le_bytes());
        name[8..12].copy_from_slice(&ecx.to_le_bytes());
        match &name {
            b"GenuineIntel" => Self::Intel,
            b"AuthenticAMD" => Self::Amd,
            b"HygonGenuine" => Self::Hygon,
            _ => Self::Other,
        }
    }
}

/// Famille affichée d'après `EAX` de la feuille 1 : famille de base (bits
/// 11:8), plus la famille étendue (bits 27:20) quand la base vaut 0xF
/// (SDM vol. 2A, `CPUID`, figure « Version Information »).
pub fn display_family(leaf1_eax: u32) -> u32 {
    let base = (leaf1_eax >> 8) & 0xF;
    if base == 0xF {
        base + ((leaf1_eax >> 20) & 0xFF)
    } else {
        base
    }
}

/// Les mots de `CPUID` (et le MSR `IA32_ARCH_CAPABILITIES`) que lit le
/// noyau ; une feuille au-delà de la plus haute annoncée vaut 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cpuid {
    pub vendor: Vendor,
    /// Famille affichée ([`display_family`]).
    pub family: u32,
    /// Feuille 01H, `ECX`.
    pub leaf1_ecx: u32,
    /// Feuille 07H sous-feuille 0, `EBX`, `ECX`, `EDX`.
    pub leaf7_ebx: u32,
    pub leaf7_ecx: u32,
    pub leaf7_edx: u32,
    /// Feuille 07H sous-feuille 2, `EDX`.
    pub leaf7_2_edx: u32,
    /// Feuille 0DH sous-feuille 1, `EAX`.
    pub leafd1_eax: u32,
    /// Feuille 8000_0008H, `EBX`.
    pub ext8_ebx: u32,
    /// Feuille 8000_0021H, `EAX`.
    pub ext21_eax: u32,
    /// MSR 0x10A, lu seulement si 07H.0 `EDX` bit 29 l'annonce (0 sinon).
    pub arch_capabilities: u64,
}

const fn bit(word: u32, n: u32) -> bool {
    word & (1 << n) != 0
}

/// Fonctionnalités du processeur que Silex emploie ou dont il décide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    pub smep: bool,
    pub smap: bool,
    pub umip: bool,
    pub xsave: bool,
    pub xsaveopt: bool,
    pub avx: bool,
    pub rdrand: bool,
    pub pcid: bool,
    pub invpcid: bool,
}

impl Features {
    pub fn from_cpuid(c: &Cpuid) -> Self {
        Self {
            smep: bit(c.leaf7_ebx, 7),
            smap: bit(c.leaf7_ebx, 20),
            umip: bit(c.leaf7_ecx, 2),
            xsave: bit(c.leaf1_ecx, 26),
            xsaveopt: bit(c.leafd1_eax, 0),
            avx: bit(c.leaf1_ecx, 28),
            rdrand: bit(c.leaf1_ecx, 30),
            pcid: bit(c.leaf1_ecx, 17),
            invpcid: bit(c.leaf7_ebx, 10),
        }
    }
}

/// Raison du refus d'un processeur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoSmep,
    NoSmap,
    NoXsave,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoSmep => "no SMEP",
            Self::NoSmap => "no SMAP",
            Self::NoXsave => "no XSAVE",
        })
    }
}

/// Processeur accepté s'il a SMEP, SMAP et XSAVE (vérifiés dans cet
/// ordre) ; UMIP est employé s'il existe, jamais exigé.
pub fn accept(f: &Features) -> Result<(), Refusal> {
    if !f.smep {
        return Err(Refusal::NoSmep);
    }
    if !f.smap {
        return Err(Refusal::NoSmap);
    }
    if !f.xsave {
        return Err(Refusal::NoXsave);
    }
    Ok(())
}

/// Composants de `XCR0` (SDM vol. 1, 13.3) : x87 (bit 0, toujours levé),
/// SSE (bit 1), AVX (bit 2).
pub const XCR0_X87: u64 = 1 << 0;
pub const XCR0_SSE: u64 = 1 << 1;
pub const XCR0_AVX: u64 = 1 << 2;

/// `XCR0` choisi : x87 et SSE, plus AVX s'il est annoncé. AVX-512 et les
/// états supérieurs ne sont jamais activés.
pub fn xcr0(f: &Features) -> u64 {
    let base = XCR0_X87 | XCR0_SSE;
    if f.avx { base | XCR0_AVX } else { base }
}

/// Classe de slab de la zone XSAVE d'un fil, d'après la taille rendue
/// par `CPUID.(0DH,0):EBX` une fois `XCR0` écrit : 1 024 ou 2 048 octets ;
/// `None` au-delà, ou en deçà de la zone ancienne et de l'en-tête (576
/// octets, SDM vol. 1, 13.4), qu'aucun processeur ne peut rendre.
pub fn xsave_class(size: u32) -> Option<u32> {
    match size {
        576..=1024 => Some(1024),
        1025..=2048 => Some(2048),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
