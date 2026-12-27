//! Fréquence du compteur d'horodatage (TSC), sans accès au matériel :
//! décodage de la feuille `CPUID` 0x15, fréquence tirée des mesures du
//! chargeur autour du service UEFI `Stall`, choix entre les deux et bornes
//! de vraisemblance, conversion d'une durée en cycles. Le chargeur et le
//! noyau font les lectures (`CPUID`, `RDTSC`).
//!
//! Références : Intel SDM vol. 1 (253665-093), 21-59 et 21-60, tableaux
//! 21-53 (feuille 15H : TSC = `ECX` × `EBX` / `EAX`, chaque champ nul
//! « non énuméré ») et 21-54 (feuille 16H : fréquences « selon la
//! spécification », à afficher seulement, jamais à employer ailleurs) ;
//! vol. 3B, 22.7.3 ; UEFI 2.10, 7.5.2 (`Stall` attend au moins la durée
//! demandée).
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

/// Fréquence du TSC en Hz d'après `CPUID` : `max_leaf` (plus haute
/// feuille de base, `EAX` de la feuille 0) et `leaf15` (`EAX`, `EBX`,
/// `ECX` de la feuille 0x15), si celle-ci existe et donne le rapport et
/// la fréquence du cristal. `None` sinon. La feuille 0x16 (fréquence de
/// base) n'est jamais lue : le SDM la réserve à l'affichage.
pub fn tsc_hz_from_cpuid(max_leaf: u32, leaf15: (u32, u32, u32)) -> Option<u64> {
    let (denominator, numerator, crystal_hz) = leaf15;
    (max_leaf >= 0x15 && denominator != 0 && numerator != 0 && crystal_hz != 0)
        .then(|| u64::from(crystal_hz) * u64::from(numerator) / u64::from(denominator))
}

/// Fréquence du TSC d'après `CPUID`, lu par `cpuid(feuille)` (qui rend
/// `[EAX, EBX, ECX, EDX]`, sous-feuille 0) : la feuille 0 d'abord, puis la
/// feuille 0x15 seulement si elle existe.
pub fn tsc_hz_with_cpuid(mut cpuid: impl FnMut(u32) -> [u32; 4]) -> Option<u64> {
    let [max_leaf, ..] = cpuid(0);
    if max_leaf < 0x15 {
        return None;
    }
    let [eax, ebx, ecx, _] = cpuid(0x15);
    tsc_hz_from_cpuid(max_leaf, (eax, ebx, ecx))
}

/// Vrai si `CPUID` annonce un TSC invariant (feuille 0x8000_0007, `EDX`
/// bit 8 : fréquence constante, compté dans tous les états), lu par
/// `cpuid(feuille)` ; la feuille n'est lue que si 0x8000_0000 l'annonce.
/// Renseignement publié dans la page de l'horloge (0.15.0).
pub fn invariant_tsc_with_cpuid(mut cpuid: impl FnMut(u32) -> [u32; 4]) -> bool {
    let [max_extended, ..] = cpuid(0x8000_0000);
    max_extended >= 0x8000_0007 && cpuid(0x8000_0007)[3] & (1 << 8) != 0
}

/// Plus petite fréquence du TSC vraisemblable : 100 MHz (une fenêtre
/// d'étalonnage de 5 ms compte encore 500 000 cycles).
pub const MIN_TSC_HZ: u64 = 100_000_000;
/// Plus grande fréquence du TSC vraisemblable : 20 GHz, quatre fois
/// au-dessus des processeurs connus (une seconde en cycles tient alors
/// largement sur 64 bits).
pub const MAX_TSC_HZ: u64 = 20_000_000_000;
/// Écart toléré entre `CPUID` et la mesure, en pour cent de la mesure.
pub const TSC_AGREEMENT_PERCENT: u64 = 1;

/// Fréquence du TSC retenue, et d'où elle vient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TscFrequency {
    /// La mesure du chargeur ; `CPUID` ne donne rien.
    Measured(u64),
    /// `CPUID`, d'accord avec la mesure à [`TSC_AGREEMENT_PERCENT`] près.
    Cpuid { hz: u64, measured: u64 },
    /// La mesure : `CPUID` la contredit au-delà de la tolérance.
    Disagreement { measured: u64, cpuid: u64 },
}

impl TscFrequency {
    /// Fréquence retenue, en Hz.
    pub fn hz(self) -> u64 {
        match self {
            Self::Measured(hz) | Self::Cpuid { hz, .. } => hz,
            Self::Disagreement { measured, .. } => measured,
        }
    }
}

impl fmt::Display for TscFrequency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mhz = |hz: u64| hz / 1_000_000;
        match *self {
            Self::Measured(hz) => write!(f, "{} MHz, measured", mhz(hz)),
            Self::Cpuid { hz, measured } => {
                write!(f, "{} MHz, cpuid (measured {} MHz)", mhz(hz), mhz(measured))
            }
            Self::Disagreement { measured, cpuid } => write!(
                f,
                "{} MHz, measured (cpuid {} MHz ignored)",
                mhz(measured),
                mhz(cpuid)
            ),
        }
    }
}

/// Mesure du TSC hors de [`MIN_TSC_HZ`]..=[`MAX_TSC_HZ`] (0 : pas de
/// mesure).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImplausibleTsc(pub u64);

impl fmt::Display for ImplausibleTsc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "implausible TSC frequency {} Hz", self.0)
    }
}

/// Fréquence du TSC à employer, d'après la mesure du chargeur `measured`
/// et `CPUID` (`cpuid`, 0 s'il ne donne rien). La mesure est la base de
/// temps : elle doit être vraisemblable. `CPUID` n'est retenu que s'il
/// s'en écarte de [`TSC_AGREEMENT_PERCENT`] au plus (il est alors plus
/// précis qu'une mesure de 10 ms) ; au-delà, la mesure l'emporte et le
/// désaccord est dit (un hyperviseur qui met à l'échelle le TSC de
/// l'invité sans corriger `CPUID` ne trompe pas le noyau).
pub fn choose_tsc_hz(measured: u64, cpuid: u64) -> Result<TscFrequency, ImplausibleTsc> {
    if !(MIN_TSC_HZ..=MAX_TSC_HZ).contains(&measured) {
        return Err(ImplausibleTsc(measured));
    }
    if cpuid == 0 {
        return Ok(TscFrequency::Measured(measured));
    }
    let tolerance = u128::from(measured) * u128::from(TSC_AGREEMENT_PERCENT) / 100;
    if u128::from(measured.abs_diff(cpuid)) <= tolerance {
        Ok(TscFrequency::Cpuid {
            hz: cpuid,
            measured,
        })
    } else {
        Ok(TscFrequency::Disagreement { measured, cpuid })
    }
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

/// Vrai si au moins `cycles` cycles séparent `from` de `now`, compteur
/// rebouclé compris. Un `now` un peu avant `from` (compteur d'un autre cœur)
/// n'est pas une attente finie. `cycles` : moins de 2^63.
pub fn elapsed(from: u64, now: u64, cycles: u64) -> bool {
    let since = now.wrapping_sub(from).cast_signed();
    since >= 0 && since.cast_unsigned() >= cycles
}

#[cfg(test)]
mod tests;
