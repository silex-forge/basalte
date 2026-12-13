//! Programme extérieur à l'espace de travail de Basalte (scénario
//! `image-outside`) : `xtask` le copie hors du dépôt, l'y compile seul avec
//! les drapeaux de `basalte-image`, puis l'assemble avec `init` par la
//! commande `cargo xtask image`. Lancé d'après son manifeste, il dit une
//! ligne et finit en code 0.
#![no_std]
#![no_main]

use basalte_sys::{debug_write, process_exit};

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_word: u64) -> ! {
    match debug_write(b"outside: started from an image composed out of the tree\n") {
        Ok(()) => process_exit(0),
        Err(_) => process_exit(1),
    }
}
