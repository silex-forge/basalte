//! Énumération de toutes les tables (jalon 1.7, N10) et copie qu'en reçoit
//! `init`.
//!
//! [`enumerate`] parcourt la XSDT et la DSDT désignée par la FADT : chaque
//! table est vérifiée (en-tête lisible, longueur de 36 octets à
//! [`MAX_TABLE_LENGTH`], somme de contrôle, plage acceptée par le filtre
//! de l'appelant) ; une table malformée ou refusée est **sautée et dite**
//! ([`Skipped`]), jamais une panique ni une erreur. Au
//! plus [`MAX_TABLES`] tables après la RSDP et la XSDT, et au plus
//! [`MAX_COPY_BYTES`] octets de tables en tout.
//!
//! La copie (le noyau l'écrit dans une `Memory` neuve, `init` la lit) :
//! en-tête de [`COPY_HEADER`] octets (`BSLTACPI`, version `u32`, nombre
//! d'entrées `u32`), puis une entrée de [`COPY_ENTRY`] octets par table
//! (signature, 4 octets nuls, adresse physique d'origine, décalage dans la
//! copie, longueur), puis les tables, chacune à un décalage multiple de 8.
//! La RSDP y a la signature [`RSDP_SIGNATURE`]. [`CopyView`] valide une
//! copie et la lit comme une [`PhysicalMemory`] : [`crate::walk`] s'y
//! applique tel quel.

use core::fmt;

use crate::{
    AcpiError, HEADER_LENGTH, MAX_TABLE_LENGTH, PhysicalMemory, checked_table, checksum,
    read_array, u32_at, u64_at, xsdt_address,
};

/// Tables énumérées au plus, après la RSDP et la XSDT.
pub const MAX_TABLES: usize = 64;
/// Entrées de la copie au plus : la RSDP, la XSDT et [`MAX_TABLES`].
pub const MAX_ENTRIES: usize = MAX_TABLES + 2;
/// Octets de tables copiés au plus (en-tête et alignements en sus).
pub const MAX_COPY_BYTES: u64 = 4 << 20;
/// Tables sautées décrites au plus ; les suivantes sont seulement
/// comptées.
pub const MAX_SKIPPED: usize = 16;
/// Signature de la RSDP dans la copie (la sienne fait 8 octets).
pub const RSDP_SIGNATURE: [u8; 4] = *b"RSDP";
/// Signature de la copie.
pub const COPY_MAGIC: [u8; 8] = *b"BSLTACPI";
/// Version du format de la copie.
pub const COPY_VERSION: u32 = 1;
/// Taille de l'en-tête de la copie.
pub const COPY_HEADER: u64 = 16;
/// Taille d'une entrée de l'index de la copie.
pub const COPY_ENTRY: u64 = 32;

/// FADT : adresse 32 bits de la DSDT (ACPI 6.5, tableau 5.9, octet 40) et
/// `X_DSDT` 64 bits (octet 140).
const FADT_DSDT: usize = 40;
const FADT_X_DSDT: usize = 140;

/// Une table énumérée : signature, adresse physique, longueur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Table {
    pub signature: [u8; 4],
    pub addr: u64,
    pub len: u64,
}

/// Raison d'une table sautée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// En-tête ou corps illisible.
    Unreadable,
    /// Longueur hors de 36 octets à 1 Mio, ou qui sort de l'espace
    /// d'adressage.
    BadLength,
    /// Somme de contrôle non nulle.
    BadChecksum,
    /// Table désignée par la FADT comme DSDT sans en avoir la signature.
    NotDsdt,
    /// Déjà énumérée à la même adresse.
    Duplicate,
    /// Au-delà de [`MAX_TABLES`].
    TooMany,
    /// Au-delà de [`MAX_COPY_BYTES`].
    CopyFull,
    /// Dans la mémoire que le noyau distribue (refusée par le filtre de
    /// [`enumerate`]) : son contenu n'est pas fiable.
    Usable,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unreadable => "unreadable",
            Self::BadLength => "bad length",
            Self::BadChecksum => "bad checksum",
            Self::NotDsdt => "not a DSDT",
            Self::Duplicate => "listed twice",
            Self::TooMany => "more than 64 tables",
            Self::CopyFull => "copy limit reached",
            Self::Usable => "in usable memory",
        })
    }
}

/// Une table sautée : son adresse et la raison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skipped {
    pub addr: u64,
    pub reason: SkipReason,
}

/// Résultat de [`enumerate`] : les tables retenues dans l'ordre (RSDP,
/// XSDT, puis l'ordre de la XSDT, la DSDT juste après la FADT) et les
/// tables sautées.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableList {
    list: [Table; MAX_ENTRIES],
    count: usize,
    skipped: [Skipped; MAX_SKIPPED],
    skipped_count: usize,
    skipped_beyond: usize,
    data: u64,
}

impl TableList {
    const EMPTY: Self = Self {
        list: [Table {
            signature: [0; 4],
            addr: 0,
            len: 0,
        }; MAX_ENTRIES],
        count: 0,
        skipped: [Skipped {
            addr: 0,
            reason: SkipReason::Unreadable,
        }; MAX_SKIPPED],
        skipped_count: 0,
        skipped_beyond: 0,
        data: 0,
    };

    /// Tables retenues.
    pub fn tables(&self) -> &[Table] {
        &self.list[..self.count]
    }

    /// Tables sautées décrites (au plus [`MAX_SKIPPED`]).
    pub fn skipped(&self) -> &[Skipped] {
        &self.skipped[..self.skipped_count]
    }

    /// Tables sautées au-delà de [`MAX_SKIPPED`], seulement comptées.
    pub fn skipped_beyond(&self) -> usize {
        self.skipped_beyond
    }

    fn skip(&mut self, addr: u64, reason: SkipReason) {
        if self.skipped_count < MAX_SKIPPED {
            self.skipped[self.skipped_count] = Skipped { addr, reason };
            self.skipped_count += 1;
        } else {
            self.skipped_beyond += 1;
        }
    }

    fn push(&mut self, table: Table) {
        self.list[self.count] = table;
        self.count += 1;
        self.data += table.len;
    }

    /// Considère la table à `addr` : vérifiée, puis retenue ou sautée.
    /// `expected` : signature exigée (DSDT) ; `allowed` : filtre des plages
    /// (voir [`enumerate`]). Rend la table retenue.
    fn consider(
        &mut self,
        mem: &mut impl PhysicalMemory,
        addr: u64,
        expected: Option<&[u8; 4]>,
        allowed: &impl Fn(u64, u64) -> bool,
    ) -> Option<Table> {
        let verdict = (|| {
            if self.count >= MAX_ENTRIES {
                return Err(SkipReason::TooMany);
            }
            if self.tables().iter().any(|t| t.addr == addr) {
                return Err(SkipReason::Duplicate);
            }
            let header: [u8; HEADER_LENGTH as usize] =
                read_array(mem, addr).map_err(|_| SkipReason::Unreadable)?;
            let len = u64::from(u32_at(&header, 4));
            if !(HEADER_LENGTH..=MAX_TABLE_LENGTH).contains(&len) || addr.checked_add(len).is_none()
            {
                return Err(SkipReason::BadLength);
            }
            if !allowed(addr, len) {
                return Err(SkipReason::Usable);
            }
            let mut signature = [0; 4];
            signature.copy_from_slice(&header[..4]);
            if expected.is_some_and(|e| *e != signature) {
                return Err(SkipReason::NotDsdt);
            }
            if self.data + len > MAX_COPY_BYTES {
                return Err(SkipReason::CopyFull);
            }
            match checksum(mem, addr, len) {
                Ok(0) => Ok(Table {
                    signature,
                    addr,
                    len,
                }),
                Ok(_) => Err(SkipReason::BadChecksum),
                Err(_) => Err(SkipReason::Unreadable),
            }
        })();
        match verdict {
            Ok(table) => {
                self.push(table);
                Some(table)
            }
            Err(reason) => {
                self.skip(addr, reason);
                None
            }
        }
    }

    /// Longueur de la copie : en-tête, index, tables alignées sur 8.
    pub fn copy_len(&self) -> u64 {
        self.placed()
            .last()
            .map_or(index_len(self.count), |(t, at)| at + t.len)
    }

    /// Chaque table et son décalage dans la copie.
    pub fn placed(&self) -> impl Iterator<Item = (Table, u64)> + '_ {
        let mut at = index_len(self.count);
        self.tables().iter().map(move |t| {
            let here = at;
            at = (at + t.len).next_multiple_of(8);
            (*t, here)
        })
    }

    /// En-tête de la copie.
    pub fn header(&self) -> [u8; COPY_HEADER as usize] {
        let mut b = [0; COPY_HEADER as usize];
        b[..8].copy_from_slice(&COPY_MAGIC);
        b[8..12].copy_from_slice(&COPY_VERSION.to_le_bytes());
        // `count` est au plus `MAX_ENTRIES` : la conversion est exacte.
        b[12..16].copy_from_slice(&(self.count as u32).to_le_bytes());
        b
    }
}

/// Une entrée de l'index de la copie.
pub fn entry(table: &Table, offset: u64) -> [u8; COPY_ENTRY as usize] {
    let mut b = [0; COPY_ENTRY as usize];
    b[..4].copy_from_slice(&table.signature);
    b[8..16].copy_from_slice(&table.addr.to_le_bytes());
    b[16..24].copy_from_slice(&offset.to_le_bytes());
    b[24..32].copy_from_slice(&table.len.to_le_bytes());
    b
}

/// Fin de l'index d'une copie de `count` entrées, alignée sur 8.
fn index_len(count: usize) -> u64 {
    COPY_HEADER + COPY_ENTRY * count as u64
}

/// Énumère les tables à partir de la RSDP à `rsdp`. La RSDP et la XSDT
/// sont exigées (même contrôle que [`crate::walk`], erreur sinon) ; toute
/// autre table malformée est sautée, comme toute table dont la plage
/// `(adresse, longueur)` est refusée par `allowed` (le noyau y refuse la
/// mémoire qu'il distribue), sans que son corps soit lu.
pub fn enumerate(
    mem: &mut impl PhysicalMemory,
    rsdp: u64,
    allowed: impl Fn(u64, u64) -> bool,
) -> Result<TableList, AcpiError> {
    if rsdp == 0 {
        return Err(AcpiError::NoRsdp);
    }
    let (xsdt, rsdp_len) = xsdt_address(mem, rsdp)?;
    let xsdt_len = checked_table(mem, xsdt, b"XSDT", HEADER_LENGTH, 8)?;
    let mut list = TableList::EMPTY;
    list.push(Table {
        signature: RSDP_SIGNATURE,
        addr: rsdp,
        len: rsdp_len,
    });
    list.push(Table {
        signature: *b"XSDT",
        addr: xsdt,
        len: xsdt_len,
    });
    for i in 0..(xsdt_len - HEADER_LENGTH) / 8 {
        let entry: [u8; 8] = read_array(mem, xsdt + HEADER_LENGTH + 8 * i)?;
        let addr = u64::from_le_bytes(entry);
        let Some(table) = list.consider(mem, addr, None, &allowed) else {
            continue;
        };
        if &table.signature == b"FACP"
            && let Some(dsdt) = dsdt_address(mem, &table)
        {
            list.consider(mem, dsdt, Some(b"DSDT"), &allowed);
        }
    }
    Ok(list)
}

/// Adresse de la DSDT que désigne la FADT `fadt` (déjà vérifiée) :
/// `X_DSDT` s'il est présent et non nul, sinon `DSDT` ; `None` sans l'un
/// ni l'autre.
pub(crate) fn dsdt_address(mem: &mut impl PhysicalMemory, fadt: &Table) -> Option<u64> {
    if fadt.len >= (FADT_X_DSDT + 8) as u64 {
        let x: [u8; 8] = read_array(mem, fadt.addr + FADT_X_DSDT as u64).ok()?;
        let x = u64_at(&x, 0);
        if x != 0 {
            return Some(x);
        }
    }
    if fadt.len >= (FADT_DSDT + 4) as u64 {
        let d: [u8; 4] = read_array(mem, fadt.addr + FADT_DSDT as u64).ok()?;
        let d = u64::from(u32_at(&d, 0));
        if d != 0 {
            return Some(d);
        }
    }
    None
}

/// Refus d'une copie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyError {
    /// Plus courte que son en-tête ou son index.
    Truncated,
    /// Signature absente.
    BadMagic,
    /// Version inconnue.
    BadVersion,
    /// Plus de [`MAX_ENTRIES`] entrées.
    TooMany,
    /// Entrée `index` dont la table sort de la copie ou entre dans l'index.
    BadEntry { index: usize },
}

/// Une copie validée, lue comme la mémoire physique d'origine.
#[derive(Debug, Clone, Copy)]
pub struct CopyView<'a> {
    bytes: &'a [u8],
    count: usize,
}

impl<'a> CopyView<'a> {
    /// Valide `bytes` : en-tête, nombre d'entrées, chaque table dans la
    /// copie après l'index.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, CopyError> {
        let header = bytes
            .get(..COPY_HEADER as usize)
            .ok_or(CopyError::Truncated)?;
        if header[..8] != COPY_MAGIC {
            return Err(CopyError::BadMagic);
        }
        if u32_at(header, 8) != COPY_VERSION {
            return Err(CopyError::BadVersion);
        }
        let count = u32_at(header, 12) as usize;
        if count > MAX_ENTRIES {
            return Err(CopyError::TooMany);
        }
        let index = index_len(count);
        if (bytes.len() as u64) < index {
            return Err(CopyError::Truncated);
        }
        let view = Self { bytes, count };
        for i in 0..count {
            let (t, offset) = view.raw(i);
            let fits = offset >= index
                && offset
                    .checked_add(t.len)
                    .is_some_and(|end| end <= bytes.len() as u64)
                && t.addr.checked_add(t.len).is_some();
            if !fits {
                return Err(CopyError::BadEntry { index: i });
            }
        }
        Ok(view)
    }

    fn raw(&self, i: usize) -> (Table, u64) {
        let at = (COPY_HEADER + COPY_ENTRY * i as u64) as usize;
        let e = &self.bytes[at..at + COPY_ENTRY as usize];
        let mut signature = [0; 4];
        signature.copy_from_slice(&e[..4]);
        (
            Table {
                signature,
                addr: u64_at(e, 8),
                len: u64_at(e, 24),
            },
            u64_at(e, 16),
        )
    }

    /// Tables de la copie, dans l'ordre de l'index.
    pub fn tables(&self) -> impl Iterator<Item = Table> + '_ {
        (0..self.count).map(|i| self.raw(i).0)
    }

    /// Première table de signature `signature`.
    pub fn find(&self, signature: &[u8; 4]) -> Option<Table> {
        self.tables().find(|t| &t.signature == signature)
    }
}

impl PhysicalMemory for CopyView<'_> {
    /// Lit dans la copie la plage physique `[addr, addr + len)` si elle
    /// tient dans une seule table copiée ; faux sinon.
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool {
        let len = buf.len() as u64;
        for i in 0..self.count {
            let (t, offset) = self.raw(i);
            let Some(inside) = addr.checked_sub(t.addr) else {
                continue;
            };
            if inside.checked_add(len).is_some_and(|end| end <= t.len) {
                // Dans la copie : vérifié par `parse`.
                let from = (offset + inside) as usize;
                buf.copy_from_slice(&self.bytes[from..from + buf.len()]);
                return true;
            }
        }
        false
    }
}
