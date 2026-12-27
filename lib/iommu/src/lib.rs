//! Remappage DMA Intel VT-d du noyau Basalte (0.18.0), sans accès au
//! matériel : ce que le noyau écrit dans les registres d'une unité, les
//! entrées des tables des bus et des contextes, les tables d'un domaine,
//! et la lecture des fautes. Spécification VT-d (Intel, révision 4.1) :
//! registres au chapitre 11, structures en 9, mode hérité (« legacy
//! mode ») seul, tables du second niveau à 3 ou 4 niveaux.
//!
//! Les registres ne sont vus que par [`Registers`], la mémoire par mots
//! ([`PhysMem`]) et les trames par [`FrameSource`] : la crate reste sans
//! `unsafe`, testée sur l'hôte et sous Miri par une unité simulée.
#![no_std]
#![forbid(unsafe_code)]

use basalte_slab::{FrameSource, PAGE, PhysMem};

pub mod ir;

/// Registres d'une unité de remappage (décalages, spécification 11.4).
pub mod reg {
    pub const CAP: u64 = 0x08;
    pub const ECAP: u64 = 0x10;
    pub const GCMD: u64 = 0x18;
    pub const GSTS: u64 = 0x1C;
    pub const RTADDR: u64 = 0x20;
    pub const CCMD: u64 = 0x28;
    pub const FSTS: u64 = 0x34;
    pub const FECTL: u64 = 0x38;
}

/// Bits de `GCMD` et `GSTS`.
pub const TRANSLATION: u32 = 1 << 31;
pub const ROOT_POINTER: u32 = 1 << 30;
pub const WRITE_BUFFER: u32 = 1 << 27;
/// Bits de `GSTS` qui ne se recopient pas dans `GCMD` (commandes d'un
/// coup : pointeurs des tables, vidage du tampon d'écriture, journal) ;
/// spécification 11.4.4.
const ONE_SHOT: u32 = 0x6900_0000;

/// Une commande d'invalidation en cours (bit 63 de `CCMD` et du registre
/// d'invalidation de la TLB).
const BUSY: u64 = 1 << 63;
/// Invalidation globale : `CIRG` = 01 (bits 62:61) de `CCMD`, `IIRG` = 01
/// (bits 61:60) du registre de la TLB, avec vidage des lectures et
/// écritures en attente (`DR`, `DW`).
const CONTEXT_GLOBAL: u64 = BUSY | 1 << 61;
const IOTLB_GLOBAL: u64 = BUSY | 1 << 60 | 1 << 49 | 1 << 48;

/// Bits de `FSTS` : faute perdue (`PFO`), faute en attente (`PPF`).
const FAULT_OVERFLOW: u32 = 1 << 0;
const FAULT_PENDING: u32 = 1 << 1;
/// `FECTL.IM` : interruption de faute masquée.
pub const FAULT_INTERRUPT_MASKED: u32 = 1 << 31;

/// Lectures d'un registre au plus en attendant qu'une commande soit
/// prise : au-delà, l'unité est déclarée bloquée.
pub const POLLS: u32 = 1_000_000;

/// Accès aux registres d'une unité.
pub trait Registers {
    fn read32(&mut self, offset: u64) -> u32;
    fn write32(&mut self, offset: u64, value: u32);
    fn read64(&mut self, offset: u64) -> u64;
    fn write64(&mut self, offset: u64, value: u64);
}

/// Tables vues par l'unité : la mémoire par mots, des trames, et le vidage
/// d'une ligne de cache écrite (une unité sans cohérence, `ECAP.C` = 0, lit
/// la mémoire sans passer par les caches des cœurs).
pub trait Tables: PhysMem + FrameSource {
    fn flush(&mut self, addr: u64);
}

/// Une commande que l'unité n'a pas prise dans le temps imparti.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stuck(pub &'static str);

/// Refus d'une table de domaine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapError {
    /// Plus de trame pour une table intermédiaire (les tables déjà prises
    /// restent, vides ou partielles).
    NoFrame,
    /// Adresse hors de ce que les niveaux du domaine couvrent.
    TooWide,
    /// La page est dans une tranche reprise d'un autre domaine
    /// ([`map_image`]) : elle ne se modifie pas d'ici.
    Shared,
}

/// Ce que les registres `CAP` et `ECAP` disent de l'unité.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub cap: u64,
    pub ecap: u64,
}

impl Capabilities {
    pub fn read(regs: &mut impl Registers) -> Self {
        Self {
            cap: regs.read64(reg::CAP),
            ecap: regs.read64(reg::ECAP),
        }
    }

    /// Niveaux de tables du second niveau pris en charge (`SAGAW`, bits
    /// 12:8) : bit 1 pour 3 niveaux (39 bits), bit 2 pour 4 (48 bits).
    pub fn supports(&self, levels: u8) -> bool {
        let sagaw = (self.cap >> 8) & 0x1F;
        matches!(levels, 3 | 4) && sagaw & (1 << (levels - 2)) != 0
    }

    /// Largeur des adresses que l'unité traduit (`MGAW` + 1, bits 21:16).
    pub fn width(&self) -> u8 {
        ((self.cap >> 16) & 0x3F) as u8 + 1
    }

    /// Identifiants de domaine pris en charge (`ND`, bits 2:0).
    pub fn domains(&self) -> u32 {
        1 << (4 + 2 * (self.cap & 7))
    }

    /// Le tampon d'écriture doit être vidé après chaque écriture de table
    /// (`RWBF`, bit 4).
    pub fn needs_write_flush(&self) -> bool {
        self.cap & (1 << 4) != 0
    }

    /// Décalage du premier registre de faute (`FRO` × 16, bits 33:24) et
    /// nombre de ces registres (`NFR` + 1, bits 47:40).
    pub fn fault_records(&self) -> (u64, u32) {
        (
            ((self.cap >> 24) & 0x3FF) * 16,
            ((self.cap >> 40) & 0xFF) as u32 + 1,
        )
    }

    /// Tous les registres que le noyau emploie tiennent dans les `bytes`
    /// premiers octets : la CAP et l'ECAP placent les registres de faute et
    /// d'invalidation, jusqu'à 16 Kio plus loin.
    pub fn registers_fit(&self, bytes: u64) -> bool {
        let (first, count) = self.fault_records();
        first + u64::from(count) * 16 <= bytes && self.iotlb() + 8 <= bytes
    }

    /// Décalage du registre d'invalidation de la TLB (`IRO` × 16 + 8,
    /// bits 17:8 d'`ECAP`).
    pub fn iotlb(&self) -> u64 {
        ((self.ecap >> 8) & 0x3FF) * 16 + 8
    }
}

/// Niveaux communs à toutes les unités : 4 si chacune les prend, sinon 3
/// si chacune les prend ; `None` sinon.
pub fn common_levels(units: impl Iterator<Item = Capabilities> + Clone) -> Option<u8> {
    [4, 3]
        .into_iter()
        .find(|&levels| units.clone().all(|c| c.supports(levels)))
}

/// Entrée de la table des bus (128 bits) qui désigne la table des
/// contextes `table` (spécification 9.1).
pub fn root_entry(table: u64) -> (u64, u64) {
    (table | 1, 0)
}

/// Entrée de contexte (128 bits, spécification 9.3) : présente, requêtes
/// non traduites seules (`TT` = 00), traduites par la table du domaine
/// `domain` de `levels` niveaux (`AW` = niveaux − 2), identifiant `did`.
pub fn context_entry(domain: u64, levels: u8, did: u16) -> (u64, u64) {
    (domain | 1, u64::from(levels - 2) | u64::from(did) << 8)
}

/// Permissions d'une entrée de table de domaine : lecture (bit 0),
/// écriture (bit 1).
const READ_WRITE: u64 = 3;
const READ: u64 = 1;
const ADDRESS: u64 = 0x000F_FFFF_FFFF_F000;
/// Bit 52, que l'unité ignore (spécification 9.8) : la table désignée est
/// celle d'un autre domaine.
const SHARED: u64 = 1 << 52;
/// Ce que couvre une table du dernier niveau.
const CHUNK: u64 = 512 * PAGE;

/// Ouvre au périphérique la page `iova`, traduite vers `phys`, en lecture
/// et, si `writable`, en écriture, dans la table de domaine `root` de
/// `levels` niveaux ;
/// prend les tables intermédiaires qui manquent. Chaque mot écrit est
/// vidé du cache ([`Tables::flush`]).
pub fn map(
    t: &mut impl Tables,
    root: u64,
    levels: u8,
    iova: u64,
    phys: u64,
    writable: bool,
) -> Result<(), MapError> {
    let at = descend(t, root, levels, iova, 1)? + index(iova, 1) * 8;
    let access = if writable { READ_WRITE } else { READ };
    t.write(at, (phys & ADDRESS) | access);
    t.flush(at);
    Ok(())
}

/// Table de niveau `stop` qui couvre `iova` ; prend celles qui manquent.
fn descend(
    t: &mut impl Tables,
    root: u64,
    levels: u8,
    iova: u64,
    stop: u8,
) -> Result<u64, MapError> {
    check_width(levels, iova)?;
    let mut table = root;
    for level in (stop + 1..=levels).rev() {
        let at = table + index(iova, level) * 8;
        let entry = t.read(at);
        table = if entry & SHARED != 0 {
            return Err(MapError::Shared);
        } else if entry & READ_WRITE != 0 {
            entry & ADDRESS
        } else {
            let next = t.alloc_frame().ok_or(MapError::NoFrame)?;
            t.write(at, next | READ_WRITE);
            t.flush(at);
            next
        };
    }
    Ok(table)
}

/// Ouvre l'image `[start, end)` à l'identique et en lecture seule dans la
/// table `root`. `built` : un domaine qui l'a déjà ; chaque tranche entière
/// de 2 Mio reprend alors sa table au lieu d'en refaire les 512 entrées
/// (0.42.1 : 68 écritures au lieu de 34 816 pour 136 Mio). Une table reprise
/// n'est ni modifiée ni rendue par `root` ; `built` doit lui survivre.
pub fn map_image(
    t: &mut impl Tables,
    root: u64,
    levels: u8,
    (start, end): (u64, u64),
    built: Option<u64>,
) -> Result<(), MapError> {
    let mut page = start;
    while page < end {
        let whole = page.is_multiple_of(CHUNK) && end - page >= CHUNK;
        if let Some(built) = built.filter(|_| whole) {
            let leaf = descend(t, built, levels, page, 1)?;
            let at = descend(t, root, levels, page, 2)? + index(page, 2) * 8;
            if t.read(at) != 0 {
                return Err(MapError::Shared);
            }
            t.write(at, leaf | READ | SHARED);
            t.flush(at);
            page += CHUNK;
        } else {
            map(t, root, levels, page, page, false)?;
            page += PAGE;
        }
    }
    Ok(())
}

/// Plages de l'image à ouvrir : celles que l'unité adresse (fin à `limit` au
/// plus), réunies si elles se touchent. Plages vides : rien.
pub fn image_ranges(ranges: [(u64, u64); 2], limit: u64) -> [(u64, u64); 2] {
    let [a, b] = ranges.map(|r| if r.0 < r.1 && r.1 <= limit { r } else { (0, 0) });
    if a != (0, 0) && b != (0, 0) && a.0 <= b.1 && b.0 <= a.1 {
        [(a.0.min(b.0), a.1.max(b.1)), (0, 0)]
    } else {
        [a, b]
    }
}

/// Ce qui reste de `[start, end)` hors de l'image `image`
/// ([`image_ranges`] : deux plages disjointes) : trois plages, vides ou non.
/// Une plage réservée n'ouvre jamais l'image, ni en écriture ni à une autre
/// carte.
pub fn outside_image((start, end): (u64, u64), image: [(u64, u64); 2]) -> [(u64, u64); 3] {
    let [mut a, mut b] = image;
    if b.0 < a.0 {
        (a, b) = (b, a);
    }
    [
        (start, end.min(a.0)),
        (start.max(a.1), end.min(b.0)),
        (start.max(a.1).max(b.1), end),
    ]
    .map(|r| if r.0 < r.1 { r } else { (0, 0) })
}

/// Retire la page `iova` de la table de domaine `root` (rien si elle n'y
/// est pas). Les tables intermédiaires restent. L'appelant invalide la
/// TLB de l'unité avant que la page ne resserve.
pub fn unmap(t: &mut impl Tables, root: u64, levels: u8, iova: u64) {
    if check_width(levels, iova).is_err() {
        return;
    }
    let mut table = root;
    for level in (2..=levels).rev() {
        let entry = t.read(table + index(iova, level) * 8);
        if entry & READ_WRITE == 0 || entry & SHARED != 0 {
            return;
        }
        table = entry & ADDRESS;
    }
    let at = table + index(iova, 1) * 8;
    t.write(at, 0);
    t.flush(at);
}

/// Rend toutes les tables du domaine `root` de `levels` niveaux, racine
/// comprise (0.33.0, audit B3) ; jamais une page ouverte au périphérique, ni
/// une table reprise d'un autre domaine ([`map_image`]).
/// Rend leur nombre. L'appelant a retiré le domaine de son contexte et
/// invalidé l'unité avant : plus rien ne lit ces tables.
pub fn free_tables(t: &mut impl Tables, root: u64, levels: u8) -> u64 {
    let mut freed = 0;
    if levels > 1 {
        for i in 0..512 {
            let entry = t.read(root + i * 8);
            if entry & READ_WRITE != 0 && entry & SHARED == 0 {
                freed += free_tables(t, entry & ADDRESS, levels - 1);
            }
        }
    }
    t.free_frame(root);
    freed + 1
}

/// Traduction de `iova` dans la table `root` : l'adresse physique, si la
/// page est ouverte.
pub fn translate(t: &impl PhysMem, root: u64, levels: u8, iova: u64) -> Option<u64> {
    check_width(levels, iova).ok()?;
    let mut table = root;
    for level in (1..=levels).rev() {
        let entry = t.read(table + index(iova, level) * 8);
        if entry & READ_WRITE == 0 {
            return None;
        }
        table = entry & ADDRESS;
    }
    Some(table | (iova & (PAGE - 1)))
}

fn index(iova: u64, level: u8) -> u64 {
    (iova >> (12 + 9 * (u32::from(level) - 1))) & 0x1FF
}

fn check_width(levels: u8, iova: u64) -> Result<(), MapError> {
    if iova >> (12 + 9 * u32::from(levels)) != 0 {
        return Err(MapError::TooWide);
    }
    Ok(())
}

/// Attend que `done(regs)` soit vrai, [`POLLS`] lectures au plus.
fn poll(
    regs: &mut impl Registers,
    what: &'static str,
    mut done: impl FnMut(&mut dyn FnMut(u64) -> u64) -> bool,
) -> Result<(), Stuck> {
    for _ in 0..POLLS {
        let mut read = |offset: u64| {
            if offset == reg::GSTS || offset == reg::FSTS {
                u64::from(regs.read32(offset))
            } else {
                regs.read64(offset)
            }
        };
        if done(&mut read) {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(Stuck(what))
}

/// Pose une commande d'un coup de `GCMD` (bits persistants recopiés de
/// `GSTS`, spécification 11.4.4) et attend que `GSTS` dise `wanted`.
fn command(
    regs: &mut impl Registers,
    bit: u32,
    wanted: bool,
    what: &'static str,
) -> Result<(), Stuck> {
    let status = regs.read32(reg::GSTS) & !ONE_SHOT;
    let value = if wanted { status | bit } else { status & !bit };
    regs.write32(reg::GCMD, value);
    poll(regs, what, |read| {
        (read(reg::GSTS) as u32 & bit != 0) == wanted
    })
}

/// Vide le tampon d'écriture de l'unité si elle l'exige (`RWBF`), après
/// une écriture de tables.
pub fn flush_write_buffer(regs: &mut impl Registers, caps: Capabilities) -> Result<(), Stuck> {
    if !caps.needs_write_flush() {
        return Ok(());
    }
    let status = regs.read32(reg::GSTS) & !ONE_SHOT;
    regs.write32(reg::GCMD, status | WRITE_BUFFER);
    poll(regs, "write buffer", |read| {
        read(reg::GSTS) as u32 & WRITE_BUFFER == 0
    })
}

/// Invalide tout le cache des contextes de l'unité.
pub fn invalidate_contexts(regs: &mut impl Registers) -> Result<(), Stuck> {
    regs.write64(reg::CCMD, CONTEXT_GLOBAL);
    poll(regs, "context invalidation", |read| {
        read(reg::CCMD) & BUSY == 0
    })
}

/// Invalide toute la TLB de l'unité (toutes les traductions de tous les
/// domaines), lectures et écritures en attente vidées.
pub fn invalidate_iotlb(regs: &mut impl Registers, caps: Capabilities) -> Result<(), Stuck> {
    let at = caps.iotlb();
    regs.write64(at, IOTLB_GLOBAL);
    poll(regs, "IOTLB invalidation", |read| read(at) & BUSY == 0)
}

/// Active la traduction de l'unité sur la table des bus `root` : table
/// posée, caches des contextes et des traductions invalidés, puis
/// traduction en marche (spécification 6.5 et 11.4.4). Interruption de
/// faute masquée : les fautes sont relevées par [`take_faults`].
pub fn enable(regs: &mut impl Registers, caps: Capabilities, root: u64) -> Result<(), Stuck> {
    let fectl = regs.read32(reg::FECTL);
    regs.write32(reg::FECTL, fectl | FAULT_INTERRUPT_MASKED);
    flush_write_buffer(regs, caps)?;
    regs.write64(reg::RTADDR, root);
    command(regs, ROOT_POINTER, true, "root table pointer")?;
    invalidate_contexts(regs)?;
    invalidate_iotlb(regs, caps)?;
    command(regs, TRANSLATION, true, "translation enable")
}

/// Vrai si les requêtes DMA de `function` (bus sur les 8 bits hauts) passent
/// par une unité qui les traduit : `served`, une unité en marche la sert ;
/// `translating`, l'état de chaque unité, relu. Seulement sur le bus 0 :
/// ailleurs, la fonction est derrière un pont, et ni les échanges directs
/// entre cartes d'un commutateur, qu'aucune unité ne voit, ni l'identité
/// qu'un pont prête aux siennes ne sont connus du noyau. Toutes les unités,
/// et pas la seule qui la sert : le noyau ne suit pas toutes les portées.
pub fn confines(function: u16, served: bool, mut translating: impl Iterator<Item = bool>) -> bool {
    function >> 8 == 0 && served && translating.all(|on| on)
}

/// Vrai si la traduction de l'unité est en marche.
pub fn enabled(regs: &mut impl Registers) -> bool {
    regs.read32(reg::GSTS) & TRANSLATION != 0
}

/// Accès refusé par l'unité (registre d'enregistrement de faute,
/// spécification 11.4.14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fault {
    /// Fonction PCI qui l'a fait (bus << 8 | périphérique << 3 | fonction).
    pub source: u16,
    /// Page visée.
    pub address: u64,
    pub write: bool,
    /// Raison (`FR`, annexe A de la spécification).
    pub reason: u8,
}

impl Fault {
    /// Lit l'enregistrement fait de `low` (bits 63:0) et `high` (127:64).
    pub fn decode(low: u64, high: u64) -> Self {
        Self {
            source: high as u16,
            address: low & !(PAGE - 1),
            // `T` (bit 126) : 1 pour une lecture.
            write: high & (1 << 62) == 0,
            reason: (high >> 32) as u8,
        }
    }

    /// Indice de l'entrée d'interruption visée si la faute est un refus
    /// du remappage des interruptions (raisons 0x20 à 0x27 ; l'indice est
    /// aux bits 63:48 de l'enregistrement).
    pub fn interrupt(&self) -> Option<u16> {
        (0x20..=0x27)
            .contains(&self.reason)
            .then_some((self.address >> 48) as u16)
    }
}

/// Relève les fautes enregistrées par l'unité, de la première signalée
/// (`FSTS.FRI`) en tournant sur ses registres, au plus `out.len()`, et les
/// efface ; rend leur nombre et vrai si des fautes ont été perdues
/// (`PFO`, levé quand tous les registres étaient pleins).
pub fn take_faults(
    regs: &mut impl Registers,
    caps: Capabilities,
    out: &mut [Fault],
) -> (usize, bool) {
    let status = regs.read32(reg::FSTS);
    let lost = status & FAULT_OVERFLOW != 0;
    let mut count = 0;
    if status & FAULT_PENDING != 0 {
        let (first, records) = caps.fault_records();
        let start = (status >> 8) & 0xFF;
        for i in 0..records {
            if count == out.len() {
                break;
            }
            let at = first + u64::from((start + i) % records) * 16;
            let high = regs.read64(at + 8);
            if high & BUSY == 0 {
                continue;
            }
            out[count] = Fault::decode(regs.read64(at), high);
            count += 1;
            // `F` s'efface en l'écrivant à 1.
            regs.write64(at + 8, BUSY);
        }
    }
    if lost {
        regs.write32(reg::FSTS, FAULT_OVERFLOW);
    }
    (count, lost)
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
