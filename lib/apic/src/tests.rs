extern crate std;

use std::string::ToString;

use super::*;

#[test]
fn x2apic_msrs_are_the_xapic_offsets_divided_by_16_from_0x800() {
    // SDM vol. 3A, tableau 13-6.
    assert_eq!(x2apic_msr(reg::ID), 0x802);
    assert_eq!(x2apic_msr(reg::TPR), 0x808);
    assert_eq!(x2apic_msr(reg::EOI), 0x80B);
    assert_eq!(x2apic_msr(reg::SVR), 0x80F);
    assert_eq!(x2apic_msr(reg::LVT_TIMER), 0x832);
    assert_eq!(x2apic_msr(reg::LVT_LINT0), 0x835);
    assert_eq!(x2apic_msr(reg::INITIAL_COUNT), 0x838);
    assert_eq!(x2apic_msr(reg::CURRENT_COUNT), 0x839);
    assert_eq!(x2apic_msr(reg::DIVIDE_CONFIG), 0x83E);
}

#[test]
fn xapic_register_offsets_are_those_of_the_sdm() {
    // SDM vol. 3A, tableau 13-1.
    assert_eq!(
        [
            reg::ID,
            reg::TPR,
            reg::EOI,
            reg::SVR,
            reg::LVT_TIMER,
            reg::LVT_LINT0,
            reg::INITIAL_COUNT,
            reg::CURRENT_COUNT,
            reg::DIVIDE_CONFIG,
        ],
        [0x20, 0x80, 0xB0, 0xF0, 0x320, 0x350, 0x380, 0x390, 0x3E0]
    );
}

#[test]
fn x2apic_is_chosen_when_cpuid_offers_it_otherwise_xapic() {
    let apic = 1 << 9;
    let x2apic = 1 << 21;
    assert_eq!(choose_mode(x2apic, apic), Some(ApicMode::X2Apic));
    assert_eq!(choose_mode(0, apic), Some(ApicMode::XApic));
    assert_eq!(choose_mode(0, 0), None);
    assert_eq!(choose_mode(x2apic, 0), None);
    assert_eq!(ApicMode::X2Apic.to_string(), "x2apic");
    assert_eq!(ApicMode::XApic.to_string(), "xapic");
}

#[test]
fn the_apic_base_msr_is_decoded_and_switched_to_x2apic() {
    // SDM vol. 3A, figure 13-26 : BSP bit 8, EXTD bit 10, EN bit 11, base
    // à partir du bit 12.
    let msr = 0xfee0_0000 | (1 << 11) | (1 << 8);
    assert_eq!(apic_base_address(msr), 0xfee0_0000);
    assert!(apic_enabled(msr));
    assert!(!apic_enabled(msr & !(1 << 11)));
    assert_eq!(with_x2apic(msr), msr | (1 << 10));
    assert_eq!(apic_base_address(u64::MAX), 0x000f_ffff_ffff_f000);
}

#[test]
fn the_spurious_register_enables_the_apic_with_the_spurious_vector() {
    assert_eq!(spurious_register(0xff), 0x1ff);
}

#[test]
fn the_pending_bit_of_a_vector_is_in_its_irr_register() {
    // SDM vol. 3A, tableau 13-1 : IRR de 0x200 à 0x270, 32 vecteurs par
    // registre.
    assert_eq!(irr_bit(0), (0x200, 1));
    assert_eq!(irr_bit(32), (0x210, 1));
    assert_eq!(irr_bit(33), (0x210, 2));
    assert_eq!(irr_bit(255), (0x270, 1 << 31));
    assert_eq!(x2apic_msr(irr_bit(32).0), 0x821);
}

#[test]
fn the_pat_entry_chosen_by_pcd_and_pwt_must_be_uncacheable() {
    // SDM vol. 3A, tableaux 14-11 et 14-12 : PCD = PWT = 1 choisit PAT3,
    // UC à la mise sous tension (WB, WT, UC-, UC, WB, WT, UC-, UC).
    let reset = 0x0007_0406_0007_0406;
    assert_eq!(IA32_PAT, 0x277);
    assert_eq!(UNCACHED_PAT_INDEX, 3);
    assert_eq!(pat_entry(reset, 0), 0x06);
    assert_eq!(pat_entry(reset, 2), 0x07);
    assert_eq!(pat_entry(reset, UNCACHED_PAT_INDEX), PAT_UC);
    assert_eq!(pat_entry(reset | (0x06 << 24), UNCACHED_PAT_INDEX), 0x06);
    assert_eq!(pat_entry(u64::MAX, 7), 0x07);
}
