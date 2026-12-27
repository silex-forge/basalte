use std::vec::Vec;

use super::*;
use basalte_slab::sim::SimMachine;

/// Unité simulée : `GSTS` suit `GCMD` (commandes d'un coup retombées),
/// `CCMD` et la TLB finissent aussitôt, sauf `stuck`.
struct Unit {
    cap: u64,
    ecap: u64,
    gsts: u32,
    fectl: u32,
    rtaddr: u64,
    fsts: u32,
    records: [(u64, u64); 4],
    writes: Vec<(u64, u64)>,
    stuck: Option<u64>,
    invalidations: Vec<u64>,
}

/// `CAP` de QEMU (intel-iommu, aw-bits=48) : SAGAW 3 et 4 niveaux,
/// MGAW 48, ND 2 (256 domaines), FRO 0x22 (× 16 = 0x220), NFR 0 (un
/// registre) ; `ECAP` : IRO 0x20 (TLB à 0x208).
const QEMU_CAP: u64 = (0x22 << 24) | (0x2F << 16) | (0b110 << 8) | 2;
const QEMU_ECAP: u64 = 0x20 << 8;

impl Unit {
    fn new(cap: u64, ecap: u64) -> Self {
        Self {
            cap,
            ecap,
            gsts: 0,
            fectl: 0,
            rtaddr: 0,
            fsts: 0,
            records: [(0, 0); 4],
            writes: Vec::new(),
            stuck: None,
            invalidations: Vec::new(),
        }
    }

    fn qemu() -> Self {
        Self::new(QEMU_CAP, QEMU_ECAP)
    }

    fn iotlb(&self) -> u64 {
        ((self.ecap >> 8) & 0x3FF) * 16 + 8
    }

    fn record_at(&self, offset: u64) -> Option<(usize, bool)> {
        let first = ((self.cap >> 24) & 0x3FF) * 16;
        let i = offset.checked_sub(first)? / 16;
        ((i as usize) < self.records.len()).then_some((i as usize, offset % 16 == 8))
    }
}

impl Registers for Unit {
    fn read32(&mut self, offset: u64) -> u32 {
        match offset {
            reg::GSTS => self.gsts,
            reg::FSTS => self.fsts,
            reg::FECTL => self.fectl,
            _ => panic!("lecture 32 bits à {offset:#x}"),
        }
    }
    fn write32(&mut self, offset: u64, value: u32) {
        self.writes.push((offset, u64::from(value)));
        match offset {
            reg::GCMD => {
                // Une commande d'un coup recopiée de `GSTS` serait un défaut.
                assert_eq!(value & self.gsts & ONE_SHOT, 0);
                if Some(reg::GCMD) == self.stuck {
                    return;
                }
                let persistent = value & !(ROOT_POINTER | WRITE_BUFFER);
                self.gsts = persistent | (value & ROOT_POINTER);
            }
            reg::FSTS => self.fsts &= !(value & 1),
            reg::FECTL => self.fectl = value,
            _ => panic!("écriture 32 bits à {offset:#x}"),
        }
    }
    fn read64(&mut self, offset: u64) -> u64 {
        match offset {
            reg::CAP => self.cap,
            reg::ECAP => self.ecap,
            reg::CCMD => 0,
            o if o == self.iotlb() => {
                if self.stuck == Some(o) {
                    BUSY
                } else {
                    0
                }
            }
            o => match self.record_at(o) {
                Some((i, true)) => self.records[i].1,
                Some((i, false)) => self.records[i].0,
                None => panic!("lecture 64 bits à {o:#x}"),
            },
        }
    }
    fn write64(&mut self, offset: u64, value: u64) {
        self.writes.push((offset, value));
        match offset {
            reg::RTADDR => self.rtaddr = value,
            reg::CCMD => self.invalidations.push(value),
            o if o == self.iotlb() => self.invalidations.push(value),
            o => match self.record_at(o) {
                Some((i, true)) => {
                    if value & BUSY != 0 {
                        self.records[i].1 &= !BUSY;
                    }
                }
                _ => panic!("écriture 64 bits à {o:#x}"),
            },
        }
    }
}

/// Tables simulées : les vidages notés.
struct Sim {
    machine: SimMachine,
    flushed: Vec<u64>,
}

impl PhysMem for Sim {
    fn read(&self, addr: u64) -> u64 {
        self.machine.read(addr)
    }
    fn write(&mut self, addr: u64, value: u64) {
        self.machine.write(addr, value)
    }
}

impl FrameSource for Sim {
    fn alloc_frame(&mut self) -> Option<u64> {
        self.machine.alloc_frame()
    }
    fn free_frame(&mut self, frame: u64) {
        self.machine.free_frame(frame)
    }
}

impl Tables for Sim {
    fn flush(&mut self, addr: u64) {
        self.flushed.push(addr);
    }
}

fn sim(frames: usize) -> Sim {
    Sim {
        machine: SimMachine::new(frames),
        flushed: Vec::new(),
    }
}

#[test]
fn the_capabilities_of_qemu_are_read() {
    let caps = Capabilities::read(&mut Unit::qemu());
    assert!(caps.supports(3) && caps.supports(4) && !caps.supports(5) && !caps.supports(2));
    assert_eq!(caps.width(), 48);
    assert_eq!(caps.domains(), 256);
    assert_eq!(caps.fault_records(), (0x220, 1));
    assert_eq!(caps.iotlb(), 0x208);
    assert!(!caps.needs_write_flush());
}

#[test]
fn levels_are_those_every_unit_supports() {
    let four = Capabilities::read(&mut Unit::qemu());
    let three = Capabilities {
        cap: 0b010 << 8,
        ecap: 0,
    };
    let none = Capabilities { cap: 0, ecap: 0 };
    assert_eq!(common_levels([four].into_iter()), Some(4));
    assert_eq!(common_levels([four, three].into_iter()), Some(3));
    assert_eq!(common_levels([four, none].into_iter()), None);
}

#[test]
fn entries_point_to_their_tables() {
    assert_eq!(root_entry(0x5000), (0x5001, 0));
    // 4 niveaux : AW = 2 ; domaine 7 aux bits 23:8.
    assert_eq!(context_entry(0x9000, 4, 7), (0x9001, 2 | 7 << 8));
    assert_eq!(context_entry(0x9000, 3, 1), (0x9001, 1 | 1 << 8));
}

#[test]
fn a_mapped_page_translates_and_nothing_else_does() {
    let mut t = sim(16);
    let root = t.alloc_frame().unwrap();
    let iova = 0x1234_5000;
    map(&mut t, root, 4, iova, 0x7777_7000, true).unwrap();
    assert_eq!(translate(&t, root, 4, iova + 0x10), Some(0x7777_7010));
    assert_eq!(translate(&t, root, 4, iova + PAGE), None);
    assert_eq!(translate(&t, root, 4, iova - PAGE), None);
    // Trois tables prises sous la racine, chaque mot écrit vidé.
    assert_eq!(t.machine.free_frames(), 16 - 4);
    assert_eq!(t.flushed.len(), 4);
    // La page voisine réemploie les tables.
    map(&mut t, root, 4, iova + PAGE, 0x7777_8000, true).unwrap();
    assert_eq!(t.machine.free_frames(), 16 - 4);
    unmap(&mut t, root, 4, iova);
    assert_eq!(translate(&t, root, 4, iova), None);
    assert_eq!(translate(&t, root, 4, iova + PAGE), Some(0x7777_8000));
    // Retirer une page jamais ouverte ne change rien.
    unmap(&mut t, root, 4, 0x8000_0000);
    assert_eq!(translate(&t, root, 4, iova + PAGE), Some(0x7777_8000));
}

#[test]
fn three_levels_cover_39_bits_only() {
    let mut t = sim(8);
    let root = t.alloc_frame().unwrap();
    assert_eq!(
        map(&mut t, root, 3, 1 << 39, 0x1000, true),
        Err(MapError::TooWide)
    );
    map(&mut t, root, 3, (1 << 39) - PAGE, 0x1000, true).unwrap();
    assert_eq!(translate(&t, root, 3, (1 << 39) - PAGE), Some(0x1000));
    assert_eq!(translate(&t, root, 4, 1 << 48), None);
}

#[test]
fn without_frames_nothing_is_opened() {
    let mut t = sim(2);
    let root = t.alloc_frame().unwrap();
    assert_eq!(
        map(&mut t, root, 4, 0x1000, 0x2000, true),
        Err(MapError::NoFrame)
    );
    assert_eq!(translate(&t, root, 4, 0x1000), None);
}

#[test]
fn enabling_sets_the_root_table_then_invalidates_then_translates() {
    let mut u = Unit::qemu();
    let caps = Capabilities::read(&mut u);
    enable(&mut u, caps, 0x8000).unwrap();
    assert!(enabled(&mut u));
    assert_eq!(u.rtaddr, 0x8000);
    assert_ne!(u.fectl & FAULT_INTERRUPT_MASKED, 0);
    // Ordre : table, pointeur posé, contextes, TLB, traduction.
    let order: Vec<u64> = u.writes.iter().map(|w| w.0).collect();
    let at = |o: u64| order.iter().position(|&x| x == o).unwrap();
    assert!(at(reg::RTADDR) < at(reg::GCMD));
    assert!(at(reg::GCMD) < at(reg::CCMD) && at(reg::CCMD) < at(0x208));
    assert_eq!(
        u.writes.last().unwrap(),
        &(reg::GCMD, u64::from(TRANSLATION))
    );
    assert_eq!(u.invalidations, [CONTEXT_GLOBAL, IOTLB_GLOBAL]);
}

#[test]
fn a_unit_that_never_answers_is_reported_stuck() {
    let mut u = Unit::qemu();
    u.stuck = Some(reg::GCMD);
    let caps = Capabilities::read(&mut u);
    assert_eq!(
        enable(&mut u, caps, 0x8000),
        Err(Stuck("root table pointer"))
    );
    let mut u = Unit::qemu();
    u.stuck = Some(0x208);
    assert_eq!(
        invalidate_iotlb(&mut u, caps),
        Err(Stuck("IOTLB invalidation"))
    );
}

#[test]
fn a_blocked_write_is_read_and_cleared() {
    let mut u = Unit::qemu();
    let caps = Capabilities::read(&mut u);
    // Écriture de 00:03.0 à 0x1235000, raison 5 ; registre 0, faute en
    // attente.
    u.records[0] = (0x0123_5000, BUSY | 5 << 32 | 0x18);
    u.fsts = FAULT_PENDING;
    let mut out = [Fault::default(); 4];
    assert_eq!(take_faults(&mut u, caps, &mut out), (1, false));
    assert_eq!(
        out[0],
        Fault {
            source: 0x18,
            address: 0x0123_5000,
            write: true,
            reason: 5
        }
    );
    assert_eq!(u.records[0].1 & BUSY, 0);
    // Une lecture (bit 62), et des fautes perdues.
    u.records[0] = (0x4000, BUSY | 1 << 62 | 6 << 32 | 0x10);
    u.fsts = FAULT_PENDING | FAULT_OVERFLOW;
    assert_eq!(take_faults(&mut u, caps, &mut out), (1, true));
    assert!(!out[0].write);
    assert_eq!(u.fsts & FAULT_OVERFLOW, 0);
    // Rien d'enregistré : rien de lu.
    u.fsts = 0;
    assert_eq!(take_faults(&mut u, caps, &mut out), (0, false));
}

#[test]
fn an_interrupt_fault_gives_its_entry() {
    // Raison 0x25 (format compatible refusé), entrée 0x31 aux bits 63:48.
    let f = Fault::decode(0x31 << 48, BUSY | 0x25 << 32 | 0x18);
    assert_eq!(f.interrupt(), Some(0x31));
    assert_eq!(f.source, 0x18);
    let dma = Fault::decode(0x1000, BUSY | 0x5 << 32);
    assert_eq!(dma.interrupt(), None);
}

#[test]
fn a_read_only_page_is_opened_for_reading_only() {
    let mut t = sim(16);
    let root = t.alloc_frame().unwrap();
    map(&mut t, root, 4, 0x5000, 0x9000, false).unwrap();
    assert_eq!(translate(&t, root, 4, 0x5008), Some(0x9008));
    // Feuille : lecture (bit 0) sans écriture (bit 1).
    let mut table = root;
    for level in (2..=4).rev() {
        table = t.read(table + index(0x5000, level) * 8) & ADDRESS;
    }
    assert_eq!(t.read(table + index(0x5000, 1) * 8), 0x9000 | 1);
}

/// Audit 0.28.0, B3 : la fin d'un domaine rend toutes ses tables, racine
/// comprise, et seulement elles (jamais une page ouverte au
/// périphérique) ; rend leur nombre.
#[test]
fn freeing_a_domain_gives_back_every_table_and_no_mapped_page() {
    for levels in [3, 4] {
        let mut t = sim(32);
        let root = t.alloc_frame().unwrap();
        for (iova, phys) in [
            (0x1234_5000, 0x7777_7000),
            (0x1234_6000, 0x7777_8000),
            (0x4000_0000, 0x7777_9000),
            (0x40_0000_0000, 0x7777_a000),
        ] {
            if levels == 3 && iova >= 1 << 39 {
                continue;
            }
            map(&mut t, root, levels, iova, phys, true).unwrap();
        }
        let taken = 32 - t.machine.free_frames() as u64;
        assert_eq!(free_tables(&mut t, root, levels), taken, "{levels} niveaux");
        assert_eq!(t.machine.free_frames(), 32, "{levels} niveaux");
    }
    // Un domaine vide : sa racine seule.
    let mut t = sim(4);
    let root = t.alloc_frame().unwrap();
    assert_eq!(free_tables(&mut t, root, 4), 1);
    assert_eq!(t.machine.free_frames(), 4);
}

/// D-6 de l'audit (0.36.0) : une unité dont un registre sort de la page
/// projetée est reconnue.
#[test]
fn registers_beyond_the_mapped_page_are_seen() {
    let unit = |fro: u64, nfr: u64, iro: u64| Capabilities {
        cap: fro << 24 | nfr << 40,
        ecap: iro << 8,
    };
    assert!(unit(0x40, 7, 0x50).registers_fit(4096));
    // Derniers registres de la page, tout juste.
    assert!(unit(0xFF, 0, 0xFF).registers_fit(4096));
    assert!(!unit(0xFF, 1, 0x50).registers_fit(4096));
    assert!(!unit(0x100, 0, 0x50).registers_fit(4096));
    assert!(!unit(0x40, 0, 0x100).registers_fit(4096));
    assert!(!unit(0x3FF, 255, 0x3FF).registers_fit(4096));
}

/// Domaine de l'image `[start, end)`, page par page.
fn built(t: &mut Sim, image: (u64, u64)) -> u64 {
    let root = t.alloc_frame().unwrap();
    map_image(t, root, 4, image, None).unwrap();
    root
}

#[test]
fn an_image_is_shared_by_whole_chunks_and_paged_at_its_edges() {
    let mut t = sim(200);
    // Trois pages, deux tranches entières, une page.
    let image = (4 * CHUNK - 3 * PAGE, 6 * CHUNK + PAGE);
    let owner = built(&mut t, image);
    let before = t.machine.free_frames();
    t.flushed.clear();
    let root = t.alloc_frame().unwrap();
    map_image(&mut t, root, 4, image, Some(owner)).unwrap();
    // Trois tables intermédiaires (deux au-dessus, deux de bord), quatre
    // pages de bord, deux tranches.
    assert_eq!(t.flushed.len(), 4 + 4 + 2);
    for page in [image.0, 4 * CHUNK, 5 * CHUNK + 7 * PAGE, image.1 - PAGE] {
        assert_eq!(translate(&t, root, 4, page), Some(page), "{page:#x}");
    }
    for page in [image.0 - PAGE, image.1] {
        assert_eq!(translate(&t, root, 4, page), None, "{page:#x}");
    }
    // Rien ne se change à travers une tranche reprise.
    let inside = 4 * CHUNK + PAGE;
    assert_eq!(
        map(&mut t, root, 4, inside, 0x1000, true),
        Err(MapError::Shared)
    );
    unmap(&mut t, root, 4, inside);
    assert_eq!(translate(&t, owner, 4, inside), Some(inside));
    // Rendre le domaine laisse l'autre entier.
    free_tables(&mut t, root, 4);
    assert_eq!(t.machine.free_frames(), before);
    assert_eq!(translate(&t, owner, 4, inside), Some(inside));
}

/// 0.42.1 : ce que coûte la première attache de la carte graphique, sur les
/// 136 Mio relevés sur une vraie machine.
#[test]
fn attaching_the_display_costs_tens_of_writes_not_tens_of_thousands() {
    let mut t = sim(200);
    let image = (0x6000_0000, 0x6880_0000);
    let owner = built(&mut t, image);
    let paged = t.flushed.len();
    let free = t.machine.free_frames();
    t.flushed.clear();
    let root = t.alloc_frame().unwrap();
    map_image(&mut t, root, 4, image, Some(owner)).unwrap();
    assert_eq!((paged, t.flushed.len()), (34_816 + 70, 68 + 2));
    // Racine et deux tables : tout ce que paie le compte du pilote.
    assert_eq!(free - t.machine.free_frames(), 3);
}

#[test]
fn an_image_beyond_the_unit_is_dropped_alone_and_touching_ranges_join() {
    let limit = 1 << 39;
    let (stolen, screen) = ((limit - PAGE, limit + PAGE), (limit - PAGE, limit));
    assert_eq!(image_ranges([stolen, screen], limit), [(0, 0), screen]);
    let (a, b) = ((0x4000, 0x8000), (0x5000, 0x6000));
    assert_eq!(image_ranges([a, b], limit), [a, (0, 0)]);
    assert_eq!(
        image_ranges([a, (0x8000, 0x9000)], limit),
        [(0x4000, 0x9000), (0, 0)]
    );
    let apart = [a, (0x9000, 0xA000)];
    assert_eq!(image_ranges(apart, limit), apart);
    assert_eq!(image_ranges([(0, 0), a], limit), [(0, 0), a]);
}

#[test]
fn a_reserved_range_never_opens_the_image() {
    let kept = |range, image| -> Vec<(u64, u64)> {
        outside_image(range, image)
            .into_iter()
            .filter(|r| r.0 < r.1)
            .collect()
    };
    let none = (0, 0);
    let image = (0x4000, 0x8000);
    let all = (0x1000, 0xF000);
    assert_eq!(kept(all, [none, none]), [all]);
    for order in [[image, none], [none, image]] {
        assert_eq!(kept(all, order), [(0x1000, 0x4000), (0x8000, 0xF000)]);
        assert_eq!(kept((0x5000, 0x6000), order), []);
        assert_eq!(kept((0x1000, 0x5000), order), [(0x1000, 0x4000)]);
        assert_eq!(kept((0x7000, 0x9000), order), [(0x8000, 0x9000)]);
        assert_eq!(kept((0x9000, 0xA000), order), [(0x9000, 0xA000)]);
        assert_eq!(kept((0x1000, 0x2000), order), [(0x1000, 0x2000)]);
    }
    let two = [(0x9000, 0xB000), image];
    assert_eq!(
        kept(all, two),
        [(0x1000, 0x4000), (0x8000, 0x9000), (0xB000, 0xF000)]
    );
}

/// 0.44.1 (relectures) : une unité à l'arrêt, dès l'abord ou après une
/// première réponse, et une fonction derrière un pont font répondre non.
#[test]
fn a_function_is_confined_only_on_the_root_bus_and_while_every_unit_translates() {
    const DISPLAY: u16 = 2 << 3;
    let mut units = [Unit::qemu(), Unit::qemu()];
    let ask = |units: &mut [Unit; 2], function, served| {
        confines(function, served, units.iter_mut().map(enabled))
    };
    let start = |unit: &mut Unit| {
        let caps = Capabilities::read(unit);
        enable(unit, caps, 0x8000).unwrap();
    };
    start(&mut units[0]);
    assert!(!ask(&mut units, DISPLAY, true), "seconde unité à l'arrêt");
    start(&mut units[1]);
    assert!(ask(&mut units, DISPLAY, true));
    assert!(!ask(&mut units, DISPLAY, false), "aucune unité ne la sert");
    for behind_a_bridge in [0x0100, 0x0110, 0xFF00] {
        assert!(!ask(&mut units, behind_a_bridge, true));
    }
    units[1].gsts &= !TRANSLATION;
    assert!(!ask(&mut units, DISPLAY, true), "arrêtée depuis");
}
