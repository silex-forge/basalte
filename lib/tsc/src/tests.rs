extern crate std;

use super::*;

#[test]
fn the_tsc_frequency_comes_from_the_crystal_leaf_first() {
    // Feuille 0x15 : cristal 38,4 MHz, rapport 125/2 → 2,4 GHz.
    assert_eq!(
        tsc_hz_from_cpuid(0x23, (2, 125, 38_400_000), 3000),
        Some((2_400_000_000, TscSource::Crystal))
    );
}

#[test]
fn without_a_complete_crystal_leaf_the_base_frequency_is_used() {
    // Rapport donné mais cristal non énuméré (ECX nul).
    assert_eq!(
        tsc_hz_from_cpuid(0x16, (2, 125, 0), 2_100),
        Some((2_100_000_000, TscSource::BaseFrequency))
    );
    // Rapport non énuméré (EBX nul) ; seuls les 16 bits bas d'EAX
    // comptent.
    assert_eq!(
        tsc_hz_from_cpuid(0x16, (0, 0, 0), 0xffff_0000 | 2_100),
        Some((2_100_000_000, TscSource::BaseFrequency))
    );
}

#[test]
fn leaves_beyond_the_highest_basic_leaf_are_not_read() {
    assert_eq!(tsc_hz_from_cpuid(0x14, (2, 125, 38_400_000), 3000), None);
    assert_eq!(
        tsc_hz_from_cpuid(0x15, (2, 125, 38_400_000), 3000),
        Some((2_400_000_000, TscSource::Crystal))
    );
    assert_eq!(tsc_hz_from_cpuid(0x15, (0, 0, 0), 3000), None);
    assert_eq!(tsc_hz_from_cpuid(0x16, (0, 0, 0), 0), None);
    // Dénominateur nul : jamais une division par zéro.
    assert_eq!(tsc_hz_from_cpuid(0x15, (0, 125, 38_400_000), 0), None);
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
fn the_loader_measures_three_stalls_of_10_ms() {
    assert_eq!(STALL_US, 10_000);
    assert_eq!(STALL_SAMPLES, 3);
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
            0x16 => [3000, 0, 0, 0],
            _ => [0xdead, 0xdead, 0xdead, 0xdead],
        }
    });
    assert_eq!(found, Some((2_400_000_000, TscSource::Crystal)));
    assert_eq!(read, [0, 0x15, 0x16]);
    // Plus haute feuille 0x0d : ni 0x15 ni 0x16 ne sont lues (un
    // processeur Intel rendrait alors les valeurs de sa plus haute
    // feuille).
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
