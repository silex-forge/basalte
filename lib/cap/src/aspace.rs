//! Espaces d'adressage des processus : tables de pages à quatre niveaux
//! (moitié haute copiée de celle du noyau), projections de `Memory`
//! (`memory_map`, `memory_unmap`, `memory_protect`), fin d'un espace, et
//! `process_status`. Conception d'ensemble, 4.2 (N9, N11) et 4.4.
//!
//! Chaque projection est un enregistrement de slab payé par le processus
//! dont c'est l'espace, comme les tables qu'elle fait naître. Elle tient
//! une référence sur sa `Memory` : détruire celle-ci vide ses poignées,
//! pas les projections, et ses trames ne reviennent qu'au dernier retrait
//! (N9).

use silex_abi::{ACCESS_EXECUTE, ACCESS_WRITE, ObjectType, PROCESS_CREATED, Rights};
use silex_memobj::{
    self as memobj, Cache, Kind, PTE_TABLE, cache_of, check_access, frame_of, pte,
    rights_of_access, user_range,
};

use crate::layout::*;
use crate::{Error, Kernel, Machine, PAGE, ProcessRef};

/// Ce que rend `process_status` (25).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// État (bits 0 à 7), cause (8 à 15) et vecteur (16 à 23) de la fin.
    pub state: u64,
    /// Code de sortie ou adresse de la faute.
    pub code: u64,
    /// Pages débitées au compte.
    pub used: u64,
    /// Limite du compte.
    pub limit: u64,
    /// Temps de processeur consommé, en nanosecondes (jalon 1.5).
    pub cpu_ns: u64,
    /// Mises en attente pour budget épuisé (jalon 1.5).
    pub budget_waits: u64,
}

/// Indice, dans la table de niveau `level` (4 = racine), de l'entrée qui
/// couvre `va`.
const fn index(va: u64, level: u32) -> u64 {
    (va >> (12 + 9 * (level - 1))) & 0x1FF
}

/// Droits d'une `Memory` qui comptent pour une projection.
const MAPPABLE: Rights = Rights::READ.union(Rights::WRITE).union(Rights::EXECUTE);

impl<M: Machine> Kernel<M> {
    /// Mot de l'entrée de niveau 1 qui couvre `va` dans l'espace de `p`,
    /// si ses tables existent.
    fn leaf_slot(&self, p: u64, va: u64) -> Option<u64> {
        let mut table = self.r(p + P_ASPACE);
        if table == 0 {
            // Processus mort : plus d'espace.
            return None;
        }
        for level in [4, 3, 2] {
            let entry = self.r(table + 8 * index(va, level));
            if entry & 1 == 0 {
                return None;
            }
            table = frame_of(entry);
        }
        Some(table + 8 * index(va, 1))
    }

    /// Comme [`Kernel::leaf_slot`], les tables manquantes prises et
    /// débitées à `p`.
    fn ensure_leaf_slot(&mut self, p: u64, va: u64) -> Result<u64, Error> {
        let root = self.r(p + P_ASPACE);
        let mut table = root;
        for level in [4, 3, 2] {
            let word = table + 8 * index(va, level);
            let entry = self.r(word);
            table = if entry & 1 != 0 {
                frame_of(entry)
            } else {
                let frame = self.take_frame(p)?;
                self.write_table_entry(root, level, va, word, frame | PTE_TABLE);
                frame
            };
        }
        Ok(table + 8 * index(va, 1))
    }

    /// Écrit `value` dans le mot `word` de la table de niveau `level` qui
    /// mène à `va` : au niveau 4, par [`Kernel::write_root_entry`] (les
    /// deux vues si les tables sont isolées). Seul chemin des tables de
    /// la moitié basse vers une entrée de table : une entrée de racine
    /// écrite dans une seule vue laisserait à l'anneau 3 une table rendue.
    fn write_table_entry(&mut self, root: u64, level: u32, va: u64, word: u64, value: u64) {
        if level == 4 {
            debug_assert_eq!(word, root + 8 * index(va, 4));
            self.write_root_entry(root, index(va, 4), value);
        } else {
            self.w(word, value);
        }
    }

    /// Racine des tables de `p` (vivant), à charger dans `CR3` pour
    /// l'exécuter (ordonnanceur du jalon 1.5, autotest du noyau).
    pub fn space_root(&self, p: &ProcessRef) -> Result<u64, Error> {
        Ok(self.r(self.live(p)? + P_ASPACE))
    }

    /// Entrée de la page `va` dans l'espace de `p`, si elle est présente.
    pub fn translate(&self, p: &ProcessRef, va: u64) -> Option<u64> {
        self.entry(p.0, va)
    }

    pub(crate) fn entry(&self, p: u64, va: u64) -> Option<u64> {
        let slot = self.leaf_slot(p, va)?;
        let entry = self.r(slot);
        (entry & 1 != 0).then_some(entry)
    }

    /// Retire les pages `[va, va + pages)` des tables de `p` (une absente
    /// est ignorée), chacune invalidée dans la TLB.
    fn clear_pages(&mut self, p: u64, va: u64, pages: u64) {
        let root = self.r(p + P_ASPACE);
        for i in 0..pages {
            let page = va + i * PAGE;
            if let Some(slot) = self.leaf_slot(p, page) {
                self.w(slot, 0);
                self.machine.invalidate(root, page);
            }
        }
    }

    /// Rend à `p` les tables de la moitié basse devenues vides qui
    /// couvrent `[start, end)` (au plus `MAX_MAP_PAGES` pages : deux
    /// tables de chaque niveau). Chaque entrée retirée est invalidée avant
    /// que sa table ne revienne à l'allocateur (`INVLPG` vide aussi les
    /// caches de structures de pagination du PCID courant, SDM vol. 3A,
    /// 4.10.4.1).
    fn prune(&mut self, p: u64, start: u64, end: u64) {
        const SPAN: u64 = 1 << 21;
        let mut va = start & !(SPAN - 1);
        while va < end {
            self.prune_at(p, va);
            va += SPAN;
        }
    }

    fn prune_at(&mut self, p: u64, va: u64) {
        let root = self.r(p + P_ASPACE);
        // Entrées des niveaux 4, 3 et 2 qui mènent à `va`.
        let mut words = [(0u32, 0u64); 3];
        let mut table = root;
        for (i, level) in [4, 3, 2].into_iter().enumerate() {
            let word = table + 8 * index(va, level);
            let entry = self.r(word);
            if entry & 1 == 0 {
                return;
            }
            words[i] = (level, word);
            table = frame_of(entry);
        }
        // Du niveau 1 vers le haut, tant que la table est vide.
        for &(level, word) in words.iter().rev() {
            let child = frame_of(self.r(word));
            if (0..512).any(|i| self.r(child + 8 * i) != 0) {
                return;
            }
            self.write_table_entry(root, level, va, word, 0);
            self.machine.invalidate(root, va);
            self.give_frame(p, child);
        }
    }

    /// Vrai si une projection de `p` touche `[start, end)`.
    fn overlaps(&self, p: u64, start: u64, end: u64) -> bool {
        let mut rec = self.r(p + P_MAPS);
        while rec != 0 {
            let s = self.r(rec + MAP_START);
            if s < end && start < s + self.r(rec + MAP_PAGES) * PAGE {
                return true;
            }
            rec = self.r(rec + MAP_NEXT);
        }
        false
    }

    /// Trame (ou adresse physique) de la page `index` de `mem`, seul
    /// chemin d'une `Memory` vers une table de pages. Une page de
    /// périphérique passe le contrôle des exclusions
    /// ([`Kernel::device_range`]) ; la racine des périphériques ne donne
    /// aucune trame (`AccessDenied`).
    pub(crate) fn frame_at(&mut self, mem: u64, index: u64) -> Result<u64, Error> {
        match self.mem_kind(mem) {
            Kind::Anonymous | Kind::Window => self.back_frame(mem, index),
            Kind::Device => self.device_range(self.r(mem + M_BASE) + index * PAGE, 1),
            Kind::DeviceRoot => Err(Error::AccessDenied),
            Kind::Arena | Kind::ReadOnlyRam => Ok(self.r(mem + M_BASE) + index * PAGE),
        }
    }

    /// `memory_map(proc, mem, adresse, décalage, pages, accès)` (12). `MAP`
    /// sur les deux ; accès inclus dans les droits `READ`/`WRITE`/`EXECUTE`
    /// de `mem` ; plage alignée dans l'espace utilisateur, sans chevaucher
    /// une projection (`Busy`). Les pages sont présentes dès le retour (la
    /// faute de page du jalon 1.5 n'existe pas encore). Sans quota pour une
    /// table, rien n'est projeté (les tables déjà prises restent).
    #[allow(clippy::too_many_arguments)]
    pub fn sys_memory_map(
        &mut self,
        caller: &ProcessRef,
        proc: u64,
        mem: u64,
        va: u64,
        offset: u64,
        pages: u64,
        access: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        // Les tables et l'enregistrement sont payés par le processus dont
        // c'est l'espace : débiter un autre compte que le sien exige
        // `MANAGE` sur lui (conception, 4.4, ligne 11).
        let pc = self.find_as(caller, proc, ObjectType::Process, Rights::MAP)?;
        if pc.object != caller && !pc.rights.contains(Rights::MANAGE) {
            return Err(Error::AccessDenied);
        }
        let p = self.alive(pc.object)?;
        let mc = self.find_as(caller, mem, ObjectType::Memory, Rights::MAP)?;
        check_access(access)?;
        if !rights_of_access(access).is_subset_of(mc.rights) {
            return Err(Error::AccessDenied);
        }
        let mem = mc.object;
        if access & ACCESS_WRITE != 0 && !self.writable(mem) {
            return Err(Error::AccessDenied);
        }
        self.executable(mem, access)?;
        let end = user_range(va, pages)?;
        memobj::sub_range(self.r(mem + M_PAGES), offset, pages)?;
        if self.r(p + P_ASPACE) == 0 {
            return Err(Error::BadState);
        }
        if self.overlaps(p, va, end) {
            return Err(Error::Busy);
        }
        let rec = self.new_record(p, MAP_SIZE)?;
        let cache = Cache::from_u64(self.r(mem + M_CACHE)).unwrap_or(Cache::Uncached);
        for i in 0..pages {
            let page = va + i * PAGE;
            let filled = self.ensure_leaf_slot(p, page).and_then(|slot| {
                let frame = self.frame_at(mem, offset + i)?;
                Ok((slot, frame))
            });
            match filled {
                Ok((slot, frame)) => self.w(slot, pte(frame, access, cache)),
                Err(e) => {
                    self.clear_pages(p, va, i);
                    self.prune(p, va, end);
                    self.free_record(rec);
                    return Err(e);
                }
            }
        }
        self.w(rec + MAP_START, va);
        self.w(rec + MAP_PAGES, pages);
        self.w(rec + MAP_MEM, mem);
        self.w(rec + MAP_ALLOWED, u64::from((mc.rights & MAPPABLE).bits()));
        self.w(rec + MAP_NEXT, self.r(p + P_MAPS));
        self.w(p + P_MAPS, rec);
        self.hold(mem);
        Ok(())
    }

    /// `memory_unmap(proc, adresse, pages)` (13). `MAP` sur `proc`. Retire
    /// chaque projection contenue dans la plage ; les trous sont ignorés ;
    /// une projection coupée par la plage : `InvalidArgument`, rien retiré.
    pub fn sys_memory_unmap(
        &mut self,
        caller: &ProcessRef,
        proc: u64,
        va: u64,
        pages: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let p = self.target(caller, proc, Rights::MAP)?;
        let end = user_range(va, pages)?;
        let mut rec = self.r(p + P_MAPS);
        while rec != 0 {
            let s = self.r(rec + MAP_START);
            let e = s + self.r(rec + MAP_PAGES) * PAGE;
            if s < end && va < e && (s < va || e > end) {
                return Err(Error::InvalidArgument);
            }
            rec = self.r(rec + MAP_NEXT);
        }
        let mut link = p + P_MAPS;
        let mut rec = self.r(link);
        while rec != 0 {
            let next = self.r(rec + MAP_NEXT);
            let s = self.r(rec + MAP_START);
            if s >= va && s < end {
                self.w(link, next);
                let n = self.r(rec + MAP_PAGES);
                self.clear_pages(p, s, n);
                self.prune(p, s, s + n * PAGE);
                self.drop_mapping(rec);
            } else {
                link = rec + MAP_NEXT;
            }
            rec = next;
        }
        self.drain();
        Ok(())
    }

    /// `memory_protect(proc, adresse, pages, accès)` (14). `MAP` sur
    /// `proc` ; chaque page de la plage projetée (`InvalidArgument`
    /// sinon), l'accès inclus dans les droits de sa projection
    /// (`AccessDenied` sinon) ; rien n'est changé en cas de refus.
    pub fn sys_memory_protect(
        &mut self,
        caller: &ProcessRef,
        proc: u64,
        va: u64,
        pages: u64,
        access: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let p = self.target(caller, proc, Rights::MAP)?;
        check_access(access)?;
        let end = user_range(va, pages)?;
        let wanted = rights_of_access(access);
        let mut covered = 0;
        let mut rec = self.r(p + P_MAPS);
        while rec != 0 {
            let s = self.r(rec + MAP_START);
            let e = s + self.r(rec + MAP_PAGES) * PAGE;
            if s < end && va < e {
                let allowed = Rights::from_bits(self.r(rec + MAP_ALLOWED)).unwrap_or(Rights::NONE);
                let mem = self.r(rec + MAP_MEM);
                if !wanted.is_subset_of(allowed)
                    || access & ACCESS_WRITE != 0 && !self.writable(mem)
                {
                    return Err(Error::AccessDenied);
                }
                self.executable(mem, access)?;
                covered += (e.min(end) - s.max(va)) / PAGE;
            }
            rec = self.r(rec + MAP_NEXT);
        }
        if covered != pages {
            return Err(Error::InvalidArgument);
        }
        let root = self.r(p + P_ASPACE);
        for i in 0..pages {
            let page = va + i * PAGE;
            if let Some(slot) = self.leaf_slot(p, page) {
                let e = self.r(slot);
                self.w(slot, pte(frame_of(e), access, cache_of(e)));
                self.machine.invalidate(root, page);
            }
        }
        Ok(())
    }

    /// Contrôle d'une projection exécutable de `mem` : une `Memory` qu'on
    /// ne peut plus projeter en écriture (genre `ReadOnlyRam`, ou source
    /// scellée) peut l'être ; une `Memory` inscriptible attend le sceau
    /// (compte des projections inscriptibles, tâche 5 du jalon 1.5) :
    /// `NotSupported`. Jamais une trame à la fois inscriptible et
    /// exécutable.
    fn executable(&self, mem: u64, access: u64) -> Result<(), Error> {
        if access & ACCESS_EXECUTE != 0 && self.writable(mem) {
            return Err(Error::NotSupported);
        }
        Ok(())
    }

    /// Rend l'enregistrement `rec` et relâche sa `Memory`.
    fn drop_mapping(&mut self, rec: u64) {
        let mem = self.r(rec + MAP_MEM);
        self.free_record(rec);
        self.release(mem);
    }

    /// Fin de l'espace d'adressage de `p` (mort) : projections relâchées,
    /// tables de la moitié basse et racine rendues à son compte.
    pub(crate) fn drop_address_space(&mut self, p: u64) {
        let root = self.r(p + P_ASPACE);
        if root == 0 {
            return;
        }
        let mut rec = self.r(p + P_MAPS);
        while rec != 0 {
            let next = self.r(rec + MAP_NEXT);
            self.drop_mapping(rec);
            rec = next;
        }
        self.w(p + P_MAPS, 0);
        for i4 in 0..256 {
            let e4 = self.r(root + 8 * i4);
            if e4 & 1 == 0 {
                continue;
            }
            for i3 in 0..512 {
                let e3 = self.r(frame_of(e4) + 8 * i3);
                if e3 & 1 == 0 {
                    continue;
                }
                for i2 in 0..512 {
                    let e2 = self.r(frame_of(e3) + 8 * i2);
                    if e2 & 1 != 0 {
                        self.give_frame(p, frame_of(e2));
                    }
                }
                self.give_frame(p, frame_of(e3));
            }
            self.give_frame(p, frame_of(e4));
        }
        self.w(p + P_ASPACE, 0);
        self.give_root(p, root);
    }

    /// `process_status(proc)` (25). `READ` sur `proc`. Le temps de
    /// processeur et les mises en attente valent 0 jusqu'au jalon 1.5.
    pub fn sys_process_status(&mut self, caller: &ProcessRef, proc: u64) -> Result<Status, Error> {
        let caller = self.live(caller)?;
        let p = self
            .find_as(caller, proc, ObjectType::Process, Rights::READ)?
            .object;
        let a = self.account_of(p);
        Ok(Status {
            state: PROCESS_CREATED,
            code: 0,
            used: a.used,
            limit: a.limit,
            cpu_ns: 0,
            budget_waits: 0,
        })
    }
}
