//! File d'invalidation et remappage des interruptions (0.21.0, reste de la
//! demande K1). Spécification VT-d, révision 4.1 : file d'invalidation en
//! 6.5.2 et 11.4.9, descripteurs en 6.5.2.1 à 6.5.2.8 ; remappage des
//! interruptions au chapitre 5, entrée de la table (IRTE) en 9.10,
//! registre `IRTA` en 11.4.10.
//!
//! Une unité qui remappe les interruptions met en cache les entrées de sa
//! table ; ce cache ne s'invalide que par la file d'invalidation. Le noyau
//! met donc la file en marche avant le remappage, et passe ensuite toutes
//! ses invalidations (contextes, TLB, entrées d'interruption) par elle :
//! les registres d'invalidation ne servent plus une fois la file en
//! marche.
//!
//! La table est d'une page : 256 entrées, une par vecteur (l'indice d'une
//! entrée est son vecteur). Le format compatible reste refusé (`CFI` nul) :
//! un périphérique ne livre plus que les vecteurs que le noyau a posés
//! dans la table, jamais un vecteur choisi par son pilote (ni 240 à 255).

use crate::{Capabilities, Registers, Stuck, Tables, command, reg};

/// Registres de la file et de la table (spécification 11.4.9 et 11.4.10).
pub mod regs {
    pub const IQH: u64 = 0x80;
    pub const IQT: u64 = 0x88;
    pub const IQA: u64 = 0x90;
    pub const IRTA: u64 = 0xB8;
}

/// Bits de `GCMD` et `GSTS` : file en marche, remappage en marche, pointeur
/// de la table posé (commande d'un coup), format compatible permis.
pub const QUEUED_INVALIDATION: u32 = 1 << 26;
pub const INTERRUPT_REMAPPING: u32 = 1 << 25;
pub const TABLE_POINTER: u32 = 1 << 24;
pub const COMPATIBILITY: u32 = 1 << 23;

/// `FSTS.IQE` : un descripteur refusé par l'unité.
pub const QUEUE_ERROR: u32 = 1 << 4;

/// Entrées de la file (une page de descripteurs de 128 bits).
pub const QUEUE_ENTRIES: u64 = 256;
/// Entrées de la table des interruptions (une page) ; `IRTA.S` = 7.
pub const TABLE_ENTRIES: u64 = 256;
const TABLE_SIZE: u64 = 7;

/// Descripteurs (bits 3:0 : type ; granularité globale).
const CONTEXT_GLOBAL: u64 = 0x1 | 1 << 4;
const IOTLB_GLOBAL: u64 = 0x2 | 1 << 4 | 1 << 6 | 1 << 7;
const ENTRIES_GLOBAL: u64 = 0x4;
/// Attente : `SW` (bit 5) écrit la donnée (bits 63:32) à l'adresse (mot
/// haut, alignée sur 4).
const WAIT: u64 = 0x5 | 1 << 5;

impl Capabilities {
    /// File d'invalidation prise en charge (`ECAP.QI`, bit 1).
    pub fn queued_invalidation(&self) -> bool {
        self.ecap & (1 << 1) != 0
    }

    /// Remappage des interruptions pris en charge (`ECAP.IR`, bit 3).
    pub fn interrupt_remapping(&self) -> bool {
        self.ecap & (1 << 3) != 0
    }
}

/// File d'invalidation d'une unité : une page de descripteurs, un mot
/// d'état (dans une autre trame) que l'unité écrit à chaque attente.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Queue {
    pub base: u64,
    pub status: u64,
    /// Prochain descripteur à écrire.
    pub tail: u64,
    /// Dernière donnée d'attente écrite.
    pub sequence: u32,
}

impl Queue {
    pub const fn new(base: u64, status: u64) -> Self {
        Self {
            base,
            status,
            tail: 0,
            sequence: 0,
        }
    }

    /// Met la file en marche (traduction déjà en marche, aucune
    /// invalidation par les registres ensuite) : file vide, page posée
    /// (`QS` = 0 : 256 descripteurs de 128 bits), puis `QIE`.
    pub fn enable(&mut self, regs: &mut impl Registers) -> Result<(), Stuck> {
        if regs.read32(reg::GSTS) & QUEUED_INVALIDATION != 0 {
            command(
                regs,
                QUEUED_INVALIDATION,
                false,
                "queued invalidation disable",
            )?;
        }
        self.tail = 0;
        regs.write64(regs::IQT, 0);
        regs.write64(regs::IQA, self.base);
        command(
            regs,
            QUEUED_INVALIDATION,
            true,
            "queued invalidation enable",
        )
    }

    /// Invalide tout le cache des contextes, puis toute la TLB.
    pub fn invalidate_translations(
        &mut self,
        regs: &mut impl Registers,
        t: &mut impl Tables,
    ) -> Result<(), Stuck> {
        self.submit(regs, t, &[(CONTEXT_GLOBAL, 0), (IOTLB_GLOBAL, 0)])
    }

    /// Invalide toute la TLB.
    pub fn invalidate_iotlb(
        &mut self,
        regs: &mut impl Registers,
        t: &mut impl Tables,
    ) -> Result<(), Stuck> {
        self.submit(regs, t, &[(IOTLB_GLOBAL, 0)])
    }

    /// Invalide tout le cache des entrées d'interruption.
    pub fn invalidate_entries(
        &mut self,
        regs: &mut impl Registers,
        t: &mut impl Tables,
    ) -> Result<(), Stuck> {
        self.submit(regs, t, &[(ENTRIES_GLOBAL, 0)])
    }

    /// Écrit `descriptors` puis une attente, avance la queue, et attend que
    /// l'unité ait écrit la donnée de l'attente : tout ce qui précède est
    /// fini. Un descripteur refusé (`IQE`) ou une attente sans fin :
    /// `Stuck`.
    pub fn submit(
        &mut self,
        regs: &mut impl Registers,
        t: &mut impl Tables,
        descriptors: &[(u64, u64)],
    ) -> Result<(), Stuck> {
        self.sequence = self.sequence.wrapping_add(1).max(1);
        let wait = (WAIT | u64::from(self.sequence) << 32, self.status);
        t.write(self.status, 0);
        t.flush(self.status);
        for &(low, high) in descriptors.iter().chain([&wait]) {
            let at = self.base + self.tail * 16;
            t.write(at, low);
            t.write(at + 8, high);
            t.flush(at);
            self.tail = (self.tail + 1) % QUEUE_ENTRIES;
        }
        regs.write64(regs::IQT, self.tail * 16);
        let want = u64::from(self.sequence);
        let mut polls = 0;
        loop {
            if regs.read32(reg::FSTS) & QUEUE_ERROR != 0 {
                return Err(Stuck("invalidation queue error"));
            }
            if t.read(self.status) & 0xFFFF_FFFF == want {
                return Ok(());
            }
            polls += 1;
            if polls == crate::POLLS {
                return Err(Stuck("invalidation wait"));
            }
            core::hint::spin_loop();
        }
    }
}

/// Entrée de la table (spécification 9.10) : présente, livraison fixe,
/// destination physique, `vector` vers l'APIC d'identifiant `destination`
/// (sur 8 bits, bits 47:40 : `IRTA.EIME` reste nul), déclenchement par
/// niveau si `level`. Rend (mot bas, mot haut) ; aucune vérification de la
/// source.
pub fn entry(vector: u8, destination: u8, level: bool) -> (u64, u64) {
    let low = 1 | u64::from(level) << 4 | u64::from(vector) << 16 | u64::from(destination) << 40;
    (low, 0)
}

/// Entrée (mots bas et haut) d'un vecteur rendu : absente, fautes non
/// relevées (`FPD`, bit 1). La carte de l'ancien détenteur garde son
/// message : une faute par message remplirait le journal.
pub const WITHDRAWN: (u64, u64) = (1 << 1, 0);

/// L'entrée de mot bas `low`, tue (bit de présence nul, fautes non relevées :
/// `FPD`, bit 1) ou de nouveau présente. Une entrée absente (mot nul, ou
/// [`WITHDRAWN`]) le reste.
pub fn silenced(low: u64, silent: bool) -> u64 {
    match (low, silent) {
        (0, _) | (2, _) => low,
        (low, true) => low & !1 | 1 << 1,
        (low, false) => low & !(1 << 1) | 1,
    }
}

/// Pose la table `table` (une page) et met le remappage en marche, file
/// déjà en marche : `IRTA`, commande `SIRTP`, cache des entrées invalidé,
/// format compatible refusé, puis `IRE`.
pub fn enable(
    regs: &mut impl Registers,
    queue: &mut Queue,
    t: &mut impl Tables,
    table: u64,
) -> Result<(), Stuck> {
    regs.write64(regs::IRTA, table | TABLE_SIZE);
    command(regs, TABLE_POINTER, true, "interrupt table pointer")?;
    queue.invalidate_entries(regs, t)?;
    command(regs, COMPATIBILITY, false, "compatibility format off")?;
    command(
        regs,
        INTERRUPT_REMAPPING,
        true,
        "interrupt remapping enable",
    )
}

#[cfg(test)]
mod tests;
