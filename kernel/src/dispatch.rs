//! Répartition des entrées depuis l'anneau 3 (jalon 1.5) : chaque entrée
//! (`syscall`, exception, interruption) arrive ici avec la `TrapFrame`
//! complète du fil courant, sur la pile du cœur, interruptions masquées,
//! et finit par une sortie vers l'anneau 3 (`entry::exit_to_user`) ou
//! vers le code du noyau qui a lancé le fil.
//!
//! Une interruption est servie comme depuis l'anneau 0. Le reste va au
//! seul fil de ce stade, celui de l'autotest de l'anneau 3 ([`usertest`]).

use silex_trap::TrapFrame;

use crate::{trap, usertest};

/// Entrée depuis l'anneau 3 : `frame` est la `TrapFrame` du fil courant.
pub fn user_entry(frame: *mut TrapFrame) -> ! {
    // SAFETY: `frame` est la `TrapFrame` que `entry::set_frame` a désignée
    // avant la sortie vers l'anneau 3, vivante tant que le fil l'est ;
    // le chemin d'entrée vient de la remplir, et rien d'autre ne la
    // désigne pendant cette entrée (un cœur, interruptions masquées).
    let f = unsafe { &mut *frame };
    let interrupted = f.vector < 256 && trap::interrupt(trap::kind_of(f.vector as u8));
    usertest::entered(f, interrupted)
}
