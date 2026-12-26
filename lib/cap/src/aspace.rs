//! Espaces d'adressage des processus : tables de pages à quatre niveaux
//! (moitié haute copiée de celle du noyau), projections de `Memory`
//! (`memory_map`, `memory_unmap`, `memory_protect`). Conception d'ensemble, 4.2 (N9, N11) et 4.4.
//!
//! Chaque projection est un enregistrement de slab payé par le processus
//! dont c'est l'espace, comme les tables qu'elle fait naître. Elle tient
//! une référence sur sa `Memory` : détruire celle-ci vide ses poignées,
//! pas les projections, et ses trames ne reviennent qu'au dernier retrait
//! (N9).

use basalte_abi::{
    ACCESS_EXECUTE, ACCESS_REVOCABLE, ACCESS_WRITE, MAX_LAZY_MAP_PAGES, MAX_MAP_PAGES, ObjectType,
    Rights, USER_END, USER_START,
};
use basalte_memobj::{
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
    /// Pages réservées aux processus qu'il a créés (0.37.0) : rendues par
    /// le mode `PROCESS_STATUS_QUOTA`.
    pub reserved: u64,
    /// Temps de processeur consommé par ses fils, en cycles du TSC (le
    /// noyau le rend en nanosecondes).
    pub cpu_cycles: u64,
    /// Mises en attente pour budget épuisé (jalon 1.5).
    pub budget_waits: u64,
    /// Adresse de l'instruction qui a fauté (0 sans faute) : rendue par
    /// le mode `PROCESS_STATUS_FAULT` de l'appel.
    pub fault_rip: u64,
    /// Identifiant du processus (0.12.0) : rendu par le mode
    /// `PROCESS_STATUS_ID`.
    pub id: u64,
}

/// Indice, dans la table de niveau `level` (4 = racine), de l'entrée qui
/// couvre `va`.
const fn index(va: u64, level: u32) -> u64 {
    (va >> (12 + 9 * (level - 1))) & 0x1FF
}

/// Travail d'un appel sur les tables de pages (plan du jalon 1.5, « Travail
/// borné par appel ») : entrées présentes de niveau 1 écrites ou effacées,
/// et tables parcourues.
pub(crate) const WALK_BUDGET: u64 = 512;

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
    pub(crate) fn ensure_leaf_slot(&mut self, p: u64, va: u64) -> Result<u64, Error> {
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

    /// Parcourt les entrées présentes de niveau 1 qui couvrent `[start,
    /// end)` dans l'espace de `p` : `leaf(k, mot, adresse)` sur chacune,
    /// `table_done(k, adresse)` à la fin de chaque table de niveau 1 (une
    /// adresse qu'elle couvre). Travail borné : au plus [`WALK_BUDGET`]
    /// entrées présentes et [`WALK_BUDGET`] tables (une table de niveau 1
    /// parcourue, ou une entrée absente d'un niveau supérieur sautée avec
    /// tout ce qu'elle couvrirait). Rend l'adresse où le parcours s'arrête
    /// (`end` s'il est fini) ; il avance toujours d'au moins une page.
    ///
    /// Coût réel (relecture du jalon 1.5, mémoire, M3), constant mais
    /// au-delà de « 512 » : une table de niveau 1 se lit en entier même
    /// vide (512 mots), soit au plus 512 × 512 lectures ; `prune_at` à
    /// chaque fin de table relit jusqu'à 3 × 512 mots, soit au plus
    /// 512 × 2 048 ≈ 1 M lectures pour `memory_unmap` ; s'y ajoutent, sur
    /// au plus `MAX_MAPPINGS` (4 096) projections, `drop_mapping` (unmap),
    /// `executable` et `coalesce` (protect). Aucun de ces termes ne dépend
    /// d'une valeur de l'appelant au-delà de ces bornes.
    fn walk(
        &mut self,
        p: u64,
        start: u64,
        end: u64,
        mut leaf: impl FnMut(&mut Self, u64, u64),
        mut table_done: impl FnMut(&mut Self, u64),
    ) -> u64 {
        let root = self.r(p + P_ASPACE);
        let (mut va, mut tables, mut entries) = (start, 0, 0);
        'chunks: while va < end && tables < WALK_BUDGET && entries < WALK_BUDGET {
            tables += 1;
            let mut table = root;
            for level in [4, 3, 2] {
                let entry = self.r(table + 8 * index(va, level));
                if entry & 1 == 0 {
                    // Rien sous cette entrée : saut jusqu'à la suivante.
                    let span = 1u64 << (12 + 9 * (level - 1));
                    va = (va & !(span - 1)) + span;
                    continue 'chunks;
                }
                table = frame_of(entry);
            }
            let stop = (((va >> 21) + 1) << 21).min(end);
            while va < stop && entries < WALK_BUDGET {
                let slot = table + 8 * index(va, 1);
                if self.r(slot) & 1 != 0 {
                    leaf(self, slot, va);
                    entries += 1;
                }
                va += PAGE;
            }
            table_done(self, va - PAGE);
        }
        va.min(end)
    }

    /// Une projection de `p` contient-elle `at` strictement (une coupe à
    /// `at` prendrait un enregistrement payé par `p`) ?
    fn cuts(&self, p: u64, at: u64) -> bool {
        let i = self.map_lower_bound(p, at);
        i > 0 && {
            let rec = self.map_at(p, i - 1);
            self.r(rec + MAP_START) < at && self.map_end(rec) > at
        }
    }

    /// Les coupes à `va` et à `stop` d'un appel de `caller` sur les
    /// projections de `p` : `MANAGE` exigé sur `proc` quand `p` n'est pas
    /// l'appelant (elles débitent son compte, comme `memory_map` ;
    /// relecture du jalon 1.5, mémoire, M1).
    fn may_cut(&self, caller: u64, proc: u64, p: u64, va: u64, stop: u64) -> Result<(), Error> {
        if p != caller && (self.cuts(p, va) || self.cuts(p, stop)) {
            self.target(caller, proc, Rights::MANAGE)?;
        }
        Ok(())
    }

    /// Coupe en deux la projection de `p` qui contient `at` strictement
    /// (rien sinon) : la seconde moitié, un enregistrement neuf payé par
    /// `p`, tient elle aussi la `Memory`. `Exhausted`, `QuotaExceeded`,
    /// `OutOfMemory` : rien n'a changé.
    fn split_at(&mut self, p: u64, at: u64) -> Result<(), Error> {
        let i = self.map_lower_bound(p, at);
        if i == 0 {
            return Ok(());
        }
        let rec = self.map_at(p, i - 1);
        let (start, pages) = (self.r(rec + MAP_START), self.r(rec + MAP_PAGES));
        if self.map_end(rec) <= at {
            return Ok(());
        }
        let head = (at - start) / PAGE;
        let mem = self.r(rec + MAP_MEM);
        let tail = self.new_record(p, self.map_record_size(mem))?;
        if let Err(e) = self.map_insert(p, i, tail) {
            self.free_record(tail);
            return Err(e);
        }
        let access = self.r(rec + MAP_ACCESS);
        self.w(tail + MAP_START, at);
        self.w(tail + MAP_PAGES, pages - head);
        self.w(tail + MAP_MEM, mem);
        self.w(tail + MAP_ALLOWED, self.r(rec + MAP_ALLOWED));
        self.w(tail + MAP_OFFSET, self.r(rec + MAP_OFFSET) + head);
        self.w(tail + MAP_ACCESS, access);
        self.hold(mem);
        self.track_mapping(mem, tail);
        self.w(rec + MAP_PAGES, head);
        if access & ACCESS_WRITE != 0 {
            self.set_writable_pages(rec, head);
            self.set_writable_pages(tail, pages - head);
        }
        Ok(())
    }

    /// Faute de page à `va` dans l'espace de `p` pour l'accès `access`
    /// (`ACCESS_*` : lecture, plus l'écriture ou l'exécution tentée), venue
    /// de l'anneau 3 ou d'une copie du noyau (`usercopy`). Une page absente
    /// d'une projection d'une mémoire anonyme (ou d'une fenêtre) dont
    /// l'accès le permet est prise (trame de la mémoire, mise à zéro à sa
    /// première prise ; ses tables existent depuis `memory_map`, 0.35.0) et
    /// projetée avec l'accès de la projection. La page de l'horloge
    /// (`CLOCK_PAGE`, 0.15.0) se projette en lecture seule à sa première
    /// lecture ([`Kernel::install_clock`]), ses tables manquantes débitées
    /// alors à `p`. Hors de toute projection : `BadAddress` ;
    /// accès refusé ou page déjà présente (violation de droits) :
    /// `AccessDenied` ; sans quota pour une table de l'horloge :
    /// `QuotaExceeded`. Le répartiteur fait mourir le processus sur toute erreur.
    ///
    /// Aucune invalidation : le processeur ne garde en TLB aucune
    /// traduction dont une entrée n'est pas présente (SDM vol. 3A,
    /// 4.10.2.3), ni en cache des structures de pagination une entrée
    /// absente (4.10.3.1) ; la page était absente, rien ne la traduit. Avec
    /// les tables isolées, la même règle vaut pour la vue utilisateur, sous
    /// l'autre PCID.
    pub fn user_fault(&mut self, p: &ProcessRef, va: u64, access: u64) -> Result<(), Error> {
        let p = self.live(p)?;
        if self.r(p + P_ASPACE) != 0
            && va & !(PAGE - 1) == basalte_abi::CLOCK_PAGE
            && self.clock_frame != 0
        {
            return self.clock_fault(p, access);
        }
        if self.r(p + P_ASPACE) == 0 || !(USER_START..USER_END).contains(&va) {
            return Err(Error::BadAddress);
        }
        let page = va & !(PAGE - 1);
        // Dernière projection qui commence à `page` ou avant.
        let i = self.map_lower_bound(p, page + 1);
        if i == 0 {
            return Err(Error::BadAddress);
        }
        let rec = self.map_at(p, i - 1);
        if self.map_end(rec) <= page {
            return Err(Error::BadAddress);
        }
        let allowed = self.r(rec + MAP_ACCESS);
        let mem = self.r(rec + MAP_MEM);
        if self.recalled(mem) {
            // En cours de révocation (0.38.0) : rien de neuf n'y naît.
            return Err(Error::BadAddress);
        }
        if access & !allowed != 0 || !matches!(self.mem_kind(mem), Kind::Anonymous | Kind::Window) {
            return Err(Error::AccessDenied);
        }
        if let Some(entry) = self.entry(p, page) {
            return taken_before(entry, access);
        }
        let index = self.r(rec + MAP_OFFSET) + (page - self.r(rec + MAP_START)) / PAGE;
        let slot = self.ensure_leaf_slot(p, page)?;
        let frame = self.back_frame(mem, index)?;
        let cache = Cache::from_u64(self.r(mem + M_CACHE)).unwrap_or(Cache::Uncached);
        self.w(slot, pte(frame, allowed, cache));
        Ok(())
    }

    /// Tables que [`Kernel::reserve_tables`] prendrait pour `[va, end)` :
    /// compter ne prend ni ne met à zéro aucune trame (au plus trois
    /// lectures par tranche de 2 Mio).
    fn missing_tables(&self, p: u64, va: u64, end: u64) -> u64 {
        let root = self.r(p + P_ASPACE);
        let mut missing = 0;
        // Une table manque si l'entrée de niveau `level` qui la désigne est
        // absente, ou une de celles qui mènent à cette entrée.
        for level in [4, 3, 2] {
            let span = 1u64 << (12 + 9 * (level - 1));
            let mut at = va;
            while at < end {
                let mut table = root;
                let present = (level..=4).rev().all(|l| {
                    let entry = self.r(table + 8 * index(at, l));
                    table = frame_of(entry);
                    entry & 1 != 0
                });
                missing += u64::from(!present);
                at = (at & !(span - 1)) + span;
            }
        }
        missing
    }

    /// Tables de niveaux 3, 2 et 1 qui mènent à chaque page de `[va, end)`
    /// dans l'espace de `p`, les manquantes prises et débitées à `p` (une
    /// par tranche de 2 Mio au plus, [`MAX_LAZY_MAP_PAGES`] bornant
    /// l'appel). `QuotaExceeded` ou `OutOfMemory` : celles déjà prises
    /// restent, à rendre par l'appelant ([`Kernel::prune`]).
    fn reserve_tables(&mut self, p: u64, va: u64, end: u64) -> Result<(), Error> {
        const SPAN: u64 = 1 << 21;
        let mut at = va;
        while at < end {
            self.ensure_leaf_slot(p, at)?;
            at = (at & !(SPAN - 1)) + SPAN;
        }
        Ok(())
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
    /// couvrent `[start, end)` (au plus `MAX_LAZY_MAP_PAGES` pages : 513
    /// tables de niveau 1, deux de chaque niveau au-dessus), aucune
    /// projection n'y restant. Chaque entrée retirée est invalidée avant
    /// que sa table ne revienne à l'allocateur (`INVLPG` vide aussi les
    /// caches de structures de pagination du PCID courant, SDM vol. 3A,
    /// 4.10.4.1).
    fn prune(&mut self, p: u64, start: u64, end: u64) {
        const SPAN: u64 = 1 << 21;
        let mut va = start & !(SPAN - 1);
        while va < end {
            self.prune_at(p, va, (0, 0));
            va += SPAN;
        }
    }

    /// Rend les tables vides qui mènent à `va`, de la table de niveau 1
    /// vers le haut, sauf celle dont l'étendue touche encore une
    /// projection de `p` hors de `gone` (`[début, fin)`, la plage qu'on
    /// retire, dont les projections sont encore inscrites) : une
    /// projection paresseuse garde ses tables, prises à la projection, même
    /// vides (0.35.0).
    fn prune_at(&mut self, p: u64, va: u64, gone: (u64, u64)) {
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
        // Du niveau 1 vers le haut, tant que la table est vide et que son
        // étendue ne sert plus à aucune projection.
        for &(level, word) in words.iter().rev() {
            let child = frame_of(self.r(word));
            if (0..512).any(|i| self.r(child + 8 * i) != 0) {
                return;
            }
            // La table pointée par une entrée de niveau `level` couvre
            // 2^(12 + 9 × (level − 1)) octets.
            let span = 1u64 << (12 + 9 * (level - 1));
            let start = va & !(span - 1);
            if self.overlaps_outside(p, start, start + span, gone) {
                return;
            }
            self.write_table_entry(root, level, va, word, 0);
            self.machine.invalidate(root, va);
            self.give_frame(p, child);
        }
    }

    /// Vrai si une projection de `p` touche `[start, end)` hors de
    /// `gone` (`[début, fin)`, vide si `début >= fin`).
    fn overlaps_outside(&self, p: u64, start: u64, end: u64, gone: (u64, u64)) -> bool {
        let (g0, g1) = gone;
        if g0 >= g1 || g1 <= start || g0 >= end {
            return self.overlaps(p, start, end);
        }
        (start < g0 && self.overlaps(p, start, g0)) || (g1 < end && self.overlaps(p, g1, end))
    }

    /// Vrai si une projection de `p` touche `[start, end)` (`start` <
    /// `end`) : la table est triée et sans chevauchement, seules la
    /// projection qui précède `start` et celle qui suit peuvent toucher.
    fn overlaps(&self, p: u64, start: u64, end: u64) -> bool {
        let i = self.map_lower_bound(p, start);
        (i > 0 && self.map_end(self.map_at(p, i - 1)) > start)
            || (i < self.map_count(p) && self.r(self.map_at(p, i) + MAP_START) < end)
    }

    /// La projection `rec` a désormais `pages` pages inscriptibles : la
    /// source de sa `Memory` compte les projections qui en ont au moins
    /// une (`M_WRITERS`, condition du sceau).
    fn set_writable_pages(&mut self, rec: u64, pages: u64) {
        let old = self.r(rec + MAP_WPAGES);
        self.w(rec + MAP_WPAGES, pages);
        if (old == 0) != (pages == 0) {
            let src = self.source_of(self.r(rec + MAP_MEM));
            let writers = self.r(src + M_WRITERS);
            self.w(
                src + M_WRITERS,
                if pages == 0 { writers - 1 } else { writers + 1 },
            );
        }
    }

    /// Trame (ou adresse physique) de la page `index` de `mem`, seul
    /// chemin d'une `Memory` vers une table de pages. Une page de
    /// périphérique passe le contrôle des exclusions
    /// ([`Kernel::device_range`]) ; la racine des périphériques ne donne
    /// aucune trame (`AccessDenied`).
    ///
    /// Spectre v1 : seule la descente de l'arbre des trames (mémoire
    /// anonyme, fenêtre) charge une adresse qui dépend de l'indice ; elle
    /// le masque ([`Kernel::back_frame`]). Pour les autres genres, l'indice
    /// ne sert qu'à calculer une adresse physique, comparée aux exclusions
    /// (`device_range`) puis écrite dans une entrée de table après le
    /// contrôle de borne de l'appelant : aucun chargement n'en dépend.
    pub(crate) fn frame_at(&mut self, mem: u64, index: u64) -> Result<u64, Error> {
        match self.mem_kind(mem) {
            Kind::Anonymous | Kind::Window => self.back_frame(mem, index),
            Kind::Device => self.device_range(self.r(mem + M_BASE) + index * PAGE, 1),
            Kind::DeviceRoot | Kind::Lent => Err(Error::AccessDenied),
            Kind::Arena | Kind::ReadOnlyRam | Kind::Pinned => {
                Ok(self.r(mem + M_BASE) + index * PAGE)
            }
        }
    }

    /// `memory_map(proc, mem, adresse, décalage, pages, accès)` (12). `MAP`
    /// sur les deux ; accès inclus dans les droits `READ`/`WRITE`/`EXECUTE`
    /// de `mem` ; plage alignée dans l'espace utilisateur, sans chevaucher
    /// une projection (`Busy`). Une mémoire anonyme (ou une fenêtre) est
    /// projetée sans écrire d'entrée, au plus `MAX_LAZY_MAP_PAGES` pages par
    /// appel : ses tables sont prises ici, ses pages à la faute
    /// ([`Kernel::user_fault`]). Les autres genres (sans arbre de trames)
    /// sont présents dès le retour, au plus `MAX_MAP_PAGES` pages par appel
    /// (`InvalidArgument` au-delà). Sans quota pour les tables, rien n'est
    /// projeté ni gardé ; une projection paresseuse est alors refusée avant
    /// d'en prendre une seule. Une mémoire qu'on peut reprendre (0.38.0,
    /// `memory_revoke`) exige `ACCESS_REVOCABLE` dans `accès`
    /// (`AccessDenied` sinon) : qui projette sait qu'il peut fauter.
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
        let accepts = access & ACCESS_REVOCABLE != 0;
        let access = access & !ACCESS_REVOCABLE;
        check_access(access)?;
        if !rights_of_access(access).is_subset_of(mc.rights) {
            return Err(Error::AccessDenied);
        }
        let mem = mc.object;
        if self.tracked(mem) && !accepts {
            return Err(Error::AccessDenied);
        }
        if mem == self.arena {
            // La racine de l'arène autorise et se dérive ; projetée, elle
            // montrerait les tampons de tous les pilotes (0.36.0).
            return Err(Error::AccessDenied);
        }
        if access & ACCESS_WRITE != 0 && !self.writable(mem) {
            return Err(Error::AccessDenied);
        }
        self.executable(mem, access, mc.rights)?;
        let end = user_range(va, pages)?;
        memobj::sub_range(self.r(mem + M_PAGES), offset, pages)?;
        if self.r(p + P_ASPACE) == 0 {
            return Err(Error::BadState);
        }
        let lazy = matches!(self.mem_kind(mem), Kind::Anonymous | Kind::Window);
        if pages
            > if lazy {
                MAX_LAZY_MAP_PAGES
            } else {
                MAX_MAP_PAGES
            }
        {
            return Err(Error::InvalidArgument);
        }
        if self.overlaps(p, va, end) {
            return Err(Error::Busy);
        }
        // Scellée avant d'être exécutable : ses trames ne sont plus
        // inscriptibles par aucun alias. Une projection qui échoue ensuite
        // la laisse scellée (le sceau ne se lève jamais).
        if access & ACCESS_EXECUTE != 0 {
            self.seal(mem, &mut { crate::memory::SEAL_STEP })?;
        }
        let rec = self.new_record(p, self.map_record_size(mem))?;
        let at = self.map_lower_bound(p, va);
        if let Err(e) = self.map_insert(p, at, rec) {
            self.free_record(rec);
            return Err(e);
        }
        let cache = Cache::from_u64(self.r(mem + M_CACHE)).unwrap_or(Cache::Uncached);
        // Une projection paresseuse n'écrit aucune feuille, mais ses tables
        // sont prises ici, une par tranche de 2 Mio, débitées à `p` : une
        // faute n'en prend plus (0.35.0 ; avant, une table manquante à la
        // faute, compte épuisé, tuait le processus, parfois à sa première
        // instruction). Les autres genres écrivent chaque feuille.
        let short = lazy && self.account_of(p).free() < self.missing_tables(p, va, end);
        let filled = if short {
            Err(Error::QuotaExceeded)
        } else if lazy {
            self.reserve_tables(p, va, end)
        } else {
            (0..pages).try_for_each(|i| {
                let slot = self.ensure_leaf_slot(p, va + i * PAGE)?;
                let frame = self.frame_at(mem, offset + i)?;
                self.w(slot, pte(frame, access, cache));
                Ok(())
            })
        };
        if let Err(e) = filled {
            // Retirée avant le rendu des tables : elle ne les garde pas.
            self.map_remove(p, at, at + 1);
            self.free_record(rec);
            if !lazy {
                self.clear_pages(p, va, pages);
            }
            if !short {
                self.prune(p, va, end);
            }
            return Err(e);
        }
        self.w(rec + MAP_START, va);
        self.w(rec + MAP_PAGES, pages);
        self.w(rec + MAP_MEM, mem);
        self.w(rec + MAP_ALLOWED, u64::from((mc.rights & MAPPABLE).bits()));
        self.w(rec + MAP_OFFSET, offset);
        self.w(rec + MAP_ACCESS, access);
        self.hold(mem);
        self.track_mapping(mem, rec);
        if access & ACCESS_WRITE != 0 {
            self.set_writable_pages(rec, pages);
        }
        // Avec ses voisines, si elle les prolonge ou qu'elles la prolongent.
        self.coalesce(p, at, at + 2);
        self.drain();
        Ok(())
    }

    /// `memory_unmap(proc, adresse, pages)` (13) → pages traitées. `MAP`
    /// sur `proc`. Retire chaque projection contenue dans la plage ; les
    /// trous sont ignorés ; une projection coupée par une borne de la plage
    /// est d'abord coupée en deux (depuis 0.4.45 : les projections voisines
    /// identiques étant refusionnées, une plage projetée en deux appels peut
    /// n'en faire qu'une ; `Exhausted` au-delà de `MAX_MAPPINGS`, rien
    /// retiré). Travail borné ([`Kernel::walk`]) :
    /// l'appel s'arrête après `n` pages, efface leurs entrées, rend les
    /// tables vidées, retire les projections finies et raccourcit celle qui
    /// déborde ; l'appelant reprend à `adresse + n × 4096`.
    pub fn sys_memory_unmap(
        &mut self,
        caller: &ProcessRef,
        proc: u64,
        va: u64,
        pages: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let p = self.target(caller, proc, Rights::MAP)?;
        let end = user_range(va, pages)?;
        // La projection coupée par `va` l'est d'abord (seule coupe, payée
        // par `p` : `MANAGE` exigé pour un autre processus) ; celles qui
        // commencent dans la plage, `[lo, …)`, n'en sortent plus. Aucune
        // coupe à `end` (relecture du jalon 1.5, mémoire, M2) : la dernière
        // projection touchée garde ses pages d'après l'arrêt du parcours
        // par `trim_front`, sans enregistrement neuf, que ce parcours
        // atteigne `end` ou s'arrête avant.
        self.may_cut(caller, proc, p, va, va)?;
        self.split_at(p, va)?;
        let stop = self.unmap_range(p, va, end);
        self.drain();
        Ok((stop - va) / PAGE)
    }

    /// Retire les projections de `p` dans `[va, end)`, dont aucune ne
    /// commence avant `va` et ne le dépasse ; travail borné
    /// ([`Kernel::walk`]) : rend l'adresse où il s'arrête, celle qui
    /// déborde raccourcie. Sert `memory_unmap` et `memory_revoke`.
    pub(crate) fn unmap_range(&mut self, p: u64, va: u64, end: u64) -> u64 {
        let lo = self.map_lower_bound(p, va);
        let root = self.r(p + P_ASPACE);
        let stop = self.walk(
            p,
            va,
            end,
            |k, slot, page| {
                k.w(slot, 0);
                k.machine.invalidate(root, page);
            },
            // Les projections de `[va, page]` sont retirées après le
            // parcours : leurs tables ne leur servent plus.
            |k, page| k.prune_at(p, page, (va, page + PAGE)),
        );
        // Projections qui commencent avant l'arrêt : `[lo, cut)` ; la
        // dernière garde ses pages d'après l'arrêt.
        let mut cut = self.map_lower_bound(p, stop);
        if cut > lo {
            let rec = self.map_at(p, cut - 1);
            if self.map_end(rec) > stop {
                self.trim_front(rec, stop);
                cut -= 1;
            }
        }
        for i in lo..cut {
            self.drop_mapping(self.map_at(p, i));
        }
        self.map_remove(p, lo, cut);
        stop
    }

    /// La projection `rec` commence désormais à `at` (dans sa plage) : ses
    /// pages d'avant, dont les entrées sont effacées, la quittent.
    fn trim_front(&mut self, rec: u64, at: u64) {
        let cut = (at - self.r(rec + MAP_START)) / PAGE;
        let pages = self.r(rec + MAP_PAGES) - cut;
        self.w(rec + MAP_START, at);
        self.w(rec + MAP_PAGES, pages);
        self.w(rec + MAP_OFFSET, self.r(rec + MAP_OFFSET) + cut);
        if self.r(rec + MAP_ACCESS) & ACCESS_WRITE != 0 {
            self.set_writable_pages(rec, pages);
        }
    }

    /// `memory_protect(proc, adresse, pages, accès)` (14) → pages traitées.
    /// `MAP` sur `proc` ; chaque page de la plage projetée
    /// (`InvalidArgument` sinon), l'accès inclus dans les droits de sa
    /// projection (`AccessDenied` sinon) ; rien n'est changé en cas de
    /// refus. Travail borné ([`Kernel::walk`]) : l'appel s'arrête après `n`
    /// pages ; les projections sont coupées à `adresse` et à l'arrêt
    /// (`Exhausted` au-delà de `MAX_MAPPINGS`, rien n'a changé que la
    /// coupe) ; l'appelant reprend à `adresse + n × 4096`.
    pub fn sys_memory_protect(
        &mut self,
        caller: &ProcessRef,
        proc: u64,
        va: u64,
        pages: u64,
        access: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let p = self.target(caller, proc, Rights::MAP)?;
        check_access(access)?;
        let end = user_range(va, pages)?;
        let wanted = rights_of_access(access);
        // Projections qui touchent la plage : `[first, last)`.
        let mut first = self.map_lower_bound(p, va);
        if first > 0 && self.map_end(self.map_at(p, first - 1)) > va {
            first -= 1;
        }
        let last = self.map_lower_bound(p, end);
        let mut covered = 0;
        for i in first..last {
            let rec = self.map_at(p, i);
            let (s, e) = (self.r(rec + MAP_START), self.map_end(rec));
            let allowed = Rights::from_bits(self.r(rec + MAP_ALLOWED)).unwrap_or(Rights::NONE);
            let mem = self.r(rec + MAP_MEM);
            if !wanted.is_subset_of(allowed)
                || access & ACCESS_WRITE != 0 && !self.writable(mem)
                || self.recalled(mem)
            {
                return Err(Error::AccessDenied);
            }
            self.executable(mem, access, allowed)?;
            covered += (e.min(end) - s.max(va)) / PAGE;
        }
        if covered != pages {
            return Err(Error::InvalidArgument);
        }
        // Jusqu'où va le travail de cet appel (parcours à vide), et le droit
        // de couper, avant tout effet.
        let stop = self.walk(p, va, end, |_, _, _| {}, |_, _| {});
        self.may_cut(caller, proc, p, va, stop)?;
        // Un seul budget de sceau pour tout l'appel, quel que soit le nombre
        // de mémoires de la plage : épuisé, `WouldBlock` avant toute
        // écriture d'entrée ; l'appel suivant reprend où le sceau en est.
        if access & ACCESS_EXECUTE != 0 {
            let mut budget = crate::memory::SEAL_STEP;
            for i in first..last {
                self.seal(self.r(self.map_at(p, i) + MAP_MEM), &mut budget)?;
            }
        }
        // Les projections coupées à ses bornes : chacune garde un seul
        // accès.
        self.split_at(p, va)?;
        self.split_at(p, stop)?;
        let write = access & ACCESS_WRITE != 0;
        for i in self.map_lower_bound(p, va)..self.map_lower_bound(p, stop) {
            let rec = self.map_at(p, i);
            self.w(rec + MAP_ACCESS, access);
            self.set_writable_pages(rec, if write { self.r(rec + MAP_PAGES) } else { 0 });
        }
        let root = self.r(p + P_ASPACE);
        self.walk(
            p,
            va,
            stop,
            |k, slot, page| {
                let old = k.r(slot);
                k.w(slot, pte(frame_of(old), access, cache_of(old)));
                k.machine.invalidate(root, page);
            },
            |_, _| {},
        );
        // Les projections coupées puis rendues identiques à leurs voisines
        // se refusionnent : avec celle d'avant `va`, entre elles, et avec
        // celle qui suit l'arrêt.
        let (lo, hi) = (self.map_lower_bound(p, va), self.map_lower_bound(p, stop));
        self.coalesce(p, lo, hi + 1);
        self.drain();
        Ok((stop - va) / PAGE)
    }

    /// Contrôle d'une projection exécutable de `mem` (règle de 1.2, 6.3 :
    /// jamais une trame à la fois inscriptible et exécutable, dans aucun
    /// processus) : une `ReadOnlyRam` ou une source déjà scellée peut
    /// l'être ; une mémoire anonyme (ou une fenêtre) le peut si aucune
    /// projection inscriptible de sa source n'existe et si aucun fil n'en
    /// a une page pour tampon de messages (`Busy` sinon), et
    /// l'appelant la scelle une fois la projection faite ; arène et
    /// périphériques jamais (`NotSupported`). Le sceau ôte l'écriture à
    /// tous et pour toujours : il faut pouvoir l'écrire (`WRITE` dans
    /// `rights`) et la tenir entière, pas par une fenêtre (`AccessDenied`
    /// sinon ; 0.36.0, constat D-3 de l'audit).
    fn executable(&self, mem: u64, access: u64, rights: Rights) -> Result<(), Error> {
        if access & ACCESS_EXECUTE == 0 || !self.writable(mem) {
            return Ok(());
        }
        match self.mem_kind(mem) {
            Kind::Window => Err(Error::AccessDenied),
            Kind::Anonymous if !rights.contains(Rights::WRITE) => Err(Error::AccessDenied),
            Kind::Anonymous
                if self.r(self.source_of(mem) + M_WRITERS) == 0
                    && self.r(self.source_of(mem) + M_BUFFERS) == 0 =>
            {
                Ok(())
            }
            Kind::Anonymous => Err(Error::Busy),
            _ => Err(Error::NotSupported),
        }
    }

    /// Vrai si la projection `b` prolonge exactement `a` : contiguës, même
    /// `Memory`, décalage continu, mêmes droits permis et même accès (leurs
    /// entrées présentes sont alors identiques à celles d'une seule).
    fn extends(&self, a: u64, b: u64) -> bool {
        self.map_end(a) == self.r(b + MAP_START)
            && self.r(a + MAP_MEM) == self.r(b + MAP_MEM)
            && self.r(a + MAP_OFFSET) + self.r(a + MAP_PAGES) == self.r(b + MAP_OFFSET)
            && self.r(a + MAP_ALLOWED) == self.r(b + MAP_ALLOWED)
            && self.r(a + MAP_ACCESS) == self.r(b + MAP_ACCESS)
    }

    /// Fusionne chaque projection d'indice `[lo, hi)` (bornés au nombre)
    /// qui prolonge la précédente gardée (celle d'indice `lo - 1` comprise),
    /// en une passe : au plus `hi - lo` enregistrements rendus et un seul
    /// glissement de la table. Les enregistrements absorbés relâchent leur
    /// `Memory`, que la projection gardée tient encore.
    fn coalesce(&mut self, p: u64, lo: u64, hi: u64) {
        let hi = hi.min(self.map_count(p));
        let lo = lo.max(1);
        if lo >= hi {
            return;
        }
        let mut kept = lo;
        for i in lo..hi {
            let (last, rec) = (self.map_at(p, kept - 1), self.map_at(p, i));
            if self.extends(last, rec) {
                let pages = self.r(last + MAP_PAGES) + self.r(rec + MAP_PAGES);
                self.w(last + MAP_PAGES, pages);
                if self.r(last + MAP_ACCESS) & ACCESS_WRITE != 0 {
                    self.set_writable_pages(last, pages);
                }
                self.drop_mapping(rec);
            } else {
                self.map_set(p, kept, rec);
                kept += 1;
            }
        }
        self.map_remove(p, kept, hi);
    }

    /// Rend l'enregistrement `rec` (sorti de la table) et relâche sa
    /// `Memory`.
    pub(crate) fn drop_mapping(&mut self, rec: u64) {
        let mem = self.r(rec + MAP_MEM);
        self.set_writable_pages(rec, 0);
        self.untrack_mapping(mem, rec);
        self.free_record(rec);
        self.release(mem);
    }
}

/// Faute sur une page déjà présente d'entrée `entry` : un autre cœur l'a
/// prise entre la faute et le verrou du noyau (0.16.0, fils sur plusieurs
/// cœurs), le fil reprend si l'entrée permet l'accès `access` ; sinon
/// c'est une violation de droits.
pub(crate) fn taken_before(entry: u64, access: u64) -> Result<(), Error> {
    const USER: u64 = 1 << 2;
    const WRITABLE: u64 = 1 << 1;
    const NO_EXECUTE: u64 = 1 << 63;
    let denied = entry & USER == 0
        || (access & ACCESS_WRITE != 0 && entry & WRITABLE == 0)
        || (access & ACCESS_EXECUTE != 0 && entry & NO_EXECUTE != 0);
    if denied {
        Err(Error::AccessDenied)
    } else {
        Ok(())
    }
}
