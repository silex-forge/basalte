//! Sonde du scénario `boot-entry` (0.29.0, demande de l'audit de
//! l'assemblage) : un service qui déclare `boot-entry:firmware` ne reçoit
//! que les pages de cette entrée de l'image de démarrage, en lecture
//! seule. L'image porte aussi `wifi.conf`, un réseau enregistré avec sa
//! phrase de passe d'essai : le service ne doit pouvoir le lire d'aucune
//! façon.
//!
//! 1. Le bloc de départ ne donne qu'une capacité, l'entrée `firmware`, et
//!    sa longueur exacte.
//! 2. La poignée tient `READ` et `MAP`, rien d'autre ; sa taille est celle
//!    des pages de l'entrée.
//! 3. Les octets projetés sont ceux de l'entrée, puis des zéros jusqu'à
//!    la fin de la page : ni la table de l'image, ni la phrase de passe.
//! 4. Au-delà de la fenêtre, toute projection et toute dérivation sont
//!    refusées ; l'écriture, la copie de la poignée aussi.
//! 5. Aucune autre poignée dans sa table : ni l'image, ni rien d'autre.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::start_block;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error, INIT_SELF, Rights, debug_write, handle_duplicate,
    handle_info, memory_derive, memory_map, process_exit,
};

#[used]
static TEST_BUILD: [u8; 31] = *b"BASALTE-TEST-BUILD: entry-probe";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
const VIEW_VA: u64 = 1 << 40;
/// Longueur de l'entrée `firmware` (`xtask`, `boot_entry_fixture`) :
/// deux pages et un reste.
const FIRMWARE_BYTES: u64 = 2 * PAGE + 123;
/// Phrase de passe d'essai de l'entrée `wifi.conf`.
const SECRET: &[u8] = b"phrase-de-passe-d-essai";

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"entry-probe: FAILED (", why, b")\n"]);
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

/// Octet `i` de l'entrée `firmware` : jamais nul.
fn firmware_byte(i: u64) -> u8 {
    (i % 251) as u8 + 1
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: service lancé par `init` (manifeste `boot-entry.silex`),
    // `word` est son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block refused"));

    // 1. Une capacité, l'entrée, sa longueur.
    check(block.grants().len() == 1, b"one capability");
    let entry = block.entry("firmware").unwrap_or_else(|| fail(b"entry"));
    check(block.entry("wifi.conf").is_none(), b"other entry");
    check(u64::from(entry.bytes) == FIRMWARE_BYTES, b"entry length");
    let h = u64::from(entry.handle.unwrap_or_else(|| fail(b"entry handle")));
    let pages = FIRMWARE_BYTES.div_ceil(PAGE);

    // 2. `READ` et `MAP` seulement, la taille des pages de l'entrée.
    let info = handle_info(h, 0).unwrap_or_else(|_| fail(b"handle_info"));
    let rights = Rights::from_bits(info.word >> 8 & 0xFFFF).unwrap_or(Rights::NONE);
    check(rights == Rights::READ | Rights::MAP, b"rights");
    check(info.bytes == pages * PAGE, b"window size");
    say(&[b"entry-probe: firmware given alone, READ and MAP, its pages only\n"]);

    // 3. Les octets de l'entrée, puis des zéros.
    check(
        memory_map(ME, h, VIEW_VA, 0, pages, ACCESS_READ).is_ok(),
        b"map",
    );
    // SAFETY: `pages` pages projetées en lecture à `VIEW_VA`, gardées
    // jusqu'à la fin du processus.
    let seen =
        unsafe { core::slice::from_raw_parts(VIEW_VA as *const u8, (pages * PAGE) as usize) };
    let (body, tail) = seen.split_at(FIRMWARE_BYTES as usize);
    check(
        body.iter()
            .enumerate()
            .all(|(i, b)| *b == firmware_byte(i as u64)),
        b"entry bytes",
    );
    check(tail.iter().all(|b| *b == 0), b"padding");
    check(
        !seen.windows(8).any(|w| w == b"SILEXIMG"),
        b"image header seen",
    );
    check(
        !seen.windows(SECRET.len()).any(|w| w == SECRET),
        b"secret seen",
    );

    // 4. Rien au-delà, ni écriture, ni copie de la poignée.
    let read = u64::from((Rights::READ | Rights::MAP).bits());
    check(
        memory_map(ME, h, VIEW_VA + pages * PAGE, pages, 1, ACCESS_READ).is_err(),
        b"map past the window",
    );
    check(
        memory_map(ME, h, VIEW_VA + 8 * pages * PAGE, 0, pages + 1, ACCESS_READ).is_err(),
        b"map longer than the window",
    );
    check(
        memory_derive(h, pages, 1, read, 0).is_err(),
        b"derive past the window",
    );
    check(
        memory_derive(h, 0, pages + 1, read, 0).is_err(),
        b"derive longer than the window",
    );
    check(
        memory_derive(h, 0, 1, read | u64::from(Rights::WRITE.bits()), 0)
            == Err(Error::AccessDenied),
        b"derive WRITE",
    );
    check(
        memory_map(
            ME,
            h,
            VIEW_VA + 16 * pages * PAGE,
            0,
            1,
            ACCESS_READ | ACCESS_WRITE,
        )
        .is_err(),
        b"map for writing",
    );
    check(
        handle_duplicate(h, read, 0, 0) == Err(Error::AccessDenied),
        b"duplicate",
    );

    // 5. Aucune autre poignée.
    for other in 3..256 {
        check(
            handle_info(other, 0) == Err(Error::InvalidHandle),
            b"another handle",
        );
    }
    say(&[b"entry-probe: image table, other entries and the rest of the image out of reach\n"]);
    process_exit(0)
}
