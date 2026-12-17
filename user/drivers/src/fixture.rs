//! Contenu de l'entrée de données `big` du scénario `shared-image`
//! (0.17.0) : le mot de 8 octets d'indice `j` vaut `word(j)` (mélange
//! `splitmix64`, sans état : chaque page se vérifie seule). `xtask`
//! fabrique l'entrée avec la même fonction (`build::shared_fixture`).

/// Taille de l'entrée, en octets (64 Mio).
pub const BYTES: u64 = 64 << 20;

/// Mot d'indice `j`.
pub const fn word(j: u64) -> u64 {
    let mut z = j.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
