use std::vec;
use std::vec::Vec;

use super::*;
use basalte_arch::PAGE_SIZE;

/// Mémoire physique simulée : des plages lisibles, chacune à son adresse ;
/// toute lecture qui ne tient pas dans une seule plage est refusée.
#[derive(Default)]
struct FakeMemory {
    areas: Vec<(u64, Vec<u8>)>,
    reads: usize,
}

impl FakeMemory {
    fn put(&mut self, addr: u64, bytes: Vec<u8>) {
        self.areas.push((addr, bytes));
    }
}

impl PhysicalMemory for FakeMemory {
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool {
        self.reads += 1;
        for (start, bytes) in &self.areas {
            let Some(offset) = addr.checked_sub(*start) else {
                continue;
            };
            let Ok(offset) = usize::try_from(offset) else {
                continue;
            };
            if let Some(src) = offset
                .checked_add(buf.len())
                .and_then(|end| bytes.get(offset..end))
            {
                buf.copy_from_slice(src);
                return true;
            }
        }
        false
    }
}

const RSDP_ADDR: u64 = 0x7fb7_e014;
const XSDT_ADDR: u64 = 0x7fb7_d0e8;
const FACP_ADDR: u64 = 0x7fb7_9000;
const MADT_ADDR: u64 = 0x7fb7_8000;

/// Ajuste l'octet `at` pour que la somme de `bytes` soit nulle.
fn fix_checksum(bytes: &mut [u8], at: usize) {
    bytes[at] = 0;
    let sum = bytes.iter().fold(0u8, |s, b| s.wrapping_add(*b));
    bytes[at] = 0u8.wrapping_sub(sum);
}

fn rsdp(revision: u8, xsdt: u64) -> Vec<u8> {
    let mut b = vec![0u8; 36];
    b[..8].copy_from_slice(b"RSD PTR ");
    b[9..15].copy_from_slice(b"BASALT");
    b[15] = revision;
    b[16..20].copy_from_slice(&0x7fb7_d000_u32.to_le_bytes());
    b[20..24].copy_from_slice(&36u32.to_le_bytes());
    b[24..32].copy_from_slice(&xsdt.to_le_bytes());
    fix_checksum(&mut b[..20], 8);
    fix_checksum(&mut b, 32);
    b
}

/// Table au format `DESCRIPTION_HEADER` + `body`, somme de contrôle juste.
fn table(signature: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 36];
    b[..4].copy_from_slice(signature);
    let len = u32::try_from(36 + body.len()).unwrap();
    b[4..8].copy_from_slice(&len.to_le_bytes());
    b[8] = 1;
    b[10..16].copy_from_slice(b"BASALT");
    b.extend_from_slice(body);
    fix_checksum(&mut b, 9);
    b
}

fn xsdt(entries: &[u64]) -> Vec<u8> {
    let body: Vec<u8> = entries.iter().flat_map(|e| e.to_le_bytes()).collect();
    table(b"XSDT", &body)
}

/// Corps d'une MADT : adresse de l'APIC local, drapeaux, structures.
fn madt_body(lapic: u32, flags: u32, entries: &[&[u8]]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&lapic.to_le_bytes());
    b.extend_from_slice(&flags.to_le_bytes());
    for e in entries {
        b.extend_from_slice(e);
    }
    b
}

/// Structure « Processor Local APIC » (type 0, 8 octets).
const LOCAL_APIC: [u8; 8] = [0, 8, 0, 0, 1, 0, 0, 0];

/// Structure « Local APIC Address Override » (type 5, 12 octets).
fn lapic_override(addr: u64) -> Vec<u8> {
    let mut b = vec![5, 12, 0, 0];
    b.extend_from_slice(&addr.to_le_bytes());
    b
}

/// Machine ordinaire : RSDP → XSDT → (FACP, MADT).
fn machine() -> FakeMemory {
    let mut mem = FakeMemory::default();
    mem.put(RSDP_ADDR, rsdp(2, XSDT_ADDR));
    mem.put(XSDT_ADDR, xsdt(&[FACP_ADDR, MADT_ADDR]));
    mem.put(FACP_ADDR, table(b"FACP", &[0; 8]));
    mem.put(
        MADT_ADDR,
        table(b"APIC", &madt_body(0xfee0_0000, 1, &[&LOCAL_APIC])),
    );
    mem
}

fn replace(mem: &mut FakeMemory, addr: u64, bytes: Vec<u8>) {
    mem.areas.retain(|(a, _)| *a != addr);
    mem.put(addr, bytes);
}

#[test]
fn a_valid_machine_gives_the_local_apic_address_and_the_tables_walked() {
    let mut mem = machine();
    let tables = walk(&mut mem, RSDP_ADDR).unwrap();
    assert_eq!(tables.madt.local_apic_address, 0xfee0_0000);
    assert!(tables.madt.pcat_compat);
    let madt_len = 36 + 8 + LOCAL_APIC.len() as u64;
    assert_eq!(
        tables.ranges,
        [
            TableRange {
                addr: RSDP_ADDR,
                len: 36
            },
            TableRange {
                addr: XSDT_ADDR,
                len: 36 + 16
            },
            TableRange {
                addr: MADT_ADDR,
                len: madt_len
            },
            // Pas de MCFG : plage vide.
            TableRange { addr: 0, len: 0 },
        ]
    );
    assert!(tables.mcfg.ecams().is_empty());
}

#[test]
fn the_pcat_compat_flag_is_read() {
    let mut mem = machine();
    replace(
        &mut mem,
        MADT_ADDR,
        table(b"APIC", &madt_body(0xfee0_0000, 0, &[])),
    );
    assert!(!walk(&mut mem, RSDP_ADDR).unwrap().madt.pcat_compat);
}

#[test]
fn a_local_apic_address_override_wins_over_the_header() {
    let mut mem = machine();
    let over = lapic_override(0x1_fee0_0000);
    replace(
        &mut mem,
        MADT_ADDR,
        table(
            b"APIC",
            &madt_body(0xfee0_0000, 1, &[&LOCAL_APIC, &over, &LOCAL_APIC]),
        ),
    );
    let tables = walk(&mut mem, RSDP_ADDR).unwrap();
    assert_eq!(tables.madt.local_apic_address, 0x1_fee0_0000);
}

#[test]
fn two_address_overrides_are_refused() {
    let mut mem = machine();
    let over = lapic_override(0x1_fee0_0000);
    replace(
        &mut mem,
        MADT_ADDR,
        table(b"APIC", &madt_body(0xfee0_0000, 1, &[&over, &over])),
    );
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadMadtEntry { offset: 56 })
    );
}

#[test]
fn an_override_of_the_wrong_length_is_refused() {
    let mut mem = machine();
    let mut over = lapic_override(0x1_fee0_0000);
    over[1] = 10;
    over.truncate(10);
    replace(
        &mut mem,
        MADT_ADDR,
        table(b"APIC", &madt_body(0xfee0_0000, 1, &[&over])),
    );
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadMadtEntry { offset: 44 })
    );
}

#[test]
fn no_rsdp_is_an_error() {
    assert_eq!(walk(&mut machine(), 0), Err(AcpiError::NoRsdp));
}

#[test]
fn an_unreadable_rsdp_is_an_error() {
    let mut mem = machine();
    assert_eq!(
        walk(&mut mem, 0x1000),
        Err(AcpiError::Unreadable { addr: 0x1000 })
    );
}

#[test]
fn a_bad_rsdp_signature_is_refused() {
    let mut mem = machine();
    let mut r = rsdp(2, XSDT_ADDR);
    r[7] = b'_';
    replace(&mut mem, RSDP_ADDR, r);
    assert_eq!(walk(&mut mem, RSDP_ADDR), Err(AcpiError::BadRsdpSignature));
}

#[test]
fn a_wrong_rsdp_checksum_is_refused() {
    let mut mem = machine();
    let mut r = rsdp(2, XSDT_ADDR);
    r[10] ^= 1; // OEMID, dans les 20 premiers octets
    replace(&mut mem, RSDP_ADDR, r);
    assert_eq!(walk(&mut mem, RSDP_ADDR), Err(AcpiError::BadRsdpChecksum));
}

#[test]
fn a_wrong_extended_checksum_is_refused() {
    let mut mem = machine();
    let mut r = rsdp(2, XSDT_ADDR);
    r[33] = 1; // réservé, couvert seulement par la somme étendue
    replace(&mut mem, RSDP_ADDR, r);
    assert_eq!(walk(&mut mem, RSDP_ADDR), Err(AcpiError::BadRsdpChecksum));
}

#[test]
fn a_revision_0_rsdp_is_refused() {
    // ACPI 1.0 : pas de XSDT, seulement une RSDT à adresses de 32 bits.
    let mut mem = machine();
    let mut r = rsdp(0, XSDT_ADDR);
    r.truncate(20);
    fix_checksum(&mut r, 8);
    replace(&mut mem, RSDP_ADDR, r);
    assert_eq!(walk(&mut mem, RSDP_ADDR), Err(AcpiError::RsdpRevision0));
}

#[test]
fn an_rsdp_shorter_than_its_v2_layout_is_refused() {
    let mut mem = machine();
    let mut r = rsdp(2, XSDT_ADDR);
    r[20..24].copy_from_slice(&20u32.to_le_bytes());
    fix_checksum(&mut r[..20], 8);
    fix_checksum(&mut r, 32);
    replace(&mut mem, RSDP_ADDR, r);
    assert_eq!(walk(&mut mem, RSDP_ADDR), Err(AcpiError::BadRsdpLength));
}

#[test]
fn a_null_xsdt_address_is_refused() {
    let mut mem = machine();
    replace(&mut mem, RSDP_ADDR, rsdp(2, 0));
    assert_eq!(walk(&mut mem, RSDP_ADDR), Err(AcpiError::NoXsdt));
}

#[test]
fn a_bad_xsdt_signature_is_refused() {
    let mut mem = machine();
    let mut x = xsdt(&[MADT_ADDR]);
    x[..4].copy_from_slice(b"RSDT");
    fix_checksum(&mut x, 9);
    replace(&mut mem, XSDT_ADDR, x);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadSignature {
            addr: XSDT_ADDR,
            expected: *b"XSDT"
        })
    );
}

#[test]
fn a_wrong_xsdt_checksum_is_refused() {
    let mut mem = machine();
    let mut x = xsdt(&[FACP_ADDR, MADT_ADDR]);
    x[40] ^= 0x80;
    replace(&mut mem, XSDT_ADDR, x);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadChecksum { addr: XSDT_ADDR })
    );
}

#[test]
fn an_xsdt_length_past_the_readable_memory_is_refused() {
    let mut mem = machine();
    let mut x = xsdt(&[FACP_ADDR, MADT_ADDR]);
    x[4..8].copy_from_slice(&(36u32 + 8 * 100).to_le_bytes());
    fix_checksum(&mut x, 9);
    replace(&mut mem, XSDT_ADDR, x);
    assert!(matches!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::Unreadable { .. })
    ));
}

#[test]
fn an_xsdt_length_that_is_not_header_plus_whole_entries_is_refused() {
    let mut mem = machine();
    for len in [0u32, 35, 36 + 7, 36 + 12] {
        let mut x = xsdt(&[FACP_ADDR, MADT_ADDR]);
        x[4..8].copy_from_slice(&len.to_le_bytes());
        fix_checksum(&mut x, 9);
        replace(&mut mem, XSDT_ADDR, x);
        assert_eq!(
            walk(&mut mem, RSDP_ADDR),
            Err(AcpiError::BadLength { addr: XSDT_ADDR }),
            "longueur {len}"
        );
    }
}

#[test]
fn a_huge_table_length_is_refused_before_any_read_of_its_body() {
    let mut mem = machine();
    // En-tête suivi d'un nombre entier d'entrées, juste au-delà de la
    // borne : seule la borne refuse (sans elle, la somme lirait 1 Mio).
    let huge = 36 + 8 * 131_068;
    assert!(huge > MAX_TABLE_LENGTH);
    let mut x = xsdt(&[FACP_ADDR, MADT_ADDR]);
    x[4..8].copy_from_slice(&u32::try_from(huge).unwrap().to_le_bytes());
    fix_checksum(&mut x, 9);
    replace(&mut mem, XSDT_ADDR, x);
    mem.reads = 0;
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadLength { addr: XSDT_ADDR })
    );
    // RSDP (deux lectures et deux sommes) et en-tête de la XSDT : rien
    // d'autre.
    assert_eq!(mem.reads, 5);
}

#[test]
fn a_table_that_wraps_around_the_address_space_is_refused() {
    let mut mem = machine();
    let top = u64::MAX - 20;
    replace(&mut mem, RSDP_ADDR, {
        let mut r = rsdp(2, top);
        fix_checksum(&mut r, 32);
        r
    });
    assert!(matches!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::Unreadable { .. } | AcpiError::BadLength { .. })
    ));
}

#[test]
fn no_madt_is_an_error() {
    let mut mem = machine();
    replace(&mut mem, XSDT_ADDR, xsdt(&[FACP_ADDR]));
    assert_eq!(walk(&mut mem, RSDP_ADDR), Err(AcpiError::NoMadt));
}

#[test]
fn a_wrong_madt_checksum_is_refused() {
    let mut mem = machine();
    let mut m = table(b"APIC", &madt_body(0xfee0_0000, 1, &[&LOCAL_APIC]));
    m[36] ^= 0x10;
    replace(&mut mem, MADT_ADDR, m);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadChecksum { addr: MADT_ADDR })
    );
}

#[test]
fn a_madt_without_its_fixed_fields_is_refused() {
    let mut mem = machine();
    replace(&mut mem, MADT_ADDR, table(b"APIC", &[0; 7]));
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadLength { addr: MADT_ADDR })
    );
}

#[test]
fn a_madt_entry_shorter_than_its_header_or_past_the_table_is_refused() {
    let mut mem = machine();
    // Longueur 0 : sans ce refus, le parcours ne progresserait plus.
    replace(
        &mut mem,
        MADT_ADDR,
        table(b"APIC", &madt_body(0xfee0_0000, 1, &[&[0, 0, 0, 0]])),
    );
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadMadtEntry { offset: 44 })
    );
    // Longueur qui déborde de la table.
    replace(
        &mut mem,
        MADT_ADDR,
        table(
            b"APIC",
            &madt_body(0xfee0_0000, 1, &[&LOCAL_APIC, &[0, 200, 0, 0]]),
        ),
    );
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadMadtEntry { offset: 52 })
    );
    // Un seul octet restant : pas même l'en-tête d'une structure.
    replace(
        &mut mem,
        MADT_ADDR,
        table(b"APIC", &madt_body(0xfee0_0000, 1, &[&[9]])),
    );
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadMadtEntry { offset: 44 })
    );
}

#[test]
fn an_unreadable_table_before_the_madt_is_skipped() {
    // Une SSDT ou une table d'un fabricant en mémoire illisible, avant la
    // MADT dans la XSDT : la MADT reste trouvée.
    let mut mem = machine();
    replace(
        &mut mem,
        XSDT_ADDR,
        xsdt(&[0x1234_5000, FACP_ADDR, MADT_ADDR]),
    );
    let tables = walk(&mut mem, RSDP_ADDR).unwrap();
    assert_eq!(tables.madt.local_apic_address, 0xfee0_0000);
    assert_eq!(tables.ranges[2].addr, MADT_ADDR);
}

#[test]
fn an_unreadable_xsdt_entry_without_a_madt_after_it_is_no_madt() {
    let mut mem = machine();
    replace(&mut mem, XSDT_ADDR, xsdt(&[FACP_ADDR, 0x1234_5000]));
    assert_eq!(walk(&mut mem, RSDP_ADDR), Err(AcpiError::NoMadt));
}

#[test]
fn an_unreadable_madt_body_is_an_error() {
    // Signature lisible, corps tronqué : la MADT elle-même est illisible.
    let mut mem = machine();
    replace(&mut mem, MADT_ADDR, b"APIC".to_vec());
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::Unreadable { addr: MADT_ADDR })
    );
}

/// Fenêtre simulée sur la mémoire de `machine` : une page à la fois,
/// projetée puis retirée à chaque lecture ; les pages illisibles sont
/// refusées.
struct FakeWindow {
    mem: FakeMemory,
    /// (page, décalage, longueur) de chaque lecture, dans l'ordre.
    reads: Vec<(u64, usize, usize)>,
    unreadable: Vec<u64>,
}

impl PageWindow for FakeWindow {
    fn read_in_page(&mut self, page: u64, offset: usize, buf: &mut [u8]) -> bool {
        assert_eq!(page % PAGE_SIZE, 0, "page alignée");
        assert!(
            offset + buf.len() <= PAGE_SIZE as usize,
            "lecture dans la page"
        );
        self.reads.push((page, offset, buf.len()));
        if self.unreadable.contains(&page) {
            return false;
        }
        // La mémoire simulée ne lit qu'une plage à la fois : chaque
        // morceau tient dans une page, donc dans la plage qui le couvre.
        self.mem.read(page + offset as u64, buf)
    }
}

fn window(mem: FakeMemory) -> PageByPage<FakeWindow> {
    PageByPage(FakeWindow {
        mem,
        reads: Vec::new(),
        unreadable: Vec::new(),
    })
}

#[test]
fn reads_are_split_at_page_boundaries() {
    let mut mem = FakeMemory::default();
    mem.put(0x1ff0, (0..48u8).collect());
    let mut w = window(mem);
    let mut buf = [0u8; 40];
    assert!(w.read(0x1ff4, &mut buf));
    assert_eq!(buf.to_vec(), (4..44u8).collect::<Vec<_>>());
    assert_eq!(w.0.reads, [(0x1000, 0xff4, 12), (0x2000, 0, 28)]);
    // Rien à lire : rien n'est projeté.
    assert!(w.read(0x5000, &mut []));
    assert_eq!(w.0.reads.len(), 2);
    // Une page illisible fait échouer toute la lecture.
    w.0.unreadable.push(0x2000);
    assert!(!w.read(0x1ff4, &mut buf));
    // Fin au-delà de l'espace d'adressage : refusée sans lecture.
    let before = w.0.reads.len();
    assert!(!w.read(u64::MAX - 3, &mut buf));
    assert_eq!(w.0.reads.len(), before);
}

#[test]
fn an_rsdp_in_the_legacy_bios_area_across_a_page_is_read_through_the_window() {
    // RSDP à cheval sur deux pages de la zone du BIOS (0xE0000 à 0xFFFFF),
    // hors de toute mémoire vive : lue page par page.
    let legacy = 0xF_0FF0;
    let mut mem = machine();
    mem.areas.retain(|(a, _)| *a != RSDP_ADDR);
    mem.put(legacy, rsdp(2, XSDT_ADDR));
    let mut w = window(mem);
    let tables = walk(&mut w, legacy).unwrap();
    assert_eq!(tables.madt.local_apic_address, 0xfee0_0000);
    assert!(w.0.reads.contains(&(0xF_0000, 0xFF0, 16)));
    assert!(w.0.reads.contains(&(0xF_1000, 0, 20)));
}

#[test]
fn errors_are_named_for_the_kernel_message() {
    use std::string::ToString;
    assert_eq!(AcpiError::NoRsdp.to_string(), "no RSDP");
    assert_eq!(
        AcpiError::RsdpRevision0.to_string(),
        "RSDP revision 0 (ACPI 1.0, no XSDT) refused"
    );
    assert_eq!(
        AcpiError::BadChecksum { addr: 0x1000 }.to_string(),
        "bad checksum in the table at 0x1000"
    );
    assert_eq!(AcpiError::NoMadt.to_string(), "no MADT");
}

/// Structure « Processor Local x2APIC » (type 9, 16 octets) d'identifiant
/// `id` et de drapeaux `flags`.
fn local_x2apic(id: u32, flags: u32) -> Vec<u8> {
    let mut b = vec![9, 16, 0, 0];
    b.extend_from_slice(&id.to_le_bytes());
    b.extend_from_slice(&flags.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b
}

#[test]
fn processors_enabled_or_online_capable_are_counted() {
    let mut mem = machine();
    assert_eq!(walk(&mut mem, RSDP_ADDR).unwrap().madt.processors, 1);
    // Désactivé (drapeaux 0) : pas compté ; « Online Capable » (bit 1) :
    // compté, il peut être mis en ligne ; x2APIC compté de même.
    let disabled = [0u8, 8, 1, 1, 0, 0, 0, 0];
    let capable = [0u8, 8, 2, 2, 2, 0, 0, 0];
    let x2 = local_x2apic(300, 1);
    let x2_off = local_x2apic(301, 0);
    replace(
        &mut mem,
        MADT_ADDR,
        table(
            b"APIC",
            &madt_body(
                0xfee0_0000,
                1,
                &[&LOCAL_APIC, &disabled, &capable, &x2, &x2_off],
            ),
        ),
    );
    let m = walk(&mut mem, RSDP_ADDR).unwrap().madt;
    assert_eq!(m.processors, 3);
    assert_eq!(m.apic_ids(), &[0, 2, 300]);
}

/// Défaut de 0.4.0 : une structure de processeur d'une longueur
/// non standard (8 pour le Local APIC, 16 pour le x2APIC, ACPI 6.5,
/// 5.2.12.2 et 5.2.12.12) ne fait plus échouer la MADT : elle est sautée
/// par son champ de longueur. Ses drapeaux sont lus s'ils tiennent dans
/// la structure ; sinon le processeur est compté (le compte ne sert qu'à
/// dimensionner la réserve du noyau : compter trop est sûr).
#[test]
fn a_processor_structure_of_a_non_standard_length_is_skipped_by_its_length() {
    let mut mem = machine();
    let short = [0u8, 6, 1, 1, 0, 0];
    let long_disabled = [0u8, 10, 2, 2, 0, 0, 0, 0, 0xAA, 0xAA];
    let mut short_x2 = local_x2apic(300, 1);
    short_x2[1] = 12;
    short_x2.truncate(12);
    replace(
        &mut mem,
        MADT_ADDR,
        table(
            b"APIC",
            &madt_body(
                0xfee0_0000,
                1,
                &[&short, &long_disabled, &short_x2, &LOCAL_APIC],
            ),
        ),
    );
    let m = walk(&mut mem, RSDP_ADDR).unwrap().madt;
    assert_eq!(m.processors, 3);
    assert_eq!(m.apic_ids(), &[0]);
}

/// Structure « I/O APIC » (type 1, 12 octets ; ACPI 6.5, table 5.24).
fn io_apic(id: u8, address: u32, gsi_base: u32) -> Vec<u8> {
    let mut b = vec![1, 12, id, 0];
    b.extend_from_slice(&address.to_le_bytes());
    b.extend_from_slice(&gsi_base.to_le_bytes());
    b
}

fn with_madt_entries(entries: &[&[u8]]) -> FakeMemory {
    let mut mem = machine();
    replace(
        &mut mem,
        MADT_ADDR,
        table(b"APIC", &madt_body(0xfee0_0000, 1, entries)),
    );
    mem
}

#[test]
fn every_io_apic_of_the_madt_is_listed_with_its_address_and_first_interrupt() {
    let a = io_apic(0, 0xfec0_0000, 0);
    let b = io_apic(1, 0xfec0_1000, 24);
    let mut mem = with_madt_entries(&[&LOCAL_APIC, &a, &b]);
    let madt = walk(&mut mem, RSDP_ADDR).unwrap().madt;
    assert_eq!(
        madt.ioapics(),
        &[
            IoApic {
                id: 0,
                address: 0xfec0_0000,
                gsi_base: 0
            },
            IoApic {
                id: 1,
                address: 0xfec0_1000,
                gsi_base: 24
            }
        ]
    );
    assert!(!madt.ioapics_dropped);
    assert_eq!(madt.processors, 1);
}

#[test]
fn an_io_apic_structure_too_short_for_its_fields_is_refused_a_longer_one_read() {
    let short = [1u8, 8, 0, 0, 0, 0, 0xc0, 0xfe];
    let mut mem = with_madt_entries(&[&short]);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadMadtEntry { offset: 44 })
    );
    let mut long = io_apic(2, 0xfec0_0000, 0);
    long[1] = 16;
    long.extend_from_slice(&[0; 4]);
    let mut mem = with_madt_entries(&[&long]);
    let madt = walk(&mut mem, RSDP_ADDR).unwrap().madt;
    assert_eq!(madt.ioapics().len(), 1);
    assert_eq!(madt.ioapics()[0].address, 0xfec0_0000);
}

#[test]
fn io_apic_registers_that_cross_a_page_are_refused() {
    // IOREGSEL à +0, IOWIN à +0x10, quatre octets : tout dans la page.
    let fits = io_apic(0, 0xfec0_0fec, 0);
    let mut mem = with_madt_entries(&[&fits]);
    assert!(walk(&mut mem, RSDP_ADDR).is_ok());
    let crosses = io_apic(0, 0xfec0_0fed, 0);
    let mut mem = with_madt_entries(&[&crosses]);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadMadtEntry { offset: 44 })
    );
}

#[test]
fn io_apics_beyond_the_capacity_are_reported_dropped() {
    let many: Vec<Vec<u8>> = (0..=MAX_IOAPICS as u32)
        .map(|i| io_apic(i as u8, 0xfec0_0000 + i * 0x1000, i * 24))
        .collect();
    let refs: Vec<&[u8]> = many.iter().map(Vec::as_slice).collect();
    let mut mem = with_madt_entries(&refs);
    let madt = walk(&mut mem, RSDP_ADDR).unwrap().madt;
    assert_eq!(madt.ioapics().len(), MAX_IOAPICS);
    assert!(madt.ioapics_dropped);
}

// ---- MCFG (espace de configuration PCI Express projeté) ----

const MCFG_ADDR: u64 = 0x7fb7_7000;

/// Structure d'allocation de la MCFG (16 octets : base, segment, premier
/// et dernier bus, réservé).
fn ecam_entry(base: u64, segment: u16, start: u8, end: u8) -> Vec<u8> {
    let mut b = base.to_le_bytes().to_vec();
    b.extend_from_slice(&segment.to_le_bytes());
    b.extend_from_slice(&[start, end, 0, 0, 0, 0]);
    b
}

/// Machine avec une MCFG de corps `entries` (après les 8 octets réservés).
fn with_mcfg(entries: &[Vec<u8>]) -> FakeMemory {
    let mut mem = machine();
    replace(
        &mut mem,
        XSDT_ADDR,
        xsdt(&[FACP_ADDR, MADT_ADDR, MCFG_ADDR]),
    );
    let mut body = vec![0u8; 8];
    for e in entries {
        body.extend_from_slice(e);
    }
    mem.put(MCFG_ADDR, table(b"MCFG", &body));
    mem
}

#[test]
fn the_ecam_of_q35_is_read_from_the_mcfg() {
    let mut mem = with_mcfg(&[ecam_entry(0xe000_0000, 0, 0, 255)]);
    let tables = walk(&mut mem, RSDP_ADDR).unwrap();
    assert_eq!(
        tables.mcfg.ecams(),
        &[Ecam {
            base: 0xe000_0000,
            segment: 0,
            start_bus: 0,
            end_bus: 255
        }]
    );
    // 256 bus de 1 Mio : 0xE0000000 à 0xF0000000.
    assert_eq!(
        tables.mcfg.ecams()[0].window(),
        Some((0xe000_0000, 0xf000_0000))
    );
    assert_eq!(
        tables.ranges[3],
        TableRange {
            addr: MCFG_ADDR,
            len: 36 + 8 + 16
        }
    );
}

#[test]
fn an_ecam_whose_first_bus_is_not_zero_has_no_window() {
    // Le sens de la base quand le premier bus n'est pas 0 n'a pas été
    // vérifié dans la spécification : rien n'est rendu dérivable.
    let e = Ecam {
        base: 0xe000_0000,
        segment: 0,
        start_bus: 1,
        end_bus: 255,
    };
    assert_eq!(e.window(), None);
    let top = Ecam {
        base: u64::MAX - 0xF_FFFF,
        segment: 0,
        start_bus: 0,
        end_bus: 0,
    };
    assert_eq!(top.window(), None);
    let small = Ecam {
        base: 0xb000_0000,
        segment: 1,
        start_bus: 0,
        end_bus: 63,
    };
    assert_eq!(small.window(), Some((0xb000_0000, 0xb400_0000)));
}

#[test]
fn a_malformed_mcfg_is_refused() {
    // Fin de bus avant le début.
    let mut mem = with_mcfg(&[ecam_entry(0xe000_0000, 0, 8, 7)]);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadMcfgEntry { offset: 44 })
    );
    // Base non alignée sur 1 Mio.
    let mut mem = with_mcfg(&[ecam_entry(0xe000_1000, 0, 0, 255)]);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadMcfgEntry { offset: 44 })
    );
    // Corps qui n'est pas un nombre entier de structures.
    let mut mem = with_mcfg(&[vec![0; 8]]);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadLength { addr: MCFG_ADDR })
    );
    // Somme de contrôle fausse.
    let mut mem = with_mcfg(&[ecam_entry(0xe000_0000, 0, 0, 255)]);
    let mut bad = table(
        b"MCFG",
        &[&[0u8; 8][..], &ecam_entry(0xe000_0000, 0, 0, 255)].concat(),
    );
    bad[9] ^= 1;
    replace(&mut mem, MCFG_ADDR, bad);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR),
        Err(AcpiError::BadChecksum { addr: MCFG_ADDR })
    );
}

#[test]
fn ecams_beyond_the_capacity_are_not_kept() {
    let many: Vec<Vec<u8>> = (0..=MAX_ECAMS as u16)
        .map(|i| ecam_entry(0x1_0000_0000 + u64::from(i) * 0x1000_0000, i, 0, 255))
        .collect();
    let mut mem = with_mcfg(&many);
    let tables = walk(&mut mem, RSDP_ADDR).unwrap();
    assert_eq!(tables.mcfg.ecams().len(), MAX_ECAMS);
}

// --- Énumération de toutes les tables et copie pour `init` (jalon 1.7, N10)

use crate::enumerate::{
    COPY_ENTRY, COPY_HEADER, COPY_MAGIC, CopyError, CopyView, MAX_COPY_BYTES, MAX_ENTRIES,
    MAX_SKIPPED, MAX_TABLES, RSDP_SIGNATURE, SkipReason, Skipped, Table, TableList, entry,
    enumerate,
};

const DSDT_ADDR: u64 = 0x7fb6_0000;

/// FADT dont l'octet 40 désigne `dsdt` (32 bits) et, si `x_dsdt` est
/// donné, l'octet 140 aussi (64 bits) : longueur 244 (ACPI 6.5) ou 116.
fn fadt(dsdt: u32, x_dsdt: Option<u64>) -> Vec<u8> {
    let mut body = vec![0u8; if x_dsdt.is_some() { 244 - 36 } else { 116 - 36 }];
    body[40 - 36..44 - 36].copy_from_slice(&dsdt.to_le_bytes());
    if let Some(x) = x_dsdt {
        body[140 - 36..148 - 36].copy_from_slice(&x.to_le_bytes());
    }
    table(b"FACP", &body)
}

/// Machine de `q35` réduite : RSDP → XSDT → (FACP → DSDT, APIC, MCFG).
fn q35() -> FakeMemory {
    let mut mem = FakeMemory::default();
    mem.put(RSDP_ADDR, rsdp(2, XSDT_ADDR));
    mem.put(XSDT_ADDR, xsdt(&[FACP_ADDR, MADT_ADDR, MCFG_ADDR]));
    mem.put(FACP_ADDR, fadt(DSDT_ADDR as u32, None));
    mem.put(DSDT_ADDR, table(b"DSDT", &[0x5b; 300]));
    mem.put(
        MADT_ADDR,
        table(b"APIC", &madt_body(0xfee0_0000, 1, &[&LOCAL_APIC])),
    );
    let mut mcfg = vec![0u8; 8];
    mcfg.extend_from_slice(&ecam_entry(0xe000_0000, 0, 0, 255));
    mem.put(MCFG_ADDR, table(b"MCFG", &mcfg));
    mem
}

fn signatures(list: &TableList) -> Vec<[u8; 4]> {
    list.tables().iter().map(|t| t.signature).collect()
}

#[test]
fn every_table_of_the_xsdt_and_the_dsdt_of_the_fadt_are_listed_in_order() {
    let mut mem = q35();
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    assert_eq!(
        signatures(&list),
        [
            RSDP_SIGNATURE,
            *b"XSDT",
            *b"FACP",
            *b"DSDT",
            *b"APIC",
            *b"MCFG"
        ]
    );
    assert!(list.skipped().is_empty());
    assert_eq!(list.skipped_beyond(), 0);
    let dsdt = list.tables()[3];
    assert_eq!((dsdt.addr, dsdt.len), (DSDT_ADDR, 336));
    assert_eq!(
        (list.tables()[0].addr, list.tables()[0].len),
        (RSDP_ADDR, 36)
    );
}

#[test]
fn the_64_bit_dsdt_address_of_a_long_fadt_wins_over_the_32_bit_one() {
    let mut mem = q35();
    let x = 0x1_0000_0000;
    replace(&mut mem, FACP_ADDR, fadt(0x1234_5000, Some(x)));
    mem.put(x, table(b"DSDT", &[1; 8]));
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    assert_eq!(list.tables()[3].addr, x);
    // `X_DSDT` nul : l'adresse 32 bits sert.
    replace(&mut mem, FACP_ADDR, fadt(DSDT_ADDR as u32, Some(0)));
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    assert_eq!(list.tables()[3].addr, DSDT_ADDR);
    // Ni l'une ni l'autre : pas de DSDT, rien de sauté.
    replace(&mut mem, FACP_ADDR, fadt(0, None));
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    assert_eq!(
        signatures(&list),
        [RSDP_SIGNATURE, *b"XSDT", *b"FACP", *b"APIC", *b"MCFG"]
    );
    assert!(list.skipped().is_empty());
}

#[test]
fn a_malformed_table_is_skipped_and_named_never_an_error() {
    let mut mem = q35();
    let (bad_sum, short, huge, missing, wraps) = (
        0x1000_0000,
        0x1100_0000,
        0x1200_0000,
        0x1300_0000,
        u64::MAX - 8,
    );
    let mut t = table(b"SSDT", &[7; 20]);
    t[9] ^= 1;
    mem.put(bad_sum, t);
    let mut t = table(b"SSDT", &[]);
    t[4..8].copy_from_slice(&35u32.to_le_bytes());
    mem.put(short, t);
    let mut t = table(b"SSDT", &[]);
    t[4..8].copy_from_slice(&(MAX_TABLE_LENGTH as u32 + 1).to_le_bytes());
    mem.put(huge, t);
    replace(
        &mut mem,
        XSDT_ADDR,
        xsdt(&[
            bad_sum, FACP_ADDR, short, MADT_ADDR, huge, missing, MADT_ADDR, wraps, MCFG_ADDR,
        ]),
    );
    // La DSDT que désigne la FADT n'en est pas une.
    replace(&mut mem, DSDT_ADDR, table(b"SSDT", &[0; 4]));
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    assert_eq!(
        signatures(&list),
        [RSDP_SIGNATURE, *b"XSDT", *b"FACP", *b"APIC", *b"MCFG"]
    );
    let skip = |addr, reason| Skipped { addr, reason };
    assert_eq!(
        list.skipped(),
        [
            skip(bad_sum, SkipReason::BadChecksum),
            skip(DSDT_ADDR, SkipReason::NotDsdt),
            skip(short, SkipReason::BadLength),
            skip(huge, SkipReason::BadLength),
            skip(missing, SkipReason::Unreadable),
            skip(MADT_ADDR, SkipReason::Duplicate),
            skip(wraps, SkipReason::Unreadable),
        ]
    );
    // Corps illisible après un en-tête lisible.
    let cut = 0x1400_0000;
    mem.put(cut, table(b"SSDT", &[3; 100])[..40].to_vec());
    replace(&mut mem, XSDT_ADDR, xsdt(&[cut]));
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    assert_eq!(list.skipped(), [skip(cut, SkipReason::Unreadable)]);
}

#[test]
fn the_rsdp_and_the_xsdt_are_required_as_by_the_walk() {
    let mut mem = q35();
    assert_eq!(enumerate(&mut mem, 0, |_, _| true), Err(AcpiError::NoRsdp));
    let mut bad = xsdt(&[MADT_ADDR]);
    bad[9] ^= 1;
    replace(&mut mem, XSDT_ADDR, bad);
    assert_eq!(
        enumerate(&mut mem, RSDP_ADDR, |_, _| true),
        Err(AcpiError::BadChecksum { addr: XSDT_ADDR })
    );
}

/// `n` tables valides distinctes, 4 Kio l'une de l'autre, à partir de 2 Gio.
fn many_tables(mem: &mut FakeMemory, n: u64) -> Vec<u64> {
    (0..n)
        .map(|i| {
            let addr = 0x8000_0000 + i * 4096;
            mem.put(addr, table(b"SSDT", &[i as u8; 4]));
            addr
        })
        .collect()
}

#[test]
fn at_most_64_tables_are_kept_and_more_than_16_skipped_only_counted() {
    let mut mem = q35();
    let addrs = many_tables(&mut mem, MAX_TABLES as u64 + 20);
    replace(&mut mem, XSDT_ADDR, xsdt(&addrs));
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    assert_eq!(list.tables().len(), MAX_ENTRIES);
    assert_eq!(list.tables()[MAX_ENTRIES - 1].addr, addrs[MAX_TABLES - 1]);
    assert_eq!(list.skipped().len(), MAX_SKIPPED);
    assert!(
        list.skipped()
            .iter()
            .all(|s| s.reason == SkipReason::TooMany)
    );
    assert_eq!(list.skipped()[0].addr, addrs[MAX_TABLES]);
    assert_eq!(list.skipped_beyond(), 20 - MAX_SKIPPED);
}

/// Mémoire d'une table de `len` octets à `addr` : en-tête puis zéros,
/// somme juste, sans tampon de sa taille.
struct BigTables {
    small: FakeMemory,
    big: Vec<(u64, [u8; 36])>,
    len: u64,
}

impl PhysicalMemory for BigTables {
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool {
        for (start, header) in &self.big {
            let Some(inside) = addr.checked_sub(*start) else {
                continue;
            };
            if inside + buf.len() as u64 <= self.len {
                for (i, b) in buf.iter_mut().enumerate() {
                    *b = header.get(inside as usize + i).copied().unwrap_or(0);
                }
                return true;
            }
        }
        self.small.read(addr, buf)
    }
}

// Cinq tables d'un Mio dont chaque octet est lu et sommé : une dizaine de
// minutes sous Miri, presque toute la durée de `miri-acpi`. La crate
// interdit `unsafe` et la limite tient à `MAX_TABLE_LENGTH`, qu'on ne
// réduit pas pour un essai : il est joué sur l'hôte seulement.
#[test]
#[cfg_attr(miri, ignore = "5 Mio lus octet par octet, sans unsafe à vérifier")]
fn tables_past_4_mib_in_all_are_skipped_for_the_copy_limit() {
    let mut small = FakeMemory::default();
    let addrs: Vec<u64> = (0..5)
        .map(|i| 0x1_0000_0000 + i * MAX_TABLE_LENGTH)
        .collect();
    small.put(RSDP_ADDR, rsdp(2, XSDT_ADDR));
    small.put(XSDT_ADDR, xsdt(&addrs));
    let header = |i: u64| {
        let mut h = table(b"SSDT", &[]);
        h[4..8].copy_from_slice(&(MAX_TABLE_LENGTH as u32).to_le_bytes());
        h[20] = i as u8;
        fix_checksum(&mut h, 9);
        let mut a = [0; 36];
        a.copy_from_slice(&h);
        a
    };
    let mut mem = BigTables {
        small,
        big: addrs
            .iter()
            .enumerate()
            .map(|(i, a)| (*a, header(i as u64)))
            .collect(),
        len: MAX_TABLE_LENGTH,
    };
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    // 36 + 76 + 3 Mio tiennent dans 4 Mio, pas un quatrième Mio.
    assert_eq!(list.tables().len(), 2 + 3);
    let data: u64 = list.tables().iter().map(|t| t.len).sum();
    assert!(data <= MAX_COPY_BYTES);
    assert_eq!(
        list.skipped(),
        [
            Skipped {
                addr: addrs[3],
                reason: SkipReason::CopyFull
            },
            Skipped {
                addr: addrs[4],
                reason: SkipReason::CopyFull
            },
        ]
    );
}

#[test]
fn a_table_in_memory_the_kernel_hands_out_is_skipped() {
    // Le noyau refuse toute table dans la mémoire qu'il distribue : sautée
    // dès son en-tête lu, sans que son corps compte (la trame peut déjà
    // servir à autre chose).
    let mut mem = q35();
    let usable = |addr: u64, _len: u64| addr == MADT_ADDR || addr == DSDT_ADDR;
    let list = enumerate(&mut mem, RSDP_ADDR, |addr, len| !usable(addr, len)).unwrap();
    assert_eq!(
        signatures(&list),
        [RSDP_SIGNATURE, *b"XSDT", *b"FACP", *b"MCFG"]
    );
    let skip = |addr, reason| Skipped { addr, reason };
    assert_eq!(
        list.skipped(),
        [
            skip(DSDT_ADDR, SkipReason::Usable),
            skip(MADT_ADDR, SkipReason::Usable)
        ]
    );
    // Le filtre reçoit la longueur de l'en-tête.
    let mut seen = Vec::new();
    let cell = core::cell::RefCell::new(&mut seen);
    enumerate(&mut mem, RSDP_ADDR, |addr, len| {
        cell.borrow_mut().push((addr, len));
        true
    })
    .unwrap();
    let madt_len = q35()
        .areas
        .iter()
        .find(|(a, _)| *a == MADT_ADDR)
        .map(|(_, b)| b.len() as u64);
    assert!(seen.contains(&(MADT_ADDR, madt_len.unwrap())));
}

#[test]
fn skip_reasons_are_named_for_the_kernel_message() {
    let names: Vec<std::string::String> = [
        SkipReason::Unreadable,
        SkipReason::BadLength,
        SkipReason::BadChecksum,
        SkipReason::NotDsdt,
        SkipReason::Duplicate,
        SkipReason::TooMany,
        SkipReason::CopyFull,
        SkipReason::Usable,
    ]
    .iter()
    .map(|r| std::format!("{r}"))
    .collect();
    assert_eq!(
        names,
        [
            "unreadable",
            "bad length",
            "bad checksum",
            "not a DSDT",
            "listed twice",
            "more than 64 tables",
            "copy limit reached",
            "in usable memory"
        ]
    );
}

/// La copie que le noyau écrit : en-tête, index, tables lues dans `mem`.
fn copy_of(list: &TableList, mem: &mut impl PhysicalMemory) -> Vec<u8> {
    let mut out = vec![0u8; list.copy_len() as usize];
    out[..COPY_HEADER as usize].copy_from_slice(&list.header());
    for (i, (t, at)) in list.placed().enumerate() {
        let e = (COPY_HEADER + COPY_ENTRY * i as u64) as usize;
        out[e..e + COPY_ENTRY as usize].copy_from_slice(&entry(&t, at));
        assert!(at.is_multiple_of(8));
        assert!(mem.read(t.addr, &mut out[at as usize..(at + t.len) as usize]));
    }
    out
}

#[test]
fn the_copy_is_walked_like_the_firmware_tables() {
    let mut mem = q35();
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    let copy = copy_of(&list, &mut mem);
    assert_eq!(copy[..8], COPY_MAGIC);
    let mut view = CopyView::parse(&copy).unwrap();
    assert_eq!(view.tables().collect::<Vec<Table>>(), list.tables());
    let rsdp = view.find(&RSDP_SIGNATURE).unwrap().addr;
    assert_eq!(rsdp, RSDP_ADDR);
    let direct = walk(&mut mem, RSDP_ADDR).unwrap();
    assert_eq!(walk(&mut view, rsdp).unwrap(), direct);
    assert_eq!(view.find(b"DSDT").map(|t| t.addr), Some(DSDT_ADDR));
    // Une lecture à cheval sur deux tables, ou hors de toute table, est
    // refusée.
    let mut two = [0u8; 8];
    assert!(!view.read(RSDP_ADDR + 32, &mut two));
    assert!(!view.read(0x10, &mut two));
    assert!(view.read(MADT_ADDR, &mut two));
    assert_eq!(&two[..4], b"APIC");
}

#[test]
fn a_malformed_copy_is_refused() {
    let mut mem = q35();
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    let good = copy_of(&list, &mut mem);
    let with = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut c = good.clone();
        f(&mut c);
        CopyView::parse(&c).err()
    };
    assert_eq!(with(&|c| c.truncate(15)), Some(CopyError::Truncated));
    assert_eq!(with(&|c| c[0] = b'X'), Some(CopyError::BadMagic));
    assert_eq!(with(&|c| c[8] = 2), Some(CopyError::BadVersion));
    assert_eq!(
        with(&|c| c[12..16].copy_from_slice(&(MAX_ENTRIES as u32 + 1).to_le_bytes())),
        Some(CopyError::TooMany)
    );
    assert_eq!(
        with(&|c| c.truncate((COPY_HEADER + COPY_ENTRY * 3) as usize)),
        Some(CopyError::Truncated)
    );
    let field = |i: usize, at: usize| (COPY_HEADER + COPY_ENTRY * i as u64) as usize + at;
    // Longueur qui sort de la copie.
    assert_eq!(
        with(&|c| {
            let at = field(2, 24);
            c[at..at + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        }),
        Some(CopyError::BadEntry { index: 2 })
    );
    // Table dans l'index.
    assert_eq!(
        with(&|c| {
            let at = field(1, 16);
            c[at..at + 8].copy_from_slice(&8u64.to_le_bytes());
        }),
        Some(CopyError::BadEntry { index: 1 })
    );
    // Adresse d'origine qui sort de l'espace d'adressage.
    assert_eq!(
        with(&|c| {
            let at = field(0, 8);
            c[at..at + 8].copy_from_slice(&(u64::MAX - 4).to_le_bytes());
        }),
        Some(CopyError::BadEntry { index: 0 })
    );
}

#[test]
fn mutated_copies_never_panic() {
    let mut mem = q35();
    let list = enumerate(&mut mem, RSDP_ADDR, |_, _| true).unwrap();
    let good = copy_of(&list, &mut mem);
    // Générateur congruentiel déterministe (Knuth, MMIX).
    let mut x: u64 = 0x5EED_1007;
    let mut next = || {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        x >> 33
    };
    let rounds = if cfg!(miri) { 40 } else { 2000 };
    for _ in 0..rounds {
        let mut c = good.clone();
        for _ in 0..1 + next() % 8 {
            let at = (next() as usize) % c.len();
            c[at] = next() as u8;
        }
        if next() % 8 == 0 {
            c.truncate((next() as usize) % good.len());
        }
        if let Ok(mut view) = CopyView::parse(&c) {
            let _ = view.tables().count();
            if let Some(r) = view.find(&RSDP_SIGNATURE) {
                let _ = walk(&mut view, r.addr);
            }
        }
    }
}

// ---- Registre de réinitialisation de la FADT (0.6.20) ----

/// Corps d'une FADT (après l'en-tête de 36 octets) long de `len` octets,
/// avec ses drapeaux, l'adresse générique de son registre de
/// réinitialisation et la valeur à y écrire.
fn fadt_body(
    len: usize,
    flags: u32,
    space: u8,
    width: u8,
    offset: u8,
    port: u64,
    value: u8,
) -> Vec<u8> {
    let mut body = vec![0u8; len];
    let at = |field: usize| field - 36;
    if len >= at(116) {
        body[at(112)..at(116)].copy_from_slice(&flags.to_le_bytes());
    }
    if len >= at(129) {
        body[at(116)] = space;
        body[at(117)] = width;
        body[at(118)] = offset;
        body[at(120)..at(128)].copy_from_slice(&port.to_le_bytes());
        body[at(128)] = value;
    }
    body
}

fn reset_of(body: &[u8]) -> Option<ResetRegister> {
    let mut mem = machine();
    replace(&mut mem, FACP_ADDR, table(b"FACP", body));
    walk(&mut mem, RSDP_ADDR).unwrap().reset
}

#[test]
fn the_reset_register_of_the_fadt_is_read_when_announced_in_io_space() {
    // QEMU q35 : port 0xCF9, valeur 0x0F, FADT de 244 octets.
    let body = fadt_body(244 - 36, 1 << 10, 1, 8, 0, 0xCF9, 0x0F);
    assert_eq!(
        reset_of(&body),
        Some(ResetRegister {
            port: 0xCF9,
            value: 0x0F
        })
    );
    // La plus courte qui le porte : 129 octets.
    let body = fadt_body(129 - 36, 1 << 10, 1, 8, 0, 0x92, 0x01);
    assert_eq!(
        reset_of(&body),
        Some(ResetRegister {
            port: 0x92,
            value: 0x01
        })
    );
    // D'autres drapeaux levés ne gênent pas.
    let body = fadt_body(244 - 36, u32::MAX, 1, 8, 0, 0xFFFF, 0xAB);
    assert_eq!(
        reset_of(&body),
        Some(ResetRegister {
            port: 0xFFFF,
            value: 0xAB
        })
    );
}

#[test]
fn a_reset_register_that_cannot_be_used_is_none_never_an_error() {
    // Non annoncé (seul le bit 10 compte).
    assert_eq!(
        reset_of(&fadt_body(208, !(1 << 10), 1, 8, 0, 0xCF9, 6)),
        None
    );
    // En mémoire, dans l'espace de configuration PCI.
    assert_eq!(
        reset_of(&fadt_body(208, 1 << 10, 0, 8, 0, 0xFED0_0000, 6)),
        None
    );
    assert_eq!(reset_of(&fadt_body(208, 1 << 10, 2, 8, 0, 0xCF9, 6)), None);
    // Large de 16 bits, décalé, port au-delà de 16 bits.
    assert_eq!(reset_of(&fadt_body(208, 1 << 10, 1, 16, 0, 0xCF9, 6)), None);
    assert_eq!(reset_of(&fadt_body(208, 1 << 10, 1, 8, 4, 0xCF9, 6)), None);
    assert_eq!(
        reset_of(&fadt_body(208, 1 << 10, 1, 8, 0, 0x1_0CF9, 6)),
        None
    );
    // FADT d'ACPI 1.0 (116 octets) ou un octet trop courte.
    assert_eq!(
        reset_of(&fadt_body(116 - 36, 1 << 10, 1, 8, 0, 0xCF9, 6)),
        None
    );
    assert_eq!(
        reset_of(&fadt_body(128 - 36, 1 << 10, 1, 8, 0, 0xCF9, 6)),
        None
    );
    // La FADT de la machine de test (44 octets).
    assert_eq!(walk(&mut machine(), RSDP_ADDR).unwrap().reset, None);
    // Somme fausse : ignorée, le reste des tables est lu.
    let mut mem = machine();
    let mut fadt = table(b"FACP", &fadt_body(208, 1 << 10, 1, 8, 0, 0xCF9, 6));
    fadt[9] ^= 1;
    replace(&mut mem, FACP_ADDR, fadt);
    let tables = walk(&mut mem, RSDP_ADDR).unwrap();
    assert_eq!(tables.reset, None);
    assert_eq!(tables.madt.local_apic_address, 0xfee0_0000);
    // Pas de FADT du tout.
    let mut mem = machine();
    replace(&mut mem, XSDT_ADDR, xsdt(&[MADT_ADDR]));
    assert_eq!(walk(&mut mem, RSDP_ADDR).unwrap().reset, None);
}

fn iso(source: u8, gsi: u32, flags: u16) -> [u8; 10] {
    let mut entry = [2, 10, 0, source, 0, 0, 0, 0, 0, 0];
    entry[4..8].copy_from_slice(&gsi.to_le_bytes());
    entry[8..].copy_from_slice(&flags.to_le_bytes());
    entry
}

#[test]
fn isa_overrides_preserve_defaults_and_resolve_the_right_controller() {
    let a = io_apic(0, 0xfec0_0000, 0);
    let b = io_apic(1, 0xfec0_1000, 24);
    let mut mem = with_madt_entries(&[&iso(0, 2, 0), &a, &iso(1, 25, 15), &b, &iso(12, 12, 5)]);
    let m = walk(&mut mem, RSDP_ADDR).unwrap().madt;
    for (irq, route) in m.isa.iter().enumerate() {
        let gsi = match irq {
            0 => 2,
            1 => 25,
            _ => irq as u32,
        };
        assert_eq!(
            *route,
            IsaRoute {
                gsi,
                active_low: irq == 1,
                level: irq == 1
            }
        );
    }
    assert_eq!(m.ioapic_pin(m.isa[1].gsi, &[24, 8]), Some((1, 1)));
    assert_eq!(m.ioapic_pin(23, &[24, 8]), Some((0, 23)));
    assert_eq!(m.ioapic_pin(32, &[24, 8]), None);
    assert_eq!(m.ioapic_pin(24, &[25, 8]), None);
    assert_eq!(m.ioapic_pin(20, &[24]), None);
    let mut mem = with_madt_entries(&[&a, &a]);
    let m = walk(&mut mem, RSDP_ADDR).unwrap().madt;
    assert_eq!(m.ioapic_pin(2, &[24, 24]), None);
}

#[test]
fn isa_overrides_reject_ambiguous_sources_reserved_flags_and_bad_sizes() {
    let bad = |entries: &[&[u8]], offset| {
        assert_eq!(
            walk(&mut with_madt_entries(entries), RSDP_ADDR),
            Err(AcpiError::BadMadtEntry { offset })
        );
    };
    let mut bus = iso(1, 25, 0);
    bus[2] = 1;
    bad(&[&bus], 44);
    bad(&[&iso(16, 0, 0)], 44);
    bad(&[&[2, 2]], 44);
    bad(&[&iso(1, 25, 0), &iso(1, 26, 0)], 54);
    bad(&[&io_apic(0, 0xfec0_0001, 0)], 44);
    for f in [2, 8, 10, 16, 0x8000] {
        bad(&[&iso(12, 12, f)], 44);
    }
    for flags in [0, 1, 3, 4, 5, 7, 12, 13, 15] {
        let mut mem = with_madt_entries(&[&iso(1, u32::MAX, flags)]);
        let route = walk(&mut mem, RSDP_ADDR).unwrap().madt.isa[1];
        assert_eq!(route.active_low, flags & 3 == 3);
        assert_eq!(route.level, flags & 12 == 12);
        assert_eq!(route.gsi, u32::MAX);
    }
}

#[test]
fn the_smp_list_deduplicates_both_kinds_and_never_uses_a_broadcast_address() {
    let broadcast = [0u8, 8, 1, 255, 1, 0, 0, 0];
    let entries: Vec<Vec<u8>> = (0..67).map(|id| local_x2apic(id, 1)).collect();
    let mut list = vec![LOCAL_APIC.as_slice(), &broadcast];
    let all = local_x2apic(u32::MAX, 1);
    list.push(&all);
    list.extend(entries.iter().map(Vec::as_slice));
    let mut mem = with_madt_entries(&list);
    let m = walk(&mut mem, RSDP_ADDR).unwrap().madt;
    assert_eq!(m.apic_ids().len(), MAX_PROCESSORS);
    assert!(m.apic_ids().iter().copied().eq(0..64));
    assert_eq!(m.excess_processors, 3);
    assert_eq!(m.processors, 70);
}

// ---- Arrêt de la machine : S5 par la FADT et la DSDT (0.7.14) ----

use crate::power::{AcpiEnable, NoPowerOff, PowerOff, s5_types};

/// `Name (_S5, Package (n) { a, b, 0, 0 })` en AML, `a` et `b` encodés
/// comme un compilateur ASL le fait (0 et 1 : `ZeroOp`, `OneOp` ; sinon
/// `BytePrefix`).
fn s5_aml(a: u8, b: u8) -> Vec<u8> {
    let small = |v: u8| match v {
        0 => vec![0x00],
        1 => vec![0x01],
        v => vec![0x0A, v],
    };
    let mut elements = small(a);
    elements.extend(small(b));
    elements.extend([0x00, 0x00]);
    let mut aml = vec![0x08, b'_', b'S', b'5', b'_', 0x12];
    aml.push(u8::try_from(elements.len() + 2).unwrap());
    aml.push(4);
    aml.extend(elements);
    aml
}

/// FADT de 244 octets : DSDT, port et valeur d'activation de l'ACPI,
/// blocs de contrôle PM1a et PM1b (champs de 32 bits), drapeaux.
fn power_fadt(dsdt: u32, smi: (u32, u8), pm1a: u32, pm1b: u32, flags: u32) -> Vec<u8> {
    let mut body = vec![0u8; 244 - 36];
    let at = |field: usize| field - 36;
    body[at(40)..at(44)].copy_from_slice(&dsdt.to_le_bytes());
    body[at(48)..at(52)].copy_from_slice(&smi.0.to_le_bytes());
    body[at(52)] = smi.1;
    body[at(64)..at(68)].copy_from_slice(&pm1a.to_le_bytes());
    body[at(68)..at(72)].copy_from_slice(&pm1b.to_le_bytes());
    body[at(89)] = 2;
    body[at(112)..at(116)].copy_from_slice(&flags.to_le_bytes());
    table(b"FACP", &body)
}

fn power_machine(fadt: Vec<u8>, dsdt_body: &[u8]) -> FakeMemory {
    let mut mem = machine();
    replace(&mut mem, FACP_ADDR, fadt);
    mem.put(DSDT_ADDR, table(b"DSDT", dsdt_body));
    mem
}

fn power_of(fadt: Vec<u8>, dsdt_body: &[u8]) -> Result<PowerOff, NoPowerOff> {
    walk(&mut power_machine(fadt, dsdt_body), RSDP_ADDR)
        .unwrap()
        .power_off
}

#[test]
fn the_s5_package_is_read_whatever_the_encoding_of_its_values() {
    assert_eq!(s5_types(&s5_aml(0, 0)), Some((0, 0)));
    assert_eq!(s5_types(&s5_aml(5, 5)), Some((5, 5)));
    assert_eq!(s5_types(&s5_aml(7, 1)), Some((7, 1)));
    // Nom précédé de la racine, valeurs en mots, longueur de paquet sur
    // deux octets.
    let rooted = [
        0x08, b'\\', b'_', b'S', b'5', b'_', 0x12, 0x4A, 0x00, 0x02, 0x0B, 0x05, 0x00, 0x0C, 0x06,
        0x00, 0x00, 0x00,
    ];
    assert_eq!(s5_types(&rooted), Some((5, 6)));
    // Noyé dans d'autre code.
    let mut around = vec![0x5B; 700];
    around.extend(s5_aml(5, 0));
    around.extend([0x5B; 90]);
    assert_eq!(s5_types(&around), Some((5, 0)));
}

#[test]
fn anything_that_is_not_a_plain_s5_package_is_refused() {
    assert_eq!(s5_types(&[]), None);
    assert_eq!(s5_types(b"_S5_"), None);
    // Référence au nom sans `NameOp` devant (appel, portée).
    let mut call = s5_aml(5, 5);
    call[0] = 0x70;
    assert_eq!(s5_types(&call), None);
    // `_S5` défini autrement qu'un paquet (méthode, tampon).
    let mut method = s5_aml(5, 5);
    method[5] = 0x14;
    assert_eq!(s5_types(&method), None);
    // Un seul élément, valeur hors du champ de trois bits, élément qui
    // n'est pas un entier écrit, paquet coupé par la fin de la table.
    let one = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x04, 0x01, 0x0A, 0x05];
    assert_eq!(s5_types(&one), None);
    assert_eq!(s5_types(&s5_aml(8, 0)), None);
    let named = [
        0x08, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x02, b'A', b'B', b'C', b'D',
    ];
    assert_eq!(s5_types(&named), None);
    let whole = s5_aml(5, 5);
    for cut in 5..whole.len() - 2 {
        assert_eq!(s5_types(&whole[..cut]), None, "{cut}");
    }
    // D'autres états de sommeil ne sont pas pris pour S5.
    let mut s4 = s5_aml(6, 6);
    s4[3] = b'4';
    assert_eq!(s5_types(&s4), None);
    // Un premier `_S5_` qui n'en est pas un n'empêche pas de trouver le vrai.
    let mut both = call.clone();
    both.extend(s5_aml(3, 2));
    assert_eq!(s5_types(&both), Some((3, 2)));
}

#[test]
fn the_power_off_of_q35_is_read_from_the_fadt_and_the_dsdt() {
    // QEMU q35 : PM1a_CNT au port 0x604, SMI au port 0xB2 (valeur 2),
    // `_S5` = { 0, 0, 0, 0 } loin dans la DSDT.
    let mut dsdt = vec![0x5B; 5000];
    dsdt.extend(s5_aml(0, 0));
    dsdt.extend([0x5B; 33]);
    let fadt = power_fadt(DSDT_ADDR as u32, (0xB2, 2), 0x604, 0, 1 << 10);
    assert_eq!(
        power_of(fadt, &dsdt),
        Ok(PowerOff {
            pm1a: 0x604,
            pm1b: None,
            type_a: 0,
            type_b: 0,
            enable: Some(AcpiEnable {
                port: 0xB2,
                value: 2
            }),
        })
    );
    // Deux blocs de contrôle, pas de port SMI (ACPI toujours actif).
    let fadt = power_fadt(DSDT_ADDR as u32, (0, 0), 0x1804, 0x1904, 0);
    assert_eq!(
        power_of(fadt, &s5_aml(7, 6)),
        Ok(PowerOff {
            pm1a: 0x1804,
            pm1b: Some(0x1904),
            type_a: 7,
            type_b: 6,
            enable: None,
        })
    );
}

/// Octets placés devant le paquet `_S5` : tous les décalages sur plus de
/// deux morceaux. Sous Miri (des milliers de fois plus lent : 26 minutes
/// pour la série entière), seulement ceux qui coupent le paquet à la
/// première frontière, et un à la seconde.
fn offsets_before_s5() -> Vec<usize> {
    if cfg!(miri) {
        (488..=514).chain([1010]).collect()
    } else {
        (0..1200).collect()
    }
}

/// Le paquet `_S5` est trouvé où qu'il tombe par rapport aux morceaux lus.
#[test]
fn the_s5_package_is_found_across_every_chunk_boundary() {
    for before in offsets_before_s5() {
        let mut dsdt = vec![0x5B; before];
        dsdt.extend(s5_aml(5, 2));
        dsdt.extend([0x5B; 7]);
        let fadt = power_fadt(DSDT_ADDR as u32, (0, 0), 0x404, 0, 0);
        let power = power_of(fadt, &dsdt).unwrap_or_else(|e| panic!("{before}: {e:?}"));
        assert_eq!((power.type_a, power.type_b), (5, 2), "{before}");
    }
}

/// La plus longue forme lue : racine devant le nom, longueur du paquet
/// sur quatre octets, deux entiers en double mot.
fn longest_s5(a: u8, b: u8) -> Vec<u8> {
    let mut aml = vec![0x08, b'\\'];
    aml.extend(b"_S5_");
    aml.extend([0x12, 0xC0, 0x01, 0x00, 0x00, 0x04]);
    aml.extend([0x0C, a, 0, 0, 0, 0x0C, b, 0, 0, 0]);
    aml
}

/// Le recouvrement entre deux morceaux est la plus longue forme moins un
/// octet : coupée où que ce soit, elle est relue entière au tour suivant.
#[test]
fn the_longest_s5_form_is_found_across_every_chunk_boundary() {
    assert_eq!(crate::power::OVERLAP, longest_s5(0, 0).len() - 1);
    assert_eq!(s5_types(&longest_s5(6, 3)), Some((6, 3)));
    for before in offsets_before_s5() {
        let mut dsdt = vec![0x5B; before];
        dsdt.extend(longest_s5(6, 3));
        let fadt = power_fadt(DSDT_ADDR as u32, (0, 0), 0x404, 0, 0);
        let power = power_of(fadt, &dsdt).unwrap_or_else(|e| panic!("{before}: {e:?}"));
        assert_eq!((power.type_a, power.type_b), (6, 3), "{before}");
    }
}

#[test]
fn a_machine_without_a_usable_s5_says_why() {
    let ok = || power_fadt(DSDT_ADDR as u32, (0xB2, 2), 0x604, 0, 0);
    // Pas de FADT du tout, ou trop courte pour ses blocs de contrôle.
    let mut mem = machine();
    replace(&mut mem, XSDT_ADDR, xsdt(&[MADT_ADDR]));
    assert_eq!(
        walk(&mut mem, RSDP_ADDR).unwrap().power_off,
        Err(NoPowerOff::NoFadt)
    );
    assert_eq!(
        walk(&mut machine(), RSDP_ADDR).unwrap().power_off,
        Err(NoPowerOff::NoFadt)
    );
    // ACPI réduit au matériel : pas de bloc PM1.
    let reduced = power_fadt(DSDT_ADDR as u32, (0, 0), 0x604, 0, 1 << 20);
    assert_eq!(
        power_of(reduced, &s5_aml(5, 5)),
        Err(NoPowerOff::HardwareReduced)
    );
    // Bloc de contrôle absent ou hors des ports.
    let none = power_fadt(DSDT_ADDR as u32, (0, 0), 0, 0, 0);
    assert_eq!(
        power_of(none, &s5_aml(5, 5)),
        Err(NoPowerOff::NoControlBlock)
    );
    let far = power_fadt(DSDT_ADDR as u32, (0, 0), 0x1_0000, 0, 0);
    assert_eq!(
        power_of(far, &s5_aml(5, 5)),
        Err(NoPowerOff::NoControlBlock)
    );
    let far_b = power_fadt(DSDT_ADDR as u32, (0, 0), 0x604, 0x1_0000, 0);
    assert_eq!(
        power_of(far_b, &s5_aml(5, 5)),
        Err(NoPowerOff::NoControlBlock)
    );
    // DSDT absente, illisible, de somme fausse, sans `_S5`.
    let no_dsdt = power_fadt(0, (0, 0), 0x604, 0, 0);
    assert_eq!(power_of(no_dsdt, &s5_aml(5, 5)), Err(NoPowerOff::NoDsdt));
    let mut mem = power_machine(ok(), &s5_aml(5, 5));
    let mut bad = table(b"DSDT", &s5_aml(5, 5));
    bad[40] ^= 1;
    replace(&mut mem, DSDT_ADDR, bad);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR).unwrap().power_off,
        Err(NoPowerOff::NoDsdt)
    );
    assert_eq!(power_of(ok(), &[0x5B; 400]), Err(NoPowerOff::NoS5));
    // Port SMI hors des ports : pas d'activation possible, donc pas d'arrêt
    // promis.
    let smi = power_fadt(DSDT_ADDR as u32, (0x1_0000, 2), 0x604, 0, 0);
    assert_eq!(
        power_of(smi, &s5_aml(5, 5)),
        Err(NoPowerOff::NoControlBlock)
    );
    // La 64 bits l'emporte quand elle est là.
    let mut long = power_fadt(0x1234_5000, (0, 0), 0x604, 0, 0);
    long[140..148].copy_from_slice(&DSDT_ADDR.to_le_bytes());
    fix_checksum(&mut long, 9);
    assert_eq!(power_of(long, &s5_aml(5, 5)).map(|p| p.type_a), Ok(5));
}

/// Le mot écrit dans un bloc de contrôle : le type de S5 et `SLP_EN`, les
/// autres bits gardés (`SCI_EN`), l'ancien type effacé.
#[test]
fn the_control_word_sets_the_sleep_type_and_the_enable_bit_and_keeps_the_rest() {
    assert_eq!(PowerOff::control_word(0, 0), 0x2000);
    assert_eq!(PowerOff::control_word(0x0001, 5), 0x2000 | 5 << 10 | 1);
    assert_eq!(PowerOff::control_word(0x1C01, 0), 0x2001);
    assert_eq!(PowerOff::control_word(0x1C01, 2), 0x2000 | 2 << 10 | 1);
    assert_eq!(PowerOff::control_word(0xFFFF, 7), 0xFFFF);
    // Un type hors du champ ne déborde pas sur `SLP_EN` ni au-delà.
    assert_eq!(PowerOff::control_word(0, 0xFF), 0x2000 | 7 << 10);
}

// ---- DMAR (unités de remappage DMA, Intel VT-d) ----

const DMAR_ADDR: u64 = 0x7fb7_6000;

/// Portée d'un seul pas : type, bus, (périphérique, fonction).
fn scope(kind: u8, bus: u8, device: u8, function: u8) -> Vec<u8> {
    vec![kind, 8, 0, 0, 0, bus, device, function]
}

/// Unité de remappage (type 0) : drapeaux, segment, registres, portées.
fn drhd(flags: u8, registers: u64, scopes: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = scopes.concat();
    let mut b = vec![0, 0];
    b.extend_from_slice(&u16::try_from(16 + body.len()).unwrap().to_le_bytes());
    b.extend_from_slice(&[flags, 0, 0, 0]);
    b.extend_from_slice(&registers.to_le_bytes());
    b.extend_from_slice(&body);
    b
}

/// Plage réservée (type 1) : base, dernier octet, portées.
fn rmrr(base: u64, limit: u64, scopes: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = scopes.concat();
    let mut b = vec![1, 0];
    b.extend_from_slice(&u16::try_from(24 + body.len()).unwrap().to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&base.to_le_bytes());
    b.extend_from_slice(&limit.to_le_bytes());
    b.extend_from_slice(&body);
    b
}

/// Machine avec une DMAR de largeur `haw` + 1 et de structures `entries`.
fn with_dmar(haw: u8, entries: &[Vec<u8>]) -> FakeMemory {
    let mut mem = machine();
    replace(
        &mut mem,
        XSDT_ADDR,
        xsdt(&[FACP_ADDR, MADT_ADDR, DMAR_ADDR]),
    );
    let mut body = vec![haw, 1];
    body.extend_from_slice(&[0; 10]);
    for e in entries {
        body.extend_from_slice(e);
    }
    mem.put(DMAR_ADDR, table(b"DMAR", &body));
    mem
}

#[test]
fn no_dmar_means_no_remapping_unit() {
    let tables = walk(&mut machine(), RSDP_ADDR).unwrap();
    assert_eq!(tables.dmar, None);
}

#[test]
fn the_unit_of_q35_and_a_reserved_range_are_read_from_the_dmar() {
    // QEMU : une unité pour tout le segment 0, une portée IOAPIC.
    let mut mem = with_dmar(
        47,
        &[
            drhd(1, 0xfed9_0000, &[scope(3, 0, 0x1f, 0)]),
            rmrr(0x7f00_0000, 0x7f0f_ffff, &[scope(1, 0, 0x14, 0)]),
        ],
    );
    let dmar = walk(&mut mem, RSDP_ADDR).unwrap().dmar.unwrap().unwrap();
    assert_eq!((dmar.width, dmar.flags, dmar.dropped), (48, 1, false));
    let [unit] = dmar.units() else { panic!() };
    assert_eq!(
        (unit.segment, unit.registers, unit.all),
        (0, 0xfed9_0000, true)
    );
    assert_eq!(unit.scopes.list()[0].kind, 3);
    // Un IOAPIC n'est pas une fonction PCI.
    assert_eq!(unit.scopes.list()[0].function(), None);
    let [range] = dmar.reserved() else { panic!() };
    assert_eq!((range.start, range.end), (0x7f00_0000, 0x7f10_0000));
    assert!(range.scopes.covers(0x14 << 3));
    assert!(!range.scopes.covers(0x14 << 3 | 1));
    assert_eq!(dmar.unit_for(0, 0x14 << 3), Some(0));
    assert_eq!(dmar.unit_for(1, 0x14 << 3), None);
}

#[test]
fn a_function_named_by_a_unit_belongs_to_it_before_the_catch_all() {
    // Machine Intel ordinaire : une unité pour l'affichage (00:02.0),
    // une pour tout le reste.
    let mut mem = with_dmar(
        38,
        &[
            drhd(0, 0xfed9_0000, &[scope(1, 0, 2, 0)]),
            drhd(1, 0xfed9_1000, &[]),
        ],
    );
    let dmar = walk(&mut mem, RSDP_ADDR).unwrap().dmar.unwrap().unwrap();
    assert_eq!(dmar.width, 39);
    assert_eq!(dmar.unit_for(0, 2 << 3), Some(0));
    assert_eq!(dmar.unit_for(0, 3 << 3), Some(1));
    assert_eq!(dmar.unit_for(0, 2 << 3 | 1), Some(1));
}

#[test]
fn a_scope_through_bridges_names_no_function() {
    // Deux pas : le bus du second dépend du pont, que le noyau ne lit pas.
    let long = vec![1, 10, 0, 0, 0, 0, 0x1c, 0, 0, 0];
    let mut mem = with_dmar(38, &[drhd(0, 0xfed9_0000, &[long])]);
    let dmar = walk(&mut mem, RSDP_ADDR).unwrap().dmar.unwrap().unwrap();
    let s = dmar.units()[0].scopes.list()[0];
    assert_eq!((s.steps, s.function()), (2, None));
    assert_eq!(dmar.unit_for(0, 0x1c << 3), None);
}

#[test]
fn other_structures_are_skipped_by_their_length() {
    // ATSR (type 2) de 8 octets entre deux unités.
    let atsr = vec![2, 0, 8, 0, 0, 0, 0, 0];
    let mut mem = with_dmar(38, &[drhd(0, 0x1000, &[]), atsr, drhd(1, 0x2000, &[])]);
    let dmar = walk(&mut mem, RSDP_ADDR).unwrap().dmar.unwrap().unwrap();
    assert_eq!(dmar.units().len(), 2);
}

#[test]
fn too_many_units_are_noted_not_kept() {
    let units: Vec<Vec<u8>> = (0..9).map(|i| drhd(0, 0x1000 * (i + 1), &[])).collect();
    let mut mem = with_dmar(38, &units);
    let dmar = walk(&mut mem, RSDP_ADDR).unwrap().dmar.unwrap().unwrap();
    assert_eq!(dmar.units().len(), dmar::MAX_UNITS);
    assert!(dmar.dropped);
}

/// 0.42.2 : une plage réservée à la seule carte graphique.
#[test]
fn a_range_for_one_function_alone_is_told_apart() {
    const DISPLAY: u16 = 2 << 3;
    let display = scope(1, 0, 2, 0);
    let bridged = vec![1, 10, 0, 0, 0, 0, 2, 0, 0, 0];
    for (scopes, alone) in [
        (vec![], false),
        (vec![display.clone()], true),
        (vec![display.clone(), display.clone()], true),
        (vec![display.clone(), scope(1, 0, 3, 0)], false),
        (vec![display, bridged.clone()], false),
        (vec![bridged], false),
        (vec![scope(1, 0, 2, 1)], false),
    ] {
        let mut mem = with_dmar(38, &[drhd(1, 0x1000, &[]), rmrr(0x1000, 0x1FFF, &scopes)]);
        let dmar = walk(&mut mem, RSDP_ADDR).unwrap().dmar.unwrap().unwrap();
        assert_eq!(dmar.reserved()[0].scopes.only(DISPLAY), alone, "{scopes:?}");
    }
}

/// 0.42.1 : la frontière des portées gardées par structure, unité ou plage.
#[test]
fn scopes_are_kept_up_to_sixteen_then_noted_as_dropped() {
    for count in [8u8, 9, 16, 17] {
        let list: Vec<Vec<u8>> = (0..count).map(|slot| scope(1, 0, slot, 0)).collect();
        for entry in [drhd(0, 0x1000, &list), rmrr(0x1000, 0x1FFF, &list)] {
            let mut mem = with_dmar(38, &[entry]);
            let dmar = walk(&mut mem, RSDP_ADDR).unwrap().dmar.unwrap().unwrap();
            let kept = dmar
                .units()
                .iter()
                .map(|u| &u.scopes)
                .chain(dmar.reserved().iter().map(|r| &r.scopes))
                .map(|s| s.list().len())
                .sum::<usize>();
            assert_eq!(kept, usize::from(count.min(16)), "{count}");
            assert_eq!(dmar.dropped, count > 16, "{count}");
        }
    }
}

#[test]
fn a_malformed_dmar_is_an_error_kept_apart_from_the_walk() {
    let bad = |entries: &[Vec<u8>]| {
        walk(&mut with_dmar(38, entries), RSDP_ADDR)
            .unwrap()
            .dmar
            .unwrap()
    };
    // Registres non alignés sur une page.
    assert_eq!(
        bad(&[drhd(1, 0xfed9_0800, &[])]),
        Err(AcpiError::BadDmarEntry { offset: 48 })
    );
    // Plage réservée vide ou non alignée.
    assert_eq!(
        bad(&[rmrr(0x2000, 0x1fff, &[])]),
        Err(AcpiError::BadDmarEntry { offset: 48 })
    );
    assert_eq!(
        bad(&[rmrr(0x2000, 0x2ffe, &[])]),
        Err(AcpiError::BadDmarEntry { offset: 48 })
    );
    // Structure plus longue que la table.
    let mut long = drhd(1, 0x1000, &[]);
    long[2] = 200;
    assert_eq!(bad(&[long]), Err(AcpiError::BadDmarEntry { offset: 48 }));
    // Portée de longueur impaire, ou qui déborde de sa structure.
    let mut odd = drhd(1, 0x1000, &[scope(1, 0, 2, 0)]);
    odd[17] = 7;
    assert_eq!(bad(&[odd]), Err(AcpiError::BadDmarEntry { offset: 64 }));
    let mut over = drhd(1, 0x1000, &[scope(1, 0, 2, 0)]);
    over[17] = 10;
    assert_eq!(bad(&[over]), Err(AcpiError::BadDmarEntry { offset: 64 }));
    // Somme de contrôle fausse : la DMAR seule est refusée.
    let mut mem = with_dmar(38, &[drhd(1, 0x1000, &[])]);
    let mut sum = table(b"DMAR", &[38, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    sum[9] ^= 1;
    replace(&mut mem, DMAR_ADDR, sum);
    assert_eq!(
        walk(&mut mem, RSDP_ADDR).unwrap().dmar,
        Some(Err(AcpiError::BadChecksum { addr: DMAR_ADDR }))
    );
}

fn facs_of(body: &[u8]) -> Option<u64> {
    let mut mem = machine();
    replace(&mut mem, FACP_ADDR, table(b"FACP", body));
    walk(&mut mem, RSDP_ADDR).unwrap().facs
}

#[test]
fn the_facs_of_the_fadt_is_found_by_either_field() {
    let at = |field: usize| field - 36;
    // FIRMWARE_CTRL (32 bits) seul.
    let mut body = vec![0u8; 244 - 36];
    body[at(36)..at(40)].copy_from_slice(&0x7FBE_0000u32.to_le_bytes());
    assert_eq!(facs_of(&body), Some(0x7FBE_0000));
    // X_FIRMWARE_CTRL (64 bits), s'il n'est pas nul, l'emporte.
    body[at(132)..at(140)].copy_from_slice(&0x1_2345_6000u64.to_le_bytes());
    assert_eq!(facs_of(&body), Some(0x1_2345_6000));
    // FADT courte : le seul champ de 32 bits.
    let short = body[..at(132)].to_vec();
    assert_eq!(facs_of(&short), Some(0x7FBE_0000));
    // Aucun des deux : pas de FACS.
    assert_eq!(facs_of(&vec![0u8; 244 - 36]), None);
}

/// B6 de l'audit (0.36.0) : les ports PM1 et SMI sont connus, donc à
/// réserver, même quand la machine ne s'éteint pas par eux.
#[test]
fn the_power_ports_are_known_without_a_usable_s5() {
    let ports = |fadt| {
        walk(&mut power_machine(fadt, &[0x5B; 40]), RSDP_ADDR)
            .unwrap()
            .control_ports
    };
    let all = crate::power::ControlPorts {
        pm1a: Some(0x604),
        pm1b: Some(0x704),
        smi: Some(0xB2),
    };
    let dsdt = DSDT_ADDR as u32;
    assert_eq!(ports(power_fadt(dsdt, (0xB2, 2), 0x604, 0x704, 0)), all);
    // ACPI réduit au matériel, DSDT absente.
    assert_eq!(ports(power_fadt(0, (0xB2, 2), 0x604, 0x704, 1 << 20)), all);
    // Un champ hors des ports n'efface pas les autres.
    let odd = ports(power_fadt(dsdt, (0xB2, 2), 0x1_0000, 0, 0));
    assert_eq!((odd.pm1a, odd.pm1b, odd.smi), (None, None, Some(0xB2)));
    // Sans FADT utilisable : aucun.
    let none = walk(&mut machine(), RSDP_ADDR).unwrap().control_ports;
    assert_eq!(none, Default::default());
}
