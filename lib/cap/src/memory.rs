//! Objets `Memory` : création, dérivation, adresse physique de l'arène,
//! pages prises à la demande, fin. Règles de `basalte-memobj` ; conception
//! d'ensemble, 4.2 (genres, N1, N2) et 4.4.

use basalte_abi::{
    DMA_BLOCK_PAGES_MAX, INIT_ACPI_TABLES, INIT_BOOT_IMAGE, INIT_DEVICE_ROOT, INIT_DMA_ARENA,
    INIT_FRAMEBUFFER, INIT_KERNEL_LOG, INIT_SMBIOS_TABLES, ObjectType, PIN_PAGES_MAX,
    PROCESS_DYING, Rights,
};
use basalte_memobj::{self as memobj, Cache, DEVICE_RIGHTS, DEVICE_ROOT_RIGHTS, Exclusions, Kind};

use crate::layout::*;
use crate::{Cap, DmaBatch, Error, Kernel, Machine, PAGE, ProcessRef, checked_rights};

/// Pages d'une épingle ouvertes ou fermées à la fois dans l'IOMMU.
const PIN_BATCH: usize = 64;

/// Pages scellées au plus par appel (travail borné, plan du jalon 1.5).
pub(crate) const SEAL_STEP: u64 = 512;
/// Pages prises au plus par un appel à `memory_pin` (0.36.0, constat D-5
/// de l'audit) : le verrou du noyau est rendu entre deux pas.
pub(crate) const PIN_STEP: u64 = 512;

impl<M: Machine> Kernel<M> {
    /// Genre de l'objet `Memory` `obj`.
    pub(crate) fn mem_kind(&self, obj: u64) -> Kind {
        Kind::from_u64(self.kind(obj)).unwrap_or(Kind::Device)
    }

    /// `memory_create(pages, drapeaux, compte)` (10) → poignée. Les pages et
    /// les nœuds de leur arbre sont débités à la création au compte désigné
    /// (`MANAGE` sur ce `Process` ; 0 : l'appelant), qui paie aussi
    /// l'objet ; les trames ne sont prises qu'à la première utilisation.
    pub fn sys_memory_create(
        &mut self,
        caller: &ProcessRef,
        pages: u64,
        flags: u64,
        account: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        if flags != 0 {
            return Err(Error::InvalidArgument);
        }
        memobj::check_pages(pages)?;
        let payer = if account == 0 {
            caller
        } else {
            self.target(caller, account, Rights::MANAGE)?
        };
        let promised = pages + memobj::nodes_for(pages);
        self.charge(payer, promised)?;
        let obj = match self.new_object(payer, M_SIZE, ObjectType::Memory, Kind::Anonymous as u64) {
            Ok(obj) => obj,
            Err(e) => {
                self.refund(payer, promised);
                return Err(e);
            }
        };
        self.w(obj + M_PAGES, pages);
        self.w(obj + M_HEIGHT, u64::from(memobj::height(pages)));
        self.w(obj + M_CACHE, Cache::WriteBack as u64);
        self.handle_for(caller, obj, ObjectType::Memory)
    }

    /// `memory_create_dma(autorité, pages)` (17, 0.19.0, demande W2) →
    /// poignée vers un bloc DMA contigu pris à la demande hors de l'arène.
    /// `autorité` : une poignée de l'arène ou d'une de ses dérivées avec
    /// `DMA` (`AccessDenied` sans `DMA`, `InvalidArgument` pour une autre
    /// mémoire). `pages` de 1 à [`DMA_BLOCK_PAGES_MAX`], arrondies à la
    /// puissance de deux supérieure : le bloc entier est débité au compte
    /// de l'appelant (`QuotaExceeded`), qui paie aussi l'objet, et rendu à
    /// sa fin. Sans bloc libre assez grand : `OutOfMemory`, rien de pris
    /// ni de débité. Droits : lire, écrire, projeter, dupliquer, donner,
    /// `DMA` ; jamais exécuter ; pas de dérivée.
    pub fn sys_memory_create_dma(
        &mut self,
        caller: &ProcessRef,
        authority: u64,
        pages: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let auth = self.find_as(caller, authority, ObjectType::Memory, Rights::DMA)?;
        if self.mem_kind(self.usable(auth)?.object) != Kind::Arena {
            return Err(Error::InvalidArgument);
        }
        if pages == 0 || pages > DMA_BLOCK_PAGES_MAX {
            return Err(Error::InvalidArgument);
        }
        let order = pages.next_power_of_two().trailing_zeros();
        let pages = 1u64 << order;
        self.charge(caller, pages)?;
        let Some(base) = self.machine.alloc_block(order) else {
            self.refund(caller, pages);
            return Err(Error::OutOfMemory);
        };
        let obj = match self.new_object(caller, M_SIZE, ObjectType::Memory, Kind::Pinned as u64) {
            Ok(obj) => obj,
            Err(e) => {
                self.machine.free_block(base, order);
                self.refund(caller, pages);
                return Err(e);
            }
        };
        self.w(obj + M_PAGES, pages);
        self.w(obj + M_BASE, base);
        self.w(obj + M_CACHE, Cache::WriteBack as u64);
        let rights = Rights::READ
            | Rights::WRITE
            | Rights::MAP
            | Rights::DUPLICATE
            | Rights::TRANSFER
            | Rights::DMA;
        self.insert_new(caller, obj, rights)
    }

    /// Adresse physique de la plage `[start, start + pages)` d'une mémoire
    /// de périphérique, si elle ne touche aucune exclusion (`AccessDenied`
    /// sinon). Seul lieu de ce contrôle : toute dérivation d'un `Device` ou
    /// de la racine, et toute trame d'un `Device` donnée à une table de
    /// pages ([`Kernel::frame_at`]), passent par lui.
    pub(crate) fn device_range(&self, start: u64, pages: u64) -> Result<u64, Error> {
        let end = pages
            .checked_mul(PAGE)
            .and_then(|len| start.checked_add(len))
            .ok_or(Error::InvalidArgument)?;
        if self.exclusions.touches(start, end) {
            return Err(Error::AccessDenied);
        }
        Ok(start)
    }

    /// `memory_derive(h, décalage, pages, droits, cache)` (11) → poignée.
    /// `DUPLICATE` sur `h` ; sous-plage de la source ; droits inclus dans
    /// ceux de `h` (`DMA` ne vient donc jamais d'ailleurs que de l'arène),
    /// sauf depuis la racine des périphériques, qui ne se projette pas
    /// elle-même et donne à ses dérivées les droits demandés parmi
    /// [`DEVICE_RIGHTS`] ; mode de cache choisi depuis la racine, hérité
    /// ensuite (`cache_for`) ; `REVOKE` en plus de tout cela, si l'auteur
    /// le demande : la dérivée est révocable (0.38.0, `memory_revoke`) ;
    /// plage de périphérique qui touche une exclusion : `AccessDenied`.
    pub fn sys_memory_derive(
        &mut self,
        caller: &ProcessRef,
        h: u64,
        offset: u64,
        pages: u64,
        rights: u64,
        cache: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let cap = self.find(caller, h)?;
        if cap.otype != ObjectType::Memory {
            return Err(Error::WrongType);
        }
        let cap = self.usable(cap)?;
        let src = cap.object;
        let kind = self.mem_kind(src);
        if matches!(kind, Kind::Pinned | Kind::Lent) {
            // Un bloc DMA ne se découpe pas : il se donne entier ; une
            // épingle non plus.
            return Err(Error::InvalidArgument);
        }
        // `REVOKE` ne vient pas de la source : il ne porte que sur ce que
        // cet appel crée, et ne donne rien sur elle (0.38.0).
        let revoker = u64::from(Rights::REVOKE.bits());
        let (revocable, rights) = (rights & revoker != 0, rights & !revoker);
        let mut rights = if kind == Kind::DeviceRoot {
            device_root_rights(cap.rights, rights)?
        } else {
            checked_rights(cap, rights)?
        };
        if revocable {
            rights = rights | Rights::REVOKE;
        }
        memobj::sub_range(self.r(src + M_PAGES), offset, pages)?;
        let inherited = Cache::from_u64(self.r(src + M_CACHE)).unwrap_or(Cache::Uncached);
        let cache = memobj::cache_for(kind, inherited, cache)?;
        if matches!(kind, Kind::Anonymous | Kind::Window) {
            // Fenêtre de `pages` pages sur la mémoire anonyme, qu'elle garde
            // en vie ; celle d'une fenêtre porte sur la même source.
            let (root, first) = match kind {
                Kind::Window => (self.r(src + M_BASE), self.r(src + M_OFFSET)),
                _ => (src, 0),
            };
            let obj = self.new_derived(caller, src, Kind::Window, revocable)?;
            self.w(obj + M_PAGES, pages);
            self.w(obj + M_BASE, root);
            self.w(obj + M_OFFSET, first + offset);
            self.w(obj + M_CACHE, Cache::WriteBack as u64);
            self.hold(root);
            return self.insert_new(caller, obj, rights);
        }
        let (new_kind, base) = match kind {
            Kind::Device | Kind::DeviceRoot => {
                let start = self.device_range(self.r(src + M_BASE) + offset * PAGE, pages)?;
                (Kind::Device, start)
            }
            Kind::Arena | Kind::ReadOnlyRam => (kind, self.r(src + M_BASE) + offset * PAGE),
            _ => return Err(Error::InvalidArgument),
        };
        let from_arena = (kind == Kind::Arena).then(|| self.arena_pages(base, pages));
        if let Some(range) = from_arena.clone() {
            let most = self.arena_users[range].iter().max().copied().unwrap_or(0);
            if src == self.arena && most > 0 {
                return Err(Error::Busy);
            }
            if most == u16::MAX {
                return Err(Error::Exhausted);
            }
        }
        let obj = self.new_derived(caller, src, new_kind, revocable)?;
        self.w(obj + M_PAGES, pages);
        self.w(obj + M_BASE, base);
        self.w(obj + M_CACHE, cache as u64);
        if let Some(range) = from_arena {
            self.arena_users[range].iter_mut().for_each(|n| *n += 1);
        }
        if new_kind == Kind::ReadOnlyRam {
            self.set_flag(obj, FLAG_SEALED, true);
        }
        if src == self.arena {
            // Une plage tirée de la racine de l'arène passe d'un détenteur à
            // un autre : rien du précédent ne doit rester (au plus toute
            // l'arène, 4 096 pages) ; personne d'autre ne la tient (0.36.0).
            for i in 0..pages {
                self.machine.zero_frame(base + i * PAGE);
            }
        }
        self.insert_new(caller, obj, rights)
    }

    /// Places de `arena_users` des `pages` pages à `base`, dans l'arène.
    fn arena_pages(&self, base: u64, pages: u64) -> core::ops::Range<usize> {
        let first = ((base - self.r(self.arena + M_BASE)) / PAGE) as usize;
        first..first + pages as usize
    }

    /// Poignée de droits `rights` vers l'objet neuf `obj` ; sans place dans
    /// la table, l'objet meurt aussitôt.
    fn insert_new(&mut self, caller: u64, obj: u64, rights: Rights) -> Result<u64, Error> {
        match self.insert(caller, obj, ObjectType::Memory, rights, 0) {
            Ok(h) => Ok(u64::from(h.raw())),
            Err(e) => {
                self.hold(obj);
                self.release(obj);
                self.drain();
                Err(e)
            }
        }
    }

    /// `memory_physical(h)` (15) → adresse physique de base. `DMA` exigé :
    /// seuls l'arène, ses dérivées et les blocs DMA le portent.
    pub fn sys_memory_physical(&mut self, caller: &ProcessRef, h: u64) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, h, ObjectType::Memory, Rights::DMA)?;
        match self.mem_kind(cap.object) {
            Kind::Arena | Kind::Pinned => Ok(self.r(cap.object + M_BASE)),
            // Pages éparses : une adresse par page (`memory_pin_page`).
            Kind::Lent => Err(Error::InvalidArgument),
            _ => Err(Error::AccessDenied),
        }
    }

    /// `memory_attach(mémoire, périphérique)` (16, 0.18.0) : ouvre la
    /// mémoire DMA `mem` (`DMA` exigé : une plage de l'arène, un bloc DMA
    /// depuis 0.19.0 ; la racine de l'arène, `AccessDenied` depuis 0.36.0 :
    /// la carte verrait les tampons de tous les pilotes) à la seule
    /// fonction PCI dont `device` est la page de configuration (`WRITE`
    /// exigé ; une mémoire de périphérique d'une page, `InvalidArgument`
    /// sinon), dans son domaine de l'IOMMU ([`Machine::dma_attach`]). Une
    /// mémoire ne s'attache qu'une fois (`Busy`) ; sa fin la retire du
    /// domaine. Une erreur de la machine ne laisse rien d'attaché.
    pub fn sys_memory_attach(
        &mut self,
        caller: &ProcessRef,
        mem: u64,
        device: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let m = self.find_as(caller, mem, ObjectType::Memory, Rights::DMA)?;
        let d = self.find_as(caller, device, ObjectType::Memory, Rights::WRITE)?;
        // Le périphérique n'écrit que si la poignée le permet (audit
        // 0.28.0, B1 : une poignée `READ | DMA` ouvrait en écriture).
        let writable = m.rights.contains(Rights::WRITE);
        let (m, d) = (self.usable(m)?.object, self.usable(d)?.object);
        if !matches!(self.mem_kind(m), Kind::Arena | Kind::Pinned | Kind::Lent)
            || self.mem_kind(d) != Kind::Device
            || self.r(d + M_PAGES) != 1
        {
            return Err(Error::InvalidArgument);
        }
        if m == self.arena {
            return Err(Error::AccessDenied);
        }
        if self.r(m + M_ATTACHED) != 0 {
            return Err(Error::Busy);
        }
        let device = self.r(d + M_BASE);
        let id = if self.mem_kind(m) == Kind::Lent {
            self.attach_lent(m, device)?
        } else {
            // Tables du domaine débitées au compte qui paie la mémoire
            // (0.33.0, audit B3), rendues à la sortie de la dernière page.
            let owner = self.r(m + OWNER);
            let (base, pages) = (self.r(m + M_BASE), self.r(m + M_PAGES));
            let budget = self.account_of(owner).free();
            let (id, taken) = self
                .machine
                .dma_attach(device, base, pages, writable, owner, budget);
            self.charge_tables(owner, taken);
            id?
        };
        self.w(m + M_ATTACHED, id);
        Ok(())
    }

    /// `dma_confined(périphérique)` (6, 0.43.0) → 1 si les requêtes DMA de la
    /// fonction PCI dont `device` est la page de configuration (`READ` exigé ;
    /// une mémoire de périphérique d'une page, `InvalidArgument` sinon) sont
    /// traduites par une IOMMU en marche, 0 sinon ([`Machine::dma_confined`]).
    /// Ne change rien.
    pub fn sys_dma_confined(&mut self, caller: &ProcessRef, device: u64) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let d = self.find_as(caller, device, ObjectType::Memory, Rights::READ)?;
        let d = self.usable(d)?.object;
        if self.mem_kind(d) != Kind::Device || self.r(d + M_PAGES) != 1 {
            return Err(Error::InvalidArgument);
        }
        let device = self.r(d + M_BASE);
        self.machine.dma_confined(device).map(u64::from)
    }

    /// Débite à `owner` les `taken` tables de l'IOMMU prises pour lui ; la
    /// machine n'en prend jamais plus que la place de son compte.
    fn charge_tables(&mut self, owner: u64, taken: u64) {
        if taken > 0 {
            let mut a = self.account_of(owner);
            a.charge(taken)
                .expect("memory: IOMMU tables beyond the budget given");
            self.set_account(owner, a);
        }
    }

    /// Attache l'épingle `pin` à la fonction `device`, par lots d'au plus
    /// [`PIN_BATCH`] pages (une seule invalidation de l'IOMMU, au dernier
    /// lot, 0.36.0), en écriture seulement si l'épingle porte `WRITE` ; un échec retire ce
    /// qui a été attaché.
    fn attach_lent(&mut self, pin: u64, device: u64) -> Result<u64, Error> {
        let writable = self.flags(pin) & FLAG_LENT_WRITABLE != 0;
        let pages = self.r(pin + M_PAGES);
        let owner = self.r(pin + OWNER);
        let mut id = 0;
        let mut done = 0;
        while done < pages {
            let mut batch = [0; PIN_BATCH];
            let count = self
                .lent_batch(pin, done, &mut batch)
                .expect("memory: a pinned page missing at its attachment");
            let budget = self.account_of(owner).free();
            let lot = DmaBatch {
                frames: &batch[..count],
                last: done + count as u64 == pages,
            };
            let (got, taken) = self
                .machine
                .dma_attach_frames(device, lot, writable, owner, budget);
            self.charge_tables(owner, taken);
            match got {
                Ok(got) => id = got,
                Err(e) => {
                    self.detach_lent(pin, id, done);
                    return Err(e);
                }
            }
            done += count as u64;
        }
        Ok(id)
    }

    /// Retire de la fonction `id` les `count` premières pages de `pin`,
    /// par lots ; les tables rendues sont remboursées au compte qui paie
    /// l'épingle.
    fn detach_lent(&mut self, pin: u64, id: u64, count: u64) {
        if id == 0 {
            return;
        }
        let owner = self.r(pin + OWNER);
        let mut done = 0;
        while done < count {
            let mut batch = [0; PIN_BATCH];
            // Un retour ici rendrait des trames encore ouvertes à la carte :
            // l'invalidation n'est faite qu'au dernier lot.
            let got = self
                .lent_batch(pin, done, &mut batch)
                .expect("memory: a pinned page missing at its detachment")
                .min((count - done) as usize);
            // Les trames restent à l'épingle jusqu'au dernier lot, dont
            // l'invalidation couvre tous les autres.
            let lot = DmaBatch {
                frames: &batch[..got],
                last: done + got as u64 == count,
            };
            let freed = self.machine.dma_detach_frames(id, lot);
            self.refund_tables(owner, freed);
            done += got as u64;
        }
    }

    /// Rembourse à `owner` les `freed` tables de l'IOMMU rendues.
    fn refund_tables(&mut self, owner: u64, freed: u64) {
        if freed > 0 {
            self.refund(owner, freed);
        }
    }

    /// Trames des pages de `pin` à partir de `first`, au plus un lot ;
    /// rend leur nombre.
    fn lent_batch(
        &self,
        pin: u64,
        first: u64,
        batch: &mut [u64; PIN_BATCH],
    ) -> Result<usize, Error> {
        let count = (self.r(pin + M_PAGES) - first).min(PIN_BATCH as u64) as usize;
        for (i, slot) in batch[..count].iter_mut().enumerate() {
            *slot = self.lent_frame(pin, first + i as u64)?;
        }
        Ok(count)
    }

    /// Trame de la page `index` de l'épingle `pin` (déjà prise à
    /// l'épingle).
    fn lent_frame(&self, pin: u64, index: u64) -> Result<u64, Error> {
        let index = self
            .machine
            .clamp(index as usize, self.r(pin + M_PAGES) as usize)
            .ok_or(Error::InvalidArgument)? as u64;
        let src = self.r(pin + M_BASE);
        let at = self.r(pin + M_OFFSET) + index;
        let height = self.r(src + M_HEIGHT) as u32;
        memobj::lookup(&self.machine, src + M_ROOT, height, at).ok_or(Error::InvalidArgument)
    }

    /// `memory_pin(autorité, source)` (18, 0.22.0, demande K3) → poignée
    /// d'une épingle de la mémoire vive `source` (anonyme ou fenêtre,
    /// `READ` exigé), qui peut venir d'un autre processus. `autorité` :
    /// l'arène ou une de ses dérivées avec `DMA`, comme
    /// `memory_create_dma`. Toutes les pages de la source sont prises à
    /// l'appel (au plus [`PIN_PAGES_MAX`] ; par pas de [`PIN_STEP`] :
    /// `WouldBlock` tant qu'il en reste, et le noyau refait l'appel sans
    /// que le processus le voie, 0.36.0) et tenues tant que l'épingle
    /// vit, même si la source est fermée ou détruite. Droits : `READ`,
    /// `DMA`, et `WRITE` si la poignée source l'avait ; ni projection, ni
    /// dérivée, ni transfert. L'objet est payé par l'appelant. Une source
    /// qu'on peut reprendre est refusée (`AccessDenied`, 0.38.0) : le
    /// périphérique y écrirait après la révocation.
    pub fn sys_memory_pin(
        &mut self,
        caller: &ProcessRef,
        authority: u64,
        source: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let auth = self.find_as(caller, authority, ObjectType::Memory, Rights::DMA)?;
        if self.mem_kind(self.usable(auth)?.object) != Kind::Arena {
            return Err(Error::AccessDenied);
        }
        let cap = self.find_as(caller, source, ObjectType::Memory, Rights::READ)?;
        let src = self.usable(cap)?.object;
        if self.tracked(src) {
            return Err(Error::AccessDenied);
        }
        let pages = self.r(src + M_PAGES);
        let (root, offset) = match self.mem_kind(src) {
            Kind::Anonymous => (src, 0),
            Kind::Window => (self.r(src + M_BASE), self.r(src + M_OFFSET)),
            _ => return Err(Error::InvalidArgument),
        };
        if pages > PIN_PAGES_MAX {
            return Err(Error::InvalidArgument);
        }
        // Une page prise le reste tant que la mémoire vit : le pas suivant,
        // de cet appel ou d'un autre, reprend à la première qui manque.
        let from = self.r(src + M_BACKED_UPTO);
        let to = pages.min(from + PIN_STEP);
        for i in from..to {
            self.back_frame(src, i)?;
            self.w(src + M_BACKED_UPTO, i + 1);
        }
        if to < pages {
            return Err(Error::WouldBlock);
        }
        let obj = self.new_object(caller, M_SIZE, ObjectType::Memory, Kind::Lent as u64)?;
        self.w(obj + M_PAGES, pages);
        self.w(obj + M_BASE, root);
        self.w(obj + M_OFFSET, offset);
        self.w(obj + M_CACHE, Cache::WriteBack as u64);
        self.hold(root);
        // Inscriptible seulement si la source peut l'être encore : jamais
        // de DMA en écriture dans du code scellé ; et tant qu'elle vit,
        // l'épingle inscriptible compte comme une projection inscriptible
        // (`M_WRITERS`) : la source ne se scelle pas sous elle.
        let writable = cap.rights.contains(Rights::WRITE) && self.writable(src);
        if writable {
            self.w(root + M_WRITERS, self.r(root + M_WRITERS) + 1);
        }
        self.set_flag(obj, FLAG_LENT_WRITABLE, writable);
        let mut rights = Rights::READ | Rights::DMA;
        if writable {
            rights = rights | Rights::WRITE;
        }
        self.insert_new(caller, obj, rights)
    }

    /// `memory_pin_page(épingle, page)` (19, 0.22.0) → adresse physique de
    /// la page `page` d'une épingle (`DMA` exigé ; autre mémoire :
    /// `AccessDenied` ; page au-delà : `InvalidArgument`).
    pub fn sys_memory_pin_page(
        &mut self,
        caller: &ProcessRef,
        pin: u64,
        page: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, pin, ObjectType::Memory, Rights::DMA)?;
        let obj = self.usable(cap)?.object;
        if self.mem_kind(obj) != Kind::Lent {
            return Err(Error::AccessDenied);
        }
        self.lent_frame(obj, page)
    }

    /// Scelle la mémoire source de `mem` : posé par la première projection
    /// exécutable, accepté seulement si aucune projection inscriptible de
    /// la source n'existe (`M_WRITERS` nul) ; `memory_map` et
    /// `memory_protect` refusent ensuite tout accès en écriture.
    ///
    /// Une source anonyme prend au sceau toutes ses pages (déjà débitées),
    /// et l'alias de chacune dans la projection physique du noyau passe en
    /// lecture seule ([`Machine::seal_frame`]) : plus aucun chemin, même un
    /// défaut du noyau, n'écrit une trame qu'un processus peut exécuter.
    /// Travail borné : au plus `budget` pages, décomptées de `budget`
    /// (commun à toutes les mémoires d'un appel système, [`SEAL_STEP`] en
    /// tout). Dès le premier pas, la source est en cours de scellement
    /// (`FLAG_SEALING` : plus jamais inscriptible) ; tant que le sceau n'est
    /// pas fini, l'appel rend `WouldBlock` (l'appelant ne projette rien et
    /// recommence ; budget épuisé avant cette mémoire : rien de fait), et
    /// `OutOfMemory` si le noyau ne peut pas sceller une page (plus de
    /// trame pour découper une grande page) : le travail fait reste, un
    /// nouvel appel reprend à la page suivante. Un sceau commencé ne se
    /// défait pas ; la mort de la mémoire rend ses alias.
    pub(crate) fn seal(&mut self, mem: u64, budget: &mut u64) -> Result<(), Error> {
        let src = self.source_of(mem);
        if self.flags(src) & FLAG_SEALED != 0 {
            return Ok(());
        }
        if self.mem_kind(src) == Kind::Anonymous {
            if *budget == 0 {
                return Err(Error::WouldBlock);
            }
            self.set_flag(src, FLAG_SEALING, true);
            let (from, pages) = (self.r(src + M_SEALED_UPTO), self.r(src + M_PAGES));
            let to = pages.min(from + *budget);
            *budget -= to - from;
            for i in from..to {
                let sealed = self.back_frame(src, i).and_then(|frame| {
                    if self.machine.seal_frame(frame) {
                        Ok(())
                    } else {
                        Err(Error::OutOfMemory)
                    }
                });
                if let Err(e) = sealed {
                    if i > from {
                        self.machine.seal_frames_done();
                    }
                    self.w(src + M_SEALED_UPTO, i);
                    return Err(e);
                }
            }
            if to > from {
                self.machine.seal_frames_done();
            }
            self.w(src + M_SEALED_UPTO, to);
            if to < pages {
                return Err(Error::WouldBlock);
            }
        }
        self.set_flag(src, FLAG_SEALED, true);
        Ok(())
    }

    /// Mémoire qui porte les trames de `mem` : la source anonyme d'une
    /// fenêtre, sinon `mem` elle-même. Le sceau y est posé et lu : une
    /// fenêtre partage les trames de sa source.
    pub(crate) fn source_of(&self, mem: u64) -> u64 {
        if self.mem_kind(mem) == Kind::Window {
            self.r(mem + M_BASE)
        } else {
            mem
        }
    }

    /// Vrai si `mem` vient d'un processus mourant ou mort : elle-même, ou
    /// la source d'une fenêtre, payée par un compte qui ne vit plus. Ses
    /// trames restent débitées au mort, et une projection déjà faite les
    /// garde ; rien de neuf ne les atteint (0.10.2).
    pub(crate) fn lender_gone(&self, mem: u64) -> bool {
        let gone = |obj: u64| self.state(self.r(obj + OWNER)) >= PROCESS_DYING;
        gone(mem) || gone(self.source_of(mem))
    }

    /// Vrai si `mem` peut être projetée en écriture : ni `ReadOnlyRam` (en
    /// lecture seule par son genre), ni scellée (sur sa source).
    pub(crate) fn writable(&self, mem: u64) -> bool {
        self.mem_kind(mem) != Kind::ReadOnlyRam
            && self.flags(self.source_of(mem)) & (FLAG_SEALED | FLAG_SEALING) == 0
    }

    /// Trame de la page `index` de la `Memory` désignée par la poignée `h`
    /// de `p` (`READ` exigé), prise si elle manque : le chemin de la faute
    /// de page du jalon 1.5, offert au noyau pour ses autotests.
    pub fn back_page(&mut self, p: &ProcessRef, h: u64, index: u64) -> Result<u64, Error> {
        let p = self.live(p)?;
        let obj = self.find_as(p, h, ObjectType::Memory, Rights::READ)?.object;
        self.back_frame(obj, index)
    }

    /// Trame de la page `index` de la mémoire anonyme ou de la fenêtre
    /// `obj`, prise à la première demande (chemin de la faute de page du
    /// jalon 1.5). Ses trames sont déjà débitées : `OutOfMemory` ne peut
    /// venir que d'un invariant global violé.
    ///
    /// L'indice est contrôlé contre la taille de `obj` lui-même : une
    /// fenêtre ne donne jamais une trame hors de ses pages (relecture du
    /// jalon 1.6, C1 : un tampon de messages déclaré à la page 2 d'une
    /// fenêtre d'une page lisait et écrivait la page suivante de la source).
    pub(crate) fn back_frame(&mut self, obj: u64, index: u64) -> Result<u64, Error> {
        let kind = self.mem_kind(obj);
        if !matches!(kind, Kind::Window | Kind::Anonymous) {
            return Err(Error::InvalidArgument);
        }
        // Indice contrôlé puis masqué (Spectre v1) contre les pages de
        // `obj` : même en spéculation, rien au-delà de la fenêtre.
        let index = self
            .machine
            .clamp(index as usize, self.r(obj + M_PAGES) as usize)
            .ok_or(Error::InvalidArgument)? as u64;
        let (src, index) = if kind == Kind::Window {
            // Décalage + indice ≤ pages de la source (`memory_derive`) :
            // l'addition vérifiée ne refuse qu'un objet incohérent.
            let at = self.r(obj + M_OFFSET).checked_add(index);
            (self.r(obj + M_BASE), at.ok_or(Error::InvalidArgument)?)
        } else {
            (obj, index)
        };
        // Contrôlé puis masqué de nouveau contre la source : la descente de
        // l'arbre ne part jamais d'un indice hors d'elle.
        let pages = self.r(src + M_PAGES) as usize;
        let index = self
            .machine
            .clamp(index as usize, pages)
            .ok_or(Error::InvalidArgument)? as u64;
        let height = self.r(src + M_HEIGHT) as u32;
        memobj::back(&mut self.machine, src + M_ROOT, height, index)
    }

    /// Fin d'un objet `Memory` : une mémoire anonyme entre dans la liste de
    /// travail du cœur 0 (un seul cœur jusqu'au jalon 1.8), qui rend ses
    /// trames par pas ([`Kernel::memory_death_step`]) ; la source d'une
    /// fenêtre est relâchée. Aucune projection ne reste : elles tiennent
    /// l'objet.
    pub(crate) fn end_memory(&mut self, obj: u64) {
        if self.tracked(obj) {
            self.untrack(obj);
        }
        match self.mem_kind(obj) {
            Kind::Anonymous => {
                let owner = self.r(obj + OWNER);
                self.w(owner + P_ENDING, self.r(owner + P_ENDING) + 1);
                self.w(obj + M_DYING_CURSOR, 0);
                // Travail propre de celui qui la paie, dans le tourniquet
                // de démontage (0.36.0) : en queue de ses mémoires mortes.
                self.w(obj + M_DYING_NEXT, 0);
                let tail = self.r(owner + P_MEM_DYING_TAIL);
                if tail == 0 {
                    self.w(owner + P_MEM_DYING, obj);
                } else {
                    self.w(tail + M_DYING_NEXT, obj);
                }
                self.w(owner + P_MEM_DYING_TAIL, obj);
                self.activate(owner);
                return;
            }
            Kind::Window => {
                let src = self.r(obj + M_BASE);
                self.release(src);
            }
            Kind::Arena => {
                // Attachée à une fonction (0.18.0) : retirée de son domaine
                // avant que la plage ne puisse être dérivée de nouveau.
                let id = self.r(obj + M_ATTACHED);
                if id != 0 {
                    let (base, pages) = (self.r(obj + M_BASE), self.r(obj + M_PAGES));
                    let freed = self.machine.dma_detach(id, base, pages);
                    self.refund_tables(self.r(obj + OWNER), freed);
                }
                // Ses pages que personne d'autre ne tient redeviennent à
                // prendre (0.36.0). La racine ne finit jamais.
                let range = self.arena_pages(self.r(obj + M_BASE), self.r(obj + M_PAGES));
                self.arena_users[range].iter_mut().for_each(|n| *n -= 1);
            }
            Kind::Pinned => {
                // Retiré de son domaine, puis rendu à l'allocateur et au
                // compte de son créateur, après son enregistrement (le
                // remboursement peut finir un processus démonté).
                let (base, pages) = (self.r(obj + M_BASE), self.r(obj + M_PAGES));
                let id = self.r(obj + M_ATTACHED);
                if id != 0 {
                    let freed = self.machine.dma_detach(id, base, pages);
                    self.refund_tables(self.r(obj + OWNER), freed);
                }
                self.machine.free_block(base, pages.trailing_zeros());
                let owner = self.r(obj + OWNER);
                self.free_record(obj);
                self.refund(owner, pages);
                return;
            }
            Kind::Lent => {
                // Retirée page par page de son domaine, puis la source
                // relâchée : ses trames ne se rendent qu'après.
                let id = self.r(obj + M_ATTACHED);
                self.detach_lent(obj, id, self.r(obj + M_PAGES));
                let src = self.r(obj + M_BASE);
                if self.flags(obj) & FLAG_LENT_WRITABLE != 0 {
                    self.w(src + M_WRITERS, self.r(src + M_WRITERS) - 1);
                }
                self.release(src);
            }
            Kind::Device | Kind::DeviceRoot | Kind::ReadOnlyRam => {}
        }
        self.free_record(obj);
    }

    /// Un pas de la mort de la mémoire anonyme `obj` ([`memobj::free_step`]
    /// : une page, ou un sous-arbre vide sauté) : une page scellée retrouve
    /// son alias inscriptible, est mise à zéro, puis rendue. Vrai quand
    /// tout est rendu : ses pages remboursées, son enregistrement rendu.
    pub(crate) fn memory_death_step(&mut self, obj: u64) -> bool {
        let height = self.r(obj + M_HEIGHT) as u32;
        let cursor = self.r(obj + M_DYING_CURSOR);
        let sealed = cursor < self.r(obj + M_SEALED_UPTO);
        let next = memobj::free_step(
            &mut self.machine,
            obj + M_ROOT,
            height,
            cursor,
            |m, frame| {
                if sealed {
                    m.unseal_frame(frame);
                    m.zero_frame(frame);
                }
            },
        );
        if let Some(next) = next {
            self.w(obj + M_DYING_CURSOR, next);
            return false;
        }
        let pages = self.r(obj + M_PAGES);
        let owner = self.r(obj + OWNER);
        self.w(owner + P_ENDING, self.r(owner + P_ENDING) - 1);
        self.free_record(obj);
        self.refund(owner, pages + memobj::nodes_for(pages));
        true
    }

    /// Déclare la racine des périphériques : une `Memory` `DeviceRoot` qui
    /// couvre `[0, 2^width)` (`width` : `MAXPHYADDR`, 13 à 52), privée des
    /// plages `excluded` (mémoire vive, micrologiciel, APIC local, arène),
    /// payée par la racine et tenue par le noyau, poignée à l'indice
    /// `INIT_DEVICE_ROOT` avec les seuls [`DEVICE_ROOT_RIGHTS`]. Trop
    /// d'exclusions : `Exhausted`, rien n'est posé.
    pub fn install_device_root(
        &mut self,
        width: u32,
        excluded: impl IntoIterator<Item = (u64, u64)>,
    ) -> Result<(), Error> {
        if !(13..=52).contains(&width) {
            return Err(Error::InvalidArgument);
        }
        let mut exclusions = Exclusions::new();
        for (start, end) in excluded {
            exclusions.add(start, end)?;
        }
        let root = self.root;
        let obj = self.new_object(root, M_SIZE, ObjectType::Memory, Kind::DeviceRoot as u64)?;
        self.w(obj + M_PAGES, 1 << (width - 12));
        self.w(obj + M_CACHE, Cache::Uncached as u64);
        self.hold(obj);
        let placed = self.insert_at(
            root,
            u64::from(INIT_DEVICE_ROOT),
            obj,
            ObjectType::Memory,
            DEVICE_ROOT_RIGHTS,
        );
        self.unless_placed(obj, placed)?;
        self.exclusions = exclusions;
        Ok(())
    }

    /// Déclare l'arène DMA (`pages` pages à `base`) : un objet `Arena` payé
    /// par la racine et tenu par le noyau (il ne meurt jamais), poignée à
    /// l'indice `INIT_DMA_ARENA` de la racine avec `DMA`, sans `EXECUTE`.
    pub fn install_arena(&mut self, base: u64, pages: u64) -> Result<(), Error> {
        if pages > crate::ARENA_MAX_PAGES {
            return Err(Error::InvalidArgument);
        }
        let root = self.root;
        let obj = self.new_object(root, M_SIZE, ObjectType::Memory, Kind::Arena as u64)?;
        self.w(obj + M_PAGES, pages);
        self.w(obj + M_BASE, base);
        self.w(obj + M_CACHE, Cache::WriteBack as u64);
        self.hold(obj);
        self.arena = obj;
        let rights = Rights::valid_for(ObjectType::Memory)
            .without(Rights::EXECUTE)
            .without(Rights::REVOKE);
        let placed = self.insert_at(
            root,
            u64::from(INIT_DMA_ARENA),
            obj,
            ObjectType::Memory,
            rights,
        );
        self.unless_placed(obj, placed)
    }

    /// Déclare l'image de démarrage (`pages` pages à l'adresse physique
    /// `base`) : une `ReadOnlyRam` payée par la racine, poignée à l'indice
    /// `INIT_BOOT_IMAGE` avec `READ`, `MAP`, `EXECUTE`, `DUPLICATE` et
    /// `TRANSFER` (conception d'ensemble, capacités de départ d'`init` ;
    /// `DUPLICATE` depuis le jalon 1.7, pour qu'`init` la donne aux services
    /// qui la déclarent ; `EXECUTE` et `TRANSFER` depuis 0.17.0, A1 : une
    /// fenêtre d'un programme de l'image se projette exécutable sans copie
    /// et se donne par message). Jamais inscriptible : genre, sceau de
    /// naissance, alias de la projection physique en lecture seule
    /// (vérifié au démarrage par le noyau).
    pub fn install_boot_image(&mut self, base: u64, pages: u64) -> Result<(), Error> {
        let rights =
            Rights::READ | Rights::MAP | Rights::EXECUTE | Rights::DUPLICATE | Rights::TRANSFER;
        self.install_read_only_ram(INIT_BOOT_IMAGE, base, pages, rights)
    }

    /// Donne à `init` le journal du noyau (0.6.21) : les `pages` pages à
    /// l'adresse physique `base`, que le noyau garde pour toujours et
    /// tient à jour ligne par ligne, deviennent une `ReadOnlyRam` payée
    /// par la racine, à l'indice `INIT_KERNEL_LOG` avec `READ`, `MAP` et
    /// `DUPLICATE`. Lecture seule pour tout processus (aucune projection
    /// inscriptible, jamais) : le noyau en est le seul écrivain, par sa
    /// propre projection. `InvalidArgument` sans page, `Busy` si l'indice
    /// est déjà servi.
    pub fn install_kernel_log(&mut self, base: u64, pages: u64) -> Result<(), Error> {
        self.install_read_only_ram(
            INIT_KERNEL_LOG,
            base,
            pages,
            Rights::READ | Rights::MAP | Rights::DUPLICATE,
        )
    }

    /// Pose à l'indice de départ `index` une `ReadOnlyRam` de `pages`
    /// pages à `base`, avec `rights` (jamais `WRITE`).
    fn install_read_only_ram(
        &mut self,
        index: u32,
        base: u64,
        pages: u64,
        rights: Rights,
    ) -> Result<(), Error> {
        debug_assert!(!rights.contains(Rights::WRITE));
        if pages == 0 {
            return Err(Error::InvalidArgument);
        }
        let root = self.root;
        let slot = self
            .slot_of(root, u64::from(index))
            .ok_or(Error::InvalidArgument)?;
        if self.r(slot + S_OBJECT) != 0 {
            return Err(Error::Busy);
        }
        let obj = self.new_object(root, M_SIZE, ObjectType::Memory, Kind::ReadOnlyRam as u64)?;
        // Scellée dès sa naissance : aucune projection inscriptible, jamais
        // (`M_WRITERS` reste nul ; le genre la refuse déjà).
        self.set_flag(obj, FLAG_SEALED, true);
        self.w(obj + M_PAGES, pages);
        self.w(obj + M_BASE, base);
        self.w(obj + M_CACHE, Cache::WriteBack as u64);
        self.hold(obj);
        let placed = self.insert_at(root, u64::from(index), obj, ObjectType::Memory, rights);
        self.unless_placed(obj, placed)?;
        // L'objet reste vivant par sa poignée : le noyau ne le tient pas.
        self.release(obj);
        Ok(())
    }

    /// Donne à `init` la copie des tables ACPI (N10, jalon 1.7) : `h`,
    /// poignée de la racine vers une `Memory` anonyme que le noyau vient
    /// de remplir (pas une fenêtre, aucune projection inscriptible), est
    /// scellée en entier (plus jamais inscriptible, alias de la projection
    /// physique compris), posée à l'indice `INIT_ACPI_TABLES` avec `READ`,
    /// `MAP` et `DUPLICATE`, puis fermée. `InvalidHandle` sans `h`,
    /// `InvalidArgument` pour tout autre objet, `Busy` si l'indice est déjà
    /// servi ; rien ne change alors. Une erreur du sceau (`OutOfMemory`)
    /// laisse `h` à l'appelant, sceau commencé.
    pub fn install_acpi_tables(&mut self, h: u64) -> Result<(), Error> {
        self.install_sealed_copy(h, INIT_ACPI_TABLES)
    }

    /// Donne à `init` la copie des tables SMBIOS (0.9.0), à l'indice
    /// `INIT_SMBIOS_TABLES` : mêmes conditions, mêmes droits et mêmes
    /// erreurs que [`Self::install_acpi_tables`].
    pub fn install_smbios_tables(&mut self, h: u64) -> Result<(), Error> {
        self.install_sealed_copy(h, INIT_SMBIOS_TABLES)
    }

    fn install_sealed_copy(&mut self, h: u64, index: u32) -> Result<(), Error> {
        let root = self.root;
        let cap = self.find(root, h)?;
        let obj = cap.object;
        if cap.otype != ObjectType::Memory
            || self.mem_kind(obj) != Kind::Anonymous
            || self.r(obj + M_WRITERS) != 0
        {
            return Err(Error::InvalidArgument);
        }
        self.move_to_init_index(
            cap,
            index,
            Rights::READ | Rights::MAP | Rights::DUPLICATE,
            |k| {
                let mut budget = k.r(obj + M_PAGES);
                k.seal(obj, &mut budget)
            },
        )
    }

    /// Plage physique (adresse de base, pages) de la mémoire de
    /// périphérique que désigne `h` chez `caller` ; `None` pour toute autre
    /// poignée. Le noyau y reconnaît le tampon d'écran au moment où un
    /// processus le projette (0.7.13), quelle que soit la poignée par
    /// laquelle il l'a reçu.
    pub fn device_span(&self, caller: &ProcessRef, h: u64) -> Option<(u64, u64)> {
        let cap = self.find(self.live(caller).ok()?, h).ok()?;
        if cap.otype != ObjectType::Memory
            || Kind::from_u64(self.kind(cap.object)) != Some(Kind::Device)
        {
            return None;
        }
        Some((self.r(cap.object + M_BASE), self.r(cap.object + M_PAGES)))
    }

    /// Donne à `init` le tampon GOP (E4, jalon 1.7) : `h`, poignée de la
    /// racine vers une `Memory` de genre `Device` (dérivée de la racine
    /// des périphériques, donc hors de toute mémoire vive et de toute plage
    /// exclue), est posée à l'indice `INIT_FRAMEBUFFER` avec `READ`,
    /// `WRITE`, `MAP`, `DUPLICATE` et, depuis 0.7.15, `TRANSFER` (un pilote
    /// d'écran le passe au compositeur dans un message), puis fermée. `InvalidHandle` sans
    /// `h`, `InvalidArgument` pour tout autre objet (la racine des
    /// périphériques comprise), `Busy` si l'indice est déjà servi ; rien ne
    /// change alors.
    pub fn install_framebuffer(&mut self, h: u64) -> Result<(), Error> {
        let cap = self.find(self.root, h)?;
        if cap.otype != ObjectType::Memory || self.mem_kind(cap.object) != Kind::Device {
            return Err(Error::InvalidArgument);
        }
        self.move_to_init_index(
            cap,
            INIT_FRAMEBUFFER,
            Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE | Rights::TRANSFER,
            |_| Ok(()),
        )
    }

    /// Déplace la poignée `cap` de la racine à l'indice `index` d'`init`
    /// avec `rights` : `Busy` si l'indice est servi (vérifié avant tout
    /// changement), puis `prepare` (le sceau de la copie ACPI : son erreur
    /// laisse la poignée à l'appelant), pose, fermeture de `cap`.
    fn move_to_init_index(
        &mut self,
        cap: Cap,
        index: u32,
        rights: Rights,
        prepare: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let root = self.root;
        let index = u64::from(index);
        let slot = self.slot_of(root, index).ok_or(Error::InvalidArgument)?;
        if self.r(slot + S_OBJECT) != 0 {
            return Err(Error::Busy);
        }
        prepare(self)?;
        let obj = cap.object;
        self.hold(obj);
        let placed = self.insert_at(root, index, obj, ObjectType::Memory, rights);
        self.unless_placed(obj, placed)?;
        self.remove_slot(cap.slot);
        self.drain();
        self.release(obj);
        Ok(())
    }

    /// Mémoire vive en lecture seule (`ReadOnlyRam`) de `pages` pages à
    /// `base`, que le noyau a remplie et ne réécrit plus : objet payé par
    /// `p`, poignée dans sa table avec `rights` (jamais `WRITE` ni `DMA`,
    /// `InvalidArgument` sinon ; au moins une page). Ses trames ne sont
    /// pas rendues à sa mort : elles restent au noyau.
    pub fn read_only_memory(
        &mut self,
        p: &ProcessRef,
        base: u64,
        pages: u64,
        rights: Rights,
    ) -> Result<u64, Error> {
        let p = self.live(p)?;
        if pages == 0
            || rights.contains(Rights::WRITE)
            || rights.contains(Rights::DMA)
            || !rights.is_subset_of(Rights::valid_for(ObjectType::Memory))
        {
            return Err(Error::InvalidArgument);
        }
        let obj = self.new_object(p, M_SIZE, ObjectType::Memory, Kind::ReadOnlyRam as u64)?;
        // Scellée dès sa naissance : aucune projection inscriptible, jamais
        // (`M_WRITERS` reste nul ; le genre la refuse déjà).
        self.set_flag(obj, FLAG_SEALED, true);
        self.w(obj + M_PAGES, pages);
        self.w(obj + M_BASE, base);
        self.w(obj + M_CACHE, Cache::WriteBack as u64);
        self.handle_with(p, obj, ObjectType::Memory, rights)
    }

    /// Un objet de départ tenu par le noyau qui n'a pas trouvé son indice
    /// meurt aussitôt.
    pub(crate) fn unless_placed<T>(
        &mut self,
        obj: u64,
        placed: Result<T, Error>,
    ) -> Result<(), Error> {
        if let Err(e) = placed {
            self.release(obj);
            self.drain();
            return Err(e);
        }
        Ok(())
    }
}

/// Droits `bits` demandés pour une dérivée de la racine des périphériques
/// tenue avec `held` : `DUPLICATE` exigé, droits parmi [`DEVICE_RIGHTS`]
/// (`AccessDenied` sinon : jamais `EXECUTE` ni `DMA`), `InvalidArgument`
/// hors des droits d'une `Memory`.
fn device_root_rights(held: Rights, bits: u64) -> Result<Rights, Error> {
    let rights = Rights::from_bits(bits).ok_or(Error::InvalidArgument)?;
    if !rights.is_subset_of(Rights::valid_for(ObjectType::Memory)) {
        return Err(Error::InvalidArgument);
    }
    if !held.contains(Rights::DUPLICATE) || !rights.is_subset_of(DEVICE_RIGHTS) {
        return Err(Error::AccessDenied);
    }
    Ok(rights)
}
