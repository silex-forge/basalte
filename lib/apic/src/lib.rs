//! APIC local, sans accès au matériel : registres (décalages xAPIC et MSR
//! x2APIC), choix du mode, valeurs à écrire, registre IRR, entrée de la PAT
//! des pages non cachables, étalonnage de la minuterie par le TSC et
//! verdict sur ses battements. Le noyau fait les accès.
//!
//! Références : Intel SDM vol. 3A (253668-093), 13.4.4 et figure 13-5
//! (`IA32_APIC_BASE`), tableau 13-1 (registres xAPIC), 13.12.1, figure
//! 13-26 et tableau 13-6 (x2APIC), 13.12.5 (transitions d'état), figure
//! 13-8 (LVT), 13.5.4 et figure 13-10 (minuterie, diviseur), 13.8.4 (IRR), 13.9 et figure 13-23 (registre du vecteur
//! parasite), 13.11.1 et 13.11.2 (messages MSI), 14.12.3 et 14.12.4,
//! tableaux 14-10 à 14-12 (PAT) ; vol. 2A,
//! `CPUID` feuille 01H.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

pub mod ioapic;

/// Registre de l'APIC local. Ne se construit que dans ce module (les
/// constantes de [`reg`], [`irr_bit`], [`isr_bit`]) : chacun est un
/// décalage de la page de 4 Kio aligné sur 16 (mode xAPIC), et son MSR
/// est `0x800 + décalage / 16` (mode x2APIC), si bien qu'un accès ne peut
/// jamais sortir de la page ni de la plage des MSR de l'APIC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Register(u16);

impl Register {
    /// Décalage dans la page des registres (mode xAPIC).
    pub const fn offset(self) -> u32 {
        self.0 as u32
    }

    /// MSR du registre en mode x2APIC : `0x800 + décalage / 16`.
    pub const fn msr(self) -> u32 {
        0x800 + (self.offset() >> 4)
    }
}

/// Registres de l'APIC local (SDM vol. 3A, tableaux 13-1 et 13-6).
pub mod reg {
    use super::Register;

    /// Identifiant de l'APIC local.
    pub const ID: Register = Register(0x20);
    /// Version, et nombre d'entrées de la LVT moins 1 (bits 16 à 23).
    pub const VERSION: Register = Register(0x30);
    /// Priorité des tâches (TPR).
    pub const TPR: Register = Register(0x80);
    /// Fin d'interruption (EOI), en écriture seule.
    pub const EOI: Register = Register(0xB0);
    /// Vecteur parasite et activation logicielle (SVR).
    pub const SVR: Register = Register(0xF0);
    /// Entrée de la LVT des erreurs machine corrigées (CMCI).
    pub const LVT_CMCI: Register = Register(0x2F0);
    /// Commande d'interruption (ICR), 32 bits bas ; MSR de 64 bits en
    /// x2APIC. L'écriture envoie l'interruption.
    pub const ICR: Register = Register(0x300);
    /// Entrée de la minuterie dans la table des vecteurs locaux (LVT).
    pub const LVT_TIMER: Register = Register(0x320);
    /// Entrée du capteur thermique.
    pub const LVT_THERMAL: Register = Register(0x330);
    /// Entrée des compteurs de performance.
    pub const LVT_PERFORMANCE: Register = Register(0x340);
    /// Entrée de la broche LINT0.
    pub const LVT_LINT0: Register = Register(0x350);
    /// Entrée de la broche LINT1.
    pub const LVT_LINT1: Register = Register(0x360);
    /// Entrée des erreurs internes de l'APIC.
    pub const LVT_ERROR: Register = Register(0x370);
    /// Compte initial de la minuterie.
    pub const INITIAL_COUNT: Register = Register(0x380);
    /// Compte courant de la minuterie, en lecture seule.
    pub const CURRENT_COUNT: Register = Register(0x390);
    /// Diviseur de la minuterie.
    pub const DIVIDE_CONFIG: Register = Register(0x3E0);

    /// Tous les registres nommés.
    pub const ALL: [Register; 16] = [
        ID,
        VERSION,
        TPR,
        EOI,
        SVR,
        LVT_CMCI,
        ICR,
        LVT_TIMER,
        LVT_THERMAL,
        LVT_PERFORMANCE,
        LVT_LINT0,
        LVT_LINT1,
        LVT_ERROR,
        INITIAL_COUNT,
        CURRENT_COUNT,
        DIVIDE_CONFIG,
    ];
}

/// Entrées de la LVT dans l'ordre où les générations les ont ajoutées :
/// les quatre du Pentium, puis compteurs de performance (P6), capteur
/// thermique (Pentium 4), CMCI (Nehalem) (SDM vol. 3A, 13.4.8 et 13.5.1).
const LVT_ENTRIES: [Register; 7] = [
    reg::LVT_TIMER,
    reg::LVT_LINT0,
    reg::LVT_LINT1,
    reg::LVT_ERROR,
    reg::LVT_PERFORMANCE,
    reg::LVT_THERMAL,
    reg::LVT_CMCI,
];

/// Entrées de la LVT qui existent d'après le registre de version `version`
/// (bits 16 à 23 : nombre d'entrées moins 1) : les quatre architecturales
/// au moins, sept au plus. Écrire une entrée absente fait fauter en mode
/// x2APIC (MSR réservé), d'où ce compte.
pub fn lvt_entries(version: u32) -> &'static [Register] {
    let count = ((version >> 16) & 0xFF) as usize + 1;
    &LVT_ENTRIES[..count.clamp(4, LVT_ENTRIES.len())]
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

/// Valeur de l'ICR qui envoie au processeur lui-même une interruption
/// fixe sur `vector` (SDM vol. 3A, figure 13-12 : niveau « assert », bit
/// 14 ; raccourci « soi », bits 18-19 à 01). Sert aux autotests.
pub fn self_interrupt(vector: u8) -> u32 {
    u32::from(vector) | (1 << 14) | (1 << 18)
}

/// Bit 16 d'une entrée de la LVT : masquée.
pub const LVT_MASKED: u32 = 1 << 16;
/// Registre IRR qui porte le vecteur `vector` et masque de son bit : 32
/// vecteurs par registre, de 0x200 (vecteurs 0 à 31) à 0x270 (224 à 255).
/// Un bit à 1 : interruption acceptée par l'APIC, pas encore servie (SDM
/// vol. 3A, 13.8.4).
pub fn irr_bit(vector: u8) -> (Register, u32) {
    vector_bit(0x200, vector)
}

/// Registre ISR qui porte le vecteur `vector` et masque de son bit : de
/// 0x100 à 0x170. Un bit à 1 : interruption servie, fin pas encore
/// signalée (SDM vol. 3A, 13.8.4).
pub fn isr_bit(vector: u8) -> (Register, u32) {
    vector_bit(0x100, vector)
}

/// Bit du vecteur `vector` dans la suite de huit registres qui commence à
/// `base` (0x100 ou 0x200).
fn vector_bit(base: u16, vector: u8) -> (Register, u32) {
    (
        Register(base + 0x10 * u16::from(vector / 32)),
        1 << (vector % 32),
    )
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

/// Type de mémoire « combinaison d'écritures » (WC) dans une entrée de la
/// PAT (SDM vol. 3A, tableau 14-10).
pub const PAT_WC: u8 = 0x01;
/// Entrée de la PAT que choisit le bit PAT seul (`PCD = PWT = 0`) : PAT4
/// (tableau 14-11), WB à la mise sous tension, programmée à `WC` par le
/// noyau pour les mémoires de périphérique qui le demandent.
pub const WRITE_COMBINING_PAT_INDEX: u32 = 4;

/// `pat` dont l'entrée `index` (0 à 7) prend le type `ty` ; les autres
/// entrées ne changent pas, les bits réservés de l'octet sont mis à zéro.
pub fn pat_with(pat: u64, index: u32, ty: u8) -> u64 {
    let shift = 8 * index;
    (pat & !(0xFF << shift)) | (u64::from(ty & 0x7) << shift)
}

/// Identifiant APIC lu dans le registre `reg::ID` valant `raw` (SDM vol.
/// 3A, 13.4.6, figure 13-6) : bits 31 à 24 en xAPIC, les 32 bits en
/// x2APIC.
pub fn apic_id(mode: ApicMode, raw: u32) -> u32 {
    match mode {
        ApicMode::XApic => raw >> 24,
        ApicMode::X2Apic => raw,
    }
}

// --- Interruptions signalées par message -------------------------------------

/// Adresse d'un message MSI vers le cœur d'identifiant APIC `apic_id`
/// (SDM vol. 3A, 13.11.1, figure 13-24) : `0xFEE` en bits 31 à 20,
/// destination physique en bits 19 à 12, sans redirection (`RH = DM = 0`).
/// `None` au-delà de 255 : un identifiant x2APIC plus large ne s'exprime
/// pas sans remappage des interruptions.
pub fn msi_address(apic_id: u32) -> Option<u64> {
    (apic_id <= 0xFF).then(|| 0xFEE0_0000 | u64::from(apic_id) << 12)
}

/// Adresse d'un message MSI au format remappable (VT-d, 5.1.5.2) qui
/// désigne l'entrée `index` de la table de remappage des interruptions :
/// indice 14:0 en bits 19 à 5, bit 15 en bit 2, format remappable en bit
/// 4, `SHV` nul (la donnée n'ajoute rien : 0).
pub fn msi_remapped(index: u16) -> u64 {
    0xFEE0_0000 | u64::from(index & 0x7FFF) << 5 | 1 << 4 | u64::from(index >> 15) << 2
}

/// Donnée d'un message MSI (13.11.2, figure 13-25) : le vecteur en bits 7
/// à 0, livraison fixe (bits 10 à 8 à 0), front montant (bit 15 à 0).
pub fn msi_data(vector: u8) -> u64 {
    u64::from(vector)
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

/// Entrée de la minuterie en service (0.39.0) : une fois, non masquée,
/// livraison fixe sur `vector` ; réarmée à chaque interruption.
pub fn lvt_timer_one_shot(vector: u8) -> u32 {
    u32::from(vector)
}

/// La minuterie de l'APIC local bat-elle toujours, à la même allure, même
/// quand le cœur est au repos profond (ARAT, `CPUID.06H:EAX[2]`) ?
/// `eax(feuille)` ; la feuille 6 n'est lue que si la feuille 0 l'annonce.
pub fn always_running(eax: impl Fn(u32) -> u32) -> bool {
    eax(0) >= 6 && eax(6) & 1 << 2 != 0
}

/// Compte initial de la minuterie « une fois » pour `cycles` du TSC, quand
/// un battement vaut `tick_cycles` du TSC et `tick_count` décomptes :
/// arrondi au-dessus, plus un 4 096e (écart de l'étalonnage : partie un peu
/// tôt, l'interruption ne servirait rien et serait à refaire). Jamais nul,
/// ce qui arrêterait la minuterie. Au plus deux battements.
pub fn one_shot_count(cycles: u64, tick_cycles: u64, tick_count: u32) -> u32 {
    let cycles = u128::from(cycles.min(tick_cycles.saturating_mul(2)));
    let count = (cycles * u128::from(tick_count)).div_ceil(u128::from(tick_cycles.max(1)));
    let count = count + count.div_ceil(4096);
    u32::try_from(count).unwrap_or(u32::MAX).max(1)
}

/// Essais d'armement au plus ([`arm_one_shot`]).
pub const ARM_TRIES: u32 = 3;

/// Arme la minuterie « une fois » pour l'instant `at` du TSC : lit `clock`,
/// écrit le décompte par `write`. Le décompte part de son écriture : si le
/// cœur a été retenu entre les deux (hôte, micrologiciel) plus d'un 200e de
/// battement (50 µs), il finirait en retard d'autant, et il est refait.
/// [`ARM_TRIES`] fois au plus : au-delà, le battement des autres cœurs sert
/// de filet.
///
/// Rend ce que promet le décompte écrit ([`Armed`]).
pub fn arm_one_shot(
    at: u64,
    tick_cycles: u64,
    tick_count: u32,
    mut clock: impl FnMut() -> u64,
    mut write: impl FnMut(u32),
) -> Armed {
    let mut now = clock();
    let mut tries = 1;
    loop {
        let count = one_shot_count(at.saturating_sub(now), tick_cycles, tick_count);
        write(count);
        let after = clock();
        let held = after.saturating_sub(now) > tick_cycles / 200;
        if !held || tries == ARM_TRIES {
            let lasts = u128::from(count) * u128::from(tick_cycles);
            let lasts = lasts.div_ceil(u128::from(tick_count.max(1)));
            let lasts = u64::try_from(lasts).unwrap_or(u64::MAX);
            return Armed {
                fires: after.saturating_add(lasts),
                written: after,
                held,
            };
        }
        (now, tries) = (after, tries + 1);
    }
}

/// Ce que promet une minuterie armée ([`arm_one_shot`]), au TSC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Armed {
    /// Départ, compté depuis l'écriture du décompte.
    pub fires: u64,
    /// Instant de cette écriture, au plus tard.
    pub written: u64,
    /// Le cœur a été retenu à chacun des essais : le retard éventuel est
    /// celui de l'hôte, et `fires` n'est qu'un majorant.
    pub held: bool,
}

impl Armed {
    /// La minuterie voulue pour `at` est-elle mal programmée : en retard de
    /// plus d'un 100e de battement (100 µs) sur `at`, ou sur son écriture si
    /// l'heure était passée, sans que le cœur ait été retenu ? Une
    /// programmation juste en prend la moitié au plus.
    pub fn is_late(self, at: u64, tick_cycles: u64) -> bool {
        !self.held && self.exceeds(at, tick_cycles)
    }

    /// Départ à retenir pour juger ce cœur : `at` si le décompte la tient,
    /// sinon ce qu'il promet, que le cœur ait été retenu ou non.
    pub fn due(self, at: u64, tick_cycles: u64) -> u64 {
        if self.exceeds(at, tick_cycles) {
            self.fires
        } else {
            at
        }
    }

    fn exceeds(self, at: u64, tick_cycles: u64) -> bool {
        self.fires.saturating_sub(at.max(self.written)) > tick_cycles / 100
    }
}

/// Diviseur de la minuterie : par 16 (bits 0, 1 et 3 du registre à
/// `011`, SDM vol. 3A, figure 13-10).
pub const DIVIDE_BY_16: u32 = 0b0011;

/// Échantillons d'étalonnage.
pub const CALIBRATION_SAMPLES: usize = 4;
/// Durée d'un échantillon d'étalonnage, mesurée au TSC : 5 ms.
pub const CALIBRATION_US: u64 = 5_000;
// Une horloge lente (bus de 1 MHz divisé par 16) compte encore 300
// décomptes par fenêtre : un décompte d'erreur pèse moins de 0,4 %.
const _: () = assert!(1_000_000 / 16 * CALIBRATION_US / 1_000_000 >= 300);
// Coût au démarrage : 20 ms au plus, et plusieurs fenêtres pour pouvoir en
// écarter une préemptée.
const _: () = assert!(CALIBRATION_SAMPLES as u64 * CALIBRATION_US <= 20_000);
const _: () = assert!(CALIBRATION_SAMPLES >= 2);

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
/// Battements par seconde du contrôle de démarrage : la minuterie bat
/// pendant le contrôle toutes les 1 ms, au compte tiré du même étalonnage
/// que celui du battement (dix fois plus petit), puis est réarmée à
/// [`TICK_HZ`]. Le contrôle dure ainsi 10 ms au lieu de 100 (constat de
/// la clôture du jalon 1.5 : démarrage au-dessus de la cible de 100 ms).
pub const CHECK_HZ: u64 = 1000;
/// Battements comptés par le contrôle de démarrage, à [`CHECK_HZ`].
pub const CHECKED_TICKS: u64 = 10;
/// Durée minimale de [`CHECKED_TICKS`] battements, en µs : 20 % sous les
/// 10 ms attendues.
pub const MIN_CHECKED_US: u64 = 8_000;
/// Durée maximale de [`CHECKED_TICKS`] battements, en µs : 50 % au-dessus.
pub const MAX_CHECKED_US: u64 = 15_000;
/// Battements entre les deux lignes que le scénario `tick-wall` chronomètre
/// à l'horloge de l'hôte : 200, soit 2 s à [`TICK_HZ`].
pub const WALL_CHECK_TICKS: u64 = 200;
/// Fenêtres de [`CHECKED_TICKS`] battements mesurées au plus avant de
/// conclure que la minuterie est fausse : 20, pour qu'un hôte chargé qui
/// gâche une fenêtre courte de temps en temps ne fasse jamais échouer le
/// démarrage. Au pire 20 fenêtres de 15 ms et plus, 300 ms ; d'ordinaire
/// la première conclut.
pub const TICK_CHECK_ATTEMPTS: u32 = 20;
/// Écart toléré entre deux battements du contrôle, en µs : la part d'un
/// battement dans la plus longue fenêtre tolérée. Si toutes les fenêtres
/// sont trop longues mais que deux battements se sont suivis à cet écart
/// au plus, la minuterie n'est pas lente : des battements ont été perdus
/// ([`TickVerdict::Loaded`]).
pub const MAX_TICK_GAP_US: u64 = MAX_CHECKED_US / CHECKED_TICKS;
/// Attente maximale du dernier battement d'une fenêtre, en µs du TSC : 1 s,
/// soixante fois la plus longue fenêtre tolérée. Passé ce délai la
/// minuterie est tenue pour muette (interruption jamais livrée, LVT
/// masquée, micrologiciel qui a laissé l'APIC dans un autre état) et le
/// contrôle conclut au lieu d'attendre sans fin.
pub const TICK_DEADLINE_US: u64 = 1_000_000;

/// Verdict sur une fenêtre de [`CHECKED_TICKS`] battements, avec sa durée
/// en µs (arrondie à l'inférieur, saturée).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickVerdict {
    /// Entre [`MIN_CHECKED_US`] et [`MAX_CHECKED_US`].
    Ok(u64),
    /// Moins de [`MIN_CHECKED_US`] : la minuterie bat trop vite.
    TooFast(u64),
    /// Plus de [`MAX_CHECKED_US`] : minuterie trop lente, ou battements
    /// perdus pendant que la machine virtuelle n'avait pas le processeur.
    TooSlow(u64),
    /// Toutes les fenêtres ont duré plus de [`MAX_CHECKED_US`] (`us` : la
    /// plus courte), mais deux battements au moins se sont suivis à
    /// `gap_us` µs, [`MAX_TICK_GAP_US`] au plus : la minuterie bat à son
    /// rythme et des battements se perdent, parce qu'un hôte chargé ne
    /// laisse pas le processeur à la machine virtuelle. Le démarrage
    /// continue. Depuis 0.7.16.
    Loaded {
        /// Durée de la plus courte fenêtre, en µs.
        us: u64,
        /// Plus petit écart vu entre deux battements, en µs.
        gap_us: u64,
    },
    /// Le dernier battement n'est pas arrivé en [`TICK_DEADLINE_US`] :
    /// `served` battements servis sur [`CHECKED_TICKS`], `us` attendues.
    NoTick {
        /// Durée de l'attente, en µs.
        us: u64,
        /// Battements servis pendant l'attente.
        served: u64,
    },
}

impl TickVerdict {
    /// Durée de la fenêtre, en µs.
    pub fn us(self) -> u64 {
        match self {
            Self::Ok(us)
            | Self::TooFast(us)
            | Self::TooSlow(us)
            | Self::Loaded { us, .. }
            | Self::NoTick { us, .. } => us,
        }
    }
}

/// Verdict sur `elapsed` cycles du TSC, à `tsc_hz`, entre l'armement de la
/// minuterie et son [`CHECKED_TICKS`]-ième battement. Ce verdict compare
/// la minuterie au TSC qui l'a étalonnée : il ne dit rien d'une erreur sur
/// `tsc_hz` elle-même, que l'étalonnage reporte sur la période.
pub fn judge_ticks(elapsed: u64, tsc_hz: u64) -> TickVerdict {
    let us = if tsc_hz == 0 {
        u64::MAX
    } else {
        u64::try_from(u128::from(elapsed) * 1_000_000 / u128::from(tsc_hz)).unwrap_or(u64::MAX)
    };
    if us < MIN_CHECKED_US {
        TickVerdict::TooFast(us)
    } else if us > MAX_CHECKED_US {
        TickVerdict::TooSlow(us)
    } else {
        TickVerdict::Ok(us)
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
    /// Sert les interruptions en attente, sans jamais attendre, et dit où
    /// en sont les battements.
    fn poll(&mut self) -> TickWait;
}

/// État des battements d'une fenêtre, rendu par [`TickTimer::poll`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickWait {
    /// Le [`CHECKED_TICKS`]-ième battement est servi : TSC relevé par son
    /// gestionnaire.
    Last(u64),
    /// Battements servis jusqu'ici, moins de [`CHECKED_TICKS`].
    Served(u64),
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
///
/// Une minuterie lente et des battements perdus allongent tous deux la
/// fenêtre ; l'écart entre deux battements les départage. Une minuterie
/// lente n'en donne que de longs. Une machine virtuelle privée du
/// processeur perd des battements (ceux qui échoient en son absence n'en
/// font qu'un), mais dès qu'elle tourne plus d'une période elle en voit
/// deux se suivre à leur rythme. Si toutes les fenêtres sont trop longues
/// et que le plus petit écart vu est d'au plus [`MAX_TICK_GAP_US`], le
/// verdict est [`TickVerdict::Loaded`], pas [`TickVerdict::TooSlow`]. Les
/// écarts sont relevés par l'attente elle-même, au TSC, à chaque battement
/// qu'elle voit servi ; plusieurs battements vus d'un coup comptent pour
/// leur écart moyen, qui ne peut que majorer le plus petit. Limite : une
/// minuterie lente sur un hôte chargé peut montrer un écart court (un
/// battement en retard suivi d'un battement à l'heure) et passer pour
/// chargée ; sans vol de processeur, le contrôle reste exact. Trop rapide
/// n'est jamais excusé : le vol ne raccourcit rien.
///
/// L'attente du dernier battement est active et bornée par le TSC
/// ([`TICK_DEADLINE_US`]) : une minuterie muette rend
/// [`TickVerdict::NoTick`] dès la première fenêtre, sans autre essai — dans
/// `hlt`, un processeur que rien ne réveille ne pourrait pas regarder
/// l'heure.
pub fn check_ticks(timer: &mut impl TickTimer, count: u32, tsc_hz: u64) -> TickVerdict {
    let cycles = |us: u64| {
        u64::try_from(u128::from(tsc_hz) * u128::from(us) / 1_000_000).unwrap_or(u64::MAX)
    };
    let mut shortest: Option<TickVerdict> = None;
    let mut shortest_gap = u64::MAX;
    let deadline = cycles(TICK_DEADLINE_US);
    for _ in 0..TICK_CHECK_ATTEMPTS {
        timer.prepare();
        let armed = timer.rdtsc();
        timer.start(count);
        // Dernier battement vu servi, et quand.
        let (mut seen, mut seen_at) = (0, armed);
        let last = loop {
            let (served, now) = match timer.poll() {
                TickWait::Last(tsc) => (CHECKED_TICKS, tsc),
                TickWait::Served(served) => (served, timer.rdtsc()),
            };
            if served > seen {
                let gap = now.wrapping_sub(seen_at) / (served - seen);
                shortest_gap = shortest_gap.min(gap);
                (seen, seen_at) = (served, now);
            }
            if served >= CHECKED_TICKS {
                break now;
            }
            if timer.rdtsc().wrapping_sub(armed) >= deadline {
                return TickVerdict::NoTick {
                    us: TICK_DEADLINE_US,
                    served,
                };
            }
        };
        let elapsed = last.wrapping_sub(armed);
        let verdict = judge_ticks(elapsed, tsc_hz);
        if let TickVerdict::Ok(_) = verdict {
            return verdict;
        }
        if shortest.is_none_or(|s| verdict.us() < s.us()) {
            shortest = Some(verdict);
        }
    }
    match shortest {
        Some(TickVerdict::TooSlow(us)) if shortest_gap <= cycles(MAX_TICK_GAP_US) => {
            let gap_us =
                u64::try_from(u128::from(shortest_gap) * 1_000_000 / u128::from(tsc_hz.max(1)))
                    .unwrap_or(u64::MAX);
            TickVerdict::Loaded { us, gap_us }
        }
        Some(verdict) => verdict,
        None => TickVerdict::TooSlow(u64::MAX),
    }
}

#[cfg(test)]
mod tests;
