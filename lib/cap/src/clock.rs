//! Page de l'horloge (0.15.0, demande A24 de Pyrite) : une trame gardée
//! par le noyau, où il publie l'origine et la conversion du TSC de
//! `clock_now(0)` (`basalte_abi::clock_words`), projetée en lecture seule
//! à `CLOCK_PAGE` dans tout espace à sa première lecture.
//!
//! La projection n'est pas un enregistrement : rien n'est débité au
//! processus que les tables qui la mènent, rendues avec les autres à son
//! démontage ; la trame, elle, ne revient jamais à l'allocateur. Aucune
//! donnée propre à un processus n'y est écrite.
//!
//! Heure murale (0.20.0, demande K4) : le noyau n'en garde qu'un mot,
//! l'origine UTC (heure murale quand l'horloge monotone valait 0), lue au
//! démarrage (RTC, par le `GetTime` du chargeur) et publiée dans la page.
//! Tout processus la lit sans capacité ; seul le détenteur de la capacité
//! de l'heure (`INIT_CLOCK`, `MANAGE`) la règle par `clock_set`.

use basalte_abi::{
    ACCESS_EXECUTE, ACCESS_WRITE, CLOCK_FLAGS, CLOCK_PAGE, CLOCK_SEQUENCE, CLOCK_UTC,
    CLOCK_UTC_BASE, CLOCK_WORDS, INIT_CLOCK, ObjectType, Rights, clock_words,
};
use basalte_memobj::{Cache, pte};

use crate::layout::PW_SIZE;
use crate::{Error, Kernel, Machine, PAGE, ProcessRef};

impl<M: Machine> Kernel<M> {
    /// Pose la page de l'horloge dans la trame `frame` (nulle, gardée pour
    /// toujours par l'appelant) : origine `start_tsc`, fréquence `tsc_hz`
    /// (0 : pas d'horloge publiée, chaque lecture passe par l'appel),
    /// `invariant` si `CPUID` annonce un TSC invariant, origine UTC
    /// `utc_base` si le chargeur a lu l'heure (0.20.0). Une fois, avant le
    /// premier processus : `Busy` ensuite ; `InvalidArgument` pour une
    /// trame nulle ou non alignée.
    pub fn install_clock(
        &mut self,
        frame: u64,
        start_tsc: u64,
        tsc_hz: u64,
        invariant: bool,
        utc_base: Option<u64>,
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
        let words: [u64; CLOCK_WORDS] = clock_words(2, start_tsc, tsc_hz, invariant, utc_base);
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

    /// Pose la capacité de l'heure (0.20.0) à l'indice de départ
    /// `INIT_CLOCK`, avec `MANAGE` (le réglage) et `DUPLICATE` (le don par
    /// `init`).
    pub fn install_wall_clock(&mut self) -> Result<(), Error> {
        let obj = self.new_object(self.root, PW_SIZE, ObjectType::Clock, 0)?;
        self.hold(obj);
        let placed = self.insert_at(
            self.root,
            u64::from(INIT_CLOCK),
            obj,
            ObjectType::Clock,
            Rights::MANAGE | Rights::DUPLICATE,
        );
        self.unless_placed(obj, placed)
    }

    /// `clock_set(capacité, utc_ns)` (78, 0.20.0, demande K4) : `h` doit
    /// désigner la capacité de l'heure avec `MANAGE` ; l'heure murale
    /// devient `utc_ns` à l'instant `now_ns` de l'horloge monotone (une
    /// heure qui précéderait le démarrage : `InvalidArgument`). La nouvelle
    /// origine est republiée dans la page de l'horloge (séquence impaire
    /// pendant l'écriture) et rendue au noyau, qui la garde pour
    /// `clock_now(1)`.
    pub fn sys_clock_set(
        &mut self,
        caller: &ProcessRef,
        h: u64,
        utc_ns: u64,
        now_ns: u64,
    ) -> Result<u64, Error> {
        self.find_as(self.live(caller)?, h, ObjectType::Clock, Rights::MANAGE)?;
        let base = utc_ns.checked_sub(now_ns).ok_or(Error::InvalidArgument)?;
        let frame = self.clock_frame;
        if frame != 0 {
            let sequence = self.r(frame + CLOCK_SEQUENCE);
            self.w(frame + CLOCK_SEQUENCE, sequence + 1);
            let flags = self.r(frame + CLOCK_FLAGS);
            self.w(frame + CLOCK_UTC_BASE, base);
            self.w(frame + CLOCK_FLAGS, flags | CLOCK_UTC);
            self.w(frame + CLOCK_SEQUENCE, sequence + 2);
        }
        Ok(base)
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
