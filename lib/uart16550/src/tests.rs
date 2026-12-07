use std::collections::VecDeque;
use std::fmt::Write;
use std::vec;
use std::vec::Vec;

use crate::{COM1, PortIo, TX_EMPTY_POLLS, Uart};

/// Double de test : enregistre les écritures ; les lectures du LSR
/// consomment `lsr` et rendent 0x20 (émetteur vide) une fois la file vide.
#[derive(Default)]
struct FakePorts {
    writes: Vec<(u16, u8)>,
    lsr: VecDeque<u8>,
    reads: usize,
}

impl PortIo for FakePorts {
    fn read(&mut self, port: u16) -> u8 {
        self.reads += 1;
        assert_eq!(port, COM1 + 5, "seul le LSR est lu");
        self.lsr.pop_front().unwrap_or(0x20)
    }

    fn write(&mut self, port: u16, value: u8) {
        self.writes.push((port, value));
    }
}

#[test]
fn new_programs_115200_8n1() {
    let uart = Uart::new(FakePorts::default(), COM1);
    assert_eq!(
        uart.into_io().writes,
        vec![
            (COM1 + 1, 0x00),
            (COM1 + 3, 0x80),
            (COM1, 0x01),
            (COM1 + 1, 0x00),
            (COM1 + 3, 0x03),
            (COM1 + 2, 0xC7),
            (COM1 + 4, 0x03),
        ]
    );
}

#[test]
fn write_byte_waits_until_transmitter_is_empty() {
    let mut uart = Uart::new(FakePorts::default(), COM1);
    let io = uart.io_mut();
    io.writes.clear();
    io.lsr = VecDeque::from([0x00, 0x00, 0x20]);
    uart.write_byte(b'x');
    let io = uart.into_io();
    assert_eq!(io.reads, 3);
    assert_eq!(io.writes, vec![(COM1, b'x')]);
}

#[test]
fn newline_is_sent_as_crlf() {
    let mut uart = Uart::new(FakePorts::default(), COM1);
    uart.io_mut().writes.clear();
    uart.write_str("a\n").unwrap();
    assert_eq!(
        uart.into_io().writes,
        vec![(COM1, b'a'), (COM1, b'\r'), (COM1, b'\n')]
    );
}

#[test]
fn attach_writes_nothing() {
    let uart = Uart::attach(FakePorts::default(), COM1);
    let io = uart.into_io();
    assert!(io.writes.is_empty());
    assert_eq!(io.reads, 0);
}

#[test]
fn attach_then_write_sends_the_byte_without_reprogramming() {
    let mut uart = Uart::attach(FakePorts::default(), COM1);
    uart.write_str("ok").unwrap();
    assert_eq!(uart.into_io().writes, vec![(COM1, b'o'), (COM1, b'k')]);
}

/// Double dont l'émetteur ne se dit jamais vide.
#[derive(Default)]
struct NeverEmpty {
    writes: Vec<(u16, u8)>,
    reads: usize,
}

impl PortIo for NeverEmpty {
    fn read(&mut self, _port: u16) -> u8 {
        self.reads += 1;
        0x00
    }

    fn write(&mut self, port: u16, value: u8) {
        self.writes.push((port, value));
    }
}

#[test]
fn write_byte_gives_up_waiting_after_a_bounded_number_of_polls() {
    let mut uart = Uart::attach(NeverEmpty::default(), COM1);
    uart.write_byte(b'x');
    uart.write_byte(b'y');
    let io = uart.into_io();
    assert_eq!(io.reads, 2 * TX_EMPTY_POLLS as usize);
    assert_eq!(io.writes, vec![(COM1, b'x'), (COM1, b'y')]);
}

#[test]
fn a_base_port_near_the_top_wraps_instead_of_panicking() {
    let mut uart = Uart::attach(NeverEmpty::default(), 0xFFFE);
    uart.write_byte(b'x');
    let mut uart = Uart::new(uart.into_io(), 0xFFFE);
    uart.write_byte(b'z');
    let io = uart.into_io();
    // DATA = base + 0 ; LSR = base + 5 = 0x0003 après bouclage.
    assert_eq!(io.writes.first(), Some(&(0xFFFE, b'x')));
    assert!(
        io.writes.contains(&(0x0001, 0x03)),
        "LCR = base + 3 → 0x0001"
    );
    assert_eq!(io.writes.last(), Some(&(0xFFFE, b'z')));
}
