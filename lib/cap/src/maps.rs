//! Table triée des projections d'un processus (jalon 1.5, tâche 5) : les
//! enregistrements de projection, rangés par adresse de début croissante
//! dans au plus `MAP_INDEX_PAGES` pages de 512 mots, prises au compte du
//! processus quand la table grandit et rendues quand elle rétrécit.
//! Recherche par dichotomie (`basalte_uspace::lower_bound`, au plus 13
//! comparaisons pour 4 096 projections) ; insertion et retrait déplacent
//! la suite de la table (au plus `MAX_MAPPINGS` mots). Au plus
//! `MAX_MAPPINGS` projections : `Exhausted` au-delà.
//!
//! Les indices viennent d'une dichotomie bornée par le nombre de
//! projections, jamais d'une valeur de l'espace utilisateur.

use basalte_uspace::{MAX_MAPPINGS, lower_bound};

use crate::layout::*;
use crate::{Error, Kernel, Machine, PAGE};

impl<M: Machine> Kernel<M> {
    /// Nombre de projections de `p`.
    pub(crate) fn map_count(&self, p: u64) -> u64 {
        self.r(p + P_MAP_COUNT)
    }

    /// Mot de la case `i` de la table de `p` (page existante).
    fn index_word(&self, p: u64, i: u64) -> u64 {
        let page = self.r(p + P_MAP_INDEX + 8 * (i / MAP_INDEX_ENTRIES));
        page + 8 * (i % MAP_INDEX_ENTRIES)
    }

    /// Enregistrement de la projection `i` (0 ≤ `i` < nombre) de `p`.
    pub(crate) fn map_at(&self, p: u64, i: u64) -> u64 {
        self.r(self.index_word(p, i))
    }

    /// Premier indice dont la projection commence à `va` ou après.
    pub(crate) fn map_lower_bound(&self, p: u64, va: u64) -> u64 {
        let n = self.map_count(p) as usize;
        lower_bound(n, va, |i| self.r(self.map_at(p, i as u64) + MAP_START)) as u64
    }

    /// Fin (exclue) de la projection `rec`.
    pub(crate) fn map_end(&self, rec: u64) -> u64 {
        self.r(rec + MAP_START) + self.r(rec + MAP_PAGES) * PAGE
    }

    /// Range `rec` à l'indice `i` de la table de `p` (la suite glisse d'une
    /// case). `Exhausted` à `MAX_MAPPINGS` ; une page neuve de la table est
    /// débitée à `p` (`QuotaExceeded`, `OutOfMemory` : rien n'a changé).
    pub(crate) fn map_insert(&mut self, p: u64, i: u64, rec: u64) -> Result<(), Error> {
        let n = self.map_count(p);
        if n >= MAX_MAPPINGS {
            return Err(Error::Exhausted);
        }
        if n.is_multiple_of(MAP_INDEX_ENTRIES) {
            let page = self.take_frame(p)?;
            self.w(p + P_MAP_INDEX + 8 * (n / MAP_INDEX_ENTRIES), page);
        }
        let mut j = n;
        while j > i {
            let prev = self.map_at(p, j - 1);
            let word = self.index_word(p, j);
            self.w(word, prev);
            j -= 1;
        }
        let word = self.index_word(p, i);
        self.w(word, rec);
        self.w(p + P_MAP_COUNT, n + 1);
        Ok(())
    }

    /// Remplace l'enregistrement de la case `i` (0 ≤ `i` < nombre) de `p`.
    pub(crate) fn map_set(&mut self, p: u64, i: u64, rec: u64) {
        let word = self.index_word(p, i);
        self.w(word, rec);
    }

    /// Retire de la table de `p` les projections d'indices `[lo, hi)` (les
    /// enregistrements restent à l'appelant) ; les pages devenues vides
    /// reviennent au compte de `p`.
    pub(crate) fn map_remove(&mut self, p: u64, lo: u64, hi: u64) {
        let n = self.map_count(p);
        let k = hi - lo;
        for j in lo..n - k {
            let next = self.map_at(p, j + k);
            let word = self.index_word(p, j);
            self.w(word, next);
        }
        let left = n - k;
        self.w(p + P_MAP_COUNT, left);
        let kept = left.div_ceil(MAP_INDEX_ENTRIES);
        for page in kept..n.div_ceil(MAP_INDEX_ENTRIES) {
            let slot = p + P_MAP_INDEX + 8 * page;
            let frame = self.r(slot);
            self.w(slot, 0);
            self.give_frame(p, frame);
        }
    }
}
