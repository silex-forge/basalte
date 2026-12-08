extern crate std;
use std::string::ToString;

use super::*;

/// Valeurs d'un processeur Intel récent : SMEP, SMAP, UMIP, XSAVE,
/// XSAVEOPT, AVX, RDRAND, PCID, INVPCID.
fn intel() -> Cpuid {
    Cpuid {
        vendor: Vendor::Intel,
        family: 6,
        leaf1_ecx: 1 << 17 | 1 << 26 | 1 << 28 | 1 << 30,
        leaf1_edx: 1 << 7 | 1 << 13,
        leaf7_ebx: 1 << 7 | 1 << 10 | 1 << 20,
        leaf7_ecx: 1 << 2,
        leaf7_edx: 0,
        leaf7_2_edx: 0,
        leafd1_eax: 1,
        ext8_ebx: 0,
        ext21_eax: 0,
        arch_capabilities: 0,
    }
}

#[test]
fn a_recent_processor_is_accepted_with_all_its_features() {
    let f = Features::from_cpuid(&intel());
    assert_eq!(accept(&f), Ok(()));
    assert!(f.smep && f.smap && f.umip && f.xsave && f.xsaveopt && f.avx && f.rdrand);
    assert!(f.pcid && f.invpcid);
}

#[test]
fn each_required_protection_is_refused_by_name() {
    let mut c = intel();
    c.leaf7_ebx &= !(1 << 7);
    assert_eq!(accept(&Features::from_cpuid(&c)), Err(Refusal::NoSmep));
    let mut c = intel();
    c.leaf7_ebx &= !(1 << 20);
    assert_eq!(accept(&Features::from_cpuid(&c)), Err(Refusal::NoSmap));
    let mut c = intel();
    c.leaf1_ecx &= !(1 << 26);
    assert_eq!(accept(&Features::from_cpuid(&c)), Err(Refusal::NoXsave));
    assert_eq!(Refusal::NoSmep.to_string(), "no SMEP");
    assert_eq!(Refusal::NoSmap.to_string(), "no SMAP");
    assert_eq!(Refusal::NoXsave.to_string(), "no XSAVE");
}

#[test]
fn cr4_is_built_from_scratch_with_the_wanted_bits_only() {
    let f = Features::from_cpuid(&intel());
    assert!(f.mce && f.pge);
    assert_eq!(
        cr4(&f, true),
        CR4_PAE
            | CR4_MCE
            | CR4_PGE
            | CR4_OSFXSR
            | CR4_OSXMMEXCPT
            | CR4_UMIP
            | CR4_PCIDE
            | CR4_OSXSAVE
            | CR4_SMEP
            | CR4_SMAP
    );
    // `CR3[11:0]` non nul : `PCIDE` ne peut pas être levé.
    assert_eq!(cr4(&f, false) & CR4_PCIDE, 0);
    let mut c = intel();
    c.leaf7_ecx = 0;
    c.leaf1_edx = 0;
    c.leaf1_ecx &= !(1 << 17);
    let f = Features::from_cpuid(&c);
    assert_eq!(
        cr4(&f, true) & (CR4_UMIP | CR4_MCE | CR4_PGE | CR4_PCIDE),
        0
    );
    assert_ne!(cr4(&f, true) & CR4_PAE, 0);
}

#[test]
fn cr4_never_holds_a_bit_left_to_the_user_or_to_the_firmware() {
    // Tout annoncé : `FSGSBASE`, `PCE`, `TSD`, `LA57` et les autres bits
    // non choisis restent nuls.
    let all = Cpuid {
        leaf1_ecx: u32::MAX,
        leaf1_edx: u32::MAX,
        leaf7_ebx: u32::MAX,
        leaf7_ecx: u32::MAX,
        leaf7_edx: u32::MAX,
        ..intel()
    };
    let value = cr4(&Features::from_cpuid(&all), true);
    for forbidden in [CR4_TSD, CR4_PCE, CR4_LA57, CR4_FSGSBASE] {
        assert_eq!(value & forbidden, 0, "{forbidden:#x}");
    }
    let wanted = CR4_PAE
        | CR4_MCE
        | CR4_PGE
        | CR4_OSFXSR
        | CR4_OSXMMEXCPT
        | CR4_UMIP
        | CR4_PCIDE
        | CR4_OSXSAVE
        | CR4_SMEP
        | CR4_SMAP;
    assert_eq!(value & !wanted, 0);
}

#[test]
fn smep_is_checked_before_smap_and_xsave() {
    let mut c = intel();
    c.leaf7_ebx = 0;
    c.leaf1_ecx = 0;
    assert_eq!(accept(&Features::from_cpuid(&c)), Err(Refusal::NoSmep));
}

#[test]
fn xcr0_holds_x87_sse_and_avx_only_when_announced() {
    let f = Features::from_cpuid(&intel());
    assert_eq!(xcr0(&f), XCR0_X87 | XCR0_SSE | XCR0_AVX);
    let mut c = intel();
    c.leaf1_ecx &= !(1 << 28);
    assert_eq!(xcr0(&Features::from_cpuid(&c)), XCR0_X87 | XCR0_SSE);
}

#[test]
fn xsaveopt_absent_is_seen() {
    let mut c = intel();
    c.leafd1_eax = 0;
    let f = Features::from_cpuid(&c);
    assert!(!f.xsaveopt);
    assert_eq!(accept(&f), Ok(()));
}

#[test]
fn umip_is_optional() {
    let mut c = intel();
    c.leaf7_ecx = 0;
    let f = Features::from_cpuid(&c);
    assert!(!f.umip);
    assert_eq!(accept(&f), Ok(()));
}

#[test]
fn the_xsave_area_takes_the_smallest_slab_class_that_holds_it() {
    assert_eq!(xsave_class(576), Some(1024));
    assert_eq!(xsave_class(832), Some(1024));
    assert_eq!(xsave_class(1024), Some(1024));
    assert_eq!(xsave_class(1025), Some(2048));
    assert_eq!(xsave_class(2048), Some(2048));
    assert_eq!(xsave_class(2049), None);
    // Moins que l'en-tête de la zone (512 + 64 octets) : impossible.
    assert_eq!(xsave_class(575), None);
}

#[test]
fn the_vendor_is_read_from_leaf_zero() {
    let word = |s: &[u8]| u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
    let v = |s: &[u8; 12]| Vendor::from_leaf0(word(&s[0..4]), word(&s[8..12]), word(&s[4..8]));
    assert_eq!(v(b"GenuineIntel"), Vendor::Intel);
    assert_eq!(v(b"AuthenticAMD"), Vendor::Amd);
    assert_eq!(v(b"HygonGenuine"), Vendor::Hygon);
    assert_eq!(v(b"CentaurHauls"), Vendor::Other);
}

#[test]
fn the_family_adds_the_extended_family_only_at_0xf() {
    // Zen 2 : famille de base 0xF, étendue 0x8 → 0x17.
    assert_eq!(display_family(0x0083_0F10), 0x17);
    // Intel : famille 6, l'étendue n'est pas ajoutée.
    assert_eq!(display_family(0x0FF0_0655), 6);
}

// ---- Isolation des tables et exécution spéculative (tâche 3) ----

/// 07H.0 `EDX` : `MD_CLEAR` (10), `SPEC_CTRL` (26), `ARCH_CAPABILITIES`
/// (29).
const MD_CLEAR: u32 = 1 << 10;
const SPEC_CTRL: u32 = 1 << 26;
const ARCH_CAP: u32 = 1 << 29;
/// `IA32_ARCH_CAPABILITIES` : `RDCL_NO` (0), `IBRS_ALL` (1), `SSB_NO` (4),
/// `MDS_NO` (5), `TAA_NO` (8), `BHI_NO` (20).
const RDCL_NO: u64 = 1 << 0;
const IBRS_ALL: u64 = 1 << 1;
const SSB_NO: u64 = 1 << 4;
const MDS_NO: u64 = 1 << 5;
const TAA_NO: u64 = 1 << 8;
const BHI_NO: u64 = 1 << 20;

/// Intel récent, comme l'hôte de développement : IBRS amélioré, immunisé
/// contre Meltdown et MDS, `BHI_DIS_S` (07H.2 `EDX` bit 4).
fn intel_recent() -> Cpuid {
    Cpuid {
        leaf7_edx: MD_CLEAR | SPEC_CTRL | ARCH_CAP,
        leaf7_2_edx: 1 << 4,
        arch_capabilities: RDCL_NO | IBRS_ALL | MDS_NO | TAA_NO | SSB_NO,
        ..intel()
    }
}

/// Intel d'avant 2018 (Skylake) avec microcode : IBRS, IBPB, `MD_CLEAR`,
/// sans `ARCH_CAPABILITIES`.
fn intel_skylake() -> Cpuid {
    Cpuid {
        leaf7_edx: MD_CLEAR | SPEC_CTRL,
        ..intel()
    }
}

/// AMD Zen 3 (famille 0x19) : IBPB et IBRS (8000_0008H `EBX` 12 et 14),
/// `SSB_NO` absent, ni IBRS automatique ni `SRSO_NO`.
fn amd_zen3() -> Cpuid {
    Cpuid {
        vendor: Vendor::Amd,
        family: 0x19,
        ext8_ebx: 1 << 12 | 1 << 14,
        ..intel()
    }
}

fn kpti_line(c: &Cpuid, force: Option<bool>) -> std::string::String {
    kpti(c, &Features::from_cpuid(c), force).to_string()
}

#[test]
fn kernel_tables_are_isolated_unless_the_processor_is_immune() {
    assert_eq!(kpti_line(&intel_skylake(), None), "kpti on (pcid)");
    let no_pcid = Cpuid {
        leaf1_ecx: intel().leaf1_ecx & !(1 << 17),
        ..intel_skylake()
    };
    assert_eq!(kpti_line(&no_pcid, None), "kpti on (no pcid)");
    assert_eq!(kpti_line(&intel_recent(), None), "kpti off (rdcl_no)");
    assert_eq!(kpti_line(&amd_zen3(), None), "kpti off (amd)");
    let hygon = Cpuid {
        vendor: Vendor::Hygon,
        ..amd_zen3()
    };
    assert_eq!(kpti_line(&hygon, None), "kpti off (amd)");
    // Un fabricant inconnu est isolé ; le MSR n'est cru que s'il est annoncé.
    let other = Cpuid {
        vendor: Vendor::Other,
        ..intel_skylake()
    };
    assert_eq!(kpti_line(&other, None), "kpti on (pcid)");
    let unannounced = Cpuid {
        leaf7_edx: MD_CLEAR | SPEC_CTRL,
        ..intel_recent()
    };
    assert_eq!(kpti_line(&unannounced, None), "kpti on (pcid)");
}

#[test]
fn a_test_feature_forces_the_mode_and_says_so() {
    assert_eq!(
        kpti_line(&intel_recent(), Some(true)),
        "kpti on (pcid, forced)"
    );
    assert_eq!(
        kpti_line(&intel_skylake(), Some(false)),
        "kpti off (forced)"
    );
    assert!(
        kpti(
            &intel_skylake(),
            &Features::from_cpuid(&intel_skylake()),
            None
        )
        .on
    );
    assert!(!kpti(&amd_zen3(), &Features::from_cpuid(&amd_zen3()), None).on);
}

#[test]
fn the_speculation_verdict_of_a_recent_intel() {
    let s = spec(&intel_recent());
    assert_eq!(
        s.to_string(),
        "v2 eibrs, ibpb on, mds immune, ret ok, bhi hw, ssb immune"
    );
    assert!(!s.ibrs_entry() && !s.ibpb_entry() && !s.verw() && !s.bhb_loop());
    // IBRS et BHI_DIS_S levés une fois, rien à chaque passage.
    assert_eq!(s.spec_ctrl_always(), 1 | 1 << 10);
}

#[test]
fn the_speculation_verdict_of_an_old_intel() {
    let s = spec(&intel_skylake());
    assert_eq!(
        s.to_string(),
        "v2 ibrs, ibpb on, mds verw, ret ok, bhi loop, ssb exposed"
    );
    assert!(s.ibrs_entry() && s.verw() && s.bhb_loop() && !s.ibpb_entry());
    assert_eq!((s.spec_ctrl_entry(), s.spec_ctrl_exit()), (1, 0));
    assert_eq!(s.spec_ctrl_always(), 0);
    // Sans microcode : ni IBRS ni IBPB ni MD_CLEAR.
    let bare = Cpuid {
        leaf7_edx: 0,
        ..intel_skylake()
    };
    assert_eq!(
        spec(&bare).to_string(),
        "v2 exposed, ibpb absent, mds exposed, ret exposed, bhi loop, ssb exposed"
    );
}

#[test]
fn the_speculation_verdict_of_amd() {
    let s = spec(&amd_zen3());
    assert_eq!(
        s.to_string(),
        "v2 ibrs, ibpb on, mds immune, ret ibpb-entry, bhi immune, ssb exposed"
    );
    assert!(s.ibpb_entry() && s.ibrs_entry() && !s.verw());
    // IBRS automatique (8000_0021H `EAX` bit 8), SRSO_NO (29), SSB_NO (8000_0008H `EBX` 26).
    let zen4 = Cpuid {
        ext21_eax: 1 << 8 | 1 << 29,
        ext8_ebx: amd_zen3().ext8_ebx | 1 << 26,
        ..amd_zen3()
    };
    let s = spec(&zen4);
    assert_eq!(
        s.to_string(),
        "v2 autoibrs, ibpb on, mds immune, ret ok, bhi immune, ssb immune"
    );
    assert!(s.auto_ibrs() && !s.ibrs_entry() && !s.ibpb_entry());
    // SRSO hors des familles 0x17 et 0x19 : rien.
    let zen5 = Cpuid {
        family: 0x1A,
        ..amd_zen3()
    };
    assert_eq!(spec(&zen5).ret, Ret::Ok);
    let user_kernel_no = Cpuid {
        ext21_eax: 1 << 30,
        ..amd_zen3()
    };
    assert_eq!(spec(&user_kernel_no).ret, Ret::Ok);
}

#[test]
fn bhi_is_immune_with_bhi_no_and_mds_needs_both_mds_no_and_taa_no() {
    let c = Cpuid {
        arch_capabilities: intel_recent().arch_capabilities | BHI_NO,
        ..intel_recent()
    };
    assert_eq!(spec(&c).bhi, Bhi::Immune);
    assert_eq!(spec(&c).spec_ctrl_always(), 1);
    let taa = Cpuid {
        arch_capabilities: intel_recent().arch_capabilities & !TAA_NO,
        ..intel_recent()
    };
    assert_eq!(spec(&taa).mds, Mds::Verw);
}
