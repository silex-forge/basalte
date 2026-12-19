//! Travail de référence des bancs (0.24.0).
//!
//! Une chaîne dépendante de [`REFERENCE_STEPS`] pas (multiplication,
//! décalage, lecture dans une table de 4 Kio tenue dans le cache de
//! premier niveau), sans appel système ni accès à une page nouvelle : son
//! temps ne dépend que du processeur hôte, de sa fréquence du moment et de
//! sa charge, jamais du noyau. Les bancs mesurent chaque coût en
//! alternance avec lui et le jugent rapporté à lui (`‰`) : la fréquence
//! que l'hôte donne au cœur change d'une seconde à l'autre (relevé
//! 0.23.0 : jusqu'à 2,3 fois entre deux phases d'un même démarrage),
//! mais elle est la même pour les deux mesures d'une tranche.

/// Pas d'un tour.
pub const REFERENCE_STEPS: u32 = 256;

/// Table de 512 mots tirés d'un générateur congruentiel.
const TABLE: [u64; 512] = {
    let mut t = [0u64; 512];
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut i = 0;
    while i < 512 {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        t[i] = x;
        i += 1;
    }
    t
};

/// Un tour du travail de référence, à partir de `seed` (rendu changé :
/// le compilateur ne peut ni l'omettre ni le précalculer).
pub fn reference_round(seed: u64) -> u64 {
    reference_steps(seed, REFERENCE_STEPS)
}

/// `steps` pas du travail de référence (un tour en compte
/// [`REFERENCE_STEPS`]) : la régression qu'injecte le noyau
/// `bench-regression` en est faite, et coûte donc la même part du travail
/// de référence quelle que soit la fréquence du cœur.
pub fn reference_steps(seed: u64, steps: u32) -> u64 {
    let mut x = seed;
    for _ in 0..steps {
        let i = (x >> 55) as usize & (TABLE.len() - 1);
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(core::hint::black_box(TABLE[i]));
    }
    core::hint::black_box(x)
}
