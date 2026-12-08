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
