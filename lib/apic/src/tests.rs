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

#[test]
fn the_timer_lvt_is_periodic_on_its_vector_and_can_be_masked() {
    // SDM vol. 3A, figure 13-8 : mode de la minuterie bits 17-18 (01 :
    // périodique, 00 : une fois), masque bit 16.
    assert_eq!(lvt_timer_periodic(32), 32 | (1 << 17));
    assert_eq!(lvt_timer_one_shot_masked(32), 32 | (1 << 16));
    // Diviser par 16 : bits 0, 1 et 3 à 011 (figure 13-10).
    assert_eq!(DIVIDE_BY_16, 0b0011);
}

fn reading(tsc_before: u64, count: u32, tsc_after: u64) -> Reading {
    Reading {
        tsc_before,
        count,
        tsc_after,
    }
}

#[test]
fn the_timer_frequency_is_counts_per_tsc_cycle_times_the_tsc_frequency() {
    // TSC à 2 GHz ; 10 ms = 20 000 000 cycles ; 625 000 décomptes en
    // 10 ms → 62,5 MHz (bus de 1 GHz divisé par 16).
    let sample = CalibrationSample {
        start: reading(1000, 4_000_000_000, 1000),
        end: reading(20_001_000, 4_000_000_000 - 625_000, 20_001_000),
    };
    assert_eq!(timer_hz(&[sample], 2_000_000_000), Some(62_500_000));
}

#[test]
fn the_most_precise_sample_is_kept() {
    // Le premier a une incertitude de 2 000 000 cycles (une préemption
    // entre deux lectures) ; le second, de 40.
    let blurred = CalibrationSample {
        start: reading(0, 4_000_000_000, 2_000_000),
        end: reading(20_000_000, 4_000_000_000 - 700_000, 20_000_000),
    };
    let sharp = CalibrationSample {
        start: reading(100_000_000, 4_000_000_000, 100_000_020),
        end: reading(120_000_000, 4_000_000_000 - 625_000, 120_000_020),
    };
    assert_eq!(timer_hz(&[blurred, sharp], 2_000_000_000), Some(62_500_000));
    assert_eq!(timer_hz(&[sharp, blurred], 2_000_000_000), Some(62_500_000));
}

#[test]
fn an_impossible_sample_gives_no_frequency() {
    let backwards = CalibrationSample {
        start: reading(1000, 100, 1000),
        end: reading(2000, 200, 2000),
    };
    let still = CalibrationSample {
        start: reading(1000, 100, 1000),
        end: reading(1000, 50, 1000),
    };
    assert_eq!(timer_hz(&[backwards], 2_000_000_000), None);
    assert_eq!(timer_hz(&[still], 2_000_000_000), None);
    assert_eq!(timer_hz(&[], 2_000_000_000), None);
}

#[test]
fn the_initial_count_gives_the_tick_rate() {
    assert_eq!(initial_count(62_500_000, 100), Some(625_000));
    // Arrondi au plus proche.
    assert_eq!(initial_count(1_000_051, 100), Some(10_001));
    assert_eq!(initial_count(1_000_049, 100), Some(10_000));
    assert_eq!(initial_count(10, 100), None);
    assert_eq!(initial_count(u64::MAX, 100), None);
    assert_eq!(initial_count(1_000, 0), None);
}

#[test]
fn calibration_takes_four_samples_of_5_ms() {
    assert_eq!(CALIBRATION_SAMPLES, 4);
    assert_eq!(CALIBRATION_US, 5_000);
}

#[test]
fn ten_ticks_must_take_between_80_and_150_ms_of_tsc() {
    let hz = 2_000_000_000;
    let ms = |m: u64| m * hz / 1000;
    assert_eq!(judge_ticks(ms(100), hz), TickVerdict::Ok(100));
    assert_eq!(judge_ticks(ms(80), hz), TickVerdict::Ok(80));
    assert_eq!(judge_ticks(ms(150), hz), TickVerdict::Ok(150));
    assert_eq!(judge_ticks(ms(79), hz), TickVerdict::TooFast(79));
    assert_eq!(judge_ticks(ms(151), hz), TickVerdict::TooSlow(151));
    assert_eq!(judge_ticks(0, hz), TickVerdict::TooFast(0));
    assert_eq!(judge_ticks(u64::MAX, 1), TickVerdict::TooSlow(u64::MAX));
    assert_eq!(judge_ticks(1000, 0), TickVerdict::TooSlow(u64::MAX));
}

/// Minuterie simulée : horloge du TSC à 1 GHz, période réelle du
/// battement, et pour chaque fenêtre une pause de la machine virtuelle
/// juste après l'écriture du compte initial et un décalage du dernier
/// battement (positif : battements perdus ; négatif : battement en retard
/// de la fenêtre précédente compté dans celle-ci).
struct FakeTimer {
    clock: u64,
    period_ms: u64,
    windows: std::vec::Vec<(u64, i64)>,
    started_at: u64,
    used: usize,
}

const FAKE_HZ: u64 = 1_000_000_000;
const MS: u64 = FAKE_HZ / 1000;

impl FakeTimer {
    fn new(period_ms: u64, windows: &[(u64, i64)]) -> Self {
        Self {
            clock: 1_000 * MS,
            period_ms,
            windows: windows.to_vec(),
            started_at: 0,
            used: 0,
        }
    }

    fn window(&self) -> (u64, i64) {
        self.windows.get(self.used).copied().unwrap_or((0, 0))
    }
}

impl TickTimer for FakeTimer {
    fn prepare(&mut self) {
        self.clock += MS;
    }

    fn rdtsc(&mut self) -> u64 {
        self.clock
    }

    fn start(&mut self, _count: u32) {
        self.started_at = self.clock;
        // La machine virtuelle perd le processeur juste après l'écriture.
        self.clock += self.window().0 * MS;
    }

    fn last_tick_tsc(&mut self) -> u64 {
        let (_, shift) = self.window();
        let last = self.started_at + CHECKED_TICKS * self.period_ms * MS;
        let last = last.saturating_add_signed(shift * MS as i64);
        self.clock = self.clock.max(last);
        self.used += 1;
        last
    }
}

#[test]
fn a_pause_right_after_arming_cannot_shorten_the_window() {
    // TSC lu avant l'écriture du compte initial : 30 ms de pause après
    // l'écriture allongent la mesure au lieu de la raccourcir à 70 ms.
    let mut timer = FakeTimer::new(10, &[(30, 0)]);
    assert_eq!(check_ticks(&mut timer, 1, FAKE_HZ), TickVerdict::Ok(100));
    assert_eq!(timer.used, 1);
}

#[test]
fn one_window_out_of_range_is_measured_again_in_either_direction() {
    // Battements perdus (pause de l'hôte) : trop lente, mesurée de nouveau.
    let mut timer = FakeTimer::new(10, &[(0, 200), (0, 0)]);
    assert_eq!(check_ticks(&mut timer, 1, FAKE_HZ), TickVerdict::Ok(100));
    assert_eq!(timer.used, 2);
    // Battement en retard de la fenêtre précédente : trop rapide, mesurée
    // de nouveau.
    let mut timer = FakeTimer::new(10, &[(0, -25), (0, 0)]);
    assert_eq!(check_ticks(&mut timer, 1, FAKE_HZ), TickVerdict::Ok(100));
    assert_eq!(timer.used, 2);
}

#[test]
fn a_wrong_timer_fails_on_its_shortest_window_after_every_attempt() {
    // 200 Hz : toutes les fenêtres à 50 ms, même allongées par l'hôte.
    let mut timer = FakeTimer::new(5, &[(0, 0), (0, 20), (0, 0), (40, 0), (0, 0)]);
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::TooFast(50)
    );
    assert_eq!(timer.used, TICK_CHECK_ATTEMPTS as usize);
    // 50 Hz : toutes à 200 ms ou plus.
    let mut timer = FakeTimer::new(20, &[(0, 100), (0, 0), (0, 50)]);
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::TooSlow(200)
    );
    assert_eq!(timer.used, TICK_CHECK_ATTEMPTS as usize);
    // Le verdict suit la plus courte fenêtre, quelle que soit sa place.
    let mut timer = FakeTimer::new(20, &[(0, 0), (0, 0), (0, -140)]);
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::TooFast(60)
    );
}
