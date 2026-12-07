# Dépendances

## Dépendances tierces

Toute dépendance tierce est listée ici avec sa raison. Le noyau et `xtask`
n'en ont aucune.

### `uefi` 0.42.0 — chargeur (`silex-boot`) uniquement

- **Raison :** interface UEFI du chargeur (table système, services de
  démarrage, système de fichiers de l'ESP, GOP, table de configuration ACPI,
  carte mémoire, sortie des services de démarrage). Elle est absente du
  système une fois le noyau lancé : rien de cette crate ne s'exécute après le
  passage de relais.
- **Fonctionnalités :** aucune (`default-features = false`) — ni allocateur
  global, ni journal, ni gestionnaire de panique fournis par la crate.
- **Dépendances transitives** (`cargo tree -p silex-boot --target
  x86_64-unknown-uefi`) : `uefi-raw` 0.18.0, `uguid` 2.2.1, `bitflags`
  2.13.2, `log` 0.4.35, `ptr_meta` 0.3.2, `ucs2` 0.3.3 (→ `bit_field`
  0.10.4) ; macros procédurales, exécutées à la compilation seulement :
  `uefi-macros` 0.20.0, `ptr_meta_derive` 0.3.2, `syn` 3.0.10, `quote`
  1.0.47, `proc-macro2` 1.0.107, `unicode-ident` 1.0.27.

## Chaînes d'outils

- **Rust stable `1.96.0`**, figé dans `rust-toolchain.toml` : seul compilateur
  utilisé pour construire et tester le projet.
- **Nightly `nightly-2026-12-06`** (constante `MIRI_TOOLCHAIN` dans
  `xtask/src/check.rs`) : seul usage du nightly, pour exécuter Miri sur les
  crates `lib/*` dans `cargo xtask check`. Miri n'existe que sur nightly ; la
  date est figée pour des vérifications reproductibles. Installation :
  `rustup toolchain install nightly-2026-12-06 --profile minimal --component miri`.
  Aucune fonctionnalité nightly n'est utilisée par le code du projet.
