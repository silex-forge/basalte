//! Objets `Interrupt` (N3) : la racine, réserve des vecteurs MSI, et les
//! vecteurs qu'elle crée ; message MSI d'un vecteur ; liaison à une
//! notification, acquittement, déclenchement de test et livraison différée
//! d'un vecteur servi (jalon 1.6). La porte de chaque vecteur (armé,
//! signalé, en attente), que le gestionnaire d'interruption change sans
//! verrou, est `basalte_msg::Gates`, tenue par le noyau ; ce module ne voit
//! que ses décisions. Conception d'ensemble, 4.2 et 4.4.

use basalte_abi::{INIT_INTERRUPT_ROOT, ObjectType, Rights, SYSTEM_STATS_SCHED};
use basalte_apic::{ioapic::Line, msi_address, msi_data, msi_remapped};

use crate::layout::*;
use crate::{Error, Kernel, Machine, ProcessRef};

/// Vecteurs : un bit par vecteur, levé s'il est pris ou hors de la réserve.
pub(crate) type Vectors = [u64; 4];

/// Bornes de toute réserve de vecteurs de périphériques : au-dessus des
/// vecteurs d'exception et de 32, au-dessous de la classe de priorité de
/// la minuterie (240 à 255), que le noyau ne peut pas retenir par la
/// priorité de tâche de l'APIC local (relecture de 0.6.2 à 0.6.9, s1).
pub const FIRST_DEVICE_VECTOR: u8 = 33;
/// Voir [`FIRST_DEVICE_VECTOR`].
pub const LAST_DEVICE_VECTOR: u8 = 239;

/// Tous les vecteurs pris : aucune réserve avant `install_interrupt_root`.
pub(crate) const NO_VECTOR: Vectors = [u64::MAX; 4];

impl<M: Machine> Kernel<M> {
    /// Déclare la réserve des vecteurs `first..=last` et l'identifiant APIC
    /// du cœur 0 : un objet `Interrupt` racine payé par la racine, tenu par
    /// le noyau, à l'indice `INIT_INTERRUPT_ROOT` de la racine (tous les
    /// droits du type sauf `RECEIVE` : une racine ne se lie pas).
    /// `InvalidArgument` pour une réserve vide ou qui sort de
    /// [`FIRST_DEVICE_VECTOR`]`..=`[`LAST_DEVICE_VECTOR`].
    pub fn install_interrupt_root(
        &mut self,
        first: u8,
        last: u8,
        apic_id: u32,
    ) -> Result<(), Error> {
        if first > last || first < FIRST_DEVICE_VECTOR || last > LAST_DEVICE_VECTOR {
            return Err(Error::InvalidArgument);
        }
        let root = self.root;
        let obj = self.new_object(root, I_SIZE, ObjectType::Interrupt, KIND_INTERRUPT_ROOT)?;
        self.hold(obj);
        let rights = Rights::valid_for(ObjectType::Interrupt).without(Rights::RECEIVE);
        let placed = self.insert_at(
            root,
            u64::from(INIT_INTERRUPT_ROOT),
            obj,
            ObjectType::Interrupt,
            rights,
        );
        self.unless_placed(obj, placed)?;
        for v in first..=last {
            self.vectors[usize::from(v / 64)] &= !(1 << (v % 64));
        }
        self.vector_range = (first, last);
        self.apic_id = apic_id;
        Ok(())
    }

    /// `interrupt_create(racine, cœur)` (60) → poignée. `MANAGE` sur une
    /// racine ; un cœur qui sert des fils ([`Kernel::cpus_serving`] ; le
    /// cœur 0 seul jusqu'à 0.25.0), vers lequel le vecteur est dirigé
    /// (0.26.0, K6 : entrée de la table de remappage ou message
    /// compatible ; `NotSupported` si la machine ne peut pas désigner ce
    /// cœur) ; le premier vecteur libre
    /// à partir de celui qui suit le dernier pris, en tournant
    /// (`Exhausted` sinon) : un vecteur rendu ne revient qu'après tous les
    /// autres libres. L'objet est payé par l'appelant.
    pub fn sys_interrupt_create(
        &mut self,
        caller: &ProcessRef,
        root: u64,
        cpu: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, root, ObjectType::Interrupt, Rights::MANAGE)?;
        if self.kind(cap.object) != KIND_INTERRUPT_ROOT
            || cpu >= 64
            || self.cpus_serving() & 1 << cpu == 0
        {
            return Err(Error::InvalidArgument);
        }
        self.allocate_interrupt(caller, cpu, None)
    }

    /// Correspondance immuable de la MADT et des versions des IOAPIC.
    pub fn install_isa_lines(&mut self, lines: [Option<Line>; 16]) -> Result<(), Error> {
        if self.allocated_lines != 0 {
            return Err(Error::Busy);
        }
        self.isa_lines = lines;
        Ok(())
    }

    /// `interrupt_create_line(racine, irq)` (64). Réserve la broche et
    /// son vecteur ensemble. Ni la minuterie ni la cascade des PIC ne
    /// sont attribuables, même par un autre numéro ISA.
    pub fn sys_interrupt_create_line(
        &mut self,
        caller: &ProcessRef,
        root: u64,
        irq: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, root, ObjectType::Interrupt, Rights::MANAGE)?;
        if self.kind(cap.object) != KIND_INTERRUPT_ROOT {
            return Err(Error::InvalidArgument);
        }
        let irq = self
            .machine
            .clamp(irq as usize, self.isa_lines.len())
            .ok_or(Error::InvalidArgument)?;
        if matches!(irq, 0 | 2) {
            return Err(Error::AccessDenied);
        }
        let line = self.isa_lines[irq].ok_or(Error::NotSupported)?;
        for (i, alias) in self.isa_lines.iter().enumerate() {
            if alias.is_some_and(|other| other.same_pin(line)) {
                if matches!(i, 0 | 2) {
                    return Err(Error::AccessDenied);
                }
                if self.allocated_lines & (1 << i) != 0 {
                    return Err(Error::Busy);
                }
            }
        }
        if self.apic_id >= 255 {
            return Err(Error::NotSupported);
        }
        self.allocate_interrupt(caller, 0, Some((irq, line)))
    }

    fn allocate_interrupt(
        &mut self,
        caller: u64,
        cpu: u64,
        line: Option<(usize, Line)>,
    ) -> Result<u64, Error> {
        let v = (0..=255u8)
            .map(|i| self.next_vector.wrapping_add(i))
            .find(|&v| self.vectors[usize::from(v / 64)] & 1 << (v % 64) == 0)
            .ok_or(Error::Exhausted)?;
        let kind = if line.is_some() {
            KIND_INTERRUPT_LINE
        } else {
            0
        };
        let obj = self.new_object(caller, I_SIZE, ObjectType::Interrupt, kind)?;
        let mut word = u64::from(v) | cpu << 8;
        if line.is_none() {
            // Le cœur choisi : son identifiant, gardé pour le message
            // compatible, et l'entrée remappée du vecteur dirigée vers lui.
            let apic = if cpu == 0 {
                Some(self.apic_id)
            } else {
                self.machine.apic_id_of(cpu as usize)
            };
            let routed = apic.filter(|&a| self.machine.route_vector(v, cpu as usize, a));
            let Some(apic) = routed else {
                self.free_record(obj);
                return Err(Error::NotSupported);
            };
            word |= u64::from(apic) << 32;
        }
        if let Some((irq, route)) = line {
            if !self.machine.prepare_line(route, v, self.apic_id) {
                self.free_record(obj);
                return Err(Error::NotSupported);
            }
            self.allocated_lines |= 1 << irq;
            word |= (irq as u64) << 16;
        }
        self.vectors[usize::from(v / 64)] |= 1 << (v % 64);
        self.next_vector = v.wrapping_add(1);
        self.w(obj + I_VECTOR, word);
        // Une table pleine passe par end_interrupt, qui rend aussi la broche.
        self.handle_for(caller, obj, ObjectType::Interrupt)
    }

    /// `system_stats(racine, cœur, page)` (71) : contrôle seulement (le
    /// noyau remplit les comptes) — `READ` sur une racine des interruptions
    /// (`InvalidArgument` pour un vecteur), cœur qui sert des fils
    /// ([`Kernel::cpus_serving`]) et page connue
    /// (`InvalidArgument` sinon) : 0, mémoire et repos ;
    /// [`SYSTEM_STATS_SCHED`], ordonnanceur (passages directs, depuis
    /// 0.6.3).
    pub fn sys_system_stats(
        &self,
        caller: &ProcessRef,
        root: u64,
        cpu: u64,
        page: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, root, ObjectType::Interrupt, Rights::READ)?;
        if self.kind(cap.object) != KIND_INTERRUPT_ROOT
            || cpu >= crate::CPUS as u64
            || self.cpus_serving() & (1 << cpu) == 0
            || page > SYSTEM_STATS_SCHED
        {
            return Err(Error::InvalidArgument);
        }
        Ok(())
    }

    /// `interrupt_msi_message(irq)` (63) → (adresse, donnée). `MANAGE` sur
    /// un vecteur (une racine : `InvalidArgument`). Interruptions remappées
    /// (0.21.0) : format remappable, l'entrée du vecteur, donnée nulle.
    /// Sinon format compatible, vers le cœur du vecteur (0.26.0) ; cœur
    /// d'identifiant APIC au-delà de 255 : `NotSupported`.
    pub fn sys_interrupt_msi_message(
        &mut self,
        caller: &ProcessRef,
        irq: u64,
    ) -> Result<(u64, u64), Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, irq, ObjectType::Interrupt, Rights::MANAGE)?;
        if self.kind(cap.object) != 0 {
            return Err(Error::InvalidArgument);
        }
        let vector = self.r(cap.object + I_VECTOR) as u8;
        if self.machine.interrupts_remapped() {
            return Ok((msi_remapped(u16::from(vector)), 0));
        }
        // Le cœur du vecteur (0.26.0) : son identifiant, gardé à la création.
        let apic = (self.r(cap.object + I_VECTOR) >> 32) as u32;
        let address = msi_address(apic).ok_or(Error::NotSupported)?;
        Ok((address, msi_data(vector)))
    }

    /// `interrupt_bind(irq, notif, bits)` (61) : `RECEIVE` sur un vecteur
    /// (une racine n'a jamais ce droit), `SEND` sur la notification, `bits`
    /// non nuls ; une seule liaison par vecteur (`Busy`). Le vecteur tient
    /// la notification jusqu'à sa fin. Un vecteur hors de la réserve
    /// attribuée n'est jamais lié (`BadState`). Rend le numéro du vecteur :
    /// le répartiteur remet sa porte à neuf (armée).
    pub fn sys_interrupt_bind(
        &mut self,
        caller: &ProcessRef,
        irq: u64,
        notif: u64,
        bits: u64,
    ) -> Result<u8, Error> {
        let caller = self.live(caller)?;
        let i = self
            .find_as(caller, irq, ObjectType::Interrupt, Rights::RECEIVE)?
            .object;
        let n = self
            .find_as(caller, notif, ObjectType::Notification, Rights::SEND)?
            .object;
        if bits == 0 || self.kind(i) == KIND_INTERRUPT_ROOT {
            return Err(Error::InvalidArgument);
        }
        crate::notify::signal_bits(bits)?;
        if self.r(i + I_NOTIF) != 0 {
            return Err(Error::Busy);
        }
        // Jamais un vecteur hors de la réserve attribuée (relecture de
        // 0.6.2 à 0.6.9, s1) : ni exception, ni minuterie, ni vecteur
        // gardé au noyau ne reçoit de porte ni de notification, quoi que
        // dise l'enregistrement.
        let v = self.r(i + I_VECTOR) as u8;
        if !(self.vector_range.0..=self.vector_range.1).contains(&v) {
            return Err(Error::BadState);
        }
        self.hold(n);
        // Le vecteur la signalera : un émetteur de plus (0.35.0, P1).
        self.sender_gained(n);
        self.w(i + I_NOTIF, n);
        self.w(i + I_BITS, bits);
        self.bound_vectors[usize::from(v)] = i;
        Ok(v)
    }

    /// `interrupt_ack(irq)` (62) : `RECEIVE` sur un vecteur lié (`BadState`
    /// sinon). Rend le vecteur, dont le répartiteur réarme la porte (et
    /// signale aussitôt l'interruption qui attendait).
    pub fn sys_interrupt_ack(&mut self, caller: &ProcessRef, irq: u64) -> Result<u8, Error> {
        let caller = self.live(caller)?;
        let i = self
            .find_as(caller, irq, ObjectType::Interrupt, Rights::RECEIVE)?
            .object;
        if self.r(i + I_NOTIF) == 0 {
            return Err(Error::BadState);
        }
        Ok(self.r(i + I_VECTOR) as u8)
    }

    /// `interrupt_trigger(irq)` (73, fonctionnalité `debug-syscalls` du
    /// noyau) : `MANAGE` sur un vecteur (une racine : `InvalidArgument`).
    /// Rend le vecteur, que le répartiteur s'envoie (« interruption
    /// déclenchée par logiciel », 4.2).
    pub fn sys_interrupt_trigger(&mut self, caller: &ProcessRef, irq: u64) -> Result<u8, Error> {
        let caller = self.live(caller)?;
        let i = self
            .find_as(caller, irq, ObjectType::Interrupt, Rights::MANAGE)?
            .object;
        if self.kind(i) != 0 {
            return Err(Error::InvalidArgument);
        }
        Ok(self.r(i + I_VECTOR) as u8)
    }

    /// Livraison différée du vecteur `v`, servi par le gestionnaire (porte
    /// passée à « signalé ») ou par un acquittement qui le trouvait en
    /// attente : ses bits sont signalés à sa notification (réveil du
    /// receveur de l'`Endpoint` liée, ou du fil en `wait`), dans la file du
    /// cœur `cpu`. Un vecteur sans liaison (rendu entre-temps) est ignoré.
    pub fn interrupt_fired(&mut self, cpu: usize, v: u8) {
        let i = self.bound_vectors[usize::from(v)];
        if i != 0 {
            let (n, bits) = (self.r(i + I_NOTIF), self.r(i + I_BITS));
            self.signal(cpu, n, bits);
        }
    }

    /// Fin d'un vecteur : rendu à la réserve, délié (une interruption qui
    /// arrive encore sur lui ne signale plus rien), sa notification
    /// relâchée.
    pub(crate) fn end_interrupt(&mut self, obj: u64) {
        let n = self.r(obj + I_NOTIF);
        if self.kind(obj) != KIND_INTERRUPT_ROOT {
            let word = self.r(obj + I_VECTOR);
            let v = word & 0xFF;
            if self.kind(obj) == KIND_INTERRUPT_LINE {
                self.allocated_lines &= !(1 << ((word >> 16) & 15));
            }
            self.vectors[(v / 64) as usize] &= !(1 << (v % 64));
            if self.bound_vectors[(v % 256) as usize] == obj {
                self.bound_vectors[(v % 256) as usize] = 0;
            }
            self.machine.free_vector(v as u8);
        }
        self.free_record(obj);
        if n != 0 {
            self.sender_lost(n);
            self.release(n);
        }
    }
}
