//! Service d'état de l'archive. Le manifeste ne lui confie que l'écran.
//! Après avoir vérifié l'horloge et les notifications, il dessine une
//! ligne puis attend sans échéance. Toute erreur est signalée à `init`
//! par un code de sortie non nul (rôle `check`).
//!
//! Fonctionnalité `exit-after-checks` (scénario `dist-checks`, jamais dans
//! l'archive : le programme porte alors la marque de test) : fin en code 0
//! juste après les vérifications, sans l'attente finale. Le noyau ne doit
//! pas avoir annoncé le repos pendant l'attente bornée des vérifications,
//! où une échéance est inscrite.
#![no_std]
#![no_main]

/// Marque d'un programme de test (`xtask`, `TEST_BUILD_MARKER`) : cette
/// variante n'entre jamais dans l'archive.
#[cfg(feature = "exit-after-checks")]
#[used]
static TEST_BUILD: [u8; 34] = *b"BASALTE-TEST-BUILD: status (exits)";

use basalte_manifest::StartWord;
use basalte_manifest::start::{START_BYTES, StartBlock, start_block_address};
use basalte_screen::{Geometry, Pixels, Style, draw_row, row_pixels};
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error, INIT_SELF, MAX_MAP_PAGES, clock_now, handle_close,
    handle_info, memory_map, memory_unmap, notification_create, notify, process_exit, wait,
};

/// Codes de sortie d'un échec, un par vérification.
const FAILED_CLOCK: u64 = 0xD157_0001;
const FAILED_CREATE: u64 = 0xD157_0002;
const FAILED_BITS: u64 = 0xD157_0003;
const FAILED_EMPTY: u64 = 0xD157_0004;
const FAILED_DEADLINE: u64 = 0xD157_0005;
const FAILED_FOREVER: u64 = 0xD157_0006;
const FAILED_BLOCK: u64 = 0xD157_0007;
const FAILED_SCREEN: u64 = 0xD157_0008;

/// Seule capacité du manifeste, juste après la poignée du processus.
const FRAMEBUFFER: u64 = 2;

/// Horloge monotone (`clock_now`, genre 0).
const MONOTONIC: u64 = 0;
/// Attente bornée de la vérification : 20 ms.
const DEADLINE_NS: u64 = 20_000_000;
/// Pas d'échéance (`wait`).
const NO_DEADLINE: u64 = u64::MAX;

/// Instant monotone, ou fin en `FAILED_CLOCK`.
fn now() -> u64 {
    clock_now(MONOTONIC).unwrap_or_else(|_| process_exit(FAILED_CLOCK))
}

/// Vérifications sans écriture : `Err(code)` à la première qui échoue ;
/// `Ok(notification)` à attendre ensuite.
fn checks() -> Result<u64, u64> {
    let start = now();
    if start == 0 || now() < start {
        return Err(FAILED_CLOCK);
    }
    let n = notification_create().map_err(|_| FAILED_CREATE)?;
    notify(n, 0b101).map_err(|_| FAILED_BITS)?;
    if wait(n, 0) != Ok(0b101) {
        return Err(FAILED_BITS);
    }
    if wait(n, 0) != Err(Error::WouldBlock) {
        return Err(FAILED_EMPTY);
    }
    let deadline = now() + DEADLINE_NS;
    if wait(n, deadline) != Err(Error::TimedOut) || now() < deadline {
        return Err(FAILED_DEADLINE);
    }
    Ok(n)
}

/// Ligne d'état dessinée sur la dernière rangée de l'écran quand les
/// vérifications ont réussi.
const STATUS: &[u8] = b"status: checks passed, system at rest";
/// Adresse où le service projette les pages de l'écran qu'il dessine.
const SCREEN_VA: u64 = 344 << 30;

/// Pages projetées de l'écran : seuls leurs points s'écrivent.
struct Rows {
    /// Premier point projeté, compté depuis le début du tampon.
    first: usize,
    /// Points projetés.
    len: usize,
}

impl Pixels for Rows {
    fn put(&mut self, index: usize, value: u32) {
        if let Some(at) = index.checked_sub(self.first)
            && at < self.len
        {
            // SAFETY: `at` est dans les pages projetées en lecture et
            // écriture à `SCREEN_VA` par `status_line`, alignées sur 4
            // octets ; mémoire de périphérique : écriture volatile.
            unsafe { (SCREEN_VA as *mut u32).add(at).write_volatile(value) };
        }
    }
}

/// Sans écran, les contrôles de l'horloge et des notifications restent
/// utiles. Sinon, seule la dernière rangée est projetée, puis retirée.
fn status_line(block: StartBlock) -> Result<(), u64> {
    let Some(g) = block.framebuffer else {
        return Ok(());
    };
    let geometry =
        Geometry::of(g.width, g.height, g.stride, g.format).map_err(|_| FAILED_SCREEN)?;
    let fb = FRAMEBUFFER;
    let info = handle_info(fb, 0).map_err(|_| FAILED_SCREEN)?;
    if !g.valid(info.bytes) {
        return Err(FAILED_SCREEN);
    }
    let row = geometry.rows() - 1;
    let (first, end) = row_pixels(&geometry, row);
    let first_page = (first * 4 / 4096) as u64;
    let pages = (end * 4).div_ceil(4096) as u64 - first_page;
    let mut done = 0;
    while done < pages {
        let n = (pages - done).min(MAX_MAP_PAGES);
        if memory_map(
            u64::from(INIT_SELF),
            fb,
            SCREEN_VA + done * 4096,
            first_page + done,
            n,
            ACCESS_READ | ACCESS_WRITE,
        )
        .is_err()
        {
            return Err(FAILED_SCREEN);
        }
        done += n;
    }
    let mut rows = Rows {
        first: first_page as usize * 1024,
        len: pages as usize * 1024,
    };
    draw_row(&geometry, row, STATUS, Style::Plain, &mut rows);
    let mut removed = 0;
    while removed < pages {
        let n = memory_unmap(
            u64::from(INIT_SELF),
            SCREEN_VA + removed * 4096,
            pages - removed,
        )
        .map_err(|_| FAILED_SCREEN)?;
        if n == 0 || n > pages - removed {
            return Err(FAILED_SCREEN);
        }
        removed += n;
    }
    handle_close(fb).map_err(|_| FAILED_SCREEN)
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    let messages = StartWord::decode(word).messages;
    let address = start_block_address(messages);
    // SAFETY: `init` a projeté la page en lecture seule à l'adresse
    // convenue, avant de démarrer ce seul fil. On en lit l'en-tête.
    let bytes = unsafe { core::slice::from_raw_parts(address as *const u8, START_BYTES) };
    let block = StartBlock::read(bytes).unwrap_or_else(|_| process_exit(FAILED_BLOCK));
    let n = checks().unwrap_or_else(|code| process_exit(code));
    status_line(block).unwrap_or_else(|code| process_exit(code));
    if cfg!(feature = "exit-after-checks") {
        process_exit(0);
    }
    // Personne d'autre ne tient `n` : l'attente ne finit jamais. Si elle
    // finissait, c'est un défaut, et le processus ne doit pas boucler en
    // consommant le cœur.
    let _ = wait(n, NO_DEADLINE);
    process_exit(FAILED_FOREVER)
}
