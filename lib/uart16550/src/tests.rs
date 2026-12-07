use std::collections::VecDeque;
use std::fmt::Write;
use std::vec;
use std::vec::Vec;

use crate::{COM1, PortIo, Uart};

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
