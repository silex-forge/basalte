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
    /// Feuille 01H, `EDX`.
    pub leaf1_edx: u32,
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
    /// Erreur machine (`#MC`) annoncée : `CPUID.01H:EDX` bit 7.
    pub mce: bool,
    /// Pages globales annoncées : `CPUID.01H:EDX` bit 13.
    pub pge: bool,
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
            mce: bit(c.leaf1_edx, 7),
            pge: bit(c.leaf1_edx, 13),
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

/// Bits de `CR4` (Intel SDM vol. 3A, 2.5 ; vérifiés dans Linux,
/// `arch/x86/include/uapi/asm/processor-flags.h`).
pub const CR4_TSD: u64 = 1 << 2;
pub const CR4_PAE: u64 = 1 << 5;
pub const CR4_MCE: u64 = 1 << 6;
pub const CR4_PGE: u64 = 1 << 7;
pub const CR4_PCE: u64 = 1 << 8;
pub const CR4_OSFXSR: u64 = 1 << 9;
pub const CR4_OSXMMEXCPT: u64 = 1 << 10;
pub const CR4_UMIP: u64 = 1 << 11;
pub const CR4_LA57: u64 = 1 << 12;
pub const CR4_FSGSBASE: u64 = 1 << 16;
pub const CR4_PCIDE: u64 = 1 << 17;
pub const CR4_OSXSAVE: u64 = 1 << 18;
pub const CR4_SMEP: u64 = 1 << 20;
pub const CR4_SMAP: u64 = 1 << 21;

/// `CR4` du noyau, construit de rien : seuls les bits choisis ici, jamais
/// ce que le micrologiciel a laissé.
///
/// - `PAE` toujours : l'effacer en mode 64 bits est un `#GP` (SDM vol. 2B,
///   `MOV` vers `CR4`) ; pagination à 4 niveaux, donc `LA57` nul (le
///   chargeur a déjà chargé des tables à 4 niveaux).
/// - `SMEP`, `SMAP` (exigés par [`accept`]), `UMIP` s'il existe ;
///   `OSFXSR`, `OSXMMEXCPT`, `OSXSAVE` (état étendu).
/// - `MCE` s'il est annoncé : une erreur machine arrive sur sa pile de
///   secours au lieu d'arrêter le processeur.
/// - `PGE` s'il est annoncé (entrées globales du noyau).
/// - `PCIDE` s'il est annoncé et `pcid_allowed` (`CR3[11:0]` nul, sinon
///   `#GP`).
///
/// Jamais `FSGSBASE` (un fil changerait sa base de `GS` depuis l'anneau
/// 3), `PCE` (`rdpmc` en anneau 3), `TSD`, `DE`, `PSE`, `VME`, `PVI`,
/// `VMXE`, `SMXE`, `PKE`, `CET`.
pub fn cr4(f: &Features, pcid_allowed: bool) -> u64 {
    let mut value = CR4_PAE | CR4_SMEP | CR4_SMAP | CR4_OSFXSR | CR4_OSXMMEXCPT | CR4_OSXSAVE;
    for (wanted, bit) in [
        (f.umip, CR4_UMIP),
        (f.mce, CR4_MCE),
        (f.pge, CR4_PGE),
        (f.pcid && pcid_allowed, CR4_PCIDE),
    ] {
        if wanted {
            value |= bit;
        }
    }
    value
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

// ---- Isolation des tables du noyau (Meltdown) ----

/// Bits de `IA32_ARCH_CAPABILITIES` (MSR 0x10A ; Linux, `msr-index.h`).
const ARCH_RDCL_NO: u64 = 1 << 0;
const ARCH_IBRS_ALL: u64 = 1 << 1;
const ARCH_SSB_NO: u64 = 1 << 4;
const ARCH_MDS_NO: u64 = 1 << 5;
const ARCH_TAA_NO: u64 = 1 << 8;
const ARCH_BHI_NO: u64 = 1 << 20;

/// `IA32_SPEC_CTRL` : `IBRS` (bit 0), `BHI_DIS_S` (bit 10).
pub const SPEC_CTRL_IBRS: u64 = 1 << 0;
pub const SPEC_CTRL_BHI_DIS_S: u64 = 1 << 10;

/// Raison du mode des tables du noyau.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KptiReason {
    /// Isolé, avec PCID.
    Pcid,
    /// Isolé, sans PCID : chaque passage vide le TLB.
    NoPcid,
    /// Immunisé : `RDCL_NO`.
    RdclNo,
    /// Immunisé : AMD ou Hygon (liste blanche de Linux, `NO_MELTDOWN`).
    Amd,
}

/// Mode des tables du noyau.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kpti {
    pub on: bool,
    pub reason: KptiReason,
    /// Imposé par une fonctionnalité de test.
    pub forced: bool,
}

impl fmt::Display for Kpti {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self.reason {
            KptiReason::Pcid => "pcid",
            KptiReason::NoPcid => "no pcid",
            KptiReason::RdclNo => "rdcl_no",
            KptiReason::Amd => "amd",
        };
        match (self.on, self.forced) {
            (true, false) => write!(f, "kpti on ({reason})"),
            (true, true) => write!(f, "kpti on ({reason}, forced)"),
            (false, false) => write!(f, "kpti off ({reason})"),
            (false, true) => f.write_str("kpti off (forced)"),
        }
    }
}

/// `IA32_ARCH_CAPABILITIES`, s'il est annoncé (07H.0 `EDX` bit 29).
fn arch_capabilities(c: &Cpuid) -> u64 {
    if bit(c.leaf7_edx, 29) {
        c.arch_capabilities
    } else {
        0
    }
}

fn amd_like(c: &Cpuid) -> bool {
    matches!(c.vendor, Vendor::Amd | Vendor::Hygon)
}

/// Mode des tables du noyau : isolé sauf processeur immunisé (`RDCL_NO`,
/// ou AMD et Hygon de toute famille) ; `force` (fonctionnalités de test)
/// l'impose.
pub fn kpti(c: &Cpuid, f: &Features, force: Option<bool>) -> Kpti {
    let immune = if arch_capabilities(c) & ARCH_RDCL_NO != 0 {
        Some(KptiReason::RdclNo)
    } else if amd_like(c) {
        Some(KptiReason::Amd)
    } else {
        None
    };
    let isolated = if f.pcid {
        KptiReason::Pcid
    } else {
        KptiReason::NoPcid
    };
    let on = force.unwrap_or(immune.is_none());
    Kpti {
        on,
        reason: if on {
            isolated
        } else {
            immune.unwrap_or(isolated)
        },
        forced: force.is_some(),
    }
}

// ---- Exécution spéculative ----

/// Protection du noyau contre l'injection de cible de branchement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum V2 {
    /// IBRS amélioré, levé une fois.
    Eibrs,
    /// IBRS automatique d'AMD (`EFER` bit 21).
    AutoIbrs,
    /// IBRS classique, levé à chaque entrée.
    Ibrs,
    Exposed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mds {
    /// `verw` avant chaque retour vers l'anneau 3.
    Verw,
    Immune,
    Exposed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ret {
    Ok,
    /// IBPB à chaque entrée depuis l'anneau 3 (SRSO d'AMD).
    IbpbEntry,
    Exposed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bhi {
    Immune,
    /// `SPEC_CTRL.BHI_DIS_S`.
    Hw,
    /// Boucle de purge à l'entrée de `syscall`.
    Loop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ssb {
    Immune,
    Exposed,
}

/// Verdict des protections spéculatives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub v2: V2,
    pub ibpb: bool,
    pub mds: Mds,
    pub ret: Ret,
    pub bhi: Bhi,
    pub ssb: Ssb,
}

impl Spec {
    /// IBRS classique : `SPEC_CTRL` écrit à chaque entrée et sortie.
    pub fn ibrs_entry(&self) -> bool {
        self.v2 == V2::Ibrs
    }
    pub fn auto_ibrs(&self) -> bool {
        self.v2 == V2::AutoIbrs
    }
    pub fn ibpb_entry(&self) -> bool {
        self.ret == Ret::IbpbEntry
    }
    pub fn verw(&self) -> bool {
        self.mds == Mds::Verw
    }
    pub fn bhb_loop(&self) -> bool {
        self.bhi == Bhi::Loop
    }
    /// `SPEC_CTRL` écrit une fois au démarrage.
    pub fn spec_ctrl_always(&self) -> u64 {
        let ibrs = if self.v2 == V2::Eibrs {
            SPEC_CTRL_IBRS
        } else {
            0
        };
        let bhi = if self.bhi == Bhi::Hw {
            SPEC_CTRL_BHI_DIS_S
        } else {
            0
        };
        ibrs | bhi
    }
    /// `SPEC_CTRL` à chaque entrée depuis l'anneau 3 (IBRS classique).
    pub fn spec_ctrl_entry(&self) -> u64 {
        self.spec_ctrl_always() | if self.ibrs_entry() { SPEC_CTRL_IBRS } else { 0 }
    }
    /// `SPEC_CTRL` à chaque sortie vers l'anneau 3.
    pub fn spec_ctrl_exit(&self) -> u64 {
        self.spec_ctrl_always()
    }
}

impl fmt::Display for Spec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v2 = match self.v2 {
            V2::Eibrs => "eibrs",
            V2::AutoIbrs => "autoibrs",
            V2::Ibrs => "ibrs",
            V2::Exposed => "exposed",
        };
        let ibpb = if self.ibpb { "on" } else { "absent" };
        let mds = match self.mds {
            Mds::Verw => "verw",
            Mds::Immune => "immune",
            Mds::Exposed => "exposed",
        };
        let ret = match self.ret {
            Ret::Ok => "ok",
            Ret::IbpbEntry => "ibpb-entry",
            Ret::Exposed => "exposed",
        };
        let bhi = match self.bhi {
            Bhi::Immune => "immune",
            Bhi::Hw => "hw",
            Bhi::Loop => "loop",
        };
        let ssb = match self.ssb {
            Ssb::Immune => "immune",
            Ssb::Exposed => "exposed",
        };
        write!(
            f,
            "v2 {v2}, ibpb {ibpb}, mds {mds}, ret {ret}, bhi {bhi}, ssb {ssb}"
        )
    }
}

/// Verdict des protections spéculatives (plan du jalon 1.5, « Exécution
/// spéculative »). Bits : 07H.0 `EDX` 10 `MD_CLEAR`, 26 `SPEC_CTRL` ;
/// 07H.2 `EDX` 4 `BHI_CTRL` ; 8000_0008H `EBX` 12 IBPB, 14 IBRS, 26
/// `SSB_NO` ; 8000_0021H `EAX` 8 IBRS automatique, 29 `SRSO_NO`, 30
/// `SRSO_USER_KERNEL_NO` (Linux, `cpufeatures.h`, `scattered.c`).
pub fn spec(c: &Cpuid) -> Spec {
    let arch = arch_capabilities(c);
    let amd = amd_like(c);
    let spec_ctrl = bit(c.leaf7_edx, 26);
    let ibrs = spec_ctrl || amd && bit(c.ext8_ebx, 14);
    let ibpb = spec_ctrl || amd && bit(c.ext8_ebx, 12);
    let v2 = if arch & ARCH_IBRS_ALL != 0 {
        V2::Eibrs
    } else if amd && bit(c.ext21_eax, 8) {
        V2::AutoIbrs
    } else if ibrs {
        V2::Ibrs
    } else {
        V2::Exposed
    };
    let mds = if amd || arch & ARCH_MDS_NO != 0 && arch & ARCH_TAA_NO != 0 {
        Mds::Immune
    } else if bit(c.leaf7_edx, 10) {
        Mds::Verw
    } else {
        Mds::Exposed
    };
    let srso =
        amd && matches!(c.family, 0x17 | 0x19) && !bit(c.ext21_eax, 29) && !bit(c.ext21_eax, 30);
    let ret = if srso {
        if ibpb { Ret::IbpbEntry } else { Ret::Exposed }
    } else if amd || v2 != V2::Exposed {
        Ret::Ok
    } else {
        Ret::Exposed
    };
    let bhi = if amd || arch & ARCH_BHI_NO != 0 {
        Bhi::Immune
    } else if bit(c.leaf7_2_edx, 4) {
        Bhi::Hw
    } else {
        Bhi::Loop
    };
    let ssb = if arch & ARCH_SSB_NO != 0 || amd && bit(c.ext8_ebx, 26) {
        Ssb::Immune
    } else {
        Ssb::Exposed
    };
    Spec {
        v2,
        ibpb,
        mds,
        ret,
        bhi,
        ssb,
    }
}

#[cfg(test)]
mod tests;
