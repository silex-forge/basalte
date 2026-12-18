//! Horloge monotone lisible sans appel au noyau (0.15.0, demande A24 de
//! Pyrite) : la page [`CLOCK_PAGE`], en lecture seule dans chaque
//! processus, porte l'origine et la conversion du TSC qu'emploie
//! `clock_now(0)` ; [`clock_read`] en tire exactement la même valeur.
//!
//! Disposition (mots de 64 bits, petit-boutiste) : séquence
//! ([`CLOCK_SEQUENCE`], paire quand la page est stable), drapeaux
//! ([`CLOCK_FLAGS`]), TSC à l'entrée du noyau ([`CLOCK_START_TSC`]), puis
//! les trois mots de [`TscScale::parts`] ([`CLOCK_SCALE`]), puis, depuis
//! 0.20.0 (demande K4), l'origine UTC ([`CLOCK_UTC_BASE`] : l'heure murale
//! en ns depuis 1970 quand l'horloge monotone valait 0), valide avec
//! [`CLOCK_UTC`]. Le reste de la page est nul. Aucune donnée propre à un processus : la même page est
//! projetée partout.

use crate::USER_END;

/// Adresse de la page de l'horloge dans chaque espace : la dernière page
/// sous le trou canonique, hors de ce qu'un processus peut projeter
/// ([`USER_END`] exclu) ; lecture seule et jamais exécutable (le `sysret`
/// vers l'adresse suivante, raison de la garder hors des projections, ne
/// peut donc pas venir d'elle). Projetée à la première lecture.
pub const CLOCK_PAGE: u64 = USER_END;
/// Octet du mot de séquence : impair pendant une écriture du noyau.
pub const CLOCK_SEQUENCE: u64 = 0;
/// Octet du mot des drapeaux ([`CLOCK_TSC`], [`CLOCK_INVARIANT`]).
pub const CLOCK_FLAGS: u64 = 8;
/// Octet du TSC lu à l'entrée du noyau, origine de `clock_now(0)`.
pub const CLOCK_START_TSC: u64 = 16;
/// Octet des trois mots de la conversion ([`TscScale::parts`]).
pub const CLOCK_SCALE: u64 = 24;
/// Octet de l'origine UTC (0.20.0) : heure murale = horloge monotone +
/// origine, valide si [`CLOCK_UTC`].
pub const CLOCK_UTC_BASE: u64 = 48;
/// Mots utiles de la page.
pub const CLOCK_WORDS: usize = 7;
/// La page donne l'horloge de `clock_now(0)` : sans lui, appeler le noyau.
pub const CLOCK_TSC: u64 = 1 << 0;
/// Renseignement : `CPUID` annonce un TSC invariant (fréquence constante,
/// compté dans tous les états). L'horloge du noyau lit le même TSC avec
/// ou sans lui : ce bit ne change pas la lecture.
pub const CLOCK_INVARIANT: u64 = 1 << 1;
/// La page donne l'heure murale ([`CLOCK_UTC_BASE`], 0.20.0) : sans
/// lui, `clock_now(1)`.
pub const CLOCK_UTC: u64 = 1 << 2;
/// Lectures tentées par [`clock_read`] avant de rendre la main à l'appel.
pub const CLOCK_TRIES: usize = 64;

/// Lit l'horloge de la page : `word(i)` rend le mot `i` (chargement
/// `Acquire`), `tsc()` le compteur (`lfence; rdtsc`). `None` si la page ne
/// la donne pas ([`CLOCK_TSC`] absent) ou reste en cours d'écriture après
/// [`CLOCK_TRIES`] lectures : l'appelant prend alors `clock_now(0)`.
pub fn clock_read(word: impl FnMut(usize) -> u64, tsc: impl FnMut() -> u64) -> Option<u64> {
    read(word, tsc).map(|(ns, _)| ns)
}

/// Heure murale de la page (0.20.0) : horloge monotone plus l'origine
/// UTC, saturée ; `None` sans [`CLOCK_UTC`] ou comme [`clock_read`] :
/// l'appelant prend alors `clock_now(1)`.
pub fn clock_read_utc(word: impl FnMut(usize) -> u64, tsc: impl FnMut() -> u64) -> Option<u64> {
    let (ns, utc) = read(word, tsc)?;
    utc.map(|base| base.saturating_add(ns))
}

/// Un état entier de la page : horloge monotone et origine UTC publiée.
fn read(
    mut word: impl FnMut(usize) -> u64,
    mut tsc: impl FnMut() -> u64,
) -> Option<(u64, Option<u64>)> {
    let at = |offset: u64| (offset / 8) as usize;
    for _ in 0..CLOCK_TRIES {
        let sequence = word(at(CLOCK_SEQUENCE));
        if sequence & 1 != 0 {
            core::hint::spin_loop();
            continue;
        }
        let flags = word(at(CLOCK_FLAGS));
        let start = word(at(CLOCK_START_TSC));
        let s = at(CLOCK_SCALE);
        let scale = TscScale::from_parts([word(s), word(s + 1), word(s + 2)]);
        let base = word(at(CLOCK_UTC_BASE));
        let now = tsc();
        if word(at(CLOCK_SEQUENCE)) != sequence {
            continue;
        }
        if flags & CLOCK_TSC == 0 {
            return None;
        }
        let utc = (flags & CLOCK_UTC != 0).then_some(base);
        return Some((scale.ns(now.saturating_sub(start)), utc));
    }
    None
}

/// Mots de la page pour une origine `start_tsc` et une fréquence `tsc_hz`
/// (0 : pas d'horloge, [`CLOCK_TSC`] absent), séquence `sequence` (paire),
/// origine UTC `utc_base` ([`CLOCK_UTC`] si présente).
pub fn clock_words(
    sequence: u64,
    start_tsc: u64,
    tsc_hz: u64,
    invariant: bool,
    utc_base: Option<u64>,
) -> [u64; CLOCK_WORDS] {
    let mut flags = 0;
    if tsc_hz != 0 {
        flags |= CLOCK_TSC;
    }
    if invariant {
        flags |= CLOCK_INVARIANT;
    }
    if utc_base.is_some() {
        flags |= CLOCK_UTC;
    }
    let [d, v, shift] = TscScale::new(tsc_hz).parts();
    [
        sequence,
        flags,
        start_tsc,
        d,
        v,
        shift,
        utc_base.unwrap_or(0),
    ]
}

/// Conversion des cycles du TSC en nanosecondes sans division à l'usage
/// (partie C du jalon 1.6) : `floor(cycles × 10⁹ / hz)` par la division
/// d'un mot double par un mot à diviseur fixe de Möller et Granlund
/// (« Improved division by invariant integers », 2011, algorithme 4), dont
/// la réciproque est calculée une fois par [`TscScale::new`]. Le résultat est
/// exactement celui de `basalte_sched::elapsed_ns` (même saturation, 0 pour une fréquence
/// nulle) : prouvé par propriété contre la division sur toute la plage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TscScale {
    /// Fréquence décalée à gauche jusqu'à son bit de poids fort (0 : nulle).
    d: u64,
    /// Réciproque : `floor((2¹²⁸ − 1) / d) − 2⁶⁴`.
    v: u64,
    /// Décalage de normalisation (zéros de tête de la fréquence).
    shift: u32,
}

impl TscScale {
    /// Conversion d'une fréquence nulle : toujours 0.
    pub const ZERO: Self = Self {
        d: 0,
        v: 0,
        shift: 0,
    };

    /// Conversion à `hz` cycles par seconde (une division sur 128 bits).
    pub const fn new(hz: u64) -> Self {
        if hz == 0 {
            return Self::ZERO;
        }
        let shift = hz.leading_zeros();
        let d = hz << shift;
        Self {
            d,
            v: (u128::MAX / d as u128 - (1 << 64)) as u64,
            shift,
        }
    }

    /// Mots de la conversion, pour la ranger dans des atomiques.
    pub const fn parts(self) -> [u64; 3] {
        [self.d, self.v, self.shift as u64]
    }

    /// Conversion rangée par [`TscScale::parts`] ; d'autres mots donnent un
    /// résultat sans signification (jamais de faute).
    pub const fn from_parts(parts: [u64; 3]) -> Self {
        Self {
            d: parts[0],
            v: parts[1],
            shift: (parts[2] & 63) as u32,
        }
    }

    /// `floor(cycles × 10⁹ / hz)`, saturé à `u64::MAX` : deux
    /// multiplications et au plus deux corrections.
    pub const fn ns(self, cycles: u64) -> u64 {
        if self.d == 0 {
            return 0;
        }
        let n = cycles as u128 * 1_000_000_000;
        // Le numérateur normalisé doit tenir sur 128 bits et son mot haut
        // rester sous `d`, sinon le quotient dépasse 64 bits.
        if self.shift > 0 && n >> (128 - self.shift) != 0 {
            return u64::MAX;
        }
        let u = n << self.shift;
        let (u1, u0) = ((u >> 64) as u64, u as u64);
        if u1 >= self.d {
            return u64::MAX;
        }
        let q = (self.v as u128 * u1 as u128).wrapping_add(u);
        let mut q1 = ((q >> 64) as u64).wrapping_add(1);
        let q0 = q as u64;
        let mut r = u0.wrapping_sub(q1.wrapping_mul(self.d));
        if r > q0 {
            q1 = q1.wrapping_sub(1);
            r = r.wrapping_add(self.d);
        }
        if r >= self.d {
            q1 += 1;
        }
        q1
    }
}
