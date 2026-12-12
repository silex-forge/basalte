use std::collections::VecDeque;
use std::fmt::Write;
use std::vec;
use std::vec::Vec;

use crate::{COM1, PortIo, TX_EMPTY_POLLS, Uart};

/// Double de test : enregistre les écritures (hors registre de travail) ;
/// les lectures du LSR consomment `lsr` et rendent 0x20 (émetteur vide)
/// une fois la file vide ; le registre de travail (base + 7) rend ce qu'on
/// y a écrit, comme une vraie UART.
#[derive(Default)]
struct FakePorts {
    writes: Vec<(u16, u8)>,
    lsr: VecDeque<u8>,
    reads: usize,
    scratch: u8,
}

impl PortIo for FakePorts {
    fn read(&mut self, port: u16) -> u8 {
        if port == COM1 + 7 {
            return self.scratch;
        }
        self.reads += 1;
        assert_eq!(
            port,
            COM1 + 5,
            "seuls le LSR et le registre de travail sont lus"
        );
        self.lsr.pop_front().unwrap_or(0x20)
    }

    fn write(&mut self, port: u16, value: u8) {
        if port == COM1 + 7 {
            self.scratch = value;
            return;
        }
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

/// Une UART reprise (panique) dont l'émetteur ne se dit jamais vide : un
/// seul délai, borné, puis elle est tenue pour morte — plus aucune attente
/// ni écriture, quel que soit le nombre d'octets (0.6.17 ; avant, chaque
/// octet attendait `TX_EMPTY_POLLS` lectures puis partait quand même : des
/// minutes de gel sur une machine sans port série dont le LSR rend 0).
#[test]
fn a_transmitter_that_never_empties_costs_one_bounded_wait_then_nothing() {
    let mut uart = Uart::attach(NeverEmpty::default(), COM1);
    assert!(uart.is_alive());
    uart.write_byte(b'x');
    assert!(!uart.is_alive());
    for _ in 0..1000 {
        uart.write_byte(b'y');
    }
    uart.write_str("a whole line of the kernel log\n").unwrap();
    let io = uart.into_io();
    assert_eq!(io.reads, TX_EMPTY_POLLS as usize);
    assert!(io.writes.is_empty());
}

/// Port absent : le registre de travail ne rend pas ce qu'on y écrit (bus
/// flottant à 0x00 ou à 0xFF). `new` le voit, ne programme rien, et aucune
/// écriture n'attend ni n'émet.
#[test]
fn an_absent_uart_is_found_at_once_and_never_waited_for() {
    struct Floating(u8, Vec<(u16, u8)>, usize);
    impl PortIo for Floating {
        fn read(&mut self, _port: u16) -> u8 {
            self.2 += 1;
            self.0
        }
        fn write(&mut self, port: u16, value: u8) {
            self.1.push((port, value));
        }
    }
    for floating in [0x00, 0xFF] {
        let mut uart = Uart::new(Floating(floating, Vec::new(), 0), COM1);
        assert!(!uart.is_alive(), "{floating:#x}");
        uart.write_str("silex 0.6.17\n").unwrap();
        let io = uart.into_io();
        // Deux essais du registre de travail au plus, rien d'autre.
        assert!(io.2 <= 2, "{} lectures", io.2);
        assert!(io.1.iter().all(|&(port, _)| port == COM1 + 7), "{:?}", io.1);
    }
    // Reprise d'une UART connue absente (gestionnaire de panique).
    let mut uart = Uart::attach_as(Floating(0, Vec::new(), 0), COM1, false);
    uart.write_str("panic: x\n").unwrap();
    let io = uart.into_io();
    assert_eq!((io.2, io.1.len()), (0, 0));
}

/// Une vraie UART rend son registre de travail : elle est programmée et
/// vivante.
#[test]
fn a_present_uart_is_alive() {
    let uart = Uart::new(FakePorts::default(), COM1);
    assert!(uart.is_alive());
    assert!(Uart::attach_as(FakePorts::default(), COM1, true).is_alive());
}

#[test]
fn a_base_port_near_the_top_wraps_instead_of_panicking() {
    /// UART à la base 0xFFFE : registre de travail en 0x0005, LSR en
    /// 0x0003, après bouclage.
    #[derive(Default)]
    struct Wrapped {
        writes: Vec<(u16, u8)>,
        scratch: u8,
    }
    impl PortIo for Wrapped {
        fn read(&mut self, port: u16) -> u8 {
            match port {
                0x0005 => self.scratch,
                0x0003 => 0x20,
                other => panic!("lecture du port {other:#x}"),
            }
        }
        fn write(&mut self, port: u16, value: u8) {
            if port == 0x0005 {
                self.scratch = value;
            } else {
                self.writes.push((port, value));
            }
        }
    }
    let mut uart = Uart::attach(Wrapped::default(), 0xFFFE);
    uart.write_byte(b'x');
    let mut uart = Uart::new(uart.into_io(), 0xFFFE);
    assert!(uart.is_alive());
    uart.write_byte(b'z');
    let io = uart.into_io();
    // DATA = base + 0 ; LCR = base + 3 = 0x0001 après bouclage.
    assert_eq!(io.writes.first(), Some(&(0xFFFE, b'x')));
    assert!(
        io.writes.contains(&(0x0001, 0x03)),
        "LCR = base + 3 → 0x0001"
    );
    assert_eq!(io.writes.last(), Some(&(0xFFFE, b'z')));
}
