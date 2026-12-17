//! Sonde du scénario `shared-image` (0.17.0, demande A1 de Pyrite) : un
//! service qui déclare `boot-image+give` projette une entrée de données
//! de l'image de démarrage (A25) sans la copier, et lance des enfants dont
//! le texte est projeté depuis l'image (`Loader::spawn_from`).
//!
//! 1. Il tient l'image avec `READ`, `MAP`, `EXECUTE`, `DUPLICATE` et
//!    `TRANSFER`, jamais `WRITE`, et aucune dérivée ne gagne `WRITE`.
//! 2. Mesure : l'entrée `big` (64 Mio) copiée dans une `Memory` à lui
//!    (ce que fait un lanceur qui lit le fichier), puis projetée depuis
//!    l'image et touchée page à page ; seules des tables sont débitées.
//! 3. Deux enfants lisent en même temps les mêmes 64 Mio par la fenêtre
//!    qu'il leur donne et trouvent les octets du générateur.
//! 4. Une écriture dans la fenêtre, puis dans le texte projeté d'un
//!    enfant, fautent (page présente, écriture, mode utilisateur).
//! 5. Un enfant projeté coûte moins de pages qu'un enfant copié ; le
//!    quota des enfants revient.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

#[path = "fixture.rs"]
mod fixture;

use basalte_bootimg::{Entry, Image};
use basalte_sys::spawn::{Child, Command, Grant, Loader, Mounts, Shared, map_pieces, unmap_all};
use basalte_sys::start::{Cap, start_block};
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CAUSE_EXITED, CAUSE_FAULT, Error, INIT_SELF, Rights, clock_now,
    cycle_counter, debug_write, handle_close, handle_info, memory_create, memory_derive,
    memory_map, notification_create, process_exit, process_fault, process_status, wait,
};

#[used]
static TEST_BUILD: [u8; 26] = *b"BASALTE-TEST-BUILD: sharer";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
const IMAGE_VA: u64 = 1 << 40;
const SCRATCH_VA: u64 = 2 << 40;
const COPY_VA: u64 = 4 << 40;
const VIEW_VA: u64 = 5 << 40;
/// Fenêtre `big` chez l'enfant (`shared.rs`).
const CHILD_VIEW_VA: u64 = 4 << 40;
const ENDED: u64 = 1;
/// Quota d'un enfant : son image copiée ou ses données, sa pile de 64
/// pages, ses blocs, les tables de 64 Mio projetés.
const CHILD_QUOTA: u64 = 256;
const SECOND: u64 = 1_000_000_000;
/// Code d'erreur d'une écriture en mode utilisateur sur une page présente
/// (P, W/R, U/S).
const WRITE_ON_PRESENT: u64 = 7;

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"sharer: FAILED (", why, b")\n"]);
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn decimal(mut n: u64, digits: &mut [u8; 20]) -> &[u8] {
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return &digits[at..];
        }
    }
}

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"clock"))
}

fn used() -> u64 {
    process_status(ME).map_or_else(|_| fail(b"own status"), |s| s.used)
}

/// L'image de démarrage (poignée, droits tenus), projetée en lecture.
fn boot_image(word: u64) -> (u64, u64, Image<'static>) {
    // SAFETY: ce processus est un service lancé par `init` (manifeste
    // `shared-image.silex`), `word` est son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block"));
    let boot = u64::from(
        block
            .handle(Cap::BootImage)
            .unwrap_or_else(|| fail(b"boot image")),
    );
    let info = handle_info(boot, 0).unwrap_or_else(|_| fail(b"boot image info"));
    let pages = info.bytes / PAGE;
    check(
        map_pieces(ME, boot, IMAGE_VA, 0, pages, ACCESS_READ),
        b"boot image map",
    );
    // SAFETY: `pages` pages projetées en lecture seule à l'instant, jamais
    // retirées : l'image vit autant que le processus.
    let bytes =
        unsafe { core::slice::from_raw_parts(IMAGE_VA as *const u8, (pages * PAGE) as usize) };
    let image = Image::parse(bytes).unwrap_or_else(|_| fail(b"boot image parse"));
    (boot, info.word >> 8 & 0xFFFF, image)
}

/// Attend la mort de `child` (sa fin signalée peut en précéder une autre).
fn dead(notif: u64, child: &Child) -> basalte_sys::Status {
    let deadline = now() + 10 * SECOND;
    loop {
        let s = process_status(child.process).unwrap_or_else(|_| fail(b"status"));
        if s.state & 0xFF == basalte_sys::PROCESS_DEAD {
            return s;
        }
        check(now() < deadline, b"child did not end");
        let _ = wait(notif, now() + SECOND / 100);
    }
}

/// Page de l'image où commence `entry` (alignée par le format).
fn first_page(entry: &Entry<'_>) -> u64 {
    check(entry.offset.is_multiple_of(PAGE), b"entry not page aligned");
    entry.offset / PAGE
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    let (boot, rights, image) = boot_image(word);
    let read_map = u64::from((Rights::READ | Rights::MAP).bits());
    let all = Rights::READ | Rights::MAP | Rights::EXECUTE | Rights::DUPLICATE | Rights::TRANSFER;
    check(rights == u64::from(all.bits()), b"boot-image+give rights");
    let big = image.find("big").unwrap_or_else(|| fail(b"no big entry"));
    check(big.len == fixture::BYTES, b"big entry size");
    let (first, pages) = (first_page(&big), big.len / PAGE);
    let with_write = read_map | u64::from(Rights::WRITE.bits());
    check(
        memory_derive(boot, first, pages, with_write, 0) == Err(Error::AccessDenied),
        b"WRITE derived from the boot image",
    );
    say(&[b"sharer: boot-image+give gives READ, MAP, EXECUTE, DUPLICATE, TRANSFER; WRITE never derived\n"]);

    // 2. Après : projeter le fichier depuis l'image et toucher chaque
    // page ; seules des tables sont débitées.
    let before = used();
    let t1 = now();
    let window = memory_derive(
        boot,
        first,
        pages,
        read_map | u64::from(Rights::DUPLICATE.bits()),
        0,
    )
    .unwrap_or_else(|_| fail(b"window"));
    check(
        map_pieces(ME, window, VIEW_VA, 0, pages, ACCESS_READ),
        b"window map",
    );
    let mut touched = 0u64;
    for p in 0..pages {
        // SAFETY: `pages` pages projetées en lecture à `VIEW_VA` à
        // l'instant ; lecture alignée.
        touched ^= unsafe { core::ptr::read_volatile((VIEW_VA + p * PAGE) as *const u64) };
    }
    let projected = now() - t1;
    let tables = used() - before;
    check(tables < pages / 64, b"pages of the image debited");
    // Avant : copier le fichier dans une `Memory` à soi (ce que fait un
    // lanceur qui le lit), après la projection : la mémoire de la copie,
    // rendue au quota par pas (A20), ne trouble pas le compte des tables.
    let bytes = image.bytes(&big);
    let t0 = now();
    let copy = memory_create(pages).unwrap_or_else(|_| fail(b"copy memory"));
    check(
        memory_map(ME, copy, COPY_VA, 0, pages, ACCESS_READ | ACCESS_WRITE).is_ok(),
        b"copy map",
    );
    // SAFETY: `pages` pages neuves projetées en lecture et écriture à
    // l'instant, à ce seul fil, retirées juste après.
    let into =
        unsafe { core::slice::from_raw_parts_mut(COPY_VA as *mut u8, (pages * PAGE) as usize) };
    into.copy_from_slice(bytes);
    let copied = now() - t0;
    check(unmap_all(COPY_VA, pages), b"copy unmap");
    let _ = handle_close(copy);

    let expected = (0..fixture::BYTES / 8).fold(0, |x, j| x ^ fixture::word(j));
    let first_words = (0..pages).fold(0, |x, p| x ^ fixture::word(p * PAGE / 8));
    check(
        touched == first_words,
        b"projected pages differ from the generator",
    );
    check(projected < copied, b"projection not faster than the copy");
    let (mut a, mut b, mut c) = ([0; 20], [0; 20], [0; 20]);
    say(&[
        b"sharer: 64 MiB copied in ",
        decimal(copied / 1000, &mut a),
        b" us, projected and touched in ",
        decimal(projected / 1000, &mut b),
        b" us (",
        decimal(tables, &mut c),
        b" pages of tables)\n",
    ]);
    say(&[b"sharer: 64 MiB projected without copy, faster than the copy\n"]);

    // 3. Deux lecteurs en même temps, par la même fenêtre.
    let program = image.find("shared").unwrap_or_else(|| fail(b"no shared"));
    let shared = Shared {
        memory: boot,
        first_page: first_page(&program),
    };
    let program = image.bytes(&program);
    let notif = notification_create().unwrap_or_else(|_| fail(b"notification"));
    // SAFETY: `SCRATCH_VA` (2 Tio) n'est projetée par rien d'autre dans ce
    // processus ; un seul fil, un seul chargeur.
    let mut loader = unsafe { Loader::new(SCRATCH_VA) };
    let quota_before = used();
    let mut random = cycle_counter();
    let mut next = || {
        random = random.rotate_left(17) ^ 0x9E37_79B9_7F4A_7C15;
        [random, random.rotate_left(32)]
    };
    let give = [Grant {
        name: "big",
        handle: window,
        rights: read_map,
    }];
    let readers = [
        launch(
            &mut loader,
            &command(program, notif, next(), &["shared", "read"], &give),
            Some(shared),
        ),
        launch(
            &mut loader,
            &command(program, notif, next(), &["shared", "read"], &give),
            Some(shared),
        ),
    ];
    for r in &readers {
        let s = dead(notif, r);
        check(s.state >> 8 & 0xFF == CAUSE_EXITED, b"reader did not exit");
        check(s.code == expected, b"reader read other bytes");
        let _ = handle_close(r.process);
    }
    say(&[b"sharer: two children read the same 64 MiB through one window, as generated\n"]);

    // 4. Écritures : dans la fenêtre, puis dans un texte projeté.
    for (mode, what) in [
        ("write", b"window".as_slice()),
        ("text", b"text".as_slice()),
    ] {
        let args = ["shared", mode];
        let child = launch(
            &mut loader,
            &command(program, notif, next(), &args, &give),
            Some(shared),
        );
        let s = dead(notif, &child);
        let f = process_fault(child.process).unwrap_or_else(|_| fail(b"fault page"));
        check(s.state >> 8 & 0xFF == CAUSE_FAULT, b"cause is not FAULT");
        check(s.state >> 16 & 0xFF == 14, b"not a page fault");
        check(
            f.state >> 24 & 0xFF == WRITE_ON_PRESENT,
            b"not a write on a present page",
        );
        let at = if mode == "write" {
            f.address == CHILD_VIEW_VA + 8
        } else {
            f.address >= child.base && f.address < child.base + (1 << 30)
        };
        check(at, b"fault address");
        say(&[
            b"sharer: a write to the shared ",
            what,
            b" faults (present page, write, user)\n",
        ]);
        let _ = handle_close(child.process);
    }

    // 5. Un enfant projeté coûte moins qu'un enfant copié.
    let copied_child = launch(
        &mut loader,
        &command(program, notif, next(), &["shared", "used"], &[]),
        None,
    );
    let projected_child = launch(
        &mut loader,
        &command(program, notif, next(), &["shared", "used"], &[]),
        Some(shared),
    );
    let (sc, sp) = (dead(notif, &copied_child), dead(notif, &projected_child));
    check(sp.code < sc.code, b"projected child not cheaper");
    let (mut a, mut b) = ([0; 20], [0; 20]);
    say(&[
        b"sharer: a child debits ",
        decimal(sp.code, &mut a),
        b" pages with its image projected, ",
        decimal(sc.code, &mut b),
        b" copied\n",
    ]);
    let _ = handle_close(copied_child.process);
    let _ = handle_close(projected_child.process);
    let _ = handle_close(window);

    let deadline = now() + 10 * SECOND;
    while used() > quota_before {
        check(now() < deadline, b"quota not back");
        let _ = wait(notif, now() + SECOND / 100);
    }
    say(&[b"sharer: quota back after its children\n"]);
    process_exit(0)
}

/// Lance `cmd`, depuis le fichier projeté `shared` s'il est donné.
fn launch(loader: &mut Loader, cmd: &Command<'_>, shared: Option<Shared>) -> Child {
    match shared {
        Some(shared) => loader.spawn_from(cmd, &Mounts::NONE, shared),
        None => loader.spawn(cmd),
    }
    .unwrap_or_else(|why| fail(why))
}

/// Ce que le scénario demande à chaque lancement de `shared`.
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
        env: &[],
        cwd: "/",
        random,
    }
}
