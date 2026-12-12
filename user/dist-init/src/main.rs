//! `init` de l'archive `dist` de Basalte : premier processus du noyau livré,
//! qui n'a pas les appels de développement (`debug_write`). Il vérifie
//! sans rien écrire ce qu'il peut vérifier à ce jalon (horloge monotone,
//! notification : bits rendus puis effacés, échéance jamais en avance),
//! puis attend sans fin et sans échéance une notification que personne ne
//! signale : le cœur se repose et le noyau l'annonce (`kernel: idle, every
//! thread waiting without deadline`). Un échec termine le processus avec
//! un code non nul, que le noyau écrit (`kernel: init exited (code …)`).
//! Distinct de l'`init` de test (`user/init`), qui ne doit jamais entrer
//! dans l'archive.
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
static TEST_BUILD: [u8; 37] = *b"BASALTE-TEST-BUILD: dist init (exits)";

use basalte_screen::{Geometry, Pixels, Style, draw_row, row_pixels};
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error, INIT_FRAMEBUFFER, INIT_SELF, MAX_MAP_PAGES, clock_now,
    handle_info, memory_map, notification_create, notify, process_exit, wait,
};

/// Codes de sortie d'un échec, un par vérification (jamais 0 : un `init`
/// fini en code 0 arrête la machine comme un succès).
const FAILED_CLOCK: u64 = 0xD157_0001;
const FAILED_CREATE: u64 = 0xD157_0002;
const FAILED_BITS: u64 = 0xD157_0003;
const FAILED_EMPTY: u64 = 0xD157_0004;
const FAILED_DEADLINE: u64 = 0xD157_0005;
const FAILED_FOREVER: u64 = 0xD157_0006;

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
const STATUS: &[u8] = b"init: checks passed, system at rest";
/// Adresse où `init` projette les pages de l'écran qu'il dessine.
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

/// Dessine `text` sur la dernière rangée de texte de l'écran, par le
/// tampon reçu à l'indice 4 et la géométrie reçue du noyau (`size` :
/// largeur | hauteur << 32 ; `layout` : pas | format << 32). Le noyau a
/// cessé d'y écrire à l'entrée d'`init`. Seules les pages de cette rangée
/// sont projetées. Sans écran, ou si quoi que ce soit ne convient pas,
/// rien n'est dessiné : l'état d'`init` ne dépend pas de l'écran.
fn status_line(size: u64, layout: u64, text: &[u8]) {
    let Ok(geometry) = Geometry::of(
        size as u32,
        (size >> 32) as u32,
        layout as u32,
        (layout >> 32) as u32,
    ) else {
        return;
    };
    let fb = u64::from(INIT_FRAMEBUFFER);
    match handle_info(fb, 0) {
        Ok(info) if info.bytes >= geometry.bytes() as u64 => {}
        _ => return,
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
            return;
        }
        done += n;
    }
    let mut rows = Rows {
        first: first_page as usize * 1024,
        len: pages as usize * 1024,
    };
    draw_row(&geometry, row, text, Style::Plain, &mut rows);
}

/// Point d'entrée, appelé par `_start` (`basalte-sys`) : `fb_size` et
/// `fb_layout` décrivent le tampon d'écran de l'indice 4 (nuls sans
/// écran).
#[unsafe(no_mangle)]
extern "C" fn basalte_main(
    _arg: u64,
    _messages: u64,
    fb_size: u64,
    _rcx: u64,
    fb_layout: u64,
) -> ! {
    let n = checks().unwrap_or_else(|code| process_exit(code));
    status_line(fb_size, fb_layout, STATUS);
    if cfg!(feature = "exit-after-checks") {
        process_exit(0);
    }
    // Personne d'autre ne tient `n` : l'attente ne finit jamais. Si elle
    // finissait, c'est un défaut, et le processus ne doit pas boucler en
    // consommant le cœur.
    let _ = wait(n, NO_DEADLINE);
    process_exit(FAILED_FOREVER)
}
