//! `ping` (jalon 1.7) : client de `pong`, service `role = check`. Il
//! appelle trois fois par la même poignée `SEND` (indice 2, donnée par
//! `init` d'après le manifeste) : le deuxième appel part pendant que
//! `pong` plante, le troisième pendant qu'il sort avec un code non nul ;
//! chacun aboutit chez le `pong` relancé — la relance ne recâble rien. Le
//! quatrième part quand `pong` sort avec le code définitif : il doit
//! finir en `PeerClosed`.
//! Avec `restart-limit`, `pong` ne répond jamais : l'appel doit finir en
//! `PeerClosed` quand `init` abandonne et ferme l'`Endpoint`.
#![no_std]
#![no_main]

use basalte_sys::{Error, call, debug_write, message_info, process_exit};

mod tls;

/// Marque d'un programme de test (`xtask`, `TEST_BUILD_MARKER`).
#[used]
static TEST_BUILD: [u8; 24] = *b"BASALTE-TEST-BUILD: ping";

/// Poignée `SEND` vers `pong` : première capacité déclarée.
const PONG: u64 = 2;

fn say(line: &[u8]) {
    if debug_write(line).is_err() {
        process_exit(1);
    }
}

fn fail(line: &[u8]) -> ! {
    say(line);
    process_exit(1)
}

/// Appelle `pong` avec `value` ; rend sa réponse.
fn ask(value: u64) -> Result<u64, Error> {
    call(PONG, message_info(0, 0, 0, false), [value, 0, 0, 0]).map(|m| m.words[0])
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_word: u64) -> ! {
    if cfg!(feature = "restart-limit") {
        // `pong` plante avant de recevoir, à chaque démarrage : l'appel
        // attend, puis `init` abandonne et ferme l'`Endpoint`.
        match ask(1) {
            Err(Error::PeerClosed) => say(b"ping: peer closed\n"),
            Ok(_) => fail(b"ping: FAILED (answered by a pong that never serves)\n"),
            Err(_) => fail(b"ping: FAILED (not PeerClosed)\n"),
        }
        process_exit(0)
    }
    // Variables locales au fil (0.11.0) : bloc préparé par `init`.
    if let Some(why) = tls::check() {
        say(b"ping: FAILED (thread-local storage: ");
        say(why);
        fail(b")\n");
    }
    say(b"ping: thread-local storage: .tdata copied and relocated, .tbss zeroed, fs:0 points to itself\n");
    say(b"ping: sending 1\n");
    if ask(1) != Ok(2) {
        fail(b"ping: FAILED (first call)\n");
    }
    say(b"ping: received 2\n");
    // `pong` plante après sa première réponse : cet appel attend le `pong`
    // relancé, par la même poignée.
    if ask(3) != Ok(4) {
        fail(b"ping: FAILED (second call, after the restart)\n");
    }
    // `pong` relancé sort avec un code non nul après cette réponse : le
    // troisième appel attend le `pong` relancé une seconde fois.
    if ask(5) != Ok(6) {
        fail(b"ping: FAILED (third call, after the second restart)\n");
    }
    // `pong` sort ensuite avec le code définitif : `init` ne le relance
    // pas et ferme son `Endpoint`, l'appel suivant ne peut plus aboutir.
    match ask(7) {
        Err(Error::PeerClosed) => say(b"ping: peer closed\n"),
        Ok(_) => fail(b"ping: FAILED (answered after the definitive exit)\n"),
        Err(_) => fail(b"ping: FAILED (not PeerClosed after the definitive exit)\n"),
    }
    process_exit(0)
}
