//! Enfant du scénario `shared-image` (0.17.0, A1), lancé par `sharer`
//! depuis l'image de démarrage sans copie de son texte
//! (`Loader::spawn_from`) : son premier argument dit ce qu'il éprouve.
//!
//! - `read` : il projette en lecture la fenêtre `big` qu'on lui donne
//!   (l'entrée de données de 64 Mio de l'image), vérifie que seules des
//!   tables lui sont débitées, qu'il ne peut ni la projeter inscriptible
//!   ni la rendre inscriptible, puis relit chaque mot contre le générateur
//!   et sort avec leur ou exclusif : deux enfants lisent ainsi les mêmes
//!   octets, au même moment sur plusieurs cœurs.
//! - `write` : il projette la fenêtre en lecture et y écrit : faute de
//!   page, lue par le parent.
//! - `text` : il écrit dans son propre texte, projeté depuis l'image :
//!   faute de page aussi.
//! - `used` : il sort avec le nombre de pages débitées à son compte (le
//!   parent compare un lancement par copie et un lancement projeté).
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

#[path = "fixture.rs"]
mod fixture;

use basalte_sys::spawn::map_pieces;
use basalte_sys::start::{launch_block, start_block};
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error, INIT_SELF, debug_write, handle_info, memory_map,
    memory_protect, process_exit, process_status,
};

#[used]
static TEST_BUILD: [u8; 26] = *b"BASALTE-TEST-BUILD: shared";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
/// Fenêtre `big` chez l'enfant ; le parent connaît l'adresse de l'écriture.
pub const VIEW_VA: u64 = 4 << 40;
/// Tables au plus pour 64 Mio projetés : 32 tables de pages, une de
/// répertoire, une de plus haut, l'enregistrement de projection.
const TABLES_MAX: u64 = 64;

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"shared: FAILED (", why, b")\n"]);
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn used() -> u64 {
    process_status(ME).map_or_else(|_| fail(b"own status"), |s| s.used)
}

/// La fenêtre `big` projetée en lecture à [`VIEW_VA`] ; rend ses pages.
fn map_big(big: u64) -> u64 {
    let pages = handle_info(big, 0).map_or(0, |i| i.bytes / PAGE);
    check(pages * PAGE == fixture::BYTES, b"window size");
    check(
        map_pieces(ME, big, VIEW_VA, 0, pages, ACCESS_READ),
        b"window map",
    );
    pages
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: ce processus est lancé par `basalte_sys::spawn`, qui projette
    // le bloc de départ et le bloc de lancement ; `word` est son mot de
    // départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block"));
    check(block.grants().is_empty(), b"start block grants");
    // SAFETY: idem.
    let launch = unsafe { launch_block(word) }.unwrap_or_else(|_| fail(b"launch block"));
    let big = || u64::from(launch.handle("big").unwrap_or_else(|| fail(b"no window")));
    match launch.args().nth(1) {
        Some("read") => {
            let big = big();
            let before = used();
            let pages = map_big(big);
            check(used() - before <= TABLES_MAX, b"pages of the image debited");
            check(
                memory_map(
                    ME,
                    big,
                    VIEW_VA + 2 * fixture::BYTES,
                    0,
                    1,
                    ACCESS_READ | ACCESS_WRITE,
                ) == Err(Error::AccessDenied),
                b"window mapped writable",
            );
            check(
                memory_protect(ME, VIEW_VA, 1, ACCESS_READ | ACCESS_WRITE)
                    == Err(Error::AccessDenied),
                b"window made writable",
            );
            let mut xor = 0;
            for j in 0..pages * PAGE / 8 {
                // SAFETY: `pages` pages projetées en lecture à `VIEW_VA` par
                // `map_big`, jamais retirées ; lecture alignée.
                let w = unsafe { core::ptr::read_volatile((VIEW_VA + 8 * j) as *const u64) };
                check(w == fixture::word(j), b"a word differs from the generator");
                xor ^= w;
            }
            say(&[
                b"shared: 64 MiB read through the window, only tables debited, never writable\n",
            ]);
            process_exit(xor)
        }
        Some("write") => {
            map_big(big());
            // SAFETY: écriture volontaire dans une page projetée en lecture
            // seule : la faute termine le processus.
            unsafe { core::ptr::write_volatile((VIEW_VA + 8) as *mut u64, 1) };
            fail(b"no fault writing the shared image")
        }
        Some("text") => {
            let at = basalte_main as extern "C" fn(u64) -> ! as usize;
            // SAFETY: écriture volontaire dans le texte du programme,
            // projeté en lecture et exécution : la faute termine le
            // processus.
            unsafe { core::ptr::write_volatile(at as *mut u8, 0xCC) };
            fail(b"no fault writing the shared text")
        }
        Some("used") => process_exit(used()),
        _ => fail(b"mode"),
    }
}
