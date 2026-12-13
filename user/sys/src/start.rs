//! Bloc de départ d'un service lancé par `init` (fonctionnalité `start`) :
//! la géométrie du tampon d'écran et la liste des capacités reçues, avec
//! la poignée de chacune. Le service y lit ses poignées au lieu de
//! supposer l'ordre du manifeste :
//!
//! ```ignore
//! use basalte_sys::start::{Cap, start_block};
//!
//! extern "C" fn basalte_main(word: u64) -> ! {
//!     // SAFETY: ce processus est un service lancé par `init`, `word` est
//!     // son mot de départ.
//!     let block = unsafe { start_block(word) }.unwrap_or_else(|_| process_exit(1));
//!     let data = block.handle(Cap::Ports(0x60, 1)); // `None` : non déclarée
//!     …
//! }
//! ```
//!
//! Le format et sa validation sont dans `basalte-manifest` (sans
//! `unsafe`) ; ce module n'ajoute que la lecture de la page.

pub use basalte_manifest::start::{
    Geometry, Grant, START_BYTES, StartBlock, StartError, start_block_address,
};
pub use basalte_manifest::{Cap, StartWord};

/// Bloc de départ du service, relu et validé.
///
/// # Safety
///
/// Le processus est un service lancé par `init` et `word` est le mot de
/// départ reçu par `basalte_main` : `init` a alors projeté le bloc en
/// lecture seule à l'adresse que ce mot désigne, pour toute la vie du
/// processus. Ailleurs (dans `init` lui-même, ou avec un autre mot),
/// l'adresse lue est quelconque.
pub unsafe fn start_block(word: u64) -> Result<StartBlock, StartError> {
    let address = start_block_address(StartWord::decode(word).messages);
    // SAFETY: par le contrat de la fonction, `init` a projeté à `address`
    // une page entière (`START_BYTES` octets y tiennent) en lecture seule,
    // jamais retirée ni réécrite : aucune écriture ne peut la viser. Des
    // octets se lisent quel que soit leur contenu ; `read` les valide.
    let bytes = unsafe { core::slice::from_raw_parts(address as *const u8, START_BYTES) };
    StartBlock::read(bytes)
}
