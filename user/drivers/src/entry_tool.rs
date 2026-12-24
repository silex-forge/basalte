//! Programme confié du scénario `boot-entry-give` (0.37.0), absent du
//! manifeste : `entry-giver` le lance depuis la fenêtre de son entrée de
//! l'image et la lui confie.
//!
//! - `child` : il n'a que cette poignée ; il relance le même programme
//!   depuis elle, en ne donnant au petit-enfant que `READ` et `MAP`.
//! - `grandchild` : il lit le programme et ne peut ni l'exécuter depuis sa
//!   poignée, ni la confier.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::spawn::{Command, Grant, Loader, Mounts, Shared};
use basalte_sys::start::launch_block;
use basalte_sys::{
    ACCESS_EXECUTE, ACCESS_READ, CAUSE_EXITED, Error, INIT_SELF, PROCESS_DEAD, Rights, clock_now,
    cycle_counter, debug_write, handle_duplicate, handle_info, memory_map, notification_create,
    process_exit, process_status, wait,
};

#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: entry-tool";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
const TOOL_VA: u64 = 1 << 40;
const SCRATCH_VA: u64 = 2 << 40;
const TRY_VA: u64 = 4 << 40;
const GRANDCHILD_QUOTA: u64 = 256;
const SECOND: u64 = 1_000_000_000;
const CHILD_DONE: u64 = 71;
const GRANDCHILD_DONE: u64 = 72;

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"entry-tool: FAILED (", why, b")\n"]);
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"clock"))
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: ce processus est lancé par `basalte_sys::spawn`, qui projette
    // le bloc de lancement ; `word` est son mot de départ.
    let launch = unsafe { launch_block(word) }.unwrap_or_else(|_| fail(b"launch block"));
    let tool = u64::from(launch.handle("tool").unwrap_or_else(|| fail(b"no tool")));
    for other in (2..256).filter(|h| *h != tool) {
        check(
            handle_info(other, 0) == Err(Error::InvalidHandle),
            b"another handle",
        );
    }
    let pages = handle_info(tool, 0).map_or(0, |i| i.bytes / PAGE);
    check(
        memory_map(ME, tool, TOOL_VA, 0, pages, ACCESS_READ).is_ok(),
        b"tool map",
    );
    // SAFETY: `pages` pages projetées en lecture à `TOOL_VA`, gardées
    // jusqu'à la fin du processus.
    let program =
        unsafe { core::slice::from_raw_parts(TOOL_VA as *const u8, (pages * PAGE) as usize) };
    check(program.starts_with(b"\x7FELF"), b"not the program");
    match launch.args().nth(1) {
        Some("child") => child(tool, program),
        Some("grandchild") => grandchild(tool),
        _ => fail(b"mode"),
    }
}

fn child(tool: u64, program: &[u8]) -> ! {
    let notif = notification_create().unwrap_or_else(|_| fail(b"notification"));
    // SAFETY: `SCRATCH_VA` (2 Tio) n'est projetée par rien d'autre dans ce
    // processus ; un seul fil, un seul chargeur.
    let mut loader = unsafe { Loader::new(SCRATCH_VA) };
    let seed = cycle_counter();
    let grandchild = loader
        .spawn_from(
            &Command {
                image: program,
                quota: GRANDCHILD_QUOTA,
                band: 1,
                end_notification: notif,
                end_bits: 1,
                grants: &[Grant {
                    name: "tool",
                    handle: tool,
                    rights: u64::from((Rights::READ | Rights::MAP).bits()),
                }],
                args: &["entry-tool", "grandchild"],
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
    let deadline = now() + 5 * SECOND;
    loop {
        let s = process_status(grandchild.process).unwrap_or_else(|_| fail(b"status"));
        if s.state & 0xFF == PROCESS_DEAD {
            check(
                s.state >> 8 & 0xFF == CAUSE_EXITED && s.code == GRANDCHILD_DONE,
                b"grandchild failed",
            );
            process_exit(CHILD_DONE)
        }
        check(now() < deadline, b"grandchild did not end");
        let _ = wait(notif, now() + SECOND / 100);
    }
}

fn grandchild(tool: u64) -> ! {
    check(
        memory_map(ME, tool, TRY_VA, 0, 1, ACCESS_READ | ACCESS_EXECUTE)
            == Err(Error::AccessDenied),
        b"mapped executable without EXECUTE",
    );
    let read = u64::from((Rights::READ | Rights::MAP).bits());
    check(
        handle_duplicate(tool, read, 0, 0) == Err(Error::AccessDenied),
        b"duplicated without DUPLICATE",
    );
    say(&[b"entry-tool: given on with READ and MAP only, neither run nor given again\n"]);
    process_exit(GRANDCHILD_DONE)
}
