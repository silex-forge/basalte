extern crate std;

use std::string::ToString;

use super::*;

#[test]
fn x2apic_msrs_are_the_xapic_offsets_divided_by_16_from_0x800() {
    // SDM vol. 3A, tableau 13-6.
    let msrs = [
        (reg::ID, 0x802),
        (reg::VERSION, 0x803),
        (reg::TPR, 0x808),
        (reg::EOI, 0x80B),
        (reg::SVR, 0x80F),
        (reg::LVT_CMCI, 0x82F),
        (reg::ICR, 0x830),
        (reg::LVT_TIMER, 0x832),
        (reg::LVT_THERMAL, 0x833),
        (reg::LVT_PERFORMANCE, 0x834),
        (reg::LVT_LINT0, 0x835),
        (reg::LVT_LINT1, 0x836),
        (reg::LVT_ERROR, 0x837),
        (reg::INITIAL_COUNT, 0x838),
        (reg::CURRENT_COUNT, 0x839),
        (reg::DIVIDE_CONFIG, 0x83E),
    ];
    for (register, msr) in msrs {
        assert_eq!(register.msr(), msr, "{:#x}", register.offset());
    }
}

#[test]
fn xapic_register_offsets_are_those_of_the_sdm() {
    // SDM vol. 3A, tableau 13-1.
    assert_eq!(
        [
            reg::ID,
            reg::VERSION,
            reg::TPR,
            reg::EOI,
            reg::SVR,
            reg::LVT_CMCI,
            reg::ICR,
            reg::LVT_TIMER,
            reg::LVT_THERMAL,
            reg::LVT_PERFORMANCE,
            reg::LVT_LINT0,
            reg::LVT_LINT1,
            reg::LVT_ERROR,
            reg::INITIAL_COUNT,
            reg::CURRENT_COUNT,
            reg::DIVIDE_CONFIG,
        ]
        .map(Register::offset),
        [
            0x20, 0x30, 0x80, 0xB0, 0xF0, 0x2F0, 0x300, 0x320, 0x330, 0x340, 0x350, 0x360, 0x370,
            0x380, 0x390, 0x3E0
        ]
    );
}

#[test]
fn every_register_is_an_aligned_offset_inside_the_page() {
    // Un `Register` ne se construit qu'ici : chacun est un décalage de la
    // page de 4 Kio aligné sur 16, et son MSR est dans 0x800..0x8FF.
    let mut all = std::vec::Vec::from(reg::ALL);
    for v in 0..=255u8 {
        all.push(irr_bit(v).0);
        all.push(isr_bit(v).0);
    }
    for register in all {
        let offset = register.offset();
        assert!(offset < 0x400 && offset % 16 == 0, "{offset:#x}");
        assert!((0x800..0x840).contains(&register.msr()), "{offset:#x}");
    }
}

#[test]
fn the_lvt_entries_to_mask_follow_the_max_lvt_entry_of_the_version_register() {
    // SDM vol. 3A, 13.4.8 et figure 13-7 : bits 16 à 23, nombre d'entrées
    // moins 1 ; 4 entrées (Pentium), 5 (P6 : compteurs de performance), 6
    // (Pentium 4 : capteur thermique), 7 (Nehalem et suivants : CMCI).
    let base = [
        reg::LVT_TIMER,
        reg::LVT_LINT0,
        reg::LVT_LINT1,
        reg::LVT_ERROR,
    ];
    let version = |max: u32| (max << 16) | 0x15;
    assert_eq!(lvt_entries(version(3)), base);
    assert_eq!(lvt_entries(version(4))[4..], [reg::LVT_PERFORMANCE]);
    assert_eq!(
        lvt_entries(version(5))[4..],
        [reg::LVT_PERFORMANCE, reg::LVT_THERMAL]
    );
    assert_eq!(
        lvt_entries(version(6))[4..],
        [reg::LVT_PERFORMANCE, reg::LVT_THERMAL, reg::LVT_CMCI]
    );
    // Au-delà, rien qui ne soit pas connu ; en deçà, les quatre entrées
    // architecturales.
    assert_eq!(lvt_entries(version(0xFF)).len(), 7);
    assert_eq!(lvt_entries(version(0)), base);
    assert_eq!(lvt_entries(u32::MAX).len(), 7);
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
fn the_pending_and_in_service_bits_of_a_vector_are_in_their_registers() {
    // SDM vol. 3A, tableau 13-1 : ISR de 0x100 à 0x170, IRR de 0x200 à
    // 0x270, 32 vecteurs par registre.
    let irr = |v| {
        let (register, bit) = irr_bit(v);
        (register.offset(), bit)
    };
    let isr = |v| {
        let (register, bit) = isr_bit(v);
        (register.offset(), bit)
    };
    assert_eq!(irr(0), (0x200, 1));
    assert_eq!(irr(32), (0x210, 1));
    assert_eq!(irr(33), (0x210, 2));
    assert_eq!(irr(255), (0x270, 1 << 31));
    assert_eq!(irr_bit(32).0.msr(), 0x821);
    assert_eq!(isr(17), (0x100, 1 << 17));
    assert_eq!(isr(32), (0x110, 1));
    assert_eq!(isr(255), (0x170, 1 << 31));
    assert_eq!(isr_bit(32).0.msr(), 0x811);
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
fn a_calibration_window_never_runs_the_count_out() {
    // Le compte repart de u32::MAX à chaque échantillon. Toute horloge dont
    // le compte de 100 Hz tient sur 32 bits (la plus rapide que le noyau
    // accepte) décompte moins que cela pendant une fenêtre.
    let fastest = u64::from(u32::MAX) * TICK_HZ;
    assert!(initial_count(fastest, TICK_HZ).is_some());
    assert!(initial_count(fastest + TICK_HZ, TICK_HZ).is_none());
    let counted = u128::from(fastest) * u128::from(CALIBRATION_US) / 1_000_000;
    assert!(counted < u128::from(u32::MAX), "{counted}");
    // Horloge lente et coût au démarrage : assertions à la compilation, à
    // côté des constantes.
}

/// Contrôle court (constat de la clôture du jalon 1.5 : 100 ms d'autotest
/// sur 144 ms de démarrage) : dix battements à `CHECK_HZ`, une période de
/// 1 ms, soit 10 ms attendues, entre 8 et 15 ms (mêmes tolérances
/// relatives qu'avant, 20 % et 50 %).
#[test]
fn ten_check_ticks_must_take_between_8_and_15_ms_of_tsc() {
    assert_eq!(CHECK_HZ, 1000);
    assert_eq!(CHECKED_TICKS * 1_000_000 / CHECK_HZ, 10_000);
    let hz = 2_000_000_000;
    let us = |u: u64| u * hz / 1_000_000;
    assert_eq!(judge_ticks(us(10_000), hz), TickVerdict::Ok(10_000));
    assert_eq!(judge_ticks(us(8_000), hz), TickVerdict::Ok(8_000));
    assert_eq!(judge_ticks(us(15_000), hz), TickVerdict::Ok(15_000));
    assert_eq!(judge_ticks(us(7_999), hz), TickVerdict::TooFast(7_999));
    assert_eq!(judge_ticks(us(15_001), hz), TickVerdict::TooSlow(15_001));
    assert_eq!(judge_ticks(0, hz), TickVerdict::TooFast(0));
    assert_eq!(judge_ticks(u64::MAX, 1), TickVerdict::TooSlow(u64::MAX));
    assert_eq!(judge_ticks(1000, 0), TickVerdict::TooSlow(u64::MAX));
}

/// Le compte du contrôle et celui du battement viennent du même
/// étalonnage : le second vaut dix fois le premier, à l'arrondi près.
#[test]
fn the_check_count_is_a_tenth_of_the_tick_count() {
    for timer_hz in [62_500_000, 62_523_099, 1_000_000 / 16, 400_000_000] {
        let check = u64::from(initial_count(timer_hz, CHECK_HZ).unwrap());
        let tick = u64::from(initial_count(timer_hz, TICK_HZ).unwrap());
        assert!(
            tick.abs_diff(10 * check) <= 5,
            "{timer_hz} : {tick} contre {check}"
        );
    }
}

/// Minuterie simulée : horloge du TSC à 1 GHz, période réelle du
/// battement (µs), et pour chaque fenêtre une pause de la machine virtuelle
/// juste après l'écriture du compte initial et un décalage du dernier
/// battement (µs ; positif : battements perdus ; négatif : battement en
/// retard de la fenêtre précédente compté dans celle-ci).
struct FakeTimer {
    clock: u64,
    period_us: u64,
    windows: std::vec::Vec<(u64, i64)>,
    started_at: u64,
    used: usize,
    /// Battements que la minuterie sert au plus par fenêtre (`None` :
    /// tous) : 0 pour une minuterie muette.
    served_at_most: Option<u64>,
}

const FAKE_HZ: u64 = 1_000_000_000;
const US: u64 = FAKE_HZ / 1_000_000;

impl FakeTimer {
    fn new(period_us: u64, windows: &[(u64, i64)]) -> Self {
        Self {
            clock: 1_000_000 * US,
            period_us,
            windows: windows.to_vec(),
            started_at: 0,
            used: 0,
            served_at_most: None,
        }
    }

    /// Minuterie qui ne sert que `ticks` battements par fenêtre.
    fn stuck_after(ticks: u64) -> Self {
        Self {
            served_at_most: Some(ticks),
            ..Self::new(1000, &[])
        }
    }

    fn window(&self) -> (u64, i64) {
        self.windows.get(self.used).copied().unwrap_or((0, 0))
    }
}

impl TickTimer for FakeTimer {
    fn prepare(&mut self) {
        self.clock += 1000 * US;
    }

    fn rdtsc(&mut self) -> u64 {
        self.clock
    }

    fn start(&mut self, _count: u32) {
        self.started_at = self.clock;
        // La machine virtuelle perd le processeur juste après l'écriture.
        self.clock += self.window().0 * US;
    }

    fn poll(&mut self) -> TickWait {
        // Chaque tour de l'attente active coûte du temps au TSC.
        self.clock += 100 * US;
        let (_, shift) = self.window();
        let last = self.started_at + CHECKED_TICKS * self.period_us * US;
        let last = last.saturating_add_signed(shift * US as i64);
        let due = (self.clock - self.started_at) / (self.period_us * US);
        match self.served_at_most {
            Some(most) if most < CHECKED_TICKS => TickWait::Served(due.min(most)),
            _ if self.clock < last => TickWait::Served(due.min(CHECKED_TICKS - 1)),
            _ => {
                self.used += 1;
                TickWait::Last(last)
            }
        }
    }
}

/// Une minuterie qui ne bat pas ne fige pas le démarrage : l'attente est
/// bornée par le TSC et conclut tout de suite, sans autre fenêtre.
#[test]
fn a_silent_timer_ends_the_check_at_the_deadline() {
    let mut timer = FakeTimer::stuck_after(0);
    let before = timer.clock;
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::NoTick {
            us: TICK_DEADLINE_US,
            served: 0
        }
    );
    let waited = (timer.clock - before) / US;
    assert!(
        (TICK_DEADLINE_US..TICK_DEADLINE_US + 2000).contains(&waited),
        "{waited} µs"
    );
}

/// Des battements qui s'arrêtent en route : même borne, et le verdict dit
/// combien sont arrivés.
#[test]
fn a_timer_that_stops_ticking_ends_the_check_too() {
    let mut timer = FakeTimer::stuck_after(3);
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::NoTick {
            us: TICK_DEADLINE_US,
            served: 3
        }
    );
}

/// La borne est très au-dessus de la plus longue fenêtre tolérée : elle ne
/// transforme pas un hôte lent en minuterie muette.
#[test]
fn the_deadline_is_far_above_a_slow_window() {
    const { assert!(TICK_DEADLINE_US >= 50 * MAX_CHECKED_US) };
    // 900 ms de pause de l'hôte, puis une bonne fenêtre.
    let mut timer = FakeTimer::new(1000, &[(0, 900_000), (0, 0)]);
    assert_eq!(check_ticks(&mut timer, 1, FAKE_HZ), TickVerdict::Ok(10_000));
    // Sans fréquence du TSC, pas d'attente du tout.
    let mut timer = FakeTimer::stuck_after(0);
    assert_eq!(
        check_ticks(&mut timer, 1, 0),
        TickVerdict::NoTick {
            us: TICK_DEADLINE_US,
            served: 0
        }
    );
}

#[test]
fn a_pause_right_after_arming_cannot_shorten_the_window() {
    // TSC lu avant l'écriture du compte initial : 3 ms de pause après
    // l'écriture allongent la mesure au lieu de la raccourcir à 7 ms.
    let mut timer = FakeTimer::new(1000, &[(3000, 0)]);
    assert_eq!(check_ticks(&mut timer, 1, FAKE_HZ), TickVerdict::Ok(10_000));
    assert_eq!(timer.used, 1);
}

#[test]
fn one_window_out_of_range_is_measured_again_in_either_direction() {
    // Battements perdus (pause de l'hôte) : trop lente, mesurée de nouveau.
    let mut timer = FakeTimer::new(1000, &[(0, 20_000), (0, 0)]);
    assert_eq!(check_ticks(&mut timer, 1, FAKE_HZ), TickVerdict::Ok(10_000));
    assert_eq!(timer.used, 2);
    // Battement en retard de la fenêtre précédente : trop rapide, mesurée
    // de nouveau.
    let mut timer = FakeTimer::new(1000, &[(0, -2500), (0, 0)]);
    assert_eq!(check_ticks(&mut timer, 1, FAKE_HZ), TickVerdict::Ok(10_000));
    assert_eq!(timer.used, 2);
    // Un hôte chargé (des dizaines de QEMU à la fois) peut gâcher beaucoup
    // de fenêtres courtes : la première bonne conclut.
    let lost = [(0, 9000); TICK_CHECK_ATTEMPTS as usize - 1];
    let mut windows = lost.to_vec();
    windows.push((0, 0));
    let mut timer = FakeTimer::new(1000, &windows);
    assert_eq!(check_ticks(&mut timer, 1, FAKE_HZ), TickVerdict::Ok(10_000));
    assert_eq!(timer.used, TICK_CHECK_ATTEMPTS as usize);
}

#[test]
fn a_wrong_timer_fails_on_its_shortest_window_after_every_attempt() {
    // 2 kHz : toutes les fenêtres à 5 ms, même allongées par l'hôte.
    let mut timer = FakeTimer::new(500, &[(0, 0), (0, 2000), (0, 0), (4000, 0), (0, 0)]);
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::TooFast(5000)
    );
    assert_eq!(timer.used, TICK_CHECK_ATTEMPTS as usize);
    // 500 Hz : toutes à 20 ms ou plus.
    let mut timer = FakeTimer::new(2000, &[(0, 10_000), (0, 0), (0, 5000)]);
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::TooSlow(20_000)
    );
    assert_eq!(timer.used, TICK_CHECK_ATTEMPTS as usize);
    // Le verdict suit la plus courte fenêtre, quelle que soit sa place.
    let mut timer = FakeTimer::new(2000, &[(0, 0), (0, 0), (0, -14_000)]);
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::TooFast(6000)
    );
}

/// Hôte qui vole le processeur (dette de 0.7.6 : des dizaines de QEMU sur
/// peu de cœurs) : la machine tourne `run_us`, puis perd le processeur
/// `away_us`. Les battements échus pendant l'absence n'en font qu'un,
/// servi au retour ; le suivant arrive à sa phase.
struct StolenTimer {
    clock: u64,
    period_us: u64,
    run_us: u64,
    away_us: u64,
    resumed_at: u64,
    started_at: u64,
    phase: u64,
    served: u64,
    windows: u32,
}

impl StolenTimer {
    fn new(period_us: u64, run_us: u64, away_us: u64) -> Self {
        Self {
            clock: 1_000_000 * US,
            period_us,
            run_us,
            away_us,
            resumed_at: 1_000_000 * US,
            started_at: 0,
            phase: 0,
            served: 0,
            windows: 0,
        }
    }
}

impl TickTimer for StolenTimer {
    fn prepare(&mut self) {
        self.clock += 100 * US;
        self.served = 0;
        self.windows += 1;
    }

    fn rdtsc(&mut self) -> u64 {
        self.clock
    }

    fn start(&mut self, _count: u32) {
        self.started_at = self.clock;
        self.phase = 0;
    }

    fn poll(&mut self) -> TickWait {
        self.clock += 100 * US;
        if self.clock - self.resumed_at >= self.run_us * US {
            self.clock += self.away_us * US;
            self.resumed_at = self.clock;
        }
        let phase = (self.clock - self.started_at) / (self.period_us * US);
        if phase > self.phase {
            self.phase = phase;
            self.served += 1;
        }
        if self.served >= CHECKED_TICKS {
            TickWait::Last(self.clock)
        } else {
            TickWait::Served(self.served)
        }
    }
}

/// Dette de 0.7.6 : sur un hôte qui ne donne à la machine qu'un quart du
/// processeur, toutes les fenêtres perdent des battements et durent plus
/// de 15 ms. Ce n'est pas une minuterie fausse : entre deux battements
/// servis sans absence, l'écart est bien d'une période. Le contrôle le
/// voit et conclut, en le disant, au lieu de faire paniquer le démarrage.
#[test]
fn ticks_lost_to_a_busy_host_are_not_a_slow_timer() {
    let mut timer = StolenTimer::new(1000, 3000, 9000);
    let verdict = check_ticks(&mut timer, 1, FAKE_HZ);
    let TickVerdict::Loaded { us, gap_us } = verdict else {
        panic!("{verdict:?}");
    };
    assert!(us > MAX_CHECKED_US, "{us} µs");
    assert!(gap_us <= MAX_TICK_GAP_US, "{gap_us} µs");
    assert_eq!(timer.windows, TICK_CHECK_ATTEMPTS);
    assert_eq!(verdict.us(), us);
    // Un hôte encore plus chargé (un seizième du processeur).
    let mut timer = StolenTimer::new(1000, 3000, 45_000);
    assert!(matches!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::Loaded { .. }
    ));
}

/// Une minuterie vraiment lente reste une panique, même volée : tous ses
/// écarts dépassent la période tolérée quand la machine ne tourne pas
/// assez longtemps pour en voir deux de suite, et sans vol tous sont longs.
#[test]
fn a_slow_timer_is_still_slow_whatever_the_host_does() {
    // 500 Hz, sans vol : écarts de 2 ms.
    let mut timer = StolenTimer::new(2000, u64::MAX / US, 0);
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::TooSlow(20_000)
    );
    // 100 Hz, volée : écarts de 10 ms au moins.
    let mut timer = StolenTimer::new(10_000, 3000, 9000);
    assert!(matches!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::TooSlow(_)
    ));
    // Trop rapide, volée ou non : le vol ne raccourcit rien.
    let mut timer = StolenTimer::new(500, u64::MAX / US, 0);
    assert_eq!(
        check_ticks(&mut timer, 1, FAKE_HZ),
        TickVerdict::TooFast(5000)
    );
}

/// Minuterie dont l'attente voit les battements deux par deux : la
/// première paire `first_us` après l'armement, les suivantes toutes les
/// `pair_us`.
struct PairedTimer {
    clock: u64,
    started_at: u64,
    first_us: u64,
    pair_us: u64,
}

impl TickTimer for PairedTimer {
    fn prepare(&mut self) {
        self.clock += 1000 * US;
    }

    fn rdtsc(&mut self) -> u64 {
        self.clock
    }

    fn start(&mut self, _count: u32) {
        self.started_at = self.clock;
    }

    fn poll(&mut self) -> TickWait {
        self.clock += 100 * US;
        let since = (self.clock - self.started_at) / US;
        let pairs = if since < self.first_us {
            0
        } else {
            1 + (since - self.first_us) / self.pair_us
        };
        if 2 * pairs >= CHECKED_TICKS {
            TickWait::Last(self.clock)
        } else {
            TickWait::Served(2 * pairs)
        }
    }
}

/// Plusieurs battements vus d'un coup comptent pour leur écart moyen, et
/// l'écart rendu est en µs : deux battements toutes les 3 ms font 1 500 µs
/// d'écart, la borne exacte ; toutes les 3,2 ms, la minuterie est lente.
#[test]
fn ticks_seen_together_count_for_their_mean_gap_in_microseconds() {
    let paired = |pair_us| PairedTimer {
        clock: 1_000_000 * US,
        started_at: 0,
        first_us: 6000,
        pair_us,
    };
    assert_eq!(
        check_ticks(&mut paired(3000), 1, FAKE_HZ),
        TickVerdict::Loaded {
            us: 18_000,
            gap_us: 1500
        }
    );
    assert_eq!(
        check_ticks(&mut paired(3200), 1, FAKE_HZ),
        TickVerdict::TooSlow(18_800)
    );
}

/// L'étalonnage retient l'échantillon le mieux encadré (somme des deux
/// encadrements), mesure du milieu d'un encadrement au milieu de l'autre,
/// et refuse un compte qui n'a pas décru.
#[test]
fn calibration_measures_between_midpoints_of_the_tightest_sample() {
    let reading = |tsc_before, count, tsc_after| Reading {
        tsc_before,
        count,
        tsc_after,
    };
    // Milieux à 50 et 1 100 : 1 000 décomptes en 1 050 cycles.
    let tight = CalibrationSample {
        start: reading(0, 2000, 100),
        end: reading(1000, 1000, 1200),
    };
    assert_eq!(timer_hz(&[tight], 1_050_000), Some(1_000_000));
    // Encadrements de 500 et 450 : somme 950 contre 300, différence 50
    // contre 100 ; c'est la somme qui compte.
    let loose = CalibrationSample {
        start: reading(0, 2000, 500),
        end: reading(1000, 1500, 1450),
    };
    assert_eq!(timer_hz(&[loose, tight], 1_050_000), Some(1_000_000));
    assert_eq!(timer_hz(&[tight, loose], 1_050_000), Some(1_000_000));
    // Compte immobile : aucun échantillon.
    let still = CalibrationSample {
        start: reading(0, 2000, 100),
        end: reading(1000, 2000, 1200),
    };
    assert_eq!(timer_hz(&[still], 1_050_000), None);
}

/// L'écart toléré entre deux battements est la part d'un battement dans
/// la plus longue fenêtre tolérée.
#[test]
fn the_tolerated_gap_is_one_tick_of_the_longest_window() {
    assert_eq!(MAX_TICK_GAP_US, MAX_CHECKED_US / CHECKED_TICKS);
}

#[test]
fn a_self_interrupt_is_fixed_asserted_and_sent_to_self() {
    // SDM vol. 3A, figure 13-12 : vecteur bits 0 à 7, mode fixe (000),
    // niveau « assert » (bit 14), raccourci « soi » (bits 18-19 à 01).
    assert_eq!(self_interrupt(17), 17 | (1 << 14) | (1 << 18));
    assert_eq!(self_interrupt(255) & 0x7ff, 255);
}

#[test]
fn entry_4_of_the_pat_becomes_write_combining_and_the_others_stay() {
    // SDM vol. 3A, tableau 14-10 : WC = 01H ; tableau 14-11 : le bit PAT
    // seul choisit PAT4.
    let reset = 0x0007_0406_0007_0406;
    assert_eq!((PAT_WC, WRITE_COMBINING_PAT_INDEX), (0x01, 4));
    let wc = pat_with(reset, WRITE_COMBINING_PAT_INDEX, PAT_WC);
    assert_eq!(wc, 0x0007_0401_0007_0406);
    for i in [0, 1, 2, 3, 5, 6, 7] {
        assert_eq!(pat_entry(wc, i), pat_entry(reset, i), "entrée {i}");
    }
    // Les bits réservés de l'octet sont mis à zéro.
    assert_eq!(pat_with(u64::MAX, 4, PAT_WC), 0xFFFF_FF01_FFFF_FFFF);
}

#[test]
fn an_msi_message_targets_one_apic_id_with_fixed_edge_delivery() {
    // SDM vol. 3A, 13.11.1 et 13.11.2 : 0FEEH en bits 31:20, destination en
    // 19:12, RH et DM à 0 ; vecteur en 7:0, livraison fixe, front.
    assert_eq!(msi_address(0), Some(0xFEE0_0000));
    assert_eq!(msi_address(1), Some(0xFEE0_1000));
    assert_eq!(msi_address(255), Some(0xFEEF_F000));
    // Un identifiant x2APIC au-delà de 8 bits ne s'exprime pas (13.11.1).
    assert_eq!(msi_address(256), None);
    assert_eq!(msi_data(33), 33);
    assert_eq!(msi_data(249), 249);
}

#[test]
fn the_apic_id_is_the_high_byte_in_xapic_mode_and_the_whole_register_in_x2apic_mode() {
    // SDM vol. 3A, 13.4.6, figure 13-6.
    assert_eq!(apic_id(ApicMode::XApic, 0x0300_0000), 3);
    assert_eq!(apic_id(ApicMode::XApic, 0xFF12_3456), 0xFF);
    assert_eq!(apic_id(ApicMode::X2Apic, 0x0000_0123), 0x123);
    assert_eq!(apic_id(ApicMode::X2Apic, u32::MAX), u32::MAX);
}

// ---- IOAPIC ----

/// IOAPIC simulé : registres indexés par `IOREGSEL` ; `stuck` : broche dont
/// le bit de masque ne prend pas.
struct FakeIoApic {
    regs: [u32; 256],
    stuck: Option<u8>,
    writes: usize,
}

impl FakeIoApic {
    fn new(pins: u8) -> Self {
        let mut regs = [0u32; 256];
        regs[1] = u32::from(pins - 1) << 16 | 0x20;
        Self {
            regs,
            stuck: None,
            writes: 0,
        }
    }
}

impl ioapic::Registers for FakeIoApic {
    fn read(&mut self, index: u8) -> u32 {
        self.regs[usize::from(index)]
    }
    fn write(&mut self, index: u8, value: u32) {
        self.writes += 1;
        let pin = index.checked_sub(0x10).map(|r| r / 2);
        if index >= 0x10 && index.is_multiple_of(2) && pin == self.stuck {
            self.regs[usize::from(index)] = value & !ioapic::MASKED;
        } else {
            self.regs[usize::from(index)] = value;
        }
    }
}

#[test]
fn every_pin_of_an_ioapic_is_masked_and_its_other_bits_kept() {
    let mut io = FakeIoApic::new(24);
    // Broche 3 laissée active par le micrologiciel, vecteur 0x41.
    io.regs[0x10 + 6] = 0x41;
    io.regs[0x10 + 8] = ioapic::MASKED | 0x30;
    let report = ioapic::mask_all(&mut io).unwrap();
    assert_eq!(
        report,
        ioapic::MaskReport {
            pins: 24,
            were_unmasked: 23
        }
    );
    for pin in 0..24u8 {
        assert_ne!(
            io.regs[usize::from(0x10 + 2 * pin)] & ioapic::MASKED,
            0,
            "broche {pin}"
        );
    }
    assert_eq!(io.regs[0x10 + 6], ioapic::MASKED | 0x41);
    assert_eq!(io.regs[0x10 + 8], ioapic::MASKED | 0x30);
    // Rien au-delà de la dernière broche.
    assert_eq!(io.regs[0x10 + 48], 0);
}

#[test]
fn a_pin_that_stays_unmasked_is_reported() {
    let mut io = FakeIoApic::new(24);
    io.stuck = Some(17);
    assert_eq!(
        ioapic::mask_all(&mut io),
        Err(ioapic::MaskError::StillUnmasked(17))
    );
}

#[test]
fn an_ioapic_with_more_pins_than_ioregsel_can_reach_is_refused_untouched() {
    // `IOREGSEL` choisit un registre sur 8 bits : la broche 119 est la
    // dernière atteignable (0x10 + 2 × 119 + 1 = 0xFF).
    assert_eq!(
        ioapic::mask_all(&mut FakeIoApic::new(120)).unwrap().pins,
        120
    );
    let mut io = FakeIoApic::new(121);
    assert_eq!(
        ioapic::mask_all(&mut io),
        Err(ioapic::MaskError::TooManyPins(121))
    );
    assert_eq!(io.writes, 0);
}

#[test]
fn ioapic_register_indices_follow_the_82093aa_datasheet() {
    // Fiche technique 82093AA, 3.2.2 et 3.2.4 : version à 01h (entrée
    // maximale aux bits 23:16), entrée n à 10h + 2n (bits bas) et
    // 11h + 2n, masque au bit 16.
    assert_eq!(ioapic::VERSION, 0x01);
    assert_eq!(ioapic::redirection_low(0), 0x10);
    assert_eq!(ioapic::redirection_low(23), 0x3E);
    assert_eq!(ioapic::pins(0x0017_0011), 24);
    assert_eq!(ioapic::MASKED, 1 << 16);
    assert_eq!(ioapic::IOREGSEL, 0x00);
    assert_eq!(ioapic::IOWIN, 0x10);
}

#[test]
fn isa_redirection_is_fixed_physical_and_masked_until_bound() {
    for (level, active_low, bits) in [
        (false, false, 0),
        (false, true, 0x2000),
        (true, false, 0x8000),
        (true, true, 0xa000),
    ] {
        let line = ioapic::Line {
            controller: 2,
            pin: 12,
            level,
            active_low,
        };
        let mut io = FakeIoApic::new(24);
        io.regs[0x28] = 0x0721;
        io.regs[0x29] = u32::MAX;
        assert!(line.program(&mut io, 0x93, 7));
        assert_eq!(io.regs[0x29], 7 << 24);
        assert_eq!(io.regs[0x28], 0x10093 | bits);
        assert!(ioapic::set_mask(&mut io, 12, false));
        assert_eq!(io.regs[0x28], 0x93 | bits);
        assert!(ioapic::set_mask(&mut io, 12, true));
        assert_eq!(io.regs[0x28], 0x10093 | bits);
        assert_eq!((io.regs[0x27], io.regs[0x2a]), (0, 0));
    }
}

#[test]
fn isa_redirection_refuses_inaccessible_pins_and_broadcast() {
    let line = ioapic::Line {
        controller: 0,
        pin: 1,
        level: false,
        active_low: false,
    };
    let mut io = FakeIoApic::new(24);
    for pin in [24, 120, 255] {
        assert!(!(ioapic::Line { pin, ..line }).program(&mut io, 33, 0));
    }
    for (vector, id) in [(31, 0), (255, 0), (33, 255), (34, 256)] {
        assert!(!line.program(&mut io, vector, id));
    }
    assert_eq!(io.writes, 0);
    io.stuck = Some(1);
    assert!(!line.program(&mut io, 33, 0));
    assert_eq!(io.regs[0x12], 0);
}

#[test]
fn a_remapped_message_names_its_entry() {
    // Format remappable (bit 4), indice 14:0 aux bits 19:5, bit 15 au bit 2.
    assert_eq!(msi_remapped(0x41), 0xFEE0_0000 | 0x41 << 5 | 1 << 4);
    assert_eq!(msi_remapped(0x8001), 0xFEE0_0000 | 1 << 5 | 1 << 4 | 1 << 2);
}

#[test]
fn a_remapped_redirection_names_the_entry_of_its_vector() {
    let line = ioapic::Line {
        controller: 0,
        pin: 12,
        level: true,
        active_low: false,
    };
    let mut io = FakeIoApic::new(24);
    assert!(line.program_remapped(&mut io, 0x93));
    // Entrée 0x93 aux bits 63:49, format remappable au bit 48 ; le vecteur
    // reste au mot bas (fin d'interruption des lignes de niveau).
    assert_eq!(io.regs[0x29], 0x93 << 17 | 1 << 16);
    assert_eq!(io.regs[0x28], 0x18093);
    for vector in [31, 255] {
        assert!(!line.program_remapped(&mut io, vector));
    }
}

/// 0.39.0 : la minuterie « une fois » ne part jamais avant l'instant voulu,
/// ni ne s'arrête sur un compte nul.
#[test]
fn a_one_shot_count_is_rounded_up_and_never_zero() {
    assert_eq!(lvt_timer_one_shot(254), 254);
    let (tick_cycles, tick_count) = (28_000_000, 625_000);
    assert_eq!(one_shot_count(0, tick_cycles, tick_count), 1);
    for cycles in [1, 44, 45, 2_800, 280_000, 13_999_999, tick_cycles] {
        let count = u64::from(one_shot_count(cycles, tick_cycles, tick_count));
        let lasts = count * tick_cycles / u64::from(tick_count);
        assert!(lasts >= cycles, "{cycles} : {lasts}");
        assert!(
            lasts <= cycles + cycles / 4096 + 3 * 45,
            "{cycles} : {lasts}"
        );
    }
    // Un instant lointain s'arrête à deux battements.
    assert!(one_shot_count(u64::MAX, tick_cycles, tick_count) < 3 * tick_count);
    assert_eq!(one_shot_count(5, 0, 7), 1);
    assert_eq!(one_shot_count(u64::MAX, 1 << 40, u32::MAX), u32::MAX);
}

/// 0.39.0 : ARAT n'est cru que si la feuille existe.
#[test]
fn arat_is_read_only_from_a_leaf_that_exists() {
    let cpu = |max, power| move |leaf| if leaf == 0 { max } else { power };
    assert!(always_running(cpu(6, 0x4)));
    assert!(always_running(cpu(0x20, 0x77)));
    assert!(!always_running(cpu(0x20, 0x73)));
    assert!(!always_running(cpu(5, 0x4)));
}

/// 0.39.0 : un cœur retenu entre la lecture du TSC et l'écriture du décompte
/// refait celui-ci ; la minuterie part à l'heure, ou tout de suite si
/// l'heure est passée.
#[test]
fn a_one_shot_armed_by_a_core_held_back_is_armed_again() {
    let (tick_cycles, tick_count) = (28_000_000, 28_000_000);
    // Retenu `holds[i]` cycles avant la i-ème écriture : instant du départ.
    let fires = |at: u64, holds: &[u64]| {
        let now = core::cell::Cell::new(1_000);
        let (mut writes, mut fires) = (0, 0);
        let promised = arm_one_shot(
            at,
            tick_cycles,
            tick_count,
            || now.get(),
            |count| {
                now.set(now.get() + holds.get(writes).copied().unwrap_or(100));
                writes += 1;
                fires = now.get() + u64::from(count);
            },
        );
        assert_eq!((promised.fires, promised.written), (fires, now.get()));
        assert_eq!(promised.held, holds.len() > 3, "retenu à chaque essai");
        assert!(!promised.is_late(at, tick_cycles), "l'hôte, pas le noyau");
        (writes, fires)
    };
    let (writes, at) = fires(10_000_000, &[]);
    assert_eq!(writes, 1);
    assert!((10_000_000..10_003_000).contains(&at), "{at}");
    let (writes, at) = fires(10_000_000, &[8_000_000]);
    assert_eq!(writes, 2);
    assert!((10_000_000..10_003_000).contains(&at), "{at}");
    let (writes, at) = fires(10_000_000, &[12_000_000]);
    assert_eq!((writes, at), (2, 12_001_101), "passée : tout de suite");
    let (writes, _) = fires(10_000_000, &[200_000; 9]);
    assert_eq!(writes, ARM_TRIES as usize, "borné");
}

/// 0.39.0, seconde relecture : un décompte qui part trop tard se voit, que
/// l'échéance ait été servie à temps par un autre cœur ou non.
#[test]
fn a_timer_programmed_late_is_seen() {
    let armed = |fires, written, held| Armed {
        fires,
        written,
        held,
    };
    let cycles = 28_000_000;
    let late = |at, fires, written| armed(fires, written, false).is_late(at, cycles);
    assert!(!late(10_000_000, 10_280_000, 1_000));
    assert!(late(10_000_000, 10_280_001, 1_000), "décompte trop long");
    assert!(
        !late(1_000, 20_000_100, 20_000_000),
        "passée : tout de suite"
    );
    assert!(
        late(1_000, 20_300_000, 20_000_000),
        "passée, et pas aussitôt"
    );
    assert!(!late(u64::MAX, 5, 1), "en avance : rien n'est perdu");
    // Retenu à chaque essai : le noyau n'a pas mal compté, mais l'heure
    // promise reste celle qui sert à juger.
    let held = armed(13_000_000, 1_000, true);
    assert!(!held.is_late(10_000_000, cycles));
    assert_eq!(held.due(10_000_000, cycles), 13_000_000);
    assert_eq!(
        armed(10_000_100, 1_000, false).due(10_000_000, cycles),
        10_000_000
    );
}
