//! Fonctionnalités du processeur (jalon 1.5) : lecture de `CPUID`,
//! verdict de `basalte-cpufeat`, refus d'un processeur sans SMEP, SMAP ou
//! XSAVE, puis `CR4.SMEP`, `CR4.SMAP`, `CR4.UMIP` (s'il existe), l'état
//! étendu (`CR4.OSFXSR`, `CR4.OSXMMEXCPT`, `CR4.OSXSAVE`, `XCR0`) et le
//! gabarit XSAVE copié dans la zone de chaque nouveau fil.
//!
//! Bits de `CR0` : Intel SDM vol. 3A, 2.5 ; vérifiés aussi dans Linux
//! (`uapi/asm/processor-flags.h` : `CR0.MP` 1, `EM` 2, `TS` 3). `CR4` est
//! construit de rien par `basalte_cpufeat::cr4`, puis relu.
//!
//! Mode des tables du noyau (isolées ou non) et protections spéculatives :
//! verdict de `basalte-cpufeat` (`kpti`, `spec`), appliqué ici pour ce qui
//! se règle une fois (`CR4.PCIDE`, `SPEC_CTRL` permanent, IBRS automatique
//! d'AMD), par `entry` pour ce qui se fait à chaque passage.

use core::arch::asm;
use core::arch::x86_64::CpuidResult;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use basalte_cpufeat::{
    CR4_PCIDE, Cpuid, Features, Kpti, Spec, Vendor, accept, display_family, display_model, kpti,
    spec, xcr0, xsave_class,
};

use crate::sync::SpinLock;
use crate::{cpu, println};

const CR0_MP: u64 = 1 << 1;
const CR0_EM: u64 = 1 << 2;
const CR0_TS: u64 = 1 << 3;
const CR0_NE: u64 = 1 << 5;
const CR0_WP: u64 = 1 << 16;
/// `EFER.NXE` : `CR0.WP` pour l'écriture, lui pour l'exécution.
const EFER_NXE: u64 = 1 << 11;
/// `EFER.AUTOIBRS` (bit 21, AMD ; Linux, `msr-index.h`).
const EFER_AUTOIBRS: u64 = 1 << 21;
const MSR_EFER: u32 = 0xC000_0080;
/// `IA32_SPEC_CTRL`.
const MSR_SPEC_CTRL: u32 = 0x48;

/// Mode imposé par une fonctionnalité de test.
const FORCED: Option<bool> = if cfg!(feature = "test-kpti-on") {
    Some(true)
} else if cfg!(feature = "test-kpti-off") {
    Some(false)
} else {
    None
};

/// Marque d'un noyau de test (`xtask`, `TEST_BUILD_MARKER`) : `dist` refuse
/// tout binaire qui la porte. Chaque fonctionnalité de test (`selftest-*`,
/// `bench`, `test-kpti-*`, `debug-syscalls`) implique `test-build`.
#[cfg(feature = "test-build")]
#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: test build";

#[cfg(all(feature = "test-kpti-on", feature = "test-kpti-off"))]
compile_error!("test-kpti-on et test-kpti-off s'excluent");

/// Tables du noyau isolées, PCID actif, `INVPCID` présent : lus sans
/// verrou par les chemins chauds.
static KPTI: AtomicBool = AtomicBool::new(false);
static PCID: AtomicBool = AtomicBool::new(false);
static INVPCID: AtomicBool = AtomicBool::new(false);

/// Tables du noyau isolées (décidé par [`init`]).
pub fn kpti_on() -> bool {
    KPTI.load(Ordering::Relaxed)
}

/// `CR4.PCIDE` levé.
pub fn pcid_on() -> bool {
    PCID.load(Ordering::Relaxed)
}

/// `INVPCID` présent.
pub fn invpcid() -> bool {
    INVPCID.load(Ordering::Relaxed)
}

/// MSR `IA32_ARCH_CAPABILITIES`, présent si `CPUID.(7,0):EDX` bit 29.
const MSR_ARCH_CAPABILITIES: u32 = 0x10A;

/// Ce que le démarrage a décidé du processeur.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cpu {
    pub xcr0: u64,
    pub stibp: bool,
    pub l1tf: bool,
    /// Taille de la zone XSAVE pour `xcr0` (`CPUID.(0DH,0):EBX`).
    pub xsave_size: u32,
    /// `CR4.UMIP` levé.
    pub umip: bool,
    /// `RDRAND` annoncé (`CPUID.01H:ECX` bit 30).
    pub rdrand: bool,
    /// `RDSEED` annoncé (`CPUID.(7,0):EBX` bit 18).
    pub rdseed: bool,
    /// `XSAVEOPT` annoncé (`CPUID.(0DH,1):EAX` bit 0).
    pub xsaveopt: bool,
    /// Mode des tables du noyau.
    pub kpti: Kpti,
    /// Protections spéculatives.
    pub spec: Spec,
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
        model: display_model(leaf1.eax),
        leaf1_ecx: leaf1.ecx,
        leaf1_edx: leaf1.edx,
        leaf7_ebx: leaf7.ebx,
        leaf7_ecx: leaf7.ecx,
        leaf7_edx: leaf7.edx,
        leaf7_2_edx,
        leafd1_eax: leaf(0xD, 1).eax,
        ext8_ebx: ext(0x8000_0008).ebx,
        ext21_eax: ext(0x8000_0021).eax,
        ext21_ecx: ext(0x8000_0021).ecx,
        arch_capabilities,
    }
}

/// Décide du processeur et le règle : panique `unsupported CPU: no SMEP`
/// (`no SMAP`, `no XSAVE`) s'il manque une protection exigée ; sinon lève
/// `CR4.SMEP`, `CR4.SMAP`, `CR4.UMIP` s'il existe, active l'état étendu
/// (`XCR0`) et écrit le gabarit XSAVE. Au tout début du noyau, un cœur,
/// interruptions masquées, avant la création du premier espace
/// d'adressage.
pub fn init(slot: usize) {
    let cpuid = read_cpuid();
    let features = Features::from_cpuid(&cpuid);
    if let Err(refusal) = accept(&features) {
        panic!("unsupported CPU: {refusal}");
    }
    // `CR4` construit de rien (`basalte_cpufeat::cr4`) : rien de ce que le
    // micrologiciel a laissé ne survit (`FSGSBASE`, `PCE`, `TSD`…).
    // `CR4.PCIDE` ne se lève qu'avec `CR3[11:0]` nul (sinon `#GP`, SDM
    // vol. 2B, `MOV` vers `CR4`).
    let cr4 = basalte_cpufeat::cr4(&features, cpu::cr3() & 0xFFF == 0);
    // SAFETY: chaque bit est annoncé par `CPUID` (SMEP, SMAP, XSAVE exigés
    // ci-dessus, les autres testés par `cr4` ; `PAE`, `OSFXSR`,
    // `OSXMMEXCPT` existent sur tout processeur 64 bits). `PAE` reste levé
    // (mode 64 bits). Le noyau ne projette aucune page utilisateur dans ses
    // tables (SMEP, SMAP sans effet sur lui), n'exécute aucune des
    // instructions que UMIP réserve à l'anneau 0 hors de l'anneau 0, et
    // n'emploie ni `rdfsbase` ni `wrgsbase` (`FSGSBASE` baissé s'il était
    // levé).
    unsafe { cpu::write_cr4(cr4) };
    if cpu::cr4() != cr4 {
        panic!("cpu: CR4 is {:#x}, expected {cr4:#x}", cpu::cr4());
    }
    let kpti = kpti(&cpuid, cr4 & CR4_PCIDE != 0, FORCED);
    let spec = spec(&cpuid);
    if slot == 0 {
        KPTI.store(kpti.on, Ordering::Relaxed);
        PCID.store(cr4 & CR4_PCIDE != 0, Ordering::Relaxed);
        INVPCID.store(features.invpcid, Ordering::Relaxed);
    }
    if spec.spec_ctrl_always() != 0 {
        // SAFETY: `SPEC_CTRL` existe (IBRS amélioré ou `BHI_CTRL` annoncés,
        // `basalte-cpufeat`) ; ses bits ne changent que la spéculation.
        unsafe { cpu::wrmsr(MSR_SPEC_CTRL, spec.spec_ctrl_always()) };
    }
    if spec.auto_ibrs() {
        // SAFETY: IBRS automatique annoncé (`CPUID 8000_0021H:EAX` bit 8) ;
        // `EFER.AUTOIBRS` ne change que la spéculation.
        unsafe { cpu::wrmsr(MSR_EFER, cpu::rdmsr(MSR_EFER) | EFER_AUTOIBRS) };
    }
    // `CR0.EM` = 0, `CR0.MP` = 1, `CR0.TS` = 0 : x87 et SSE exécutés,
    // jamais de `#NM` (pas de sauvegarde paresseuse, CVE-2018-3665).
    // `CR0.WP` = 1 et `CR0.NE` = 1 quoi qu'ait laissé le chargeur (0.36.0,
    // constat A-3 de l'audit) : les pages scellées, la GDT et les
    // paramètres d'entrée le sont aussi pour le noyau.
    // SAFETY: seuls `MP`, `EM`, `TS`, `NE`, `WP` changent ; pagination
    // intacte, et le noyau n'écrit jamais dans ses pages en lecture seule.
    unsafe { cpu::write_cr0((cpu::cr0() | CR0_MP | CR0_NE | CR0_WP) & !(CR0_EM | CR0_TS)) };
    // SAFETY: `EFER` existe sur tout processeur 64 bits.
    let efer = unsafe { cpu::rdmsr(MSR_EFER) };
    // Baissé pour de bon, il ferait fauter la première page à bit `NX` avant
    // cette ligne : l'essai ne baisse que la valeur lue.
    let efer = efer & !(u64::from(cfg!(feature = "selftest-no-nxe")) * EFER_NXE);
    if efer & EFER_NXE == 0 {
        panic!("cpu: EFER.NXE is off, no page is non-executable");
    }
    let xcr0 = xcr0(&features);
    // SAFETY: `CR4.OSXSAVE` levé ci-dessus ; x87 et SSE existent sur tout
    // processeur à XSAVE, AVX seulement s'il est annoncé (`xcr0`).
    unsafe { cpu::write_xcr0(xcr0) };
    let xsave_size = cpu::cpuid_sub(0xD, 0).ebx;
    if xsave_class(xsave_size).is_none() {
        panic!("cpu: XSAVE area of {xsave_size} bytes, more than 2048");
    }
    let actual = Cpu {
        xcr0,
        stibp: cpuid.leaf7_edx & (1 << 27) != 0
            || matches!(cpuid.vendor, Vendor::Amd | Vendor::Hygon)
                && cpuid.ext8_ebx & (1 << 15) != 0,
        l1tf: cpuid.vendor == Vendor::Intel && cpuid.arch_capabilities & 1 == 0,
        xsave_size,
        umip: features.umip,
        rdrand: features.rdrand,
        rdseed: features.rdseed,
        xsaveopt: features.xsaveopt,
        kpti,
        spec,
    };
    if slot != 0 {
        if actual != get() || pcid_on() != (cr4 & CR4_PCIDE != 0) || invpcid() != features.invpcid {
            panic!("smp: cpu {slot} differs in speculation features");
        }
        apply_stibp();
        return;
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
    *CPU.lock() = Some(actual);
}

/// STIBP doit rester levé aussi en anneau 3, y compris si IBRS
/// classique change à chaque entrée et sortie.
pub fn apply_stibp() {
    if crate::smp::stibp() != 0 {
        let c = get();
        assert!(c.stibp);
        // SAFETY: STIBP annoncé, autres bits issus du même verdict.
        unsafe {
            cpu::wrmsr(
                MSR_SPEC_CTRL,
                c.spec.spec_ctrl_always() | crate::smp::stibp(),
            )
        };
    }
}

/// Gabarit de la zone XSAVE d'un nouveau fil (`Cpu::xsave_size` octets
/// utiles), écrit par [`init`].
pub fn xsave_template() -> *const u8 {
    TEMPLATE.0.get().cast::<u8>()
}

/// Lignes `cpu: smep smap[ umip], xsave <n> bytes`, `cpu: kpti …`,
/// `spec: …` et, tables isolées, `kpti: user view holds …`.
pub fn report() {
    let c = get();
    let umip = if c.umip { " umip" } else { "" };
    println!("cpu: smep smap{umip}, xsave {} bytes", c.xsave_size);
    println!("cpu: {}", c.kpti);
    println!("spec: {}, stibp {}", c.spec, crate::smp::stibp_status());
    if c.kpti.on {
        println!(
            "kpti: user view holds {} kernel pages, all in the entry area",
            crate::entry::user_view_pages()
        );
    }
}
