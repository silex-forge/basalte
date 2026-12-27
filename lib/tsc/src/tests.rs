extern crate std;

use std::string::ToString;

use super::*;

#[test]
fn the_tsc_frequency_comes_from_a_complete_crystal_leaf_only() {
    // Feuille 0x15 : cristal 38,4 MHz, rapport 125/2 → 2,4 GHz.
    assert_eq!(
        tsc_hz_from_cpuid(0x23, (2, 125, 38_400_000)),
        Some(2_400_000_000)
    );
    // Rapport donné mais cristal non énuméré (ECX nul) : rien. La feuille
    // 0x16 (fréquence de base) n'est jamais une fréquence du TSC.
    assert_eq!(tsc_hz_from_cpuid(0x23, (2, 125, 0)), None);
    // Rapport non énuméré (EBX nul).
    assert_eq!(tsc_hz_from_cpuid(0x23, (2, 0, 38_400_000)), None);
    // Dénominateur nul : jamais une division par zéro.
    assert_eq!(tsc_hz_from_cpuid(0x23, (0, 125, 38_400_000)), None);
    // Le plus grand produit tient sur 64 bits.
    assert_eq!(
        tsc_hz_from_cpuid(0x23, (1, u32::MAX, u32::MAX)),
        Some(u64::from(u32::MAX) * u64::from(u32::MAX))
    );
}

#[test]
fn leaves_beyond_the_highest_basic_leaf_are_not_read() {
    assert_eq!(tsc_hz_from_cpuid(0x14, (2, 125, 38_400_000)), None);
    assert_eq!(
        tsc_hz_from_cpuid(0x15, (2, 125, 38_400_000)),
        Some(2_400_000_000)
    );
}

#[test]
fn the_loader_measure_keeps_the_shortest_stall() {
    // `Stall` dure au moins le délai demandé : l'échantillon le plus court
    // est le plus juste (un échantillon allongé par une préemption de
    // l'hôte est écarté).
    let deltas = [24_400_000, 24_000_123, 48_000_000];
    assert_eq!(tsc_hz_from_stall(&deltas, 10_000), Some(2_400_012_300));
    assert_eq!(tsc_hz_from_stall(&[], 10_000), None);
    assert_eq!(tsc_hz_from_stall(&[0, 0], 10_000), None);
    assert_eq!(tsc_hz_from_stall(&[1000], 0), None);
}

#[test]
fn durations_convert_to_tsc_cycles() {
    assert_eq!(tsc_cycles(2_000_000_000, 10_000), 20_000_000);
    assert_eq!(tsc_cycles(2_400_012_300, 1), 2_400);
    assert_eq!(tsc_cycles(u64::MAX, u64::MAX), u64::MAX);
}

#[test]
fn cpuid_is_read_from_leaf_0_and_never_past_the_highest_leaf() {
    // Processeur fictif : feuilles 0 à 0x16, cristal 38,4 MHz, 125/2.
    let mut read = std::vec::Vec::new();
    let found = tsc_hz_with_cpuid(|leaf| {
        read.push(leaf);
        match leaf {
            0 => [0x16, 0, 0, 0],
            0x15 => [2, 125, 38_400_000, 0],
            _ => [0xdead, 0xdead, 0xdead, 0xdead],
        }
    });
    assert_eq!(found, Some(2_400_000_000));
    assert_eq!(read, [0, 0x15]);
    // Plus haute feuille 0x0d : 0x15 n'est pas lue (un processeur Intel
    // rendrait alors les valeurs de sa plus haute feuille).
    let mut read = std::vec::Vec::new();
    let found = tsc_hz_with_cpuid(|leaf| {
        read.push(leaf);
        if leaf == 0 {
            [0x0d, 0, 0, 0]
        } else {
            [2, 125, 38_400_000, 3000]
        }
    });
    assert_eq!(found, None);
    assert_eq!(read, [0]);
}

#[test]
fn the_measure_is_the_time_base_and_cpuid_must_agree_within_1_percent() {
    let measured = 2_400_012_300;
    // Sans CPUID : la mesure.
    assert_eq!(
        choose_tsc_hz(measured, 0),
        Ok(TscFrequency::Measured(measured))
    );
    // CPUID à moins de 1 % de la mesure : CPUID, plus précis.
    assert_eq!(
        choose_tsc_hz(measured, 2_400_000_000),
        Ok(TscFrequency::Cpuid {
            hz: 2_400_000_000,
            measured
        })
    );
    let edge = measured + measured / 100;
    assert_eq!(choose_tsc_hz(measured, edge).map(|f| f.hz()), Ok(edge));
    assert_eq!(
        choose_tsc_hz(measured, measured - measured / 100).map(|f| f.hz()),
        Ok(measured - measured / 100)
    );
    // Au-delà : la mesure, et le désaccord est dit.
    assert_eq!(
        choose_tsc_hz(measured, edge + 1),
        Ok(TscFrequency::Disagreement {
            measured,
            cpuid: edge + 1
        })
    );
    assert_eq!(
        choose_tsc_hz(measured, 1_200_000_000).map(|f| f.hz()),
        Ok(measured)
    );
    // CPUID absurde : jamais une division ou un produit qui déborde.
    assert_eq!(
        choose_tsc_hz(measured, u64::MAX).map(|f| f.hz()),
        Ok(measured)
    );
}

#[test]
fn an_implausible_measure_is_refused() {
    assert_eq!(choose_tsc_hz(0, 2_400_000_000), Err(ImplausibleTsc(0)));
    assert_eq!(
        choose_tsc_hz(MIN_TSC_HZ - 1, 0),
        Err(ImplausibleTsc(MIN_TSC_HZ - 1))
    );
    assert_eq!(
        choose_tsc_hz(MAX_TSC_HZ + 1, 0),
        Err(ImplausibleTsc(MAX_TSC_HZ + 1))
    );
    assert!(choose_tsc_hz(MIN_TSC_HZ, 0).is_ok());
    assert!(choose_tsc_hz(MAX_TSC_HZ, 0).is_ok());
    // Une fenêtre d'étalonnage de 5 ms compte au moins 500 000 cycles du
    // TSC, et la plus grande attente du noyau (1 s) tient sur 64 bits.
    assert!(tsc_cycles(MIN_TSC_HZ, 5_000) >= 500_000);
    assert!(u128::from(MAX_TSC_HZ) * 1_000_000 < u128::from(u64::MAX));
}

#[test]
fn the_choice_is_written_on_one_line() {
    assert_eq!(
        TscFrequency::Measured(3_687_560_600).to_string(),
        "3687 MHz, measured"
    );
    assert_eq!(
        TscFrequency::Cpuid {
            hz: 2_400_000_000,
            measured: 2_400_012_300
        }
        .to_string(),
        "2400 MHz, cpuid (measured 2400 MHz)"
    );
    assert_eq!(
        TscFrequency::Disagreement {
            measured: 3_687_560_600,
            cpuid: 2_100_000_000
        }
        .to_string(),
        "3687 MHz, measured (cpuid 2100 MHz ignored)"
    );
    assert_eq!(
        ImplausibleTsc(7).to_string(),
        "implausible TSC frequency 7 Hz"
    );
}

/// Le TSC invariant n'est cru que sur une feuille annoncée.
#[test]
fn an_invariant_tsc_is_read_only_from_an_announced_leaf() {
    let cpu = |max: u32, edx: u32| {
        move |leaf: u32| match leaf {
            0x8000_0000 => [max, 0, 0, 0],
            0x8000_0007 => [0, 0, 0, edx],
            _ => panic!("feuille {leaf:#x} lue"),
        }
    };
    assert!(invariant_tsc_with_cpuid(cpu(0x8000_0008, 1 << 8)));
    assert!(invariant_tsc_with_cpuid(cpu(0x8000_0007, u32::MAX)));
    assert!(!invariant_tsc_with_cpuid(cpu(0x8000_0008, !(1 << 8))));
    // Feuille non annoncée : jamais lue (sa valeur serait celle d'une
    // autre feuille).
    let mut read = std::vec::Vec::new();
    assert!(!invariant_tsc_with_cpuid(|leaf| {
        read.push(leaf);
        [0x8000_0006, 0, 0, u32::MAX]
    }));
    assert_eq!(read, [0x8000_0000]);
}

#[test]
fn a_wait_ends_across_the_wrap_and_never_before_its_start() {
    assert!(!elapsed(1000, 1099, 100));
    assert!(elapsed(1000, 1100, 100));
    // Un autre cœur, un peu en retard.
    assert!(!elapsed(1000, 990, 100));
    let from = u64::MAX - 10;
    assert!(!elapsed(from, 20, 100));
    assert!(elapsed(from, 89, 100));
}
