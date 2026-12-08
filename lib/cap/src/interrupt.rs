//! Objets `Interrupt` (N3, première partie) : la racine, réserve des
//! vecteurs MSI, et les vecteurs qu'elle crée ; message MSI d'un vecteur.
//! Liaison et acquittement : jalon 1.6. Conception d'ensemble, 4.2 et 4.4.

use silex_abi::{INIT_INTERRUPT_ROOT, ObjectType, Rights};
use silex_apic::{msi_address, msi_data};

use crate::layout::*;
use crate::{Error, Kernel, Machine, ProcessRef};

/// Vecteurs : un bit par vecteur, levé s'il est pris ou hors de la réserve.
pub(crate) type Vectors = [u64; 4];

/// Tous les vecteurs pris : aucune réserve avant `install_interrupt_root`.
pub(crate) const NO_VECTOR: Vectors = [u64::MAX; 4];

impl<M: Machine> Kernel<M> {
    /// Déclare la réserve des vecteurs `first..=last` et l'identifiant APIC
    /// du cœur 0 : un objet `Interrupt` racine payé par la racine, tenu par
    /// le noyau, à l'indice `INIT_INTERRUPT_ROOT` de la racine (tous les
    /// droits du type sauf `RECEIVE` : une racine ne se lie pas).
    pub fn install_interrupt_root(
        &mut self,
        first: u8,
        last: u8,
        apic_id: u32,
    ) -> Result<(), Error> {
        if first > last {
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
        self.apic_id = apic_id;
        Ok(())
    }

    /// `interrupt_create(racine, cœur)` (60) → poignée. `MANAGE` sur une
    /// racine ; cœur 0 seul avant le jalon 1.8 ; le plus petit vecteur
    /// libre (`Exhausted` sinon) ; l'objet est payé par l'appelant.
    pub fn sys_interrupt_create(
        &mut self,
        caller: ProcessRef,
        root: u64,
        cpu: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, root, ObjectType::Interrupt, Rights::MANAGE)?;
        if self.kind(cap.object) != KIND_INTERRUPT_ROOT || cpu != 0 {
            return Err(Error::InvalidArgument);
        }
        let (word, bit) = self
            .vectors
            .iter()
            .enumerate()
            .find_map(|(i, w)| (*w != u64::MAX).then(|| (i, w.trailing_ones())))
            .ok_or(Error::Exhausted)?;
        let obj = self.new_object(caller, I_SIZE, ObjectType::Interrupt, 0)?;
        self.vectors[word] |= 1 << bit;
        self.w(obj + I_VECTOR, 64 * word as u64 + u64::from(bit));
        self.w(obj + I_CPU, cpu);
        self.handle_for(caller, obj, ObjectType::Interrupt)
    }

    /// `interrupt_msi_message(irq)` (63) → (adresse, donnée). `MANAGE` sur
    /// un vecteur (une racine : `InvalidArgument`) ; cœur d'identifiant
    /// APIC au-delà de 255 : `NotSupported`.
    pub fn sys_interrupt_msi_message(
        &mut self,
        caller: ProcessRef,
        irq: u64,
    ) -> Result<(u64, u64), Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, irq, ObjectType::Interrupt, Rights::MANAGE)?;
        if self.kind(cap.object) == KIND_INTERRUPT_ROOT {
            return Err(Error::InvalidArgument);
        }
        let address = msi_address(self.apic_id).ok_or(Error::NotSupported)?;
        Ok((address, msi_data(self.r(cap.object + I_VECTOR) as u8)))
    }

    /// Fin d'un vecteur : rendu à la réserve. Une interruption qui
    /// arriverait encore sur lui est comptée comme parasite (jalon 1.6).
    pub(crate) fn end_interrupt(&mut self, obj: u64) {
        if self.kind(obj) != KIND_INTERRUPT_ROOT {
            let v = self.r(obj + I_VECTOR);
            self.vectors[(v / 64) as usize] &= !(1 << (v % 64));
        }
        self.free_record(obj);
    }
}
