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
    assert_eq!(walk(&mut mem, RSDP_ADDR).unwrap().madt.processors, 3);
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
    assert_eq!(walk(&mut mem, RSDP_ADDR).unwrap().madt.processors, 3);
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
