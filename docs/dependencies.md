# Dépendances

## Dépendances tierces

Aucune pour le moment. Toute dépendance tierce ajoutée plus tard est listée
ici avec sa raison (le chargeur n'aura que `uefi` ; le noyau et `xtask` n'en
ont aucune).

## Chaînes d'outils

- **Rust stable `1.96.0`**, figé dans `rust-toolchain.toml` : seul compilateur
  utilisé pour construire et tester le projet.
- **Nightly `nightly-2026-12-06`** (constante `MIRI_TOOLCHAIN` dans
  `xtask/src/check.rs`) : seul usage du nightly, pour exécuter Miri sur les
  crates `lib/*` dans `cargo xtask check`. Miri n'existe que sur nightly ; la
  date est figée pour des vérifications reproductibles. Installation :
  `rustup toolchain install nightly-2026-12-06 --profile minimal --component miri`.
  Aucune fonctionnalité nightly n'est utilisée par le code du projet.
