extern crate std;
use std::string::ToString;

use super::*;

/// Valeurs d'un processeur Intel récent : SMEP, SMAP, UMIP, XSAVE,
/// XSAVEOPT, AVX, RDRAND, PCID, INVPCID.
fn intel() -> Cpuid {
    Cpuid {
        vendor: Vendor::Intel,
        family: 6,
        model: 0,
        leaf1_ecx: 1 << 17 | 1 << 26 | 1 << 28 | 1 << 30,
        leaf1_edx: 1 << 7 | 1 << 13,
        leaf7_ebx: 1 << 7 | 1 << 10 | 1 << 20,
        leaf7_ecx: 1 << 2,
        leaf7_edx: 0,
        leaf7_2_edx: 0,
        leafd1_eax: 1,
        ext8_ebx: 0,
        ext21_eax: 0,
        ext21_ecx: 0,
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
        leaf7_ebx: intel().leaf7_ebx | RTM,
        leaf7_edx: MD_CLEAR | SPEC_CTRL,
        ..intel()
    }
}

/// `RTM` (07H.0 `EBX` 11) : TSX présent.
const RTM: u32 = 1 << 11;

/// AMD Zen 3 (famille 0x19) à jour : IBPB et IBRS (8000_0008H `EBX` 12
/// et 14), `SSB_NO` absent, ni IBRS automatique ni `SRSO_NO` ; microcode
/// qui annonce `IBPB_BRTYPE` (8000_0021H `EAX` 28) et `VERW_CLEAR` (5).
fn amd_zen3() -> Cpuid {
    Cpuid {
        vendor: Vendor::Amd,
        family: 0x19,
        ext8_ebx: 1 << 12 | 1 << 14,
        ext21_eax: 1 << 28 | 1 << 5,
        ..intel()
    }
}

fn kpti_line(c: &Cpuid, force: Option<bool>) -> std::string::String {
    kpti(c, Features::from_cpuid(c).pcid, force).to_string()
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
    assert!(kpti(&intel_skylake(), true, None).on);
    assert!(!kpti(&amd_zen3(), true, None).on);
}

#[test]
fn the_kpti_reason_follows_the_pcid_actually_enabled() {
    // Relecture du jalon 1.5, mineur 5 : `PCID` annoncé mais `CR4.PCIDE`
    // refusé par le noyau : « no pcid ».
    assert_eq!(
        kpti(&intel_skylake(), false, None).to_string(),
        "kpti on (no pcid)"
    );
    assert_eq!(
        kpti(&intel_skylake(), true, None).to_string(),
        "kpti on (pcid)"
    );
}

#[test]
fn the_speculation_verdict_of_a_recent_intel() {
    let s = spec(&intel_recent());
    assert_eq!(
        s.to_string(),
        "v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb immune, its immune"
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
        "v2 ibrs, ibpb on, stale verw[mds taa], ret ok, bhi loop, ssb exposed, its immune"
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
        "v2 exposed, ibpb absent, stale exposed[mds taa], ret exposed, bhi loop, ssb exposed, its immune"
    );
}

#[test]
fn the_speculation_verdict_of_amd() {
    let s = spec(&amd_zen3());
    assert_eq!(
        s.to_string(),
        "v2 ibrs, ibpb on, stale verw[tsa], ret ibpb-entry, bhi immune, ssb exposed, its immune"
    );
    assert!(s.ibpb_entry() && s.ibrs_entry() && s.verw());
    // IBRS automatique (8000_0021H `EAX` bit 8), SRSO_NO (29), SSB_NO (8000_0008H `EBX` 26).
    let zen4 = Cpuid {
        ext21_eax: amd_zen3().ext21_eax | 1 << 8 | 1 << 29,
        ext8_ebx: amd_zen3().ext8_ebx | 1 << 26,
        ..amd_zen3()
    };
    let s = spec(&zen4);
    assert_eq!(
        s.to_string(),
        "v2 autoibrs, ibpb on, stale verw[tsa], ret ok, bhi immune, ssb immune, its immune"
    );
    assert!(s.auto_ibrs() && !s.ibrs_entry() && !s.ibpb_entry());
    let user_kernel_no = Cpuid {
        ext21_eax: 1 << 30,
        ..amd_zen3()
    };
    assert_eq!(spec(&user_kernel_no).ret, Ret::Ok);
}

#[test]
fn srso_takes_every_listed_family_and_needs_ibpb_brtype() {
    // Familles de Linux : AMD 0x17, 0x19, 0x1A, Hygon 0x18.
    for (vendor, family) in [
        (Vendor::Amd, 0x17),
        (Vendor::Amd, 0x19),
        (Vendor::Amd, 0x1A),
        (Vendor::Hygon, 0x18),
    ] {
        let c = Cpuid {
            vendor,
            family,
            ..amd_zen3()
        };
        assert_eq!(spec(&c).ret, Ret::IbpbEntry, "{vendor:?} {family:#x}");
    }
    for (vendor, family) in [
        (Vendor::Amd, 0x18),
        (Vendor::Hygon, 0x17),
        (Vendor::Amd, 0x15),
    ] {
        let c = Cpuid {
            vendor,
            family,
            ..amd_zen3()
        };
        assert_eq!(spec(&c).ret, Ret::Ok, "{vendor:?} {family:#x}");
    }
    // Sans `IBPB_BRTYPE`, l'IBPB n'atténue rien : exposé ; implicite sur
    // AMD 0x17 seulement.
    let old = Cpuid {
        ext21_eax: 0,
        ..amd_zen3()
    };
    assert_eq!(spec(&old).ret, Ret::Exposed);
    let zen2 = Cpuid {
        family: 0x17,
        ..old
    };
    assert_eq!(spec(&zen2).ret, Ret::IbpbEntry);
    let dhyana = Cpuid {
        vendor: Vendor::Hygon,
        family: 0x18,
        ..old
    };
    assert_eq!(spec(&dhyana).ret, Ret::Exposed);
}

#[test]
fn tsa_is_cleared_by_verw_only_with_verw_clear() {
    // Zen 3 à 5 sans les trois bits `TSA_*_NO` (8000_0021H `ECX` 1, 2, 7).
    for family in [0x19, 0x1A] {
        let c = Cpuid {
            family,
            ..amd_zen3()
        };
        assert_eq!(spec(&c).stale.cleared, STALE_TSA);
    }
    let no_ucode = Cpuid {
        ext21_eax: 1 << 28,
        ..amd_zen3()
    };
    let s = spec(&no_ucode);
    assert_eq!((s.stale.cleared, s.stale.exposed), (0, STALE_TSA));
    assert!(!s.verw());
    assert!(s.to_string().contains("stale exposed[tsa]"));
    // Les trois bits : immunisé ; deux ne suffisent pas.
    let immune = Cpuid {
        ext21_ecx: 1 << 1 | 1 << 2 | 1 << 7,
        ..amd_zen3()
    };
    assert_eq!(spec(&immune).stale, Stale::default());
    for missing in [1, 2, 7] {
        let c = Cpuid {
            ext21_ecx: (1 << 1 | 1 << 2 | 1 << 7) & !(1 << missing),
            ..amd_zen3()
        };
        assert_eq!(spec(&c).stale.cleared, STALE_TSA, "{missing}");
    }
    // Zen 2, Hygon : pas de TSA.
    for (vendor, family) in [(Vendor::Amd, 0x17), (Vendor::Hygon, 0x18)] {
        let c = Cpuid {
            vendor,
            family,
            ..amd_zen3()
        };
        assert_eq!(spec(&c).stale, Stale::default(), "{vendor:?}");
    }
}

/// `ARCH_CAPABILITIES` : `SBDR_SSDP_NO` 13, `FBSDP_NO` 14, `PSDP_NO` 15,
/// `FB_CLEAR` 17, `RFDS_NO` 27, `RFDS_CLEAR` 28, `ITS_NO` 62.
const MMIO_NO: u64 = 1 << 13 | 1 << 14 | 1 << 15;
const FB_CLEAR: u64 = 1 << 17;
const RFDS_NO: u64 = 1 << 27;
const RFDS_CLEAR: u64 = 1 << 28;
const ITS_NO: u64 = 1 << 62;

#[test]
fn mmio_stale_data_needs_a_listed_model_without_the_three_no_bits() {
    // Ice Lake X (0x6A), immunisé contre MDS et TAA : `verw` pour MMIO.
    let icx = Cpuid {
        model: 0x6A,
        ..intel_recent()
    };
    let s = spec(&icx).stale;
    assert_eq!((s.cleared, s.exposed), (0, STALE_MMIO));
    let fb_clear = Cpuid {
        arch_capabilities: icx.arch_capabilities | FB_CLEAR,
        ..icx
    };
    assert_eq!(spec(&fb_clear).stale.cleared, STALE_MMIO);
    assert!(spec(&fb_clear).verw());
    assert!(spec(&fb_clear).to_string().contains("stale verw[mmio]"));
    // `MD_CLEAR` et `L1D_FLUSH` (07H.0 `EDX` 28) valent `FB_CLEAR`.
    let l1d = Cpuid {
        leaf7_edx: icx.leaf7_edx | 1 << 28,
        ..icx
    };
    assert_eq!(spec(&l1d).stale.cleared, STALE_MMIO);
    // Les trois bits `*_NO` : immunisé ; deux ne suffisent pas.
    let immune = Cpuid {
        arch_capabilities: icx.arch_capabilities | MMIO_NO,
        ..icx
    };
    assert_eq!(spec(&immune).stale, Stale::default());
    for missing in [13, 14, 15] {
        let c = Cpuid {
            arch_capabilities: icx.arch_capabilities | (MMIO_NO & !(1 << missing)),
            ..icx
        };
        assert_eq!(spec(&c).stale.exposed, STALE_MMIO, "{missing}");
    }
    // Hors de la liste, ou hors de la famille 6 : non touché.
    for (family, model) in [(6, 0xC5), (0xF, 0x6A)] {
        let c = Cpuid {
            family,
            model,
            ..icx
        };
        assert_eq!(spec(&c).stale, Stale::default(), "{family} {model:#x}");
    }
}

#[test]
fn rfds_is_named_by_rfds_clear_or_a_listed_atom_model() {
    let gracemont = Cpuid {
        model: 0xBE,
        ..intel_recent()
    };
    assert_eq!(spec(&gracemont).stale.exposed, STALE_RFDS);
    let clear = Cpuid {
        arch_capabilities: gracemont.arch_capabilities | RFDS_CLEAR,
        ..gracemont
    };
    assert_eq!(spec(&clear).stale.cleared, STALE_RFDS);
    // Un hyperviseur l'annonce par `RFDS_CLEAR` hors de la liste.
    let guest = Cpuid {
        model: 0xC5,
        ..clear
    };
    assert_eq!(spec(&guest).stale.cleared, STALE_RFDS);
    // `RFDS_NO` l'emporte.
    let no = Cpuid {
        arch_capabilities: clear.arch_capabilities | RFDS_NO,
        ..clear
    };
    assert_eq!(spec(&no).stale, Stale::default());
}

#[test]
fn stale_families_are_named_cleared_then_exposed() {
    // Skylake (0x5E) sans `ARCH_CAPABILITIES`, `MD_CLEAR` sans
    // `L1D_FLUSH` : MDS et TAA effacées, MMIO exposée.
    let skl = Cpuid {
        model: 0x5E,
        ..intel_skylake()
    };
    assert!(
        spec(&skl)
            .to_string()
            .contains("stale verw[mds taa] exposed[mmio]")
    );
}

#[test]
fn its_is_named_without_its_no_or_bhi_ctrl() {
    // Ice Lake L (0x7E), sans `BHI_CTRL` : touché.
    let icl = Cpuid {
        model: 0x7E,
        leaf7_2_edx: 0,
        ..intel_recent()
    };
    assert!(spec(&icl).its);
    assert!(spec(&icl).to_string().ends_with("its exposed"));
    let its_no = Cpuid {
        arch_capabilities: icl.arch_capabilities | ITS_NO,
        ..icl
    };
    assert!(!spec(&its_no).its);
    // `BHI_CTRL` : aucun processeur touché ne l'a.
    let bhi_ctrl = Cpuid {
        leaf7_2_edx: 1 << 4,
        ..icl
    };
    assert!(!spec(&bhi_ctrl).its);
    // Hors de la liste : touché sous un hyperviseur (01H `ECX` 31) seulement.
    let other = Cpuid { model: 0xC5, ..icl };
    assert!(!spec(&other).its);
    let guest = Cpuid {
        leaf1_ecx: other.leaf1_ecx | 1 << 31,
        ..other
    };
    assert!(spec(&guest).its);
    // AMD : jamais.
    let amd = Cpuid {
        leaf1_ecx: 1 << 31,
        ..amd_zen3()
    };
    assert!(!spec(&amd).its);
}

#[test]
fn the_displayed_model_adds_the_extended_model_from_family_6() {
    // Ice Lake X : famille 6, modèle 0xA, modèle étendu 6.
    assert_eq!(display_model(0x0006_06A0), 0x6A);
    // Famille 0xF (étendue) : aussi.
    assert_eq!(display_model(0x00A2_0F10), 0x21);
    // Famille 5 : modèle de base seul.
    assert_eq!(display_model(0x0001_0540), 4);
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
    // Sans TSX, TAA ne touche pas ; avec `RTM` ou `TSX_CTRL_MSR` (bit 7), si.
    assert_eq!(spec(&taa).stale, Stale::default());
    let rtm = Cpuid {
        leaf7_ebx: taa.leaf7_ebx | RTM,
        ..taa
    };
    assert_eq!(spec(&rtm).stale.cleared, STALE_TAA);
    let tsx_ctrl = Cpuid {
        arch_capabilities: taa.arch_capabilities | 1 << 7,
        ..taa
    };
    assert_eq!(spec(&tsx_ctrl).stale.cleared, STALE_TAA);
}
