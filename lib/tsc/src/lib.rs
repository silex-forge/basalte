//! Fréquence du compteur d'horodatage (TSC), sans accès au matériel :
//! décodage des feuilles `CPUID` 0x15 et 0x16, fréquence tirée des mesures
//! du chargeur autour du service UEFI `Stall`, conversion d'une durée en
//! cycles. Le chargeur et le noyau font les lectures (`CPUID`, `RDTSC`).
//!
//! Références : Intel SDM vol. 2A (253666), `CPUID`, feuilles 15H (rapport
//! TSC / cristal et fréquence du cristal) et 16H (fréquence de base, en
//! MHz) ; UEFI 2.10, 7.5.2 (`Stall` attend au moins la durée demandée).
#![no_std]
#![forbid(unsafe_code)]

/// Origine de la fréquence du TSC lue par `CPUID`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TscSource {
    /// Feuille 0x15 : fréquence du cristal × `EBX` / `EAX`.
    Crystal,
    /// Feuille 0x16 : fréquence de base du processeur, en MHz.
    BaseFrequency,
}

/// Fréquence du TSC en Hz d'après `CPUID` : `max_leaf` (plus haute
/// feuille de base, `EAX` de la feuille 0), `leaf15` (`EAX`, `EBX`, `ECX`
/// de la feuille 0x15), `leaf16_eax` (`EAX` de la feuille 0x16). La
/// feuille 0x15 d'abord, si elle donne le rapport et la fréquence du
/// cristal ; sinon la fréquence de base de la feuille 0x16 (16 bits bas
/// d'`EAX`, en MHz). `None` si aucune ne la donne ; une feuille au-delà de
/// `max_leaf` n'est pas lue.
pub fn tsc_hz_from_cpuid(
    max_leaf: u32,
    leaf15: (u32, u32, u32),
    leaf16_eax: u32,
) -> Option<(u64, TscSource)> {
    let (denominator, numerator, crystal_hz) = leaf15;
    if max_leaf >= 0x15 && denominator != 0 && numerator != 0 && crystal_hz != 0 {
        let hz = u64::from(crystal_hz) * u64::from(numerator) / u64::from(denominator);
        return Some((hz, TscSource::Crystal));
    }
    let base_mhz = u64::from(leaf16_eax & 0xFFFF);
    (max_leaf >= 0x16 && base_mhz != 0).then_some((base_mhz * 1_000_000, TscSource::BaseFrequency))
}

/// Fréquence du TSC d'après `CPUID`, lu par `cpuid(feuille)` (qui rend
/// `[EAX, EBX, ECX, EDX]`, sous-feuille 0) : la feuille 0 d'abord, puis les
/// feuilles 0x15 et 0x16 seulement si elles existent.
pub fn tsc_hz_with_cpuid(mut cpuid: impl FnMut(u32) -> [u32; 4]) -> Option<(u64, TscSource)> {
    let [max_leaf, ..] = cpuid(0);
    let leaf15 = if max_leaf >= 0x15 {
        let [eax, ebx, ecx, _] = cpuid(0x15);
        (eax, ebx, ecx)
    } else {
        (0, 0, 0)
    };
    let leaf16_eax = if max_leaf >= 0x16 { cpuid(0x16)[0] } else { 0 };
    tsc_hz_from_cpuid(max_leaf, leaf15, leaf16_eax)
}

/// Durée d'un appel à `Stall` pendant la mesure du chargeur : 10 ms.
pub const STALL_US: u64 = 10_000;
/// Nombre d'appels à `Stall` mesurés par le chargeur.
pub const STALL_SAMPLES: usize = 3;

/// Fréquence du TSC en Hz d'après des mesures du chargeur : `deltas`, les
/// cycles du TSC comptés pendant chacun des appels à `Stall(stall_us)`.
/// `Stall` attend *au moins* la durée demandée : un échantillon ne peut
/// que surestimer la durée, si bien que le plus court est le plus juste.
/// `None` sans échantillon non nul ou si `stall_us` est nul.
pub fn tsc_hz_from_stall(deltas: &[u64], stall_us: u64) -> Option<u64> {
    let shortest = deltas.iter().copied().filter(|&d| d != 0).min()?;
    if stall_us == 0 {
        return None;
    }
    u64::try_from(u128::from(shortest) * 1_000_000 / u128::from(stall_us)).ok()
}

/// Cycles du TSC en `us` microsecondes, à `tsc_hz` (arrondi à l'inférieur,
/// saturé).
pub fn tsc_cycles(tsc_hz: u64, us: u64) -> u64 {
    u64::try_from(u128::from(tsc_hz) * u128::from(us) / 1_000_000).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
