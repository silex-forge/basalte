//! Tables SMBIOS (0.8.2 ; remises à un service depuis 0.9.0) : le point d'entrée que le chargeur a trouvé dans
//! la table de configuration de l'UEFI est vérifié ici, puis copié avec la
//! table de structures pour le seul service qui en tient la capacité.
//!
//! Rien n'est lu avant que `allowed(adresse, longueur)` — la carte mémoire,
//! côté noyau — ne l'ait permis ; rien n'est rendu si une vérification
//! échoue : ancre, longueur et somme de contrôle du point d'entrée (les deux
//! sommes du format 2.x), table non vide, bornée par [`MAX_TABLE_BYTES`],
//! sans débordement d'adresse. Le contenu de la table n'est pas analysé :
//! c'est le travail du service, sur sa copie.
//!
//! Ces tables portent des numéros de série et des identifiants de la
//! machine : le service qui reçoit la copie ne doit en exposer que ce qu'on
//! lui demande (fabricant et version du micrologiciel).

use core::fmt;

use crate::PhysicalMemory;

/// Signature de la copie remise au service.
pub const COPY_MAGIC: [u8; 4] = *b"SMB1";
/// En-tête de la copie, en octets ; le point d'entrée suit.
pub const COPY_HEADER: u64 = 32;
/// Place du point d'entrée dans la copie (complété par des zéros).
pub const COPY_ENTRY: u64 = 32;
/// Décalage de la table de structures dans la copie.
pub const COPY_TABLE: u64 = COPY_HEADER + COPY_ENTRY;
/// Taille maximale de la copie entière.
pub const MAX_COPY_BYTES: u64 = 64 * 1024;
/// Taille maximale d'une table de structures : au-delà, rien n'est remis.
pub const MAX_TABLE_BYTES: u32 = (MAX_COPY_BYTES - COPY_TABLE) as u32;

/// Longueur du point d'entrée 3.x (`_SM3_`).
const ENTRY3_BYTES: usize = 0x18;
/// Longueur du point d'entrée 2.x (`_SM_`) ; la version 2.1 annonçait 0x1E
/// pour la même structure.
const ENTRY2_BYTES: usize = 0x1F;

/// Pourquoi aucune copie n'est remise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoSmbios {
    /// La carte mémoire ne permet pas de lire le point d'entrée.
    EntryRefused,
    /// Le point d'entrée ne se lit pas.
    EntryUnreadable,
    /// Ni `_SM3_` ni `_SM_`.
    NoAnchor,
    /// Longueur annoncée impossible pour ce format.
    BadLength,
    /// Somme de contrôle du point d'entrée non nulle.
    BadChecksum,
    /// Ancre `_DMI_` absente ou seconde somme non nulle (format 2.x).
    BadIntermediate,
    /// Table de structures vide.
    EmptyTable,
    /// Table de plus de [`MAX_TABLE_BYTES`].
    TableTooLong,
    /// L'adresse de la table déborde avec sa longueur.
    TableOverflow,
    /// La carte mémoire ne permet pas de lire la table.
    TableRefused,
}

impl fmt::Display for NoSmbios {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::EntryRefused => "entry point outside readable firmware memory",
            Self::EntryUnreadable => "entry point unreadable",
            Self::NoAnchor => "no anchor",
            Self::BadLength => "bad entry point length",
            Self::BadChecksum => "bad entry point checksum",
            Self::BadIntermediate => "bad intermediate anchor or checksum",
            Self::EmptyTable => "empty structure table",
            Self::TableTooLong => "structure table too long",
            Self::TableOverflow => "structure table address overflows",
            Self::TableRefused => "structure table outside readable firmware memory",
        })
    }
}

/// Point d'entrée vérifié et table qu'il désigne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Smbios {
    entry: [u8; COPY_ENTRY as usize],
    entry_len: u8,
    major: u8,
    minor: u8,
    table_addr: u64,
    table_len: u32,
}

impl Smbios {
    /// Version du format (majeure, mineure).
    pub fn version(&self) -> (u8, u8) {
        (self.major, self.minor)
    }

    /// Adresse physique de la table de structures.
    pub fn table_addr(&self) -> u64 {
        self.table_addr
    }

    /// Longueur de la table de structures, de 1 à [`MAX_TABLE_BYTES`].
    pub fn table_len(&self) -> u32 {
        self.table_len
    }

    /// Longueur de la copie entière, au plus [`MAX_COPY_BYTES`].
    pub fn copy_len(&self) -> u64 {
        COPY_TABLE + u64::from(self.table_len)
    }

    /// En-tête de la copie : signature, longueur du point d'entrée,
    /// version, longueur de la table, longueur totale ; le reste à zéro.
    pub fn header(&self) -> [u8; COPY_HEADER as usize] {
        let mut h = [0; COPY_HEADER as usize];
        h[..4].copy_from_slice(&COPY_MAGIC);
        h[4] = self.entry_len;
        h[5] = self.major;
        h[6] = self.minor;
        h[8..12].copy_from_slice(&self.table_len.to_le_bytes());
        h[12..16].copy_from_slice(&(self.copy_len() as u32).to_le_bytes());
        h
    }

    /// Point d'entrée tel que lu, complété par des zéros.
    pub fn entry(&self) -> &[u8; COPY_ENTRY as usize] {
        &self.entry
    }
}

fn sums_to_zero(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |acc, b| acc.wrapping_add(*b)) == 0
}

/// Vérifie le point d'entrée à l'adresse physique `entry` et les bornes de
/// sa table. `allowed(adresse, longueur)` est demandé avant chaque lecture
/// et pour la table entière.
pub fn locate(
    mem: &mut impl PhysicalMemory,
    entry: u64,
    mut allowed: impl FnMut(u64, u64) -> bool,
) -> Result<Smbios, NoSmbios> {
    let mut bytes = [0u8; COPY_ENTRY as usize];
    // Les deux formats ont au moins 24 octets : de quoi lire l'ancre et la
    // longueur annoncée.
    if !allowed(entry, ENTRY3_BYTES as u64) {
        return Err(NoSmbios::EntryRefused);
    }
    if !mem.read(entry, &mut bytes[..ENTRY3_BYTES]) {
        return Err(NoSmbios::EntryUnreadable);
    }
    let (len, major, minor, table_addr, table_len) = if bytes.starts_with(b"_SM3_") {
        let len = usize::from(bytes[6]);
        if !(ENTRY3_BYTES..=bytes.len()).contains(&len) {
            return Err(NoSmbios::BadLength);
        }
        read_rest(mem, entry, &mut bytes, len, &mut allowed)?;
        if !sums_to_zero(&bytes[..len]) {
            return Err(NoSmbios::BadChecksum);
        }
        let table_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let mut addr = [0; 8];
        addr.copy_from_slice(&bytes[16..24]);
        (len, bytes[7], bytes[8], u64::from_le_bytes(addr), table_len)
    } else if bytes.starts_with(b"_SM_") {
        let len = usize::from(bytes[5]);
        if len != ENTRY2_BYTES && len != ENTRY2_BYTES - 1 {
            return Err(NoSmbios::BadLength);
        }
        read_rest(mem, entry, &mut bytes, ENTRY2_BYTES, &mut allowed)?;
        if !sums_to_zero(&bytes[..len]) {
            return Err(NoSmbios::BadChecksum);
        }
        if &bytes[16..21] != b"_DMI_" || !sums_to_zero(&bytes[16..ENTRY2_BYTES]) {
            return Err(NoSmbios::BadIntermediate);
        }
        let table_len = u32::from(u16::from_le_bytes([bytes[22], bytes[23]]));
        let addr = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        (ENTRY2_BYTES, bytes[6], bytes[7], u64::from(addr), table_len)
    } else {
        return Err(NoSmbios::NoAnchor);
    };
    if table_len == 0 {
        return Err(NoSmbios::EmptyTable);
    }
    if table_len > MAX_TABLE_BYTES {
        return Err(NoSmbios::TableTooLong);
    }
    if table_addr.checked_add(u64::from(table_len)).is_none() {
        return Err(NoSmbios::TableOverflow);
    }
    if !allowed(table_addr, u64::from(table_len)) {
        return Err(NoSmbios::TableRefused);
    }
    Ok(Smbios {
        entry: bytes,
        entry_len: len as u8,
        major,
        minor,
        table_addr,
        table_len,
    })
}

/// Lit les octets du point d'entrée au-delà des 24 premiers, jusqu'à `len`.
fn read_rest(
    mem: &mut impl PhysicalMemory,
    entry: u64,
    bytes: &mut [u8; COPY_ENTRY as usize],
    len: usize,
    allowed: &mut impl FnMut(u64, u64) -> bool,
) -> Result<(), NoSmbios> {
    if len == ENTRY3_BYTES {
        return Ok(());
    }
    if !allowed(entry, len as u64) {
        return Err(NoSmbios::EntryRefused);
    }
    if !mem.read(entry + ENTRY3_BYTES as u64, &mut bytes[ENTRY3_BYTES..len]) {
        return Err(NoSmbios::EntryUnreadable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    extern crate std;
    use std::vec;
    use std::vec::Vec;

    /// Mémoire physique faite de blocs ; compte les octets lus.
    #[derive(Default)]
    struct Fake {
        blocks: Vec<(u64, Vec<u8>)>,
        read: u64,
    }

    impl Fake {
        fn put(&mut self, addr: u64, bytes: Vec<u8>) {
            self.blocks.retain(|(a, _)| *a != addr);
            self.blocks.push((addr, bytes));
        }
    }

    impl PhysicalMemory for Fake {
        fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool {
            for (start, bytes) in &self.blocks {
                let Some(at) = addr.checked_sub(*start) else {
                    continue;
                };
                let at = at as usize;
                if at + buf.len() <= bytes.len() {
                    buf.copy_from_slice(&bytes[at..at + buf.len()]);
                    self.read += buf.len() as u64;
                    return true;
                }
            }
            false
        }
    }

    const ENTRY: u64 = 0x7F00_0000;
    const TABLE: u64 = 0x7F10_0000;

    fn fix(bytes: &mut [u8], at: usize, from: usize, to: usize) {
        bytes[at] = 0;
        let sum = bytes[from..to].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        bytes[at] = 0u8.wrapping_sub(sum);
    }

    fn entry3(table: u64, len: u32) -> Vec<u8> {
        let mut e = vec![0u8; 0x18];
        e[..5].copy_from_slice(b"_SM3_");
        e[6] = 0x18;
        (e[7], e[8], e[9], e[10]) = (3, 4, 0, 1);
        e[12..16].copy_from_slice(&len.to_le_bytes());
        e[16..24].copy_from_slice(&table.to_le_bytes());
        fix(&mut e, 5, 0, 0x18);
        e
    }

    fn entry2(table: u32, len: u16) -> Vec<u8> {
        let mut e = vec![0u8; 0x1F];
        e[..4].copy_from_slice(b"_SM_");
        e[5] = 0x1F;
        (e[6], e[7]) = (2, 8);
        e[16..21].copy_from_slice(b"_DMI_");
        e[22..24].copy_from_slice(&len.to_le_bytes());
        e[24..28].copy_from_slice(&table.to_le_bytes());
        e[28..30].copy_from_slice(&9u16.to_le_bytes());
        fix(&mut e, 21, 16, 0x1F);
        fix(&mut e, 4, 0, 0x1F);
        e
    }

    fn machine(entry: Vec<u8>) -> Fake {
        let mut mem = Fake::default();
        mem.put(ENTRY, entry);
        mem.put(TABLE, vec![0xAB; 4096]);
        mem
    }

    fn yes(_: u64, _: u64) -> bool {
        true
    }

    #[test]
    fn a_version_3_entry_point_is_located_and_described_by_the_copy_header() {
        let mut mem = machine(entry3(TABLE, 700));
        let s = locate(&mut mem, ENTRY, yes).unwrap();
        assert_eq!(s.version(), (3, 4));
        assert_eq!((s.table_addr(), s.table_len()), (TABLE, 700));
        assert_eq!(s.copy_len(), 64 + 700);
        // Le format de la copie, que le service lit, est figé.
        assert_eq!((COPY_HEADER, COPY_ENTRY, COPY_TABLE), (32, 32, 64));
        assert_eq!((MAX_COPY_BYTES, MAX_TABLE_BYTES), (65_536, 65_472));
        let h = s.header();
        assert_eq!(&h[..4], b"SMB1");
        assert_eq!((h[4], h[5], h[6], h[7]), (0x18, 3, 4, 0));
        assert_eq!(h[8..12], 700u32.to_le_bytes());
        assert_eq!(h[12..16], 764u32.to_le_bytes());
        assert_eq!(h[16..], [0; 16]);
        assert_eq!(s.entry()[..0x18], entry3(TABLE, 700)[..]);
        assert_eq!(s.entry()[0x18..], [0; 8]);
        // Seul le point d'entrée a été lu : la table est copiée ensuite.
        assert_eq!(mem.read, 0x18);
    }

    #[test]
    fn a_version_2_entry_point_is_located_with_both_checksums() {
        let mut mem = machine(entry2(TABLE as u32, 900));
        let s = locate(&mut mem, ENTRY, yes).unwrap();
        assert_eq!(s.version(), (2, 8));
        assert_eq!((s.table_addr(), s.table_len()), (TABLE, 900));
        assert_eq!(s.header()[4], 0x1F);
        assert_eq!(s.entry()[..0x1F], entry2(TABLE as u32, 900)[..]);
        assert_eq!(s.entry()[0x1F], 0);
        assert_eq!(mem.read, 0x1F);
        // La longueur 0x1E de la version 2.1 : même structure, somme sur 30.
        let mut old = entry2(TABLE as u32, 900);
        old[5] = 0x1E;
        old[0x1E] = 0;
        fix(&mut old, 21, 16, 0x1F);
        fix(&mut old, 4, 0, 0x1E);
        let s = locate(&mut machine(old), ENTRY, yes).unwrap();
        assert_eq!(s.table_len(), 900);
        assert_eq!(s.header()[4], 0x1F);
    }

    #[test]
    fn every_flipped_bit_of_an_entry_point_is_refused_or_changes_only_what_it_names() {
        for (good, checked) in [
            (entry3(TABLE, 700), 0x18usize),
            (entry2(TABLE as u32, 900), 0x1F),
        ] {
            for at in 0..checked {
                for bit in 0..8 {
                    let mut bad = good.clone();
                    bad[at] ^= 1 << bit;
                    // Un seul bit changé rompt la somme, quoi qu'il nomme.
                    let got = locate(&mut machine(bad), ENTRY, yes);
                    assert!(got.is_err(), "octet {at} bit {bit} : {got:?}");
                }
            }
        }
    }

    #[test]
    fn each_refusal_has_its_reason() {
        let with = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut e = entry3(TABLE, 700);
            change(&mut e);
            fix(&mut e, 5, 0, 0x18);
            locate(&mut machine(e), ENTRY, yes)
        };
        assert_eq!(with(&|e| e[0] = b'X'), Err(NoSmbios::NoAnchor));
        assert_eq!(with(&|e| e[6] = 0x17), Err(NoSmbios::BadLength));
        assert_eq!(with(&|e| e[6] = 0x21), Err(NoSmbios::BadLength));
        assert_eq!(
            with(&|e| e[12..16].copy_from_slice(&0u32.to_le_bytes())),
            Err(NoSmbios::EmptyTable)
        );
        assert_eq!(
            with(&|e| e[12..16].copy_from_slice(&(MAX_TABLE_BYTES + 1).to_le_bytes())),
            Err(NoSmbios::TableTooLong)
        );
        assert_eq!(
            with(&|e| e[16..24].copy_from_slice(&(u64::MAX - 699).to_le_bytes())),
            Err(NoSmbios::TableOverflow)
        );
        // La plus longue table admise, et la dernière adresse sans débordement.
        let s = with(&|e| e[12..16].copy_from_slice(&MAX_TABLE_BYTES.to_le_bytes())).unwrap();
        assert_eq!(s.copy_len(), MAX_COPY_BYTES);
        assert!(with(&|e| e[16..24].copy_from_slice(&(u64::MAX - 700).to_le_bytes())).is_ok());
        let mut sum = entry3(TABLE, 700);
        sum[5] ^= 0xFF;
        assert_eq!(
            locate(&mut machine(sum), ENTRY, yes),
            Err(NoSmbios::BadChecksum)
        );
        // Format 2.x : longueur, première somme, ancre et seconde somme.
        let with2 = |change: &dyn Fn(&mut Vec<u8>), fix_second: bool| {
            let mut e = entry2(TABLE as u32, 900);
            change(&mut e);
            if fix_second {
                fix(&mut e, 21, 16, 0x1F);
            }
            let len = usize::from(e[5]).min(0x1F);
            fix(&mut e, 4, 0, len);
            locate(&mut machine(e), ENTRY, yes)
        };
        assert_eq!(with2(&|e| e[5] = 0x1D, true), Err(NoSmbios::BadLength));
        assert_eq!(with2(&|e| e[5] = 0x20, true), Err(NoSmbios::BadLength));
        assert_eq!(
            with2(&|e| e[16] = b'X', true),
            Err(NoSmbios::BadIntermediate)
        );
        assert_eq!(
            with2(&|e| e[29] ^= 1, false),
            Err(NoSmbios::BadIntermediate)
        );
        assert_eq!(
            with2(&|e| e[22..24].copy_from_slice(&0u16.to_le_bytes()), true),
            Err(NoSmbios::EmptyTable)
        );
        let mut sum = entry2(TABLE as u32, 900);
        sum[4] ^= 0xFF;
        assert_eq!(
            locate(&mut machine(sum), ENTRY, yes),
            Err(NoSmbios::BadChecksum)
        );
    }

    #[test]
    fn nothing_is_read_that_the_memory_map_does_not_allow() {
        // Point d'entrée refusé : aucun octet lu.
        let mut mem = machine(entry3(TABLE, 700));
        assert_eq!(
            locate(&mut mem, ENTRY, |_, _| false),
            Err(NoSmbios::EntryRefused)
        );
        assert_eq!(mem.read, 0);
        // La demande porte sur l'adresse et la longueur exactes.
        let mut asked = Vec::new();
        let mut mem = machine(entry3(TABLE, 700));
        locate(&mut mem, ENTRY, |a, l| {
            asked.push((a, l));
            true
        })
        .unwrap();
        assert_eq!(asked, [(ENTRY, 0x18), (TABLE, 700)]);
        // Table refusée : rien n'est rendu.
        let mut mem = machine(entry3(TABLE, 700));
        assert_eq!(
            locate(&mut mem, ENTRY, |a, _| a == ENTRY),
            Err(NoSmbios::TableRefused)
        );
        // Format 2.x : les 31 octets sont demandés avant d'être lus.
        let mut asked = Vec::new();
        let mut mem = machine(entry2(TABLE as u32, 900));
        locate(&mut mem, ENTRY, |a, l| {
            asked.push((a, l));
            true
        })
        .unwrap();
        assert_eq!(asked, [(ENTRY, 0x18), (ENTRY, 0x1F), (TABLE, 900)]);
        let mut mem = machine(entry2(TABLE as u32, 900));
        assert_eq!(
            locate(&mut mem, ENTRY, |_, l| l == 0x18),
            Err(NoSmbios::EntryRefused)
        );
        assert_eq!(mem.read, 0x18);
    }

    #[test]
    fn an_unreadable_entry_point_is_said() {
        let mut mem = Fake::default();
        assert_eq!(locate(&mut mem, ENTRY, yes), Err(NoSmbios::EntryUnreadable));
        // Les 24 premiers octets se lisent, pas la suite du format 2.x.
        let mut mem = Fake::default();
        mem.put(ENTRY, entry2(TABLE as u32, 900)[..0x18].to_vec());
        assert_eq!(locate(&mut mem, ENTRY, yes), Err(NoSmbios::EntryUnreadable));
        // Un point d'entrée 3.x plus long que 24 octets : somme sur tout.
        let mut long = entry3(TABLE, 700);
        long.extend([1, 2, 3, 4, 5, 6, 7, 8]);
        long[6] = 0x20;
        fix(&mut long, 5, 0, 0x20);
        let mut mem = machine(long.clone());
        let s = locate(&mut mem, ENTRY, yes).unwrap();
        assert_eq!(s.header()[4], 0x20);
        assert_eq!(s.entry()[..], long[..]);
        long[0x1F] ^= 1;
        assert_eq!(
            locate(&mut machine(long), ENTRY, yes),
            Err(NoSmbios::BadChecksum)
        );
    }

    #[test]
    fn random_bytes_never_panic_and_never_pass_unchecked() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let rounds = if cfg!(miri) { 60 } else { 20_000 };
        for round in 0..rounds {
            let mut e = if round % 2 == 0 {
                entry3(TABLE, 700)
            } else {
                entry2(TABLE as u32, 900)
            };
            e.resize(32, 0);
            for _ in 0..1 + next() % 4 {
                let at = (next() % 32) as usize;
                e[at] = next() as u8;
            }
            if let Ok(s) = locate(&mut machine(e), ENTRY, yes) {
                assert!((1..=MAX_TABLE_BYTES).contains(&s.table_len()));
                assert!(
                    s.table_addr()
                        .checked_add(u64::from(s.table_len()))
                        .is_some()
                );
                assert!(s.copy_len() <= MAX_COPY_BYTES);
            }
        }
    }

    #[test]
    fn each_reason_has_its_own_text() {
        let all = [
            NoSmbios::EntryRefused,
            NoSmbios::EntryUnreadable,
            NoSmbios::NoAnchor,
            NoSmbios::BadLength,
            NoSmbios::BadChecksum,
            NoSmbios::BadIntermediate,
            NoSmbios::EmptyTable,
            NoSmbios::TableTooLong,
            NoSmbios::TableOverflow,
            NoSmbios::TableRefused,
        ];
        let texts: Vec<_> = all.iter().map(|r| std::format!("{r}")).collect();
        for (i, a) in texts.iter().enumerate() {
            assert!(!a.is_empty());
            for b in &texts[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }
}
