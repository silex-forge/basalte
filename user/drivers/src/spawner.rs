//! Lanceur du scénario `spawn` (0.12.0) : un service sans autre capacité
//! que l'image de démarrage lance `spawned` trois fois avec
//! `basalte_sys::spawn`, sur son propre quota, et voit ce que voit un
//! parent : un enfant qui reçoit ses arguments, son environnement, son
//! dossier et une poignée nommée, dont l'identifiant vient du noyau ; un
//! enfant qui apprend sa propre faute (débordement de pile) ; un enfant
//! mort d'une faute, cause et adresse lues par le parent. Puis les refus
//! (poignée qu'il n'a pas, quota au-delà du sien) et le quota rendu.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_bootimg::Image;
use basalte_sys::spawn::{Child, Command, Grant, Loader, Mount, Mounts};
use basalte_sys::start::{Cap, start_block};
use basalte_sys::{
    ACCESS_READ, CAUSE_EXITED, CAUSE_FAULT, CAUSE_KILLED, INIT_SELF, MAX_MAP_PAGES, PROCESS_DEAD,
    Rights, clock_now, cycle_counter, debug_write, handle_close, handle_info, memory_map,
    notification_create, process_create, process_exit, process_fault, process_id, process_kill,
    process_quota, process_status, wait,
};

#[used]
static TEST_BUILD: [u8; 27] = *b"BASALTE-TEST-BUILD: spawner";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
const IMAGE_VA: u64 = 1 << 40;
const SCRATCH_VA: u64 = 2 << 40;
/// Bit de fin d'un enfant, bit de sa poignée nommée `note`.
const ENDED: u64 = 1;
const NOTED: u64 = 2;
/// Fin d'un enfant commencé puis défait (refus du lanceur).
const UNMADE: u64 = 4;
/// Quota d'un enfant : son image, sa pile de 64 pages, ses blocs, ses
/// tables, sa pile de secours.
const CHILD_QUOTA: u64 = 160;
/// Code de sortie de l'enfant qui a vu son débordement de pile.
const OVERFLOWED: u64 = 42;
const SECOND: u64 = 1_000_000_000;

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"spawner: FAILED (", why, b")\n"]);
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn hex(mut n: u64, digits: &mut [u8; 18]) -> &[u8] {
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b"0123456789abcdef"[(n & 15) as usize];
        n >>= 4;
        if n == 0 {
            break;
        }
    }
    at -= 2;
    digits[at..at + 2].copy_from_slice(b"0x");
    &digits[at..]
}

/// L'image de démarrage, projetée en lecture.
fn boot_image(word: u64) -> Image<'static> {
    // SAFETY: ce processus est un service lancé par `init` (manifeste
    // `spawn.silex`), `word` est son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block"));
    let boot = u64::from(
        block
            .handle(Cap::BootImage)
            .unwrap_or_else(|| fail(b"boot image")),
    );
    let pages = handle_info(boot, 0).map_or(0, |i| i.bytes / PAGE);
    let mut done = 0;
    while done < pages {
        let n = (pages - done).min(MAX_MAP_PAGES);
        check(
            memory_map(ME, boot, IMAGE_VA + done * PAGE, done, n, ACCESS_READ).is_ok(),
            b"boot image map",
        );
        done += n;
    }
    // SAFETY: `pages` pages projetées en lecture seule à l'instant, jamais
    // retirées : l'image vit autant que le processus.
    let bytes =
        unsafe { core::slice::from_raw_parts(IMAGE_VA as *const u8, (pages * PAGE) as usize) };
    Image::parse(bytes).unwrap_or_else(|_| fail(b"boot image parse"))
}

/// Attend la fin de l'enfant (bit `ENDED`), deux secondes au plus ; rend
/// tous les bits reçus.
fn wait_end(notif: u64) -> u64 {
    let deadline = clock_now(0).unwrap_or(0) + 2 * SECOND;
    let mut bits = 0;
    while bits & ENDED == 0 {
        match wait(notif, deadline) {
            Ok(b) => bits |= b,
            Err(_) => fail(b"child end not reported"),
        }
    }
    bits
}

/// Le journal du service et s'il le tient avec `DUPLICATE` (`log+give`
/// au manifeste, A22 : `init` le donne alors avec ce droit).
fn own_log(word: u64) -> (u64, bool) {
    // SAFETY: comme dans `boot_image`.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block"));
    let log = u64::from(block.handle(Cap::Log).unwrap_or_else(|| fail(b"no log")));
    let rights = handle_info(log, 0).map_or(0, |i| i.word >> 8 & 0xFFFF);
    (log, rights & u64::from(Rights::DUPLICATE.bits()) != 0)
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    let (log, gives) = own_log(word);
    let image = boot_image(word);
    let spawned = image.find("spawned").unwrap_or_else(|| fail(b"no spawned"));
    let program = image.bytes(&spawned);
    let notif = notification_create().unwrap_or_else(|_| fail(b"notification"));
    // SAFETY: `SCRATCH_VA` (2 Tio) n'est projetée par rien d'autre dans ce
    // processus (l'image est à 1 Tio, 1 Gio au plus) ; un seul fil, un seul
    // chargeur.
    let mut loader = unsafe { Loader::new(SCRATCH_VA) };
    check(gives, b"log without DUPLICATE despite log+give");
    let before = process_status(ME).unwrap_or_else(|_| fail(b"own status"));
    // La réserve d'un enfant créé, jamais démarré, se lit au compte de son
    // créateur (0.37.0), et lui revient (vérifié à la fin).
    let quota = || process_quota(ME).unwrap_or_else(|_| fail(b"own quota"));
    let at_start = quota();
    check(
        at_start.reserved == 0 && (at_start.used, at_start.limit) == (before.used, before.limit),
        b"quota page differs from the account page",
    );
    let idle = process_create(64, 1, 0, 0).unwrap_or_else(|_| fail(b"idle child"));
    check(quota().reserved == 64, b"reserve of a child not reported");
    check(
        quota().free() + 64 + quota().used == at_start.limit,
        b"free pages",
    );
    let _ = handle_close(idle);
    let mut random = cycle_counter();
    let mut command = |args, grants| {
        random = random.rotate_left(17) ^ 0x9E37_79B9_7F4A_7C15;
        command(
            program,
            notif,
            [random, random.rotate_left(32)],
            args,
            grants,
        )
    };

    // 1. Arguments, environnement, dossier, poignée nommée, identifiant.
    let note = [Grant {
        name: "note",
        handle: notif,
        rights: u64::from(Rights::SEND.bits()),
    }];
    let child = loader
        .spawn(&command(&["spawned", "args", "un", "deux trois"], &note))
        .unwrap_or_else(|why| fail(why));
    let bits = wait_end(notif);
    let s = process_status(child.process).unwrap_or_else(|_| fail(b"status"));
    let id = process_id(child.process).unwrap_or_else(|_| fail(b"id"));
    check(s.state & 0xFF == PROCESS_DEAD, b"child not dead");
    check(s.state >> 8 & 0xFF == CAUSE_EXITED, b"child did not exit");
    check(
        id > 1 && s.code == id,
        b"child id differs from the kernel's",
    );
    check(bits & NOTED != 0, b"named handle not used");
    close(child);
    say(&[b"spawner: child got its arguments, environment, directory and named handle; its id came from the kernel\n"]);

    // 2. Débordement de pile vu par l'enfant lui-même.
    let child = loader
        .spawn(&command(&["spawned", "overflow"], &[]))
        .unwrap_or_else(|why| fail(why));
    wait_end(notif);
    let s = process_status(child.process).unwrap_or_else(|_| fail(b"status"));
    check(
        s.state >> 8 & 0xFF == CAUSE_EXITED && s.code == OVERFLOWED,
        b"overflow not reported by the child",
    );
    close(child);

    // 3. Faute de l'enfant vue par le parent.
    let child = loader
        .spawn(&command(&["spawned", "fault"], &[]))
        .unwrap_or_else(|why| fail(why));
    wait_end(notif);
    let s = process_status(child.process).unwrap_or_else(|_| fail(b"status"));
    let f = process_fault(child.process).unwrap_or_else(|_| fail(b"fault page"));
    check(s.state >> 8 & 0xFF == CAUSE_FAULT, b"cause is not FAULT");
    check(s.state >> 16 & 0xFF == 14, b"not a page fault");
    check(f.address == 0x10, b"fault address");
    check(
        f.rip >= child.base && f.rip < child.base + (1 << 30),
        b"fault rip",
    );
    let mut digits = [0; 18];
    say(&[
        b"spawner: child fault seen by its parent (page fault at ",
        hex(f.address, &mut digits),
        b", instruction in its image)\n",
    ]);
    close(child);

    // 4. Refus : une poignée que le lanceur n'a pas, un quota au-delà du
    // sien. Rien ne reste de l'enfant commencé.
    let stolen = [Grant {
        name: "stolen",
        handle: 999,
        rights: u64::from(Rights::READ.bits()),
    }];
    // L'enfant commencé puis défait signale sa fin quand son démontage
    // finit, à un moment quelconque (sur plusieurs cœurs, 0.16.0, pendant
    // l'étape suivante) : sur un autre bit que celui qu'elle attend.
    let mut refused = command(&["spawned", "args"], &stolen);
    refused.end_bits = UNMADE;
    check(
        loader.spawn(&refused) == Err(b"grant".as_slice()),
        b"a handle it does not hold was given",
    );
    let mut big = command(&["spawned", "args"], &[]);
    big.quota = before.limit + 1;
    check(
        loader.spawn(&big) == Err(b"process".as_slice()),
        b"a quota beyond its own was given",
    );
    say(&[b"spawner: a handle it does not hold and a quota beyond its own refused\n"]);

    // 5. Journal transmis (`log+give`, A22) et espace de noms (A4) :
    // l'enfant écrit une ligne au journal de son parent et relit son
    // espace de noms, héritable.
    let grants = [Grant {
        name: "log",
        handle: log,
        rights: u64::from(Rights::WRITE.bits()),
    }];
    let mounts = [
        Mount {
            prefix: "/data",
            handle: notif,
            rights: u64::from((Rights::SEND | Rights::DUPLICATE).bits()),
        },
        Mount {
            prefix: "/",
            handle: log,
            rights: u64::from(Rights::WRITE.bits()),
        },
    ];
    let child = loader
        .spawn_in(
            &command(&["spawned", "log"], &grants),
            &Mounts {
                inherit: true,
                entries: &mounts,
            },
        )
        .unwrap_or_else(|why| fail(why));
    wait_end(notif);
    let s = process_status(child.process).unwrap_or_else(|_| fail(b"status"));
    check(
        s.state >> 8 & 0xFF == CAUSE_EXITED && s.code == 0,
        b"log child failed",
    );
    close(child);
    say(&[b"spawner: its log given to a child (log+give), namespace passed\n"]);

    // 6. Un enfant tué pendant que le noyau écrit sa ligne, verrou rendu
    // (0.36.0, constat B5) : sur plusieurs cœurs, l'arrêt tombe au milieu de
    // la ligne. L'enfant ne reprend jamais.
    let grants = [
        Grant {
            name: "log",
            handle: log,
            rights: u64::from(Rights::WRITE.bits()),
        },
        note[0],
    ];
    for _ in 0..4 {
        let child = loader
            .spawn(&command(&["spawned", "talk"], &grants))
            .unwrap_or_else(|why| fail(why));
        let deadline = clock_now(0).unwrap_or(0) + 2 * SECOND;
        check(
            wait(notif, deadline) == Ok(NOTED),
            b"no note from the talker",
        );
        check(process_kill(child.process).is_ok(), b"kill");
        wait_end(notif);
        let s = process_status(child.process).unwrap_or_else(|_| fail(b"status"));
        check(s.state >> 8 & 0xFF == CAUSE_KILLED, b"talker not killed");
        close(child);
    }
    say(&[b"spawner: children killed while their line was written\n"]);

    // 7. Le quota des enfants revient au lanceur (démontage par pas).
    let deadline = clock_now(0).unwrap_or(0) + 2 * SECOND;
    loop {
        let now = process_status(ME).unwrap_or_else(|_| fail(b"own status"));
        if now.used == before.used && quota() == at_start {
            break;
        }
        if clock_now(0).unwrap_or(u64::MAX) > deadline {
            fail(b"quota not back");
        }
        let _ = wait(notif, clock_now(0).unwrap_or(0) + SECOND / 100);
    }
    say(&[b"spawner: quota back after its children\n"]);
    process_exit(0)
}

fn close(child: Child) {
    let _ = handle_close(child.process);
}

/// Ce que le scénario demande à chaque lancement : `spawned`, son quota,
/// la notification de fin, l'environnement et le dossier de l'essai.
fn command<'a>(
    program: &'a [u8],
    notif: u64,
    random: [u64; 2],
    args: &'a [&'a str],
    grants: &'a [Grant<'a>],
) -> Command<'a> {
    Command {
        image: program,
        quota: CHILD_QUOTA,
        band: 1,
        end_notification: notif,
        end_bits: ENDED,
        grants,
        args,
        env: &[("SILEX", "1"), ("LANG", "fr")],
        cwd: "/data",
        random,
    }
}
