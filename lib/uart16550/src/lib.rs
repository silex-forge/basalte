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
/// Registre de travail : rend ce qu'on y écrit, sans autre effet.
const SCR: u16 = 7;

const LCR_DLAB: u8 = 0x80;
const LCR_8N1: u8 = 0x03;
/// FIFO activées et vidées, seuil de 14 octets.
const FCR_ENABLE_CLEAR_14: u8 = 0xC7;
/// DTR + RTS.
const MCR_DTR_RTS: u8 = 0x03;
const LSR_TRANSMITTER_EMPTY: u8 = 0x20;
/// Lectures du LSR au plus avant de tenir l'UART pour morte : un émetteur
/// qui ne se dit jamais vide (UART absente ou bloquée) ne fige pas
/// l'appelant — une panique, surtout, doit pouvoir finir. À 115200 bauds,
/// un octet part en moins de 100 µs ; cette borne dépasse largement ce
/// délai pour des lectures de port de l'ordre de la microseconde. Le délai
/// n'est payé qu'une fois : ensuite plus rien n'est attendu ni écrit
/// (0.6.17 ; avant, chaque octet le payait puis partait quand même, soit
/// des minutes de gel pour un démarrage sur une machine sans port série
/// dont le LSR rend 0).
const TX_EMPTY_POLLS: u32 = 100_000;

/// Un UART 16550 à un port de base donné.
pub struct Uart<P: PortIo> {
    io: P,
    base: u16,
    /// Faux : port absent ([`Uart::new`]) ou émetteur resté plein un délai
    /// entier ; plus aucun accès aux ports.
    alive: bool,
}

impl<P: PortIo> Uart<P> {
    /// Programme l'UART : 115200 8N1, FIFO activées et vidées, interruptions
    /// coupées. D'abord le registre de travail : s'il ne rend pas ce qu'on
    /// y écrit (deux motifs), le port est absent — rien n'est programmé et
    /// aucune écriture n'attendra ni n'émettra ([`Uart::is_alive`]).
    pub fn new(io: P, base: u16) -> Self {
        let mut uart = Self::attach(io, base);
        for pattern in [0x5A, 0xA5] {
            uart.write_register(SCR, pattern);
            let port = uart.port(SCR);
            if uart.io.read(port) != pattern {
                uart.alive = false;
                return uart;
            }
        }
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
        Self::attach_as(io, base, true)
    }

    /// Comme [`Uart::attach`], en reprenant ce qu'on sait d'elle : `alive`
    /// faux, rien n'est jamais lu ni écrit.
    pub fn attach_as(io: P, base: u16, alive: bool) -> Self {
        Self { io, base, alive }
    }

    /// Faux si le port est absent ou si l'émetteur est resté plein un
    /// délai entier : les écritures sont alors sans effet et sans attente.
    pub fn is_alive(&self) -> bool {
        self.alive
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
    /// `TX_EMPTY_POLLS` lectures du LSR : au-delà, l'UART est tenue pour
    /// morte, cet octet et les suivants sont perdus sans autre attente.
    /// Sans effet sur une UART morte.
    pub fn write_byte(&mut self, byte: u8) {
        if !self.alive {
            return;
        }
        let lsr = self.port(LSR);
        for _ in 0..TX_EMPTY_POLLS {
            if self.io.read(lsr) & LSR_TRANSMITTER_EMPTY != 0 {
                self.write_register(DATA, byte);
                return;
            }
            core::hint::spin_loop();
        }
        self.alive = false;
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
