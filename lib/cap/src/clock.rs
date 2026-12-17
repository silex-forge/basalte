//! Page de l'horloge (0.15.0, demande A24 de Pyrite) : une trame gardée
//! par le noyau, où il publie l'origine et la conversion du TSC de
//! `clock_now(0)` (`basalte_abi::clock_words`), projetée en lecture seule
//! à `CLOCK_PAGE` dans tout espace à sa première lecture.
//!
//! La projection n'est pas un enregistrement : rien n'est débité au
//! processus que les tables qui la mènent, rendues avec les autres à son
//! démontage ; la trame, elle, ne revient jamais à l'allocateur. Aucune
//! donnée propre à un processus n'y est écrite.

use basalte_abi::{ACCESS_EXECUTE, ACCESS_WRITE, CLOCK_PAGE, CLOCK_WORDS, clock_words};
use basalte_memobj::{Cache, pte};

use crate::{Error, Kernel, Machine, PAGE, ProcessRef};

impl<M: Machine> Kernel<M> {
    /// Pose la page de l'horloge dans la trame `frame` (nulle, gardée pour
    /// toujours par l'appelant) : origine `start_tsc`, fréquence `tsc_hz`
    /// (0 : pas d'horloge publiée, chaque lecture passe par l'appel),
    /// `invariant` si `CPUID` annonce un TSC invariant. Une fois, avant le
    /// premier processus : `Busy` ensuite ; `InvalidArgument` pour une
    /// trame nulle ou non alignée.
    pub fn install_clock(
        &mut self,
        frame: u64,
        start_tsc: u64,
        tsc_hz: u64,
        invariant: bool,
    ) -> Result<(), Error> {
        if frame == 0 || !frame.is_multiple_of(PAGE) {
            return Err(Error::InvalidArgument);
        }
        if self.clock_frame != 0 {
            return Err(Error::Busy);
        }
        // Séquence impaire, mots, puis paire : un lecteur ne garde jamais
        // un mélange (aucun ne lit encore : la règle vaut pour un futur
        // réétalonnage).
        self.w(frame, 1);
        let words: [u64; CLOCK_WORDS] = clock_words(2, start_tsc, tsc_hz, invariant);
        for (i, word) in words.iter().enumerate().skip(1) {
            self.w(frame + 8 * i as u64, *word);
        }
        self.w(frame, words[0]);
        self.clock_frame = frame;
        Ok(())
    }

    /// Faute à `CLOCK_PAGE` (page posée) : une lecture absente projette la
    /// trame en lecture seule, jamais exécutable ; toute écriture ou
    /// exécution, ou une page déjà là, est `AccessDenied`.
    pub(crate) fn clock_fault(&mut self, p: u64, access: u64) -> Result<(), Error> {
        if access & (ACCESS_WRITE | ACCESS_EXECUTE) != 0 {
            return Err(Error::AccessDenied);
        }
        if let Some(entry) = self.entry(p, CLOCK_PAGE) {
            return crate::aspace::taken_before(entry, access);
        }
        let slot = self.ensure_leaf_slot(p, CLOCK_PAGE)?;
        self.w(slot, pte(self.clock_frame, 0, Cache::WriteBack));
        Ok(())
    }

    /// Trame de la page de l'horloge (0 avant [`Kernel::install_clock`]).
    pub fn clock_frame(&self) -> u64 {
        self.clock_frame
    }

    /// Vrai si la page de l'horloge est projetée dans l'espace de `p`.
    pub fn clock_mapped(&self, p: &ProcessRef) -> bool {
        self.entry(p.0, CLOCK_PAGE).is_some()
    }
}
