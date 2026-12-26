//! Fonctions d'appel système. Chacune prend l'appelant (son objet
//! `Process`, fourni par le noyau, jamais par le processus) et les valeurs
//! des registres telles quelles ; chacune vide la liste d'attente avant de
//! rendre. Registres et droits exigés : conception d'ensemble, 4.4.

use basalte_abi::{
    BAND_APPLICATIONS, CAUSE_KILLED, EXIT_KILLED, ObjectType, PROCESS_SUPERVISOR, Rights,
};

use crate::layout::*;
use crate::{Error, Kernel, Machine, ProcessRef, SET_TAG, checked_rights, info_of};

impl<M: Machine> Kernel<M> {
    /// `handle_close(h)` (1).
    pub fn sys_handle_close(&mut self, caller: &ProcessRef, h: u64) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let cap = self.find(caller, h)?;
        self.remove_slot(cap.slot);
        self.drain();
        Ok(())
    }

    /// `handle_duplicate(h, droits, étiquette, drapeaux)` (2) → poignée.
    /// `SET_TAG` : `Endpoint` seulement (`WrongType`), source portant
    /// `RECEIVE` ou `MANAGE`, droits produits parmi `SEND`, `DUPLICATE`,
    /// `TRANSFER` (`AccessDenied` sinon). Sans `SET_TAG`, l'étiquette doit
    /// valoir 0 et la copie garde celle de la source.
    pub fn sys_handle_duplicate(
        &mut self,
        caller: &ProcessRef,
        h: u64,
        rights: u64,
        tag: u64,
        flags: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let cap = self.usable(self.find(caller, h)?)?;
        if flags & !SET_TAG != 0 || (flags & SET_TAG == 0 && tag != 0) {
            return Err(Error::InvalidArgument);
        }
        let rights = checked_rights(cap, rights)?;
        let tag = if flags & SET_TAG != 0 {
            if cap.otype != ObjectType::Endpoint {
                return Err(Error::WrongType);
            }
            if !cap.rights.contains(Rights::RECEIVE) && !cap.rights.contains(Rights::MANAGE) {
                return Err(Error::AccessDenied);
            }
            if !rights.is_subset_of(Rights::TAGGED) {
                return Err(Error::AccessDenied);
            }
            tag
        } else {
            cap.tag
        };
        let handle = self.insert(caller, cap.object, cap.otype, rights, tag)?;
        Ok(u64::from(handle.raw()))
    }

    /// `handle_info(h, preuve)` (3) → (mot, taille en octets, étiquette).
    /// L'étiquette d'une poignée d'`Endpoint` n'est rendue que si `preuve`
    /// (non nulle) est une poignée de la même `Endpoint` portant `RECEIVE`
    /// ou `MANAGE` ; sinon 0 et le bit « étiquette cachée », que
    /// l'étiquette soit nulle ou non (rien n'en fuit).
    pub fn sys_handle_info(
        &mut self,
        caller: &ProcessRef,
        h: u64,
        proof: u64,
    ) -> Result<(u64, u64, u64), Error> {
        let caller = self.live(caller)?;
        let cap = self.find(caller, h)?;
        let proven = if proof == 0 {
            false
        } else {
            let p = self.find(caller, proof)?;
            p.object == cap.object
                && (p.rights.contains(Rights::RECEIVE) || p.rights.contains(Rights::MANAGE))
        };
        let hidden = cap.otype == ObjectType::Endpoint && !proven;
        let tag = if hidden { 0 } else { cap.tag };
        let cache = if cap.otype == ObjectType::Memory {
            self.r(cap.object + M_CACHE) << basalte_abi::INFO_CACHE_SHIFT
        } else {
            0
        };
        let orphan = cap.otype == ObjectType::Notification && self.orphaned(cap.object);
        Ok((
            info_of(cap, hidden)
                | cache
                | if orphan {
                    basalte_abi::INFO_ORPHANED
                } else {
                    0
                },
            self.size_of(cap.object, cap.otype),
            tag,
        ))
    }

    /// Taille rendue par `handle_info` : celle d'une `Memory` ; pour une
    /// `Notification`, ceux qui peuvent la signaler (0.35.0, P1) ; 0
    /// ailleurs.
    pub(crate) fn size_of(&self, obj: u64, otype: ObjectType) -> u64 {
        match otype {
            ObjectType::Memory => self.r(obj + M_PAGES) * crate::PAGE,
            ObjectType::Notification => self.r(obj + N_SENDERS),
            _ => 0,
        }
    }

    /// `object_destroy(h)` (4), `MANAGE` : révoque toutes les poignées de
    /// l'objet, dans toutes les tables (aucune n'est plus trouvée au
    /// retour ; au plus [`DESTROY_STEP`] vidées par l'appel, le reste par
    /// la liste de travail du démontage) ; un processus est tué. Ce que le
    /// noyau tient encore (projections, dérivées) garde l'objet en vie.
    /// Un objet que le noyau a posé au démarrage (racines, heure, arrêt)
    /// est refusé (`AccessDenied`, 0.36.0) : `MANAGE` y est le droit de
    /// s'en servir, et sa destruction en priverait tous les autres
    /// jusqu'au redémarrage. Une mémoire révocable, ou dérivée d'une telle,
    /// l'est aussi (0.38.0) : celui à qui elle est confiée viderait la
    /// poignée avec laquelle son auteur la reprend.
    ///
    /// [`DESTROY_STEP`]: crate::DESTROY_STEP
    pub fn sys_object_destroy(&mut self, caller: &ProcessRef, h: u64) -> Result<(), Error> {
        // Un battement déjà servi peut laisser la liste d'attente garnie.
        self.drain();
        let caller = self.live(caller)?;
        let cap = self.find(caller, h)?;
        if !cap.rights.contains(Rights::MANAGE)
            || self.flags(cap.object) & (FLAG_INSTALLED | FLAG_TRACKED) != 0
        {
            return Err(Error::AccessDenied);
        }
        self.revoke(cap.object);
        if cap.otype == ObjectType::Process {
            self.start_dying(cap.object, CAUSE_KILLED, EXIT_KILLED);
        }
        self.drain();
        Ok(())
    }

    /// `endpoint_create()` (40) → poignée, tous les droits de l'`Endpoint`.
    pub fn sys_endpoint_create(&mut self, caller: &ProcessRef) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let obj = self.new_object(caller, E_SIZE, ObjectType::Endpoint, 0)?;
        self.handle_for(caller, obj, ObjectType::Endpoint)
    }

    /// Poignée du créateur vers l'objet neuf `obj` ; sans place dans la
    /// table, l'objet meurt aussitôt.
    pub(crate) fn handle_for(
        &mut self,
        caller: u64,
        obj: u64,
        otype: ObjectType,
    ) -> Result<u64, Error> {
        self.handle_with(caller, obj, otype, Rights::for_creator(otype))
    }

    /// Comme [`Kernel::handle_for`], avec les droits `rights`.
    pub(crate) fn handle_with(
        &mut self,
        caller: u64,
        obj: u64,
        otype: ObjectType,
        rights: Rights,
    ) -> Result<u64, Error> {
        match self.insert(caller, obj, otype, rights, 0) {
            Ok(h) => Ok(u64::from(h.raw())),
            Err(e) => {
                self.w(obj + REFS, 1);
                self.release(obj);
                self.drain();
                Err(e)
            }
        }
    }

    /// `process_create(quota, bande, notification, bits)` (20) → poignée.
    /// L'objet est payé par l'appelant ; `quota` pages sont réservées sur
    /// son compte pour l'enfant (au moins [`Kernel::min_process_quota`]) ; bande
    /// au moins celle de l'appelant. Notification de fin : 0 (et `bits`
    /// nul), ou une `Notification` avec `SEND` et des bits non nuls, tenue
    /// par l'enfant et signalée à sa mort (`PROCESS_DEAD`). L'enfant naît
    /// à l'état `Created`, sous l'appelant dans l'arbre des processus.
    /// Le bit `PROCESS_SUPERVISOR` du mot de bande place le sous-arbre
    /// de l'enfant sous sa responsabilité jusqu'à sa propre mort.
    pub fn sys_process_create(
        &mut self,
        caller: &ProcessRef,
        quota: u64,
        band: u64,
        notification: u64,
        bits: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let supervisor = band & PROCESS_SUPERVISOR != 0;
        let band = band & !PROCESS_SUPERVISOR;
        if (notification == 0) != (bits == 0) || band > BAND_APPLICATIONS {
            return Err(Error::InvalidArgument);
        }
        crate::notify::signal_bits(bits)?;
        let end = if notification == 0 {
            0
        } else {
            self.find_as(caller, notification, ObjectType::Notification, Rights::SEND)?
                .object
        };
        if band < self.r(caller + P_BAND) {
            return Err(Error::AccessDenied);
        }
        if quota < self.min_process_quota() {
            return Err(Error::QuotaExceeded);
        }
        // Arbre borné en profondeur (0.36.0) : le tourniquet de démontage
        // le descend à chaque tour (au plus 64 unités).
        let depth = self.r(caller + P_DEPTH) + 1;
        if depth > crate::MAX_TREE_DEPTH {
            return Err(Error::QuotaExceeded);
        }
        let mut a = self.account_of(caller);
        a.reserve_child(quota)?;
        self.set_account(caller, a);
        let child = match self.new_object(caller, P_SIZE, ObjectType::Process, 0) {
            Ok(c) => c,
            Err(e) => {
                let mut a = self.account_of(caller);
                a.release_child(quota);
                self.set_account(caller, a);
                return Err(e);
            }
        };
        self.w(child + P_LIMIT, quota);
        self.w(child + P_DEPTH, depth);
        self.link_created(child);
        self.w(child + P_KILL_TREE, u64::from(supervisor));
        // Le groupe de budget du créateur (N13).
        self.w(child + P_GROUP, self.r(caller + P_GROUP));
        // Une référence le temps de la construction : un échec fait mourir
        // l'enfant par le chemin ordinaire (table rendue, réserve rendue).
        self.hold(child);
        let result = self.init_process(child, band).and_then(|()| {
            self.insert(
                caller,
                child,
                ObjectType::Process,
                Rights::for_creator(ObjectType::Process),
                0,
            )
        });
        self.release(child);
        match result {
            Ok(_) => {
                self.link_child(caller, child);
                if end != 0 {
                    self.hold(end);
                    // Sa fin la signalera : un émetteur de plus (P1).
                    self.sender_gained(end);
                    self.w(child + P_END_NOTIF, end);
                    self.w(child + P_END_BITS, bits);
                }
            }
            Err(_) => {
                if self.mark_dying(child, CAUSE_KILLED, EXIT_KILLED) {
                    self.reap_now(child);
                }
            }
        }
        self.drain();
        Ok(u64::from(result?.raw()))
    }
}
