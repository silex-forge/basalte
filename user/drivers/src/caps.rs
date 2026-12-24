//! Sonde du bloc de départ (scénario `start-caps`) : le service lit ses
//! poignées dans la liste qu'`init` lui laisse, et vérifie que chacune est
//! bien la capacité annoncée.
//!
//! Le manifeste `caps-probe.silex` écrit `receive` en dernier : `init` la
//! donne pourtant en premier (poignée 2). Un service qui compterait dans
//! l'ordre du texte se tromperait de poignée partout ; la liste le dit.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::{Cap, Grant, start_block};
use basalte_sys::{
    DUPLICATE_SET_TAG, Error, INFO_CACHE_SHIFT, INFO_CACHE_WRITE_COMBINING, ObjectType, Rights,
    SERVER_TAG, debug_write, handle_duplicate, handle_info, info_word, ioports_read, process_exit,
};

#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: caps-probe";

/// Ce que le manifeste déclare, à la poignée où `init` le donne.
const EXPECTED: [(Grant, ObjectType); 6] = [
    (Grant::at(Cap::Receive, 2), ObjectType::Endpoint),
    (Grant::at(Cap::Ports(0x60, 1), 3), ObjectType::IoPorts),
    (Grant::at(Cap::Irq(1), 4), ObjectType::Interrupt),
    (Grant::at(Cap::Framebuffer, 5), ObjectType::Memory),
    (Grant::at(Cap::Ports(0x64, 1), 6), ObjectType::IoPorts),
    (Grant::at(Cap::KernelLog, 7), ObjectType::Memory),
];

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"caps: FAILED ");
    say(why);
    say(b"\n");
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: ce processus est un service lancé par `init` (manifeste
    // `caps-probe.silex`), `word` est son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block refused"));

    // La liste est celle du manifeste, `receive` en tête.
    check(block.grants().len() == EXPECTED.len(), b"capability count");
    for (listed, (expected, _)) in block.grants().iter().zip(EXPECTED) {
        check(*listed == expected, b"capability or handle");
    }
    say(b"caps: 6 capabilities listed, receive first whatever the manifest order\n");

    // Chaque poignée listée est un objet du type annoncé.
    for (grant, ty) in EXPECTED {
        let handle = block
            .handle(grant.cap)
            .unwrap_or_else(|| fail(b"handle missing"));
        let info = handle_info(u64::from(handle), 0).unwrap_or_else(|_| fail(b"dead handle"));
        check(info.word & 0xFF == ty as u64, b"object type");
    }
    // Et elle sert : le port d'état de l'i8042 se lit par la poignée
    // listée pour lui, pas par celle du port de données.
    let port = |cap| block.handle(cap).map_or(0, u64::from);
    let (data, status) = (port(Cap::Ports(0x60, 1)), port(Cap::Ports(0x64, 1)));
    check(ioports_read(status, 0x64).is_ok(), b"status port");
    check(ioports_read(data, 0x64).is_err(), b"port outside its range");
    // Le tampon d'écran listé porte la géométrie du bloc.
    let screen = block.framebuffer.unwrap_or_else(|| fail(b"no geometry"));
    let fb = handle_info(port(Cap::Framebuffer), 0).unwrap_or_else(|_| fail(b"framebuffer"));
    check(screen.valid(fb.bytes), b"geometry beyond the buffer");
    // Avec `TRANSFER` (0.7.15) : un pilote d'écran le passe au compositeur
    // dans un message.
    let passable =
        Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE | Rights::TRANSFER;
    check(
        fb.word
            == info_word(ObjectType::Memory, passable, false)
                | INFO_CACHE_WRITE_COMBINING << INFO_CACHE_SHIFT,
        b"framebuffer rights or cache mode",
    );
    say(b"caps: each listed handle is the capability it is listed as\n");

    // Rien n'est donné hors de la liste, et un genre non déclaré, ou
    // déclaré avec un autre argument, n'a pas de poignée.
    for beyond in 8..16 {
        check(handle_info(beyond, 0).is_err(), b"handle beyond the list");
    }
    check(block.handle(Cap::Dma).is_none(), b"undeclared kind");
    check(block.handle(Cap::Irq(12)).is_none(), b"undeclared line");
    check(
        block.find(|c| matches!(c, Cap::Irq(_))) == Some(Grant::at(Cap::Irq(1), 4)),
        b"find by kind",
    );
    say(b"caps: nothing beyond the list, no handle for an undeclared capability\n");

    // `receive` sans `+tag` (0.14.0) : `RECEIVE` seul, rien à étiqueter.
    let recv = port(Cap::Receive);
    check(
        handle_info(recv, 0)
            .is_ok_and(|i| i.word == info_word(ObjectType::Endpoint, Rights::RECEIVE, true)),
        b"receive rights",
    );
    check(
        handle_duplicate(
            recv,
            u64::from(Rights::SEND.bits()),
            SERVER_TAG | 1,
            DUPLICATE_SET_TAG,
        ) == Err(Error::AccessDenied),
        b"tagged without +tag",
    );
    say(b"caps: receive without +tag cannot tag a handle\n");
    process_exit(0)
}
