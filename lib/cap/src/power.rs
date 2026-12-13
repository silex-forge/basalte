//! Arrêt et redémarrage de la machine (0.7.14). Un seul objet `Power`,
//! posé à l'indice de départ `INIT_POWER` d'`init` ; l'appel
//! `system_power` n'accepte que lui, avec `MANAGE`. Cette crate décide de
//! l'autorisation ; l'arrêt lui-même est l'affaire du noyau.

use basalte_abi::{INIT_POWER, ObjectType, POWER_OFF, POWER_REBOOT, Rights};

use crate::layout::*;
use crate::{Error, Kernel, Machine, ProcessRef};

/// Demande autorisée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerRequest {
    /// Éteindre la machine.
    Off,
    /// La redémarrer.
    Reboot,
}

/// Plages de ports réservées à l'arrêt, au plus.
pub(crate) const POWER_PORT_RANGES: usize = 3;
/// Plage vide (première borne au-dessus de la dernière).
pub(crate) const NO_PORTS: (u16, u16) = (1, 0);

impl<M: Machine> Kernel<M> {
    /// Pose la capacité d'arrêt à son indice de départ, avec `MANAGE` (la
    /// demande) et `DUPLICATE` (le don par `init`).
    pub fn install_power(&mut self) -> Result<(), Error> {
        let obj = self.new_object(self.root, PW_SIZE, ObjectType::Power, 0)?;
        self.hold(obj);
        let placed = self.insert_at(
            self.root,
            u64::from(INIT_POWER),
            obj,
            ObjectType::Power,
            Rights::MANAGE | Rights::DUPLICATE,
        );
        self.unless_placed(obj, placed)
    }

    /// `system_power(capacité, demande)` (76), sans l'acte : `h` doit
    /// désigner la capacité d'arrêt avec `MANAGE`, vérifié avant la
    /// demande (un appelant sans la capacité n'apprend rien des demandes
    /// permises).
    pub fn sys_system_power(
        &mut self,
        caller: &ProcessRef,
        h: u64,
        request: u64,
    ) -> Result<PowerRequest, Error> {
        self.find_as(self.live(caller)?, h, ObjectType::Power, Rights::MANAGE)?;
        match request {
            POWER_OFF => Ok(PowerRequest::Off),
            POWER_REBOOT => Ok(PowerRequest::Reboot),
            _ => Err(Error::InvalidArgument),
        }
    }

    /// Réserve les plages de ports `ranges` (bornes incluses, trois au
    /// plus) : `ioports_derive` les refuse désormais. Le noyau y range les
    /// ports qui éteignent la machine (blocs de contrôle PM1, port SMI),
    /// avant de lancer `init`.
    pub fn reserve_power_ports(&mut self, ranges: &[(u16, u16)]) -> Result<(), Error> {
        if ranges.len() > POWER_PORT_RANGES || ranges.iter().any(|&(a, b)| a > b) {
            return Err(Error::InvalidArgument);
        }
        self.power_ports = [NO_PORTS; POWER_PORT_RANGES];
        self.power_ports[..ranges.len()].copy_from_slice(ranges);
        Ok(())
    }
}
