//! Service sans `log-read` du scénario `log-read` (0.31.0) : il tient son
//! journal de service (`WRITE`) et rien d'autre ; aucune de ses poignées
//! ne relit le journal du noyau.
#![no_std]
#![no_main]

use basalte_sys::{Error, debug_write, log_read, process_exit};

#[used]
static TEST_BUILD: [u8; 29] = *b"BASALTE-TEST-BUILD: log-blind";

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_word: u64) -> ! {
    // Poignée 2 : son journal de service ; les autres ne sont rien.
    let own = log_read(2, 0) == Err(Error::AccessDenied);
    let others = (0..64u64)
        .filter(|h| *h != 2)
        .all(|h| matches!(log_read(h, 0), Err(Error::InvalidHandle | Error::WrongType)));
    let line: &[u8] = if own && others {
        b"log-blind: no handle reads the kernel journal\n"
    } else {
        b"log-blind: FAILED (a handle reads the kernel journal)\n"
    };
    let _ = debug_write(line);
    process_exit(if own && others { 0 } else { 1 })
}
