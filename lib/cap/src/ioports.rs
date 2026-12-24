//! Ports d'entrée-sortie x86. Seule la racine permet de créer une
//! plage. Elle ne donne aucun accès direct au matériel. Une plage ne
//! s'étend jamais, même avec MANAGE.

use basalte_abi::{INIT_IOPORTS_ROOT, ObjectType, Rights};

use crate::layout::*;
use crate::{Error, Kernel, Machine, ProcessRef};

/// Intervalles fermés : le DMA ISA 8237 et ses registres de page (0x80,
/// port de diagnostic, reste libre) et le CMOS, dont le bit 7 de l'indice
/// masque les NMI (0.36.0, constat B6 de l'audit) ; les deux PIC, le PIT et sa commande de voie 2,
/// le port A de contrôle du système (0x92 : réinitialisation rapide et
/// porte A20, depuis 0.28.0, audit B4), la sortie de QEMU (également
/// réservée en distribution), COM1, les registres de configuration PCI
/// qui entourent le contrôle de reset. Avec leurs alias sur les ponts
/// d'Intel (fiche du PCH de série 8, tables 9-2, 12-2 et 12-3, et 12.6 pour
/// l'horloge) : 0x10-0x1F et 0x91-0x9F pour le DMA, 0x24-0x3D et 0xA4-0xBD
/// pour les PIC (sauf 0x2E-0x2F, le super-IO, et 0xB2-0xB3), 0x50-0x53 pour
/// le PIT, 0x72-0x77 pour le CMOS.
const RESERVED: &[(u64, u64)] = &[
    (0x00, 0x1F),
    (0x20, 0x2D),
    (0x30, 0x3D),
    (0x40, 0x43),
    (0x50, 0x53),
    (0x61, 0x61),
    (0x70, 0x77),
    (0x81, 0x8F),
    (0x91, 0x9F),
    (0xA0, 0xB1),
    (0xB4, 0xBD),
    (0xC0, 0xDF),
    (0xF4, 0xF7),
    (0x3F8, 0x3FF),
    (0xCF8, 0xCFF),
];

/// Port de commande du contrôleur 8042, qu'un pilote PS/2 doit recevoir.
const I8042_COMMAND: u16 = 0x64;

/// La commande `command` du 8042 réinitialise la machine : impulsion sur la
/// ligne 0 du port de sortie (0xF0 à 0xFF, bit 0 nul), ou écriture de ce
/// port (0xD1). Arrêter la machine demande la capacité `Power`.
fn resets_the_machine(command: u8) -> bool {
    command == 0xD1 || command >= 0xF0 && command & 1 == 0
}

impl<M: Machine> Kernel<M> {
    /// Pose la racine à son indice de départ et réserve aussi le registre
    /// de réinitialisation de la FADT, s'il est dans l'espace des ports.
    pub fn install_ioports_root(&mut self, reset: Option<u16>) -> Result<(), Error> {
        let obj = self.new_object(self.root, IO_SIZE, ObjectType::IoPorts, KIND_IOPORTS_ROOT)?;
        self.w(obj + IO_FIRST, reset.map_or(u64::MAX, u64::from));
        self.hold(obj);
        let placed = self.insert_at(
            self.root,
            u64::from(INIT_IOPORTS_ROOT),
            obj,
            ObjectType::IoPorts,
            Rights::MANAGE,
        );
        self.unless_placed(obj, placed)
    }

    /// `ioports_derive(racine, premier, nombre)` (65). Aucune troncature
    /// des registres, aucun accès matériel, même pour sonder la plage.
    pub fn sys_ioports_derive(
        &mut self,
        caller: &ProcessRef,
        root: u64,
        first: u64,
        count: u64,
    ) -> Result<u64, Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, root, ObjectType::IoPorts, Rights::MANAGE)?;
        if self.kind(cap.object) != KIND_IOPORTS_ROOT {
            return Err(Error::InvalidArgument);
        }
        let last = count
            .checked_sub(1)
            .and_then(|offset| first.checked_add(offset))
            .filter(|&end| end <= u64::from(u16::MAX))
            .ok_or(Error::InvalidArgument)?;
        let power = self.power_ports.map(|(a, b)| (u64::from(a), u64::from(b)));
        if RESERVED
            .iter()
            .chain(&power)
            .any(|&(a, b)| first <= b && last >= a)
            || (first..=last).contains(&self.r(cap.object + IO_FIRST))
        {
            return Err(Error::AccessDenied);
        }
        let obj = self.new_object(caller, IO_SIZE, ObjectType::IoPorts, 0)?;
        self.w(obj + IO_FIRST, first);
        self.w(obj + IO_LAST, last);
        self.handle_for(caller, obj, ObjectType::IoPorts)
    }

    fn port(&self, caller: &ProcessRef, h: u64, port: u64, right: Rights) -> Result<u16, Error> {
        let obj = self
            .find_as(self.live(caller)?, h, ObjectType::IoPorts, right)?
            .object;
        if self.kind(obj) != 0 || !(self.r(obj + IO_FIRST)..=self.r(obj + IO_LAST)).contains(&port)
        {
            return Err(Error::InvalidArgument);
        }
        u16::try_from(port).map_err(|_| Error::InvalidArgument)
    }

    /// `ioports_read(plage, port)` (66).
    pub fn sys_ioports_read(
        &mut self,
        caller: &ProcessRef,
        h: u64,
        port: u64,
    ) -> Result<u8, Error> {
        let port = self.port(caller, h, port, Rights::READ)?;
        Ok(self.machine.read_port(port))
    }

    /// `ioports_write(plage, port, octet)` (67). `AccessDenied` pour une
    /// commande du 8042 qui réinitialise la machine (0.36.0).
    pub fn sys_ioports_write(
        &mut self,
        caller: &ProcessRef,
        h: u64,
        port: u64,
        value: u64,
    ) -> Result<(), Error> {
        let port = self.port(caller, h, port, Rights::WRITE)?;
        let value = u8::try_from(value).map_err(|_| Error::InvalidArgument)?;
        if port == I8042_COMMAND && resets_the_machine(value) {
            return Err(Error::AccessDenied);
        }
        self.machine.write_port(port, value);
        Ok(())
    }
}
