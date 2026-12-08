//! APIC local, sans accès au matériel : registres (décalages xAPIC et MSR
//! x2APIC), choix du mode, valeurs à écrire, registre IRR, entrée de la PAT
//! des pages non cachables, étalonnage de la minuterie par le TSC et
//! verdict sur ses battements. Le noyau fait les accès.
//!
//! Références : Intel SDM vol. 3A (253668-093), 13.4.4 et figure 13-5
//! (`IA32_APIC_BASE`), tableau 13-1 (registres xAPIC), 13.12.1, figure
//! 13-26 et tableau 13-6 (x2APIC), 13.12.5 (transitions d'état), figure
//! 13-8 (LVT), 13.5.4 et figure 13-10 (minuterie, diviseur), 13.8.4 (IRR), 13.9 et figure 13-23 (registre du vecteur
//! parasite), 14.12.3 et 14.12.4, tableaux 14-11 et 14-12 (PAT) ; vol. 2A,
//! `CPUID` feuille 01H.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

/// Décalages des registres de l'APIC local dans sa page (mode xAPIC).
pub mod reg {
    /// Identifiant de l'APIC local.
    pub const ID: u32 = 0x20;
    /// Priorité des tâches (TPR).
    pub const TPR: u32 = 0x80;
    /// Fin d'interruption (EOI), en écriture seule.
    pub const EOI: u32 = 0xB0;
    /// Vecteur parasite et activation logicielle (SVR).
    pub const SVR: u32 = 0xF0;
    /// Entrée de la minuterie dans la table des vecteurs locaux (LVT).
    pub const LVT_TIMER: u32 = 0x320;
    /// Entrée de la broche LINT0.
    pub const LVT_LINT0: u32 = 0x350;
    /// Compte initial de la minuterie.
    pub const INITIAL_COUNT: u32 = 0x380;
    /// Compte courant de la minuterie, en lecture seule.
    pub const CURRENT_COUNT: u32 = 0x390;
    /// Diviseur de la minuterie.
    pub const DIVIDE_CONFIG: u32 = 0x3E0;
}

/// MSR du registre de décalage xAPIC `offset` en mode x2APIC :
/// `0x800 + offset / 16`.
pub const fn x2apic_msr(offset: u32) -> u32 {
    0x800 + (offset >> 4)
}

/// MSR `IA32_APIC_BASE`.
pub const IA32_APIC_BASE: u32 = 0x1B;
/// Bit 10 d'`IA32_APIC_BASE` : mode x2APIC (EXTD).
const APIC_BASE_EXTD: u64 = 1 << 10;
/// Bit 11 d'`IA32_APIC_BASE` : APIC activé (EN).
const APIC_BASE_ENABLE: u64 = 1 << 11;
/// Bits 12 à 51 d'`IA32_APIC_BASE` : adresse physique de la page des
/// registres (au plus 52 bits d'adresse physique).
const APIC_BASE_ADDRESS: u64 = 0x000F_FFFF_FFFF_F000;

/// Bit d'`ECX` de la feuille 1 de `CPUID` : x2APIC.
const CPUID_ECX_X2APIC: u32 = 1 << 21;
/// Bit d'`EDX` de la feuille 1 de `CPUID` : APIC local présent.
const CPUID_EDX_APIC: u32 = 1 << 9;

/// Mode d'accès à l'APIC local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApicMode {
    /// Registres atteints par `rdmsr`/`wrmsr`.
    X2Apic,
    /// Registres projetés en mémoire (page de 4 Kio).
    XApic,
}

impl fmt::Display for ApicMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::X2Apic => "x2apic",
            Self::XApic => "xapic",
        })
    }
}

/// Mode retenu d'après la feuille 1 de `CPUID` (`ecx`, `edx`) : x2APIC
/// s'il est offert, sinon xAPIC ; `None` sans APIC local.
pub fn choose_mode(leaf1_ecx: u32, leaf1_edx: u32) -> Option<ApicMode> {
    if leaf1_edx & CPUID_EDX_APIC == 0 {
        None
    } else if leaf1_ecx & CPUID_ECX_X2APIC != 0 {
        Some(ApicMode::X2Apic)
    } else {
        Some(ApicMode::XApic)
    }
}

/// Adresse physique de la page des registres, lue dans `IA32_APIC_BASE`.
pub fn apic_base_address(msr: u64) -> u64 {
    msr & APIC_BASE_ADDRESS
}

/// Vrai si `IA32_APIC_BASE` dit l'APIC activé (EN).
pub fn apic_enabled(msr: u64) -> bool {
    msr & APIC_BASE_ENABLE != 0
}

/// `IA32_APIC_BASE` passé en mode x2APIC : EN et EXTD à 1, le reste
/// gardé. Passer de xAPIC (EN = 1, EXTD = 0) à x2APIC est permis ; le
/// retour ne l'est pas sans désactiver l'APIC (SDM vol. 3A, 13.12.5).
pub fn with_x2apic(msr: u64) -> u64 {
    msr | APIC_BASE_ENABLE | APIC_BASE_EXTD
}

/// Bit 8 du SVR : APIC activé par le logiciel.
const SVR_ENABLE: u32 = 1 << 8;

/// Valeur du SVR : APIC activé, interruptions parasites sur `vector`.
pub fn spurious_register(vector: u8) -> u32 {
    SVR_ENABLE | u32::from(vector)
}

/// Bit 16 d'une entrée de la LVT : masquée.
pub const LVT_MASKED: u32 = 1 << 16;
/// Décalage du registre IRR qui porte le vecteur `vector` et masque de
/// son bit : 32 vecteurs par registre, de 0x200 (vecteurs 0 à 31) à 0x270
/// (224 à 255). Un bit à 1 : interruption acceptée par l'APIC, pas encore
/// servie (SDM vol. 3A, 13.8.4).
pub fn irr_bit(vector: u8) -> (u32, u32) {
    let v = u32::from(vector);
    (0x200 + 0x10 * (v / 32), 1 << (v % 32))
}

/// MSR `IA32_PAT` : huit types de mémoire, un par octet (3 bits).
pub const IA32_PAT: u32 = 0x277;
/// Entrée de la PAT que choisit une page avec `PCD = PWT = 1` (et le bit
/// PAT à 0) : PAT3 (SDM vol. 3A, tableau 14-11) ; UC après la réinitialisation
/// (tableau 14-12).
pub const UNCACHED_PAT_INDEX: u32 = 3;
/// Type de mémoire « non cachable » (UC) dans une entrée de la PAT.
pub const PAT_UC: u8 = 0x00;

/// Type de mémoire de l'entrée `index` (0 à 7) de la PAT `pat`.
pub fn pat_entry(pat: u64, index: u32) -> u8 {
    ((pat >> (8 * index)) & 0x7) as u8
}

// --- Minuterie ----------------------------------------------------------------

/// Bits 17 et 18 de l'entrée de la minuterie à `01` : périodique (à `00` :
/// une fois).
const LVT_TIMER_PERIODIC: u32 = 1 << 17;

/// Entrée de la minuterie : périodique, non masquée, livraison fixe sur
/// `vector`.
pub fn lvt_timer_periodic(vector: u8) -> u32 {
    LVT_TIMER_PERIODIC | u32::from(vector)
}

/// Entrée de la minuterie pendant l'étalonnage : une fois, masquée (le
/// compte décroît sans qu'aucune interruption ne parte ; l'étalonnage
/// vérifie qu'il décroît).
pub fn lvt_timer_one_shot_masked(vector: u8) -> u32 {
    LVT_MASKED | u32::from(vector)
}

/// Diviseur de la minuterie : par 16 (bits 0, 1 et 3 du registre à
/// `011`, SDM vol. 3A, figure 13-10).
pub const DIVIDE_BY_16: u32 = 0b0011;

/// Échantillons d'étalonnage.
pub const CALIBRATION_SAMPLES: usize = 4;
/// Durée d'un échantillon d'étalonnage, mesurée au TSC : 5 ms.
pub const CALIBRATION_US: u64 = 5_000;

/// Lecture du compte courant de la minuterie encadrée par deux lectures du
/// TSC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub tsc_before: u64,
    pub count: u32,
    pub tsc_after: u64,
}

impl Reading {
    /// Incertitude sur l'instant de la lecture, en cycles du TSC.
    fn spread(&self) -> u64 {
        self.tsc_after.saturating_sub(self.tsc_before)
    }

    /// Instant estimé de la lecture : le milieu de l'encadrement.
    fn midpoint(&self) -> u64 {
        self.tsc_before + self.spread() / 2
    }
}

/// Un échantillon d'étalonnage : une lecture au début et une à la fin
/// d'une attente mesurée au TSC, la minuterie décomptant de son côté.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalibrationSample {
    pub start: Reading,
    pub end: Reading,
}

/// Fréquence de la minuterie (décomptes par seconde, diviseur compris)
/// d'après les échantillons `samples` et la fréquence du TSC `tsc_hz` :
/// l'échantillon dont l'encadrement est le plus étroit (le moins touché
/// par une préemption de la machine virtuelle ou une interruption de
/// l'hôte) est retenu. `None` si aucun échantillon n'est possible (le
/// compte doit décroître pendant que le TSC avance).
pub fn timer_hz(samples: &[CalibrationSample], tsc_hz: u64) -> Option<u64> {
    let best = samples
        .iter()
        .filter(|s| s.end.count < s.start.count && s.end.midpoint() > s.start.midpoint())
        .min_by_key(|s| s.start.spread() + s.end.spread())?;
    let counts = u128::from(best.start.count - best.end.count);
    let cycles = u128::from(best.end.midpoint() - best.start.midpoint());
    u64::try_from(counts * u128::from(tsc_hz) / cycles).ok()
}

/// Compte initial de la minuterie pour `ticks_per_second` battements par
/// seconde à `timer_hz` décomptes par seconde, arrondi au plus proche ;
/// `None` s'il est nul ou ne tient pas sur 32 bits.
pub fn initial_count(timer_hz: u64, ticks_per_second: u64) -> Option<u32> {
    if ticks_per_second == 0 {
        return None;
    }
    let count =
        (u128::from(timer_hz) + u128::from(ticks_per_second) / 2) / u128::from(ticks_per_second);
    u32::try_from(count).ok().filter(|&c| c != 0)
}

// --- Battements -----------------------------------------------------------------

/// Battements par seconde : un toutes les 10 ms (résolution des
/// échéances).
pub const TICK_HZ: u64 = 100;
/// Battements comptés par le contrôle de démarrage.
pub const CHECKED_TICKS: u64 = 10;
/// Durée minimale de [`CHECKED_TICKS`] battements, en ms : 20 % sous les
/// 100 ms attendues.
pub const MIN_CHECKED_MS: u64 = 80;
/// Durée maximale de [`CHECKED_TICKS`] battements, en ms : 50 % au-dessus.
pub const MAX_CHECKED_MS: u64 = 150;
/// Battements entre les deux lignes que le scénario `tick-wall` chronomètre
/// à l'horloge de l'hôte : 200, soit 2 s à [`TICK_HZ`].
pub const WALL_CHECK_TICKS: u64 = 200;
/// Fenêtres de [`CHECKED_TICKS`] battements mesurées au plus avant de
/// conclure que la minuterie est fausse.
pub const TICK_CHECK_ATTEMPTS: u32 = 5;

/// Verdict sur une fenêtre de [`CHECKED_TICKS`] battements, avec sa durée
/// en ms (arrondie à l'inférieur, saturée).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickVerdict {
    /// Entre [`MIN_CHECKED_MS`] et [`MAX_CHECKED_MS`].
    Ok(u64),
    /// Moins de [`MIN_CHECKED_MS`] : la minuterie bat trop vite.
    TooFast(u64),
    /// Plus de [`MAX_CHECKED_MS`] : minuterie trop lente, ou battements
    /// perdus pendant que la machine virtuelle n'avait pas le processeur.
    TooSlow(u64),
}

impl TickVerdict {
    /// Durée de la fenêtre, en ms.
    pub fn ms(self) -> u64 {
        match self {
            Self::Ok(ms) | Self::TooFast(ms) | Self::TooSlow(ms) => ms,
        }
    }
}

/// Verdict sur `elapsed` cycles du TSC, à `tsc_hz`, entre l'armement de la
/// minuterie et son [`CHECKED_TICKS`]-ième battement. Ce verdict compare
/// la minuterie au TSC qui l'a étalonnée : il ne dit rien d'une erreur sur
/// `tsc_hz` elle-même, que l'étalonnage reporte sur la période.
pub fn judge_ticks(elapsed: u64, tsc_hz: u64) -> TickVerdict {
    let ms = if tsc_hz == 0 {
        u64::MAX
    } else {
        u64::try_from(u128::from(elapsed) * 1000 / u128::from(tsc_hz)).unwrap_or(u64::MAX)
    };
    if ms < MIN_CHECKED_MS {
        TickVerdict::TooFast(ms)
    } else if ms > MAX_CHECKED_MS {
        TickVerdict::TooSlow(ms)
    } else {
        TickVerdict::Ok(ms)
    }
}

/// Accès du contrôle des battements à la minuterie, fournis par le noyau
/// (et simulés par les tests).
pub trait TickTimer {
    /// Arrête la minuterie, sert le battement qui attendait peut-être,
    /// remet le compte des battements à zéro et met la minuterie en mode
    /// périodique, sans l'armer.
    fn prepare(&mut self);
    /// Lit le TSC.
    fn rdtsc(&mut self) -> u64;
    /// Écrit le compte initial `count` : la minuterie démarre.
    fn start(&mut self, count: u32);
    /// Attend le [`CHECKED_TICKS`]-ième battement et rend le TSC que son
    /// gestionnaire a relevé.
    fn last_tick_tsc(&mut self) -> u64;
}

/// Contrôle de démarrage des battements : arme `timer` au compte `count`
/// et juge la durée de [`CHECKED_TICKS`] battements, jusqu'à
/// [`TICK_CHECK_ATTEMPTS`] fenêtres.
///
/// Le TSC est lu avant l'écriture qui démarre la minuterie : une pause de
/// la machine virtuelle entre les deux, des battements perdus ou un
/// gestionnaire servi en retard ne peuvent qu'allonger la mesure. Un seul
/// écart la raccourcit : un battement de la fenêtre précédente servi après
/// la remise à zéro, au plus une période. Aucune fenêtre hors bornes,
/// d'un côté ou de l'autre, n'est donc un verdict à elle seule : la
/// première fenêtre dans les bornes conclut ; si aucune ne l'est, le
/// verdict est celui de la plus courte, la moins touchée par l'hôte.
pub fn check_ticks(timer: &mut impl TickTimer, count: u32, tsc_hz: u64) -> TickVerdict {
    let mut shortest: Option<TickVerdict> = None;
    for _ in 0..TICK_CHECK_ATTEMPTS {
        timer.prepare();
        let armed = timer.rdtsc();
        timer.start(count);
        let elapsed = timer.last_tick_tsc().wrapping_sub(armed);
        let verdict = judge_ticks(elapsed, tsc_hz);
        if let TickVerdict::Ok(_) = verdict {
            return verdict;
        }
        if shortest.is_none_or(|s| verdict.ms() < s.ms()) {
            shortest = Some(verdict);
        }
    }
    shortest.unwrap_or(TickVerdict::TooSlow(u64::MAX))
}

#[cfg(test)]
mod tests;
