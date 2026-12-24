use std::cell::RefCell;
use std::rc::Rc;
use std::vec::Vec;

use super::*;
use crate::{FrameSource, ONE_SHOT, PhysMem, Tables};
use basalte_slab::sim::SimMachine;

/// Mémoire partagée par l'unité simulée et le noyau.
#[derive(Clone)]
struct Memory(Rc<RefCell<SimMachine>>);

impl PhysMem for Memory {
    fn read(&self, addr: u64) -> u64 {
        self.0.borrow().read(addr)
    }
    fn write(&mut self, addr: u64, value: u64) {
        self.0.borrow_mut().write(addr, value)
    }
}

impl FrameSource for Memory {
    fn alloc_frame(&mut self) -> Option<u64> {
        self.0.borrow_mut().alloc_frame()
    }
    fn free_frame(&mut self, frame: u64) {
        self.0.borrow_mut().free_frame(frame)
    }
}

impl Tables for Memory {
    fn flush(&mut self, _: u64) {}
}

/// Unité simulée avec file d'invalidation : à chaque écriture d'`IQT`,
/// les descripteurs de `IQH` à `IQT` sont pris ; une attente écrit sa
/// donnée, sauf `deaf` ; un type inconnu lève `IQE`.
struct Unit {
    memory: Memory,
    gsts: u32,
    fsts: u32,
    iqa: u64,
    iqh: u64,
    irta: u64,
    deaf: bool,
    taken: Vec<(u64, u64)>,
    commands: Vec<u32>,
}

impl Unit {
    fn new(memory: &Memory) -> Self {
        Self {
            memory: memory.clone(),
            gsts: 0,
            fsts: 0,
            iqa: 0,
            iqh: 0,
            irta: 0,
            deaf: false,
            taken: Vec::new(),
            commands: Vec::new(),
        }
    }

    fn types(&self) -> Vec<u64> {
        self.taken.iter().map(|d| d.0 & 0xF).collect()
    }
}

impl Registers for Unit {
    fn read32(&mut self, offset: u64) -> u32 {
        match offset {
            reg::GSTS => self.gsts,
            reg::FSTS => self.fsts,
            _ => panic!("lecture 32 bits à {offset:#x}"),
        }
    }
    fn write32(&mut self, offset: u64, value: u32) {
        assert_eq!(offset, reg::GCMD, "écriture 32 bits à {offset:#x}");
        assert_eq!(value & self.gsts & ONE_SHOT, 0);
        self.commands.push(value);
        self.gsts = value & !(TABLE_POINTER | crate::ROOT_POINTER | crate::WRITE_BUFFER)
            | value & (TABLE_POINTER | crate::ROOT_POINTER);
    }
    fn read64(&mut self, offset: u64) -> u64 {
        match offset {
            regs::IQH => self.iqh,
            _ => panic!("lecture 64 bits à {offset:#x}"),
        }
    }
    fn write64(&mut self, offset: u64, value: u64) {
        match offset {
            regs::IQA => self.iqa = value,
            regs::IRTA => self.irta = value,
            regs::IQT => {
                if self.gsts & QUEUED_INVALIDATION == 0 {
                    // File éteinte : seule la remise à zéro est permise.
                    assert_eq!(value, 0, "file éteinte");
                    self.iqh = 0;
                    return;
                }
                while self.iqh != value {
                    let at = self.iqa + self.iqh;
                    let d = (self.memory.read(at), self.memory.read(at + 8));
                    self.taken.push(d);
                    match d.0 & 0xF {
                        1 | 2 | 4 => {}
                        5 if !self.deaf => {
                            assert!(d.0 & 1 << 5 != 0);
                            self.memory.write(d.1, d.0 >> 32);
                        }
                        5 => {}
                        _ => {
                            self.fsts |= QUEUE_ERROR;
                            return;
                        }
                    }
                    self.iqh = (self.iqh + 16) % (QUEUE_ENTRIES * 16);
                }
            }
            _ => panic!("écriture 64 bits à {offset:#x}"),
        }
    }
}

fn setup() -> (Memory, Unit, Queue) {
    let mut memory = Memory(Rc::new(RefCell::new(SimMachine::new(8))));
    let unit = Unit::new(&memory);
    let base = memory.alloc_frame().unwrap();
    let status = memory.alloc_frame().unwrap();
    (memory, unit, Queue::new(base, status))
}

#[test]
fn the_capabilities_say_whether_interrupts_can_be_remapped() {
    let none = Capabilities { cap: 0, ecap: 0 };
    let qemu = Capabilities {
        cap: 0,
        ecap: 0x20 << 8 | 1 << 3 | 1 << 1,
    };
    assert!(!none.queued_invalidation() && !none.interrupt_remapping());
    assert!(qemu.queued_invalidation() && qemu.interrupt_remapping());
}

#[test]
fn the_queue_is_set_then_turned_on() {
    let (_, mut unit, mut queue) = setup();
    queue.enable(&mut unit).unwrap();
    assert_eq!(unit.iqa, queue.base);
    assert!(unit.gsts & QUEUED_INVALIDATION != 0);
}

#[test]
fn a_queue_left_on_by_the_firmware_is_turned_off_first() {
    let (_, mut unit, mut queue) = setup();
    unit.gsts = QUEUED_INVALIDATION;
    queue.enable(&mut unit).unwrap();
    assert_eq!(unit.commands[0] & QUEUED_INVALIDATION, 0);
    assert!(unit.gsts & QUEUED_INVALIDATION != 0);
}

#[test]
fn each_invalidation_ends_with_a_wait_that_the_unit_answered() {
    let (mut memory, mut unit, mut queue) = setup();
    queue.enable(&mut unit).unwrap();
    queue
        .invalidate_translations(&mut unit, &mut memory)
        .unwrap();
    queue.invalidate_iotlb(&mut unit, &mut memory).unwrap();
    queue.invalidate_entries(&mut unit, &mut memory).unwrap();
    assert_eq!(unit.types(), [1, 2, 5, 2, 5, 4, 5]);
    // Granularité globale ; TLB avec vidage des lectures et écritures.
    assert_eq!(unit.taken[0], (0x11, 0));
    assert_eq!(unit.taken[1], (0xD2, 0));
    assert_eq!(unit.taken[5], (0x4, 0));
    assert_eq!(unit.taken[6].1, queue.status);
    assert_eq!(memory.read(queue.status), u64::from(queue.sequence));
    assert_eq!(queue.tail, 7);
}

#[test]
fn the_queue_turns_around_its_page() {
    let (mut memory, mut unit, mut queue) = setup();
    queue.enable(&mut unit).unwrap();
    for _ in 0..QUEUE_ENTRIES {
        queue.invalidate_entries(&mut unit, &mut memory).unwrap();
    }
    assert_eq!(queue.tail, 0);
    assert_eq!(unit.taken.len() as u64, 2 * QUEUE_ENTRIES);
}

#[test]
fn a_wait_never_answered_is_a_stuck_unit() {
    let (mut memory, mut unit, mut queue) = setup();
    queue.enable(&mut unit).unwrap();
    unit.deaf = true;
    assert_eq!(
        queue.invalidate_entries(&mut unit, &mut memory),
        Err(Stuck("invalidation wait"))
    );
}

#[test]
fn a_refused_descriptor_is_a_stuck_unit() {
    let (mut memory, mut unit, mut queue) = setup();
    queue.enable(&mut unit).unwrap();
    assert_eq!(
        queue.submit(&mut unit, &mut memory, &[(0xF, 0)]),
        Err(Stuck("invalidation queue error"))
    );
}

#[test]
fn an_entry_sends_its_vector_to_one_apic() {
    // Présente, fixe, physique, front ; vecteur 16 à 23, destination 40 à 47.
    assert_eq!(entry(0x41, 3, false), (1 | 0x41 << 16 | 3 << 40, 0));
    assert_eq!(entry(0x41, 3, true), (1 | 1 << 4 | 0x41 << 16 | 3 << 40, 0));
}

#[test]
fn remapping_is_turned_on_after_the_table_without_the_compatibility_format() {
    let (mut memory, mut unit, mut queue) = setup();
    queue.enable(&mut unit).unwrap();
    unit.gsts |= COMPATIBILITY;
    let table = memory.alloc_frame().unwrap();
    enable(&mut unit, &mut queue, &mut memory, table).unwrap();
    assert_eq!(unit.irta, table | 7);
    assert_eq!(unit.types(), [4, 5]);
    assert!(unit.gsts & INTERRUPT_REMAPPING != 0);
    assert_eq!(unit.gsts & COMPATIBILITY, 0);
    assert!(unit.gsts & QUEUED_INVALIDATION != 0);
}

#[test]
fn a_silenced_entry_keeps_its_target_and_an_absent_one_stays_absent() {
    let (low, _) = entry(0x41, 3, false);
    let silent = silenced(low, true);
    assert_eq!(silent & 1, 0, "encore présente");
    assert_eq!(silent & 2, 2, "ses fautes relevées");
    assert_eq!(silenced(silent, true), silent);
    assert_eq!(silenced(silent, false), low);
    assert_eq!(silenced(low, false), low);
    assert_eq!(silenced(0, true), 0);
    assert_eq!(silenced(0, false), 0);
    // Celle d'un vecteur rendu : absente, et muette (relecture de la
    // 0.36.0, mineur 4 : une faute au journal par message de sa carte).
    assert_eq!(WITHDRAWN, (0b10, 0));
    assert_eq!(silenced(WITHDRAWN.0, true), WITHDRAWN.0);
    assert_eq!(silenced(WITHDRAWN.0, false), WITHDRAWN.0);
}
