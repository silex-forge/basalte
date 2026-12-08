//! `init` de test de Silex (jalon 1.5) : premier processus, chargé par le
//! noyau depuis l'image de démarrage (`\silex\boot.img`). Remplacé au
//! jalon 1.7.
#![no_std]
#![no_main]

use silex_sys::{EXIT_PANIC, debug_write, process_exit};

/// Point d'entrée, appelé par `_start` (`silex-sys`) avec `rdi` = 0.
#[unsafe(no_mangle)]
extern "C" fn silex_main(_arg: u64) -> ! {
    match debug_write(b"init: hello\n") {
        Ok(()) => process_exit(0),
        Err(_) => process_exit(EXIT_PANIC),
    }
}
