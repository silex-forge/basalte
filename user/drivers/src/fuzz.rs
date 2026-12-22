//! Fuzz de l'ABI (scénario `abi-fuzz`, 0.28.0) : ce service lance tour à
//! tour des enfants `abi-fuzz-child` qui appellent le noyau au hasard,
//! avec des arguments hostiles, sur quatre fils chacun. Un enfant qui
//! finit, faute ou reste bloqué est normal (il est tué au bout d'un
//! délai) ; ce qui ne l'est pas : une panique du noyau, un enfant qui ne
//! meurt pas quand on le tue, un quota qui ne revient pas.
//!
//! Nombre d'enfants et graine fixés à la construction :
//! `BASALTE_FUZZ_CHILDREN` (24 par défaut, la version courte de la
//! porte), `BASALTE_FUZZ_CALLS` (appels du fil principal, 4 000) et
//! `BASALTE_FUZZ_SEED` (hexadécimal ; sinon tirée au compteur de cycles et
//! écrite au journal pour rejouer).
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_bootimg::Image;
use basalte_sys::spawn::{Command, Loader};
use basalte_sys::start::{Cap, start_block};
use basalte_sys::{
    ACCESS_READ, CAUSE_EXITED, CAUSE_FAULT, CAUSE_KILLED, INIT_SELF, MAX_MAP_PAGES, PROCESS_DEAD,
    clock_now, cycle_counter, debug_write, handle_close, handle_info, memory_map,
    notification_create, process_exit, process_kill, process_status, wait,
};

#[used]
static TEST_BUILD: [u8; 28] = *b"BASALTE-TEST-BUILD: abi-fuzz";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
const IMAGE_VA: u64 = 1 << 40;
const SCRATCH_VA: u64 = 2 << 40;
const ENDED: u64 = 1;
/// Quota d'un enfant : image, piles de quatre fils, ce qu'il crée.
const CHILD_QUOTA: u64 = 512;
const MS: u64 = 1_000_000;
/// Délai avant de tuer un enfant encore en vie.
const PATIENCE: u64 = 300 * MS;

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"abi-fuzz: FAILED (", why, b")\n"]);
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

/// `n` en décimal (ou en hexadécimal si `radix` vaut 16) dans `out`.
fn digits(mut n: u64, radix: u64, out: &mut [u8; 20]) -> &[u8] {
    let mut at = out.len();
    loop {
        at -= 1;
        out[at] = b"0123456789abcdef"[(n % radix) as usize];
        n /= radix;
        if n == 0 {
            break;
        }
    }
    &out[at..]
}

fn parse(text: Option<&str>, radix: u32, default: u64) -> u64 {
    text.and_then(|t| u64::from_str_radix(t, radix).ok())
        .unwrap_or(default)
}

/// splitmix64 : la graine de l'enfant `i`.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn boot_image(word: u64) -> Image<'static> {
    // SAFETY: service lancé par `init` (manifeste `abi-fuzz.silex`).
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
    // SAFETY: projetées en lecture seule, jamais retirées.
    let bytes =
        unsafe { core::slice::from_raw_parts(IMAGE_VA as *const u8, (pages * PAGE) as usize) };
    Image::parse(bytes).unwrap_or_else(|_| fail(b"boot image parse"))
}

/// Attend la fin (bit `ENDED`) jusqu'à `deadline` ; vrai si elle est venue.
fn ended(notif: u64, deadline: u64) -> bool {
    loop {
        match wait(notif, deadline) {
            Ok(bits) if bits & ENDED != 0 => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    let children = parse(option_env!("BASALTE_FUZZ_CHILDREN"), 10, 24);
    let calls = parse(option_env!("BASALTE_FUZZ_CALLS"), 10, 4000);
    let seed = parse(option_env!("BASALTE_FUZZ_SEED"), 16, cycle_counter());
    let mut d = [0; 20];
    say(&[b"abi-fuzz: seed ", digits(seed, 16, &mut d), b"\n"]);
    let image = boot_image(word);
    let entry = image
        .find("abi-fuzz-child")
        .unwrap_or_else(|| fail(b"no child"));
    let program = image.bytes(&entry);
    let notif = notification_create().unwrap_or_else(|_| fail(b"notification"));
    // SAFETY: `SCRATCH_VA` n'est projetée par rien d'autre ; un seul fil.
    let mut loader = unsafe { Loader::new(SCRATCH_VA) };
    let before = process_status(ME).unwrap_or_else(|_| fail(b"own status"));
    let (mut exited, mut faulted, mut killed) = (0u64, 0u64, 0u64);
    let mut calls_text = [0; 20];
    let calls_text = core::str::from_utf8(digits(calls, 10, &mut calls_text)).unwrap_or("0");
    for i in 0..children {
        let child_seed = mix(seed ^ i);
        let mut hex = [0; 20];
        let hex = core::str::from_utf8(digits(child_seed, 16, &mut hex)).unwrap_or("1");
        let command = Command {
            image: program,
            quota: CHILD_QUOTA,
            band: 1,
            end_notification: notif,
            end_bits: ENDED,
            grants: &[],
            args: &["abi-fuzz-child", hex, calls_text],
            env: &[],
            cwd: "/",
            random: [mix(child_seed), mix(child_seed ^ 1)],
        };
        let child = loader.spawn(&command).unwrap_or_else(|why| fail(why));
        let now = clock_now(0).unwrap_or(0);
        if !ended(notif, now + PATIENCE) {
            check(process_kill(child.process).is_ok(), b"kill");
            check(
                ended(notif, clock_now(0).unwrap_or(0) + 2000 * MS),
                b"a killed child never ended",
            );
        }
        let s = process_status(child.process).unwrap_or_else(|_| fail(b"status"));
        check(s.state & 0xFF == PROCESS_DEAD, b"child not dead");
        match s.state >> 8 & 0xFF {
            CAUSE_EXITED => exited += 1,
            CAUSE_FAULT => faulted += 1,
            CAUSE_KILLED => killed += 1,
            _ => fail(b"unknown cause"),
        }
        check(handle_close(child.process).is_ok(), b"close");
    }
    // Tout ce que les enfants ont pris revient (démontage par pas).
    let deadline = clock_now(0).unwrap_or(0) + 5000 * MS;
    loop {
        let now = process_status(ME).unwrap_or_else(|_| fail(b"own status"));
        if now.used == before.used {
            break;
        }
        check(
            clock_now(0).unwrap_or(u64::MAX) < deadline,
            b"quota not back",
        );
        let _ = wait(notif, clock_now(0).unwrap_or(0) + 10 * MS);
    }
    let (mut a, mut b, mut c, mut e) = ([0; 20], [0; 20], [0; 20], [0; 20]);
    say(&[
        b"abi-fuzz: ",
        digits(children, 10, &mut a),
        b" children of 4 threads each (",
        digits(exited, 10, &mut b),
        b" exited, ",
        digits(faulted, 10, &mut c),
        b" faulted, ",
        digits(killed, 10, &mut e),
        b" killed), kernel intact, quota back\n",
    ]);
    process_exit(0)
}
