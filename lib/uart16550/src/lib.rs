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
/// Lectures du LSR au plus avant d'envoyer un octet sans attendre plus :
/// un émetteur qui ne se dit jamais vide (UART absente ou bloquée) ne fige
/// pas l'appelant — une panique, surtout, doit pouvoir finir. À 115200
/// bauds, un octet part en moins de 100 µs ; cette borne dépasse largement
/// ce délai pour des lectures de port de l'ordre de la microseconde.
const TX_EMPTY_POLLS: u32 = 100_000;

/// Un UART 16550 à un port de base donné.
pub struct Uart<P: PortIo> {
    io: P,
    base: u16,
}

impl<P: PortIo> Uart<P> {
    /// Programme l'UART : 115200 8N1, FIFO activées et vidées, interruptions
    /// coupées.
    pub fn new(io: P, base: u16) -> Self {
        let mut uart = Self::attach(io, base);
        uart.write_register(IER, 0x00);
        uart.write_register(LCR, LCR_DLAB);
        // Diviseur 1 : 115200 bauds.
        uart.write_register(DATA, 0x01);
        uart.write_register(IER, 0x00);
        uart.write_register(LCR, LCR_8N1);
        uart.write_register(FCR, FCR_ENABLE_CLEAR_14);
        uart.write_register(MCR, MCR_DTR_RTS);
        uart
    }

    /// Reprend une UART déjà programmée (par `new`) sans rien y écrire :
    /// ni réglage ni vidage des FIFO, donc sans perdre les octets encore en
    /// attente d'émission. Sert au gestionnaire de panique.
    pub fn attach(io: P, base: u16) -> Self {
        Self { io, base }
    }

    /// Port du registre `offset`. `base + offset` boucle sur 16 bits au lieu
    /// de déborder (`wrapping_add`) : aucune base ne fait paniquer ; une base
    /// au-delà de `0xFFF8` désignerait des ports bas, ce qu'aucune UART réelle
    /// n'impose (COM1 à COM4 sont sous `0x400`).
    fn port(&self, offset: u16) -> u16 {
        self.base.wrapping_add(offset)
    }

    fn write_register(&mut self, offset: u16, value: u8) {
        let port = self.port(offset);
        self.io.write(port, value);
    }

    /// Envoie un octet, après avoir attendu que l'émetteur soit vide, au plus
    /// `TX_EMPTY_POLLS` lectures du LSR : au-delà, l'octet est envoyé quand
    /// même (il peut alors être perdu, mais l'appelant n'est jamais figé).
    pub fn write_byte(&mut self, byte: u8) {
        let lsr = self.port(LSR);
        for _ in 0..TX_EMPTY_POLLS {
            if self.io.read(lsr) & LSR_TRANSMITTER_EMPTY != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.write_register(DATA, byte);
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
