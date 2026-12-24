//! Sonde du scénario `device-window` (0.37.0, OB-2 et OB-4 d'Opale) : une
//! mémoire de périphérique de 256 Mio, au-dessus de 4 Gio (`ivshmem-plain`
//! de QEMU, BAR 2 de 64 bits), comme la fenêtre partagée d'une carte
//! graphique.
//!
//! 1. Toute la fenêtre se dérive de la racine en un appel, en écriture
//!    combinée ; ses 32 dernières pages se redérivent, gardent ce mode, se
//!    projettent, et ce qu'elles écrivent se relit par la fenêtre.
//! 2. Rien ne se dérive au-delà.
//! 3. Écritures sans cache et combinées chronométrées, dites, jamais
//!    jugées : KVM ne suit la PAT de l'invité que si l'hôte le demande
//!    (`honor-guest-pat=on`) ou si le processeur l'impose.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_acpi::PhysicalMemory;
use basalte_acpi::enumerate::CopyView;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_DEFAULT, CACHE_WRITE_COMBINING, INFO_CACHE_MASK,
    INFO_CACHE_SHIFT, INFO_CACHE_UNCACHED, INFO_CACHE_WRITE_COMBINING, INIT_SELF, Rights,
    clock_now, debug_write, handle_close, handle_info, memory_derive, memory_map, memory_unmap,
    process_exit,
};

#[used]
static TEST_BUILD: [u8; 33] = *b"BASALTE-TEST-BUILD: device-window";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
/// Capacités du manifeste `device-window.silex`, dans l'ordre.
const TABLES: u64 = 2;
const DEVICE_ROOT: u64 = 3;
const TABLES_VA: u64 = 1 << 40;
const CONFIG_VA: u64 = 2 << 40;
const PIECE_VA: u64 = 3 << 40;
const WINDOW_VA: u64 = 4 << 40;
const TIMED_VA: u64 = 5 << 40;
/// `ivshmem` : fabricant 0x1AF4, périphérique 0x1110.
const IVSHMEM: u32 = 0x1110_1AF4;
/// Fenêtre du scénario (`xtask`) : 256 Mio.
const WINDOW_PAGES: u64 = 65536;
const PIECE_PAGES: u64 = 32;
const ROUNDS: u32 = 8;

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"device-window: FAILED (", why, b")\n"]);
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

fn map(h: u64, va: u64, offset: u64, pages: u64) {
    check(
        memory_map(ME, h, va, offset, pages, ACCESS_READ | ACCESS_WRITE).is_ok(),
        b"map",
    );
}

/// Base de l'espace de configuration du segment 0 (`MCFG`).
fn ecam() -> u64 {
    let bytes = handle_info(TABLES, 0).map_or(0, |i| i.bytes);
    check(
        memory_map(ME, TABLES, TABLES_VA, 0, bytes / PAGE, ACCESS_READ).is_ok(),
        b"ACPI copy",
    );
    // SAFETY: `bytes` octets projetés en lecture à `TABLES_VA`, gardés
    // jusqu'à la fin du processus ; la copie est scellée.
    let copy = unsafe { core::slice::from_raw_parts(TABLES_VA as *const u8, bytes as usize) };
    let mut view = CopyView::parse(copy).unwrap_or_else(|_| fail(b"ACPI copy"));
    let mcfg = view.find(b"MCFG").unwrap_or_else(|| fail(b"no MCFG"));
    let mut base = [0u8; 8];
    check(
        mcfg.len >= 44 + 16 && view.read(mcfg.addr + 44, &mut base),
        b"MCFG without a window",
    );
    u64::from_le_bytes(base)
}

/// Adresse de la BAR 2 d'`ivshmem`, cherché sur le bus 0 ; le décodage de
/// sa mémoire est ouvert.
fn window_address(ecam: u64, rights: u64) -> u64 {
    for slot in 0..32u64 {
        let first = (ecam >> 12) + (slot << 3);
        let h = memory_derive(DEVICE_ROOT, first, 1, rights, CACHE_DEFAULT)
            .unwrap_or_else(|_| fail(b"configuration page"));
        map(h, CONFIG_VA, 0, 1);
        let config = CONFIG_VA as *mut u32;
        // SAFETY: page de configuration projetée en lecture et écriture à
        // l'instant ; mots de 32 bits alignés sous 4 096 octets, écriture du
        // seul registre de commande (décodage de la mémoire).
        let found = unsafe {
            (config.read_volatile() == IVSHMEM).then(|| {
                let command = config.add(1).read_volatile() & 0xFFFF;
                config.add(1).write_volatile(command | 2);
                (config.add(6).read_volatile(), config.add(7).read_volatile())
            })
        };
        if let Some((low, high)) = found {
            check(low >> 1 & 3 == 2, b"BAR 2 is not 64-bit");
            return u64::from(low & !0xF) | u64::from(high) << 32;
        }
        check(memory_unmap(ME, CONFIG_VA, 1) == Ok(1), b"unmap");
        let _ = handle_close(h);
    }
    fail(b"no ivshmem on bus 0")
}

fn cache_of(h: u64) -> u64 {
    let info = handle_info(h, 0).unwrap_or_else(|_| fail(b"handle_info"));
    info.word >> INFO_CACHE_SHIFT & INFO_CACHE_MASK
}

/// Meilleur temps, en ns, de l'écriture de [`PIECE_PAGES`] pages de `h`.
fn timed(h: u64) -> u64 {
    map(h, TIMED_VA, 0, PIECE_PAGES);
    let mut best = u64::MAX;
    for round in 0..ROUNDS {
        let start = clock_now(0).unwrap_or(0);
        for i in 0..PIECE_PAGES * PAGE / 8 {
            // SAFETY: `PIECE_PAGES` pages projetées en écriture à
            // `TIMED_VA` à l'instant ; mot aligné.
            unsafe {
                (TIMED_VA as *mut u64)
                    .add(i as usize)
                    .write_volatile(i ^ u64::from(round))
            };
        }
        best = best.min(clock_now(0).unwrap_or(u64::MAX) - start);
    }
    check(
        memory_unmap(ME, TIMED_VA, PIECE_PAGES) == Ok(PIECE_PAGES),
        b"unmap",
    );
    best
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_: u64) -> ! {
    let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE).bits());
    let at = window_address(ecam(), rights);
    check(at >= 1 << 32, b"window below 4 GiB");

    // 1. Toute la fenêtre, puis son dernier morceau.
    let first = at / PAGE;
    let window = memory_derive(
        DEVICE_ROOT,
        first,
        WINDOW_PAGES,
        rights,
        CACHE_WRITE_COMBINING,
    )
    .unwrap_or_else(|_| fail(b"window"));
    check(
        handle_info(window, 0).map(|i| i.bytes) == Ok(WINDOW_PAGES * PAGE),
        b"window size",
    );
    let last = WINDOW_PAGES - PIECE_PAGES;
    let piece = memory_derive(window, last, PIECE_PAGES, rights, CACHE_DEFAULT)
        .unwrap_or_else(|_| fail(b"piece"));
    check(
        cache_of(window) == INFO_CACHE_WRITE_COMBINING
            && cache_of(piece) == INFO_CACHE_WRITE_COMBINING,
        b"cache mode not inherited",
    );
    map(piece, PIECE_VA, 0, PIECE_PAGES);
    map(window, WINDOW_VA, last, PIECE_PAGES);
    let words = (PIECE_PAGES * PAGE / 8) as usize;
    let pattern = |i: usize| (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ at;
    for i in 0..words {
        // SAFETY: `PIECE_PAGES` pages projetées en écriture à `PIECE_VA`.
        unsafe { (PIECE_VA as *mut u64).add(i).write_volatile(pattern(i)) };
    }
    for i in 0..words {
        // SAFETY: les mêmes pages, projetées en lecture à `WINDOW_VA`.
        let read = unsafe { (WINDOW_VA as *const u64).add(i).read_volatile() };
        check(read == pattern(i), b"a word differs through the window");
    }
    say(&[b"device-window: 256 MiB above 4 GiB derived at once, its last 32 pages written and read back\n"]);

    // 2. Rien au-delà.
    check(
        memory_derive(window, last, PIECE_PAGES + 1, rights, CACHE_DEFAULT).is_err()
            && memory_derive(window, WINDOW_PAGES, 1, rights, CACHE_DEFAULT).is_err(),
        b"derived past the window",
    );
    say(&[b"device-window: nothing derived past its end, cache mode inherited\n"]);

    // 3. Les deux modes, dits et non jugés.
    let plain = memory_derive(DEVICE_ROOT, first, PIECE_PAGES, rights, CACHE_DEFAULT)
        .unwrap_or_else(|_| fail(b"uncached"));
    check(cache_of(plain) == INFO_CACHE_UNCACHED, b"not uncached");
    let (uncached, combined) = (timed(plain), timed(piece));
    let (mut a, mut b) = ([0; 20], [0; 20]);
    say(&[
        b"device-window: 128 KiB written in ",
        decimal(uncached / 1000, &mut a),
        b" us uncached, ",
        decimal(combined / 1000, &mut b),
        b" us write-combining\n",
    ]);
    process_exit(0)
}
