//! Pilote UART 16550 générique sur un accès aux ports d'E/S.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

/// Accès aux ports d'entrée/sortie (inversion de dépendance : le matériel
/// réel vit dans le noyau, les tests utilisent un double).
pub trait PortIo {
    /// Lit un octet sur `port`.
    fn read(&mut self, port: u16) -> u8;
    /// Écrit `value` sur `port`.
    fn write(&mut self, port: u16, value: u8);
}

/// Port de base du premier port série.
pub const COM1: u16 = 0x3F8;

// Décalages des registres par rapport au port de base.
const DATA: u16 = 0; // DLL quand DLAB = 1
const IER: u16 = 1; // DLM quand DLAB = 1
const FCR: u16 = 2;
const LCR: u16 = 3;
const MCR: u16 = 4;
const LSR: u16 = 5;

const LCR_DLAB: u8 = 0x80;
const LCR_8N1: u8 = 0x03;
/// FIFO activées et vidées, seuil de 14 octets.
const FCR_ENABLE_CLEAR_14: u8 = 0xC7;
/// DTR + RTS.
const MCR_DTR_RTS: u8 = 0x03;
const LSR_TRANSMITTER_EMPTY: u8 = 0x20;

/// Un UART 16550 configuré en 115200 bauds, 8N1.
pub struct Uart<P: PortIo> {
    io: P,
    base: u16,
}

impl<P: PortIo> Uart<P> {
    /// Programme l'UART : 115200 8N1, FIFO activée, interruptions coupées.
    pub fn new(io: P, base: u16) -> Self {
        let mut uart = Self { io, base };
        uart.io.write(base + IER, 0x00);
        uart.io.write(base + LCR, LCR_DLAB);
        // Diviseur 1 : 115200 bauds.
        uart.io.write(base + DATA, 0x01);
        uart.io.write(base + IER, 0x00);
        uart.io.write(base + LCR, LCR_8N1);
        uart.io.write(base + FCR, FCR_ENABLE_CLEAR_14);
        uart.io.write(base + MCR, MCR_DTR_RTS);
        uart
    }

    /// Envoie un octet, en attendant que l'émetteur soit vide.
    pub fn write_byte(&mut self, byte: u8) {
        while self.io.read(self.base + LSR) & LSR_TRANSMITTER_EMPTY == 0 {
            core::hint::spin_loop();
        }
        self.io.write(self.base + DATA, byte);
    }

    #[cfg(test)]
    fn io_mut(&mut self) -> &mut P {
        &mut self.io
    }

    #[cfg(test)]
    fn into_io(self) -> P {
        self.io
    }
}

impl<P: PortIo> fmt::Write for Uart<P> {
    /// `\n` est émis sous la forme `\r\n`.
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            if byte == b'\n' {
                self.write_byte(b'\r');
            }
            self.write_byte(byte);
        }
        Ok(())
    }
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
