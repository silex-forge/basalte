//! Lanceur du scénario `boot-entry-give` (0.37.0, demande du shell) : un
//! service qui déclare `boot-entry:entry-tool+give` lance ce programme de
//! l'image sans tenir l'image, et le confie à son enfant.
//!
//! 1. La poignée de `entry-tool` tient `READ`, `MAP`, `EXECUTE`,
//!    `DUPLICATE` et `TRANSFER`, jamais `WRITE` ; celle de `firmware`,
//!    déclarée sans `+give`, `READ` et `MAP` seulement.
//! 2. `entry-tool` se projette en exécution, `firmware` non ; `firmware`
//!    ne se confie à personne ; rien ne se dérive au-delà de la fenêtre.
//! 3. L'enfant, lancé depuis la fenêtre (`Loader::spawn_from`), reçoit
//!    `entry-tool` et relance le même programme à son tour
//!    (`entry_tool.rs`).
//! 4. Aucune autre poignée : ni l'image, ni `wifi.conf`.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::spawn::{Command, Grant, Loader, Mounts, Shared};
use basalte_sys::start::start_block;
use basalte_sys::{
    ACCESS_EXECUTE, ACCESS_READ, CAUSE_EXITED, Error, INIT_SELF, PROCESS_DEAD, Rights, clock_now,
    cycle_counter, debug_write, handle_duplicate, handle_info, memory_derive, memory_map,
    notification_create, process_exit, process_status, wait,
};

#[used]
static TEST_BUILD: [u8; 31] = *b"BASALTE-TEST-BUILD: entry-giver";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
const TOOL_VA: u64 = 1 << 40;
const SCRATCH_VA: u64 = 2 << 40;
const TRY_VA: u64 = 4 << 40;
/// Quota de l'enfant : le sien et celui du petit-enfant qu'il lance.
const CHILD_QUOTA: u64 = 640;
const SECOND: u64 = 1_000_000_000;
/// Code de fin de l'enfant (`entry_tool.rs`).
const CHILD_DONE: u64 = 71;

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"entry-giver: FAILED (", why, b")\n"]);
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn rights_of(h: u64) -> Rights {
    let info = handle_info(h, 0).unwrap_or_else(|_| fail(b"handle_info"));
    Rights::from_bits(info.word >> 8 & 0xFFFF).unwrap_or(Rights::NONE)
}

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"clock"))
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: service lancé par `init` (manifeste `boot-entry-give.silex`),
    // `word` est son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block refused"));
    check(block.grants().len() == 2, b"two capabilities");
    check(block.entry("wifi.conf").is_none(), b"other entry");
    let entry = |name| {
        let e = block.entry(name).unwrap_or_else(|| fail(b"entry"));
        let h = e.handle.unwrap_or_else(|| fail(b"entry handle"));
        (u64::from(h), u64::from(e.bytes))
    };
    let (tool, bytes) = entry("entry-tool");
    let (firmware, _) = entry("firmware");
    let pages = bytes.div_ceil(PAGE);

    // 1. Les droits, entrée par entrée.
    let given = Rights::READ | Rights::MAP | Rights::EXECUTE | Rights::DUPLICATE | Rights::TRANSFER;
    check(rights_of(tool) == given, b"rights with +give");
    check(
        rights_of(firmware) == Rights::READ | Rights::MAP,
        b"rights without +give",
    );
    say(&[b"entry-giver: +give adds EXECUTE, DUPLICATE and TRANSFER to that entry alone\n"]);

    // 2. Ce que chacune permet.
    let read = u64::from((Rights::READ | Rights::MAP).bits());
    let run = ACCESS_READ | ACCESS_EXECUTE;
    check(
        memory_map(ME, firmware, TRY_VA, 0, 1, run) == Err(Error::AccessDenied),
        b"firmware mapped executable",
    );
    check(
        handle_duplicate(firmware, read, 0, 0) == Err(Error::AccessDenied),
        b"firmware duplicated",
    );
    check(
        memory_derive(tool, 0, 1, read | u64::from(Rights::WRITE.bits()), 0)
            == Err(Error::AccessDenied),
        b"derive WRITE",
    );
    check(
        memory_derive(tool, pages, 1, read, 0).is_err()
            && memory_derive(tool, 0, pages + 1, read, 0).is_err(),
        b"derive past the window",
    );
    say(&[b"entry-giver: the entry without +give neither runs nor is given; no WRITE, nothing past the window\n"]);

    // 4 (avant tout objet créé ici). Aucune autre poignée.
    for other in (2..256).filter(|h| *h != tool && *h != firmware) {
        check(
            handle_info(other, 0) == Err(Error::InvalidHandle),
            b"another handle",
        );
    }
    say(&[b"entry-giver: neither the image nor wifi.conf within reach\n"]);

    // 3. L'enfant, lancé depuis la fenêtre et qui la reçoit.
    check(
        memory_map(ME, tool, TOOL_VA, 0, pages, ACCESS_READ).is_ok(),
        b"tool map",
    );
    // SAFETY: `pages` pages projetées en lecture à `TOOL_VA`, gardées
    // jusqu'à la fin du processus ; `bytes` y tient.
    let program = unsafe { core::slice::from_raw_parts(TOOL_VA as *const u8, bytes as usize) };
    let notif = notification_create().unwrap_or_else(|_| fail(b"notification"));
    // SAFETY: `SCRATCH_VA` (2 Tio) n'est projetée par rien d'autre dans ce
    // processus ; un seul fil, un seul chargeur.
    let mut loader = unsafe { Loader::new(SCRATCH_VA) };
    let seed = cycle_counter();
    let child = loader
        .spawn_from(
            &Command {
                image: program,
                quota: CHILD_QUOTA,
                band: 1,
                end_notification: notif,
                end_bits: 1,
                grants: &[Grant {
                    name: "tool",
                    handle: tool,
                    rights: u64::from(given.bits()),
                }],
                args: &["entry-tool", "child"],
                env: &[],
                cwd: "/",
                random: [seed, seed.rotate_left(32) ^ 0x9E37_79B9_7F4A_7C15],
            },
            &Mounts::NONE,
            Shared {
                memory: tool,
                first_page: 0,
            },
        )
        .unwrap_or_else(|why| fail(why));
    let deadline = now() + 10 * SECOND;
    let end = loop {
        let s = process_status(child.process).unwrap_or_else(|_| fail(b"status"));
        if s.state & 0xFF == PROCESS_DEAD {
            break s;
        }
        check(now() < deadline, b"child did not end");
        let _ = wait(notif, now() + SECOND / 100);
    };
    check(
        end.state >> 8 & 0xFF == CAUSE_EXITED && end.code == CHILD_DONE,
        b"child failed",
    );
    say(&[b"entry-giver: the entry ran without the image, and its child ran it again\n"]);
    process_exit(0)
}
