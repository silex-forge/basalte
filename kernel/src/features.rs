//! Fonctionnalités du processeur (jalon 1.5) : lecture de `CPUID`,
//! verdict de `silex-cpufeat`, refus d'un processeur sans SMEP, SMAP ou
//! XSAVE, puis `CR4.SMEP`, `CR4.SMAP`, `CR4.UMIP` (s'il existe), l'état
//! étendu (`CR4.OSFXSR`, `CR4.OSXMMEXCPT`, `CR4.OSXSAVE`, `XCR0`) et le
//! gabarit XSAVE copié dans la zone de chaque nouveau fil.
//!
//! Bits de `CR0` et `CR4` : Intel SDM vol. 3A, 2.5 ; vérifiés aussi dans
//! Linux (`uapi/asm/processor-flags.h` : `CR0.MP` 1, `EM` 2, `TS` 3 ;
//! `CR4.OSFXSR` 9, `OSXMMEXCPT` 10, `UMIP` 11, `OSXSAVE` 18, `SMEP` 20,
//! `SMAP` 21).

use core::arch::asm;
use core::arch::x86_64::CpuidResult;
use core::cell::UnsafeCell;

use silex_cpufeat::{Cpuid, Features, Vendor, accept, display_family, xcr0, xsave_class};

use crate::sync::SpinLock;
use crate::{cpu, println};

const CR0_MP: u64 = 1 << 1;
const CR0_EM: u64 = 1 << 2;
const CR0_TS: u64 = 1 << 3;
const CR4_OSFXSR: u64 = 1 << 9;
const CR4_OSXMMEXCPT: u64 = 1 << 10;
const CR4_UMIP: u64 = 1 << 11;
const CR4_OSXSAVE: u64 = 1 << 18;
const CR4_SMEP: u64 = 1 << 20;
const CR4_SMAP: u64 = 1 << 21;

/// MSR `IA32_ARCH_CAPABILITIES`, présent si `CPUID.(7,0):EDX` bit 29.
const MSR_ARCH_CAPABILITIES: u32 = 0x10A;

/// Ce que le démarrage a décidé du processeur.
#[derive(Clone, Copy)]
pub struct Cpu {
    /// Taille de la zone XSAVE pour `xcr0` (`CPUID.(0DH,0):EBX`).
    pub xsave_size: u32,
    /// `CR4.UMIP` levé.
    pub umip: bool,
}

static CPU: SpinLock<Option<Cpu>> = SpinLock::new(None);

/// Ce que [`init`] a décidé ; panique avant.
pub fn get() -> Cpu {
    CPU.lock().expect("cpu: features not initialised")
}

/// Plus grande zone XSAVE acceptée (classe de slab la plus grande).
const XSAVE_MAX: usize = 2048;

/// Gabarit de la zone XSAVE d'un nouveau fil, aligné sur 64 octets
/// (exigé par `XSAVE`, SDM vol. 1, 13.4).
#[repr(C, align(64))]
struct Template(UnsafeCell<[u8; XSAVE_MAX]>);

// SAFETY: écrit une seule fois au démarrage (un cœur, interruptions
// masquées, avant tout fil), seulement lu ensuite.
unsafe impl Sync for Template {}

static TEMPLATE: Template = Template(UnsafeCell::new([0; XSAVE_MAX]));

/// Lit les feuilles de `CPUID` et `IA32_ARCH_CAPABILITIES` ; une feuille
/// au-delà de la plus haute annoncée vaut 0.
fn read_cpuid() -> Cpuid {
    let leaf0 = cpu::cpuid(0);
    let max = leaf0.eax;
    let zero = CpuidResult {
        eax: 0,
        ebx: 0,
        ecx: 0,
        edx: 0,
    };
    let leaf = |n: u32, sub: u32| {
        if n <= max {
            cpu::cpuid_sub(n, sub)
        } else {
            zero
        }
    };
    let leaf1 = leaf(1, 0);
    let leaf7 = leaf(7, 0);
    let leaf7_2_edx = if max >= 7 && leaf7.eax >= 2 {
        cpu::cpuid_sub(7, 2).edx
    } else {
        0
    };
    let max_ext = cpu::cpuid(0x8000_0000).eax;
    let ext = |n: u32| {
        if (0x8000_0000..=max_ext).contains(&n) {
            cpu::cpuid(n)
        } else {
            zero
        }
    };
    let arch_capabilities = if leaf7.edx & (1 << 29) != 0 {
        // SAFETY: MSR annoncé par `CPUID.(7,0):EDX` bit 29 (SDM vol. 2A,
        // `CPUID`), lecture sans effet de bord.
        unsafe { cpu::rdmsr(MSR_ARCH_CAPABILITIES) }
    } else {
        0
    };
    Cpuid {
        vendor: Vendor::from_leaf0(leaf0.ebx, leaf0.ecx, leaf0.edx),
        family: display_family(leaf1.eax),
        leaf1_ecx: leaf1.ecx,
        leaf7_ebx: leaf7.ebx,
        leaf7_ecx: leaf7.ecx,
        leaf7_edx: leaf7.edx,
        leaf7_2_edx,
        leafd1_eax: leaf(0xD, 1).eax,
        ext8_ebx: ext(0x8000_0008).ebx,
        ext21_eax: ext(0x8000_0021).eax,
        arch_capabilities,
    }
}

/// Décide du processeur et le règle : panique `unsupported CPU: no SMEP`
/// (`no SMAP`, `no XSAVE`) s'il manque une protection exigée ; sinon lève
/// `CR4.SMEP`, `CR4.SMAP`, `CR4.UMIP` s'il existe, active l'état étendu
/// (`XCR0`) et écrit le gabarit XSAVE. Au tout début du noyau, un cœur,
/// interruptions masquées, avant la création du premier espace
/// d'adressage.
pub fn init() {
    let cpuid = read_cpuid();
    let features = Features::from_cpuid(&cpuid);
    if let Err(refusal) = accept(&features) {
        panic!("unsupported CPU: {refusal}");
    }
    let mut cr4 = cpu::cr4() | CR4_SMEP | CR4_SMAP | CR4_OSFXSR | CR4_OSXMMEXCPT | CR4_OSXSAVE;
    if features.umip {
        cr4 |= CR4_UMIP;
    }
    // SAFETY: chaque bit est annoncé par `CPUID` (SMEP, SMAP, XSAVE exigés
    // ci-dessus, UMIP testé ; `OSFXSR`, `OSXMMEXCPT` existent sur tout
    // processeur 64 bits). Le noyau ne projette aucune page utilisateur
    // dans ses tables (SMEP, SMAP sans effet sur lui) et n'exécute
    // aucune des instructions que UMIP réserve à l'anneau 0 hors de
    // l'anneau 0.
    unsafe { cpu::write_cr4(cr4) };
    // `CR0.EM` = 0, `CR0.MP` = 1, `CR0.TS` = 0 : x87 et SSE exécutés,
    // jamais de `#NM` (pas de sauvegarde paresseuse, CVE-2018-3665).
    // SAFETY: seuls `MP`, `EM`, `TS` changent ; pagination et protection
    // intactes.
    unsafe { cpu::write_cr0((cpu::cr0() | CR0_MP) & !(CR0_EM | CR0_TS)) };
    let xcr0 = xcr0(&features);
    // SAFETY: `CR4.OSXSAVE` levé ci-dessus ; x87 et SSE existent sur tout
    // processeur à XSAVE, AVX seulement s'il est annoncé (`xcr0`).
    unsafe { cpu::write_xcr0(xcr0) };
    let xsave_size = cpu::cpuid_sub(0xD, 0).ebx;
    if xsave_class(xsave_size).is_none() {
        panic!("cpu: XSAVE area of {xsave_size} bytes, more than 2048");
    }
    let mxcsr: u32 = 0x1F80;
    let area = TEMPLATE.0.get().cast::<u8>();
    // SAFETY: `fninit` remet l'unité x87 dans son état initial ;
    // `ldmxcsr` lit 4 octets de `mxcsr` (pile) ; `xsave` écrit au plus
    // `xsave_size` (≤ 2 048) octets dans `TEMPLATE`, aligné sur 64 octets,
    // qu'aucune référence ne désigne encore (un seul cœur, avant tout
    // fil). `CR4.OSFXSR` et `CR4.OSXSAVE` sont levés. Le noyau, compilé
    // sans SSE, ne garde rien dans ces registres.
    unsafe {
        asm!(
            "fninit",
            "ldmxcsr [{mxcsr}]",
            "xsave64 [{area}]",
            mxcsr = in(reg) &raw const mxcsr,
            area = in(reg) area,
            in("eax") xcr0 as u32,
            in("edx") (xcr0 >> 32) as u32,
            options(nostack),
        );
    }
    *CPU.lock() = Some(Cpu {
        xsave_size,
        umip: features.umip,
    });
}

/// Ligne `cpu: smep smap[ umip], xsave <n> bytes`.
pub fn report() {
    let c = get();
    let umip = if c.umip { " umip" } else { "" };
    println!("cpu: smep smap{umip}, xsave {} bytes", c.xsave_size);
}
