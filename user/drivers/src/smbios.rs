//! Sonde de la copie des tables SMBIOS (scénarios `smbios`,
//! `smbios-absent`, `smbios-refused`), lancée deux fois par le même
//! manifeste sur un noyau livré :
//!
//! - sans la capacité `smbios` (service `bystander`) : aucune de ses
//!   poignées n'est une mémoire, elle le dit et finit ;
//! - avec la capacité (service `smbios-probe`) : si `init` lui a remis la
//!   copie, elle vérifie sa poignée (lecture seule, non partageable), la
//!   projette, relit l'en-tête et le point d'entrée, parcourt les
//!   structures et dit le fabricant et la version du micrologiciel (type
//!   0) — rien d'autre : la table porte aussi des numéros de série. Sans
//!   copie remise, elle le dit.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::{Cap, start_block};
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, INIT_SELF, ObjectType, Rights, handle_duplicate, handle_info,
    info_word, log_write, memory_map, process_exit,
};

#[used]
static TEST_BUILD: [u8; 32] = *b"BASALTE-TEST-BUILD: smbios-probe";

/// Poignées regardées sans la capacité : bien au-delà de celles qu'un
/// service reçoit.
const HANDLES: u64 = 64;
/// Où la copie est projetée.
const COPY_VA: u64 = 64 << 30;
const PAGE: u64 = 4096;
/// Format de la copie (`basalte_acpi::smbios`).
const COPY_ENTRY: usize = 32;
const COPY_TABLE: usize = 64;
const MAX_COPY_BYTES: u64 = 64 * 1024;

fn fail(log: u64, why: &[u8]) -> ! {
    let mut line = [0u8; 64];
    let head = b"FAILED ";
    line[..head.len()].copy_from_slice(head);
    let n = why.len().min(line.len() - head.len());
    line[head.len()..head.len() + n].copy_from_slice(&why[..n]);
    let _ = log_write(log, &line[..head.len() + n]);
    process_exit(1)
}

/// Ligne en cours d'écriture, bornée.
struct Line {
    bytes: [u8; 120],
    len: usize,
}

impl Line {
    fn new() -> Self {
        Self {
            bytes: [0; 120],
            len: 0,
        }
    }

    fn text(&mut self, text: &[u8]) -> &mut Self {
        let n = text.len().min(self.bytes.len() - self.len);
        self.bytes[self.len..self.len + n].copy_from_slice(&text[..n]);
        self.len += n;
        self
    }

    fn number(&mut self, n: u64) -> &mut Self {
        let mut digits = [0u8; 20];
        let (mut len, mut rest) = (0, n);
        loop {
            digits[len] = b'0' + (rest % 10) as u8;
            (len, rest) = (len + 1, rest / 10);
            if rest == 0 {
                break;
            }
        }
        digits[..len].reverse();
        let copy = digits;
        self.text(&copy[..len])
    }

    /// Une chaîne de la table : imprimable seulement, 28 caractères au plus.
    fn quoted(&mut self, text: &[u8]) -> &mut Self {
        self.text(b"\"");
        for &b in text.iter().take(28) {
            let shown = if b.is_ascii_graphic() || b == b' ' {
                b
            } else {
                b'?'
            };
            self.text(&[shown]);
        }
        self.text(b"\"")
    }

    fn write(&self, log: u64) {
        if log_write(log, &self.bytes[..self.len]).is_err() {
            process_exit(4);
        }
    }
}

fn sums_to_zero(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |acc, b| acc.wrapping_add(*b)) == 0
}

/// Chaîne numéro `index` (à partir de 1) de la zone de chaînes `strings`.
fn string(strings: &[u8], index: u8) -> &[u8] {
    let mut rest = strings;
    for n in 1..=index {
        let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        if n == index {
            return &rest[..end];
        }
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
    &[]
}

/// Fabricant et version du micrologiciel (structure de type 0).
type Firmware<'a> = (&'a [u8], &'a [u8]);

/// Parcourt la table : nombre de structures, et (fabricant, version) du
/// micrologiciel si la structure de type 0 est là. `None` : table
/// malformée (structure qui déborde).
fn walk(table: &[u8]) -> Option<(u64, Option<Firmware<'_>>)> {
    let (mut at, mut count, mut firmware) = (0usize, 0u64, None);
    while at + 4 <= table.len() {
        let (kind, len) = (table[at], usize::from(table[at + 1]));
        if len < 4 || at + len > table.len() {
            return None;
        }
        // La zone de chaînes finit par deux octets nuls.
        let strings_at = at + len;
        let mut end = strings_at;
        while end + 1 < table.len() && (table[end] != 0 || table[end + 1] != 0) {
            end += 1;
        }
        if end + 1 >= table.len() {
            return None;
        }
        count += 1;
        if kind == 0 && len >= 6 && firmware.is_none() {
            let strings = &table[strings_at..=end];
            firmware = Some((
                string(strings, table[at + 4]),
                string(strings, table[at + 5]),
            ));
        }
        at = end + 2;
        // Type 127 : fin de la table.
        if kind == 127 {
            break;
        }
    }
    Some((count, firmware))
}

/// Sans la capacité : rien de ce que tient le service n'est une mémoire.
fn bystander(log: u64) -> ! {
    for h in 0..HANDLES {
        if handle_info(h, 0).is_ok_and(|info| info.word & 0xFF == ObjectType::Memory as u64) {
            fail(log, b"a memory handle without the capability");
        }
    }
    if log_write(log, b"no memory handle without the capability").is_err() {
        process_exit(4);
    }
    process_exit(0)
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: ce processus est un service lancé par `init` (manifeste
    // `smbios-probe.silex`), `word` est son mot de départ.
    let Ok(block) = (unsafe { start_block(word) }) else {
        process_exit(2)
    };
    let Some(log) = block.handle(Cap::Log).map(u64::from) else {
        process_exit(3)
    };
    if !block.grants().iter().any(|g| g.cap == Cap::Smbios) {
        bystander(log)
    }
    let Some(copy) = block.handle(Cap::Smbios).map(u64::from) else {
        // Déclarée, pas remise : le chargeur n'a rien transmis, ou le
        // noyau a refusé ce qu'il a transmis.
        if log_write(log, b"no SMBIOS copy handed").is_err() {
            process_exit(4);
        }
        process_exit(0)
    };
    let check = |ok: bool, why: &[u8]| {
        if !ok {
            fail(log, why);
        }
    };
    // La poignée : une mémoire, lecture et projection seulement — elle ne
    // se double pas et ne se projette pas en écriture.
    let info = handle_info(copy, 0).unwrap_or_else(|_| fail(log, b"handle"));
    check(
        info.word == info_word(ObjectType::Memory, Rights::READ | Rights::MAP, false),
        b"object type or rights",
    );
    check(
        handle_duplicate(copy, u64::from(Rights::READ.bits()), 0, 0).is_err(),
        b"copy duplicated",
    );
    check(
        info.bytes != 0 && info.bytes <= MAX_COPY_BYTES && info.bytes.is_multiple_of(PAGE),
        b"copy size",
    );
    let (me, pages) = (u64::from(INIT_SELF), info.bytes / PAGE);
    check(
        memory_map(me, copy, COPY_VA, 0, pages, ACCESS_READ | ACCESS_WRITE).is_err(),
        b"copy mapped writable",
    );
    check(
        memory_map(me, copy, COPY_VA, 0, pages, ACCESS_READ).is_ok(),
        b"copy not mapped",
    );
    // SAFETY: `info.bytes` octets viennent d'être projetés en lecture à
    // `COPY_VA` et le restent jusqu'à la fin du processus ; la mémoire est
    // scellée, personne ne l'écrit.
    let bytes = unsafe { core::slice::from_raw_parts(COPY_VA as *const u8, info.bytes as usize) };
    // En-tête : signature, longueurs cohérentes entre elles et avec la
    // mémoire remise.
    check(&bytes[..4] == b"SMB1", b"copy signature");
    let entry_len = usize::from(bytes[4]);
    let word =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let (table_len, total) = (word(8) as usize, word(12) as usize);
    check(
        table_len != 0 && total == COPY_TABLE + table_len && total as u64 <= info.bytes,
        b"copy lengths",
    );
    check(bytes[7] == 0 && bytes[16..32] == [0; 16], b"copy header");
    // Le point d'entrée, revérifié : la sonde ne croit pas le noyau.
    let entry = &bytes[COPY_ENTRY..COPY_TABLE];
    let three = entry.starts_with(b"_SM3_");
    check(three || entry.starts_with(b"_SM_"), b"entry anchor");
    check(
        (0x18..=32).contains(&entry_len) && entry[entry_len..] == [0; 32][entry_len..],
        b"entry length",
    );
    let declared = usize::from(if three { entry[6] } else { entry[5] });
    check(
        declared <= entry_len && sums_to_zero(&entry[..declared]),
        b"entry checksum",
    );
    let (major, minor) = if three {
        (entry[7], entry[8])
    } else {
        (entry[6], entry[7])
    };
    check((bytes[5], bytes[6]) == (major, minor), b"version");
    // Au-delà de la copie, la mémoire remise est à zéro.
    check(
        bytes[total..].iter().all(|b| *b == 0),
        b"bytes beyond the copy",
    );
    let table = &bytes[COPY_TABLE..total];
    let Some((count, firmware)) = walk(table) else {
        fail(log, b"structure table")
    };
    check(count != 0, b"no structure");
    let mut line = Line::new();
    line.text(b"SMBIOS ")
        .number(u64::from(major))
        .text(b".")
        .number(u64::from(minor))
        .text(b", ")
        .number(count)
        .text(b" structures, read-only copy");
    line.write(log);
    let mut line = Line::new();
    match firmware {
        Some((vendor, version)) => {
            line.text(b"firmware vendor ")
                .quoted(vendor)
                .text(b" version ")
                .quoted(version);
        }
        None => {
            line.text(b"no firmware structure");
        }
    }
    line.write(log);
    process_exit(0)
}
