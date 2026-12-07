# Dépendances

## Dépendances tierces

Toute dépendance tierce est listée ici avec sa raison. Le noyau et `xtask`
n'en ont aucune.

### `uefi` 0.42.0 — chargeur (`silex-boot`) et outil de test (`silex-testos`)

- **Raison :** interface UEFI du chargeur (table système, services de
  démarrage, système de fichiers de l'ESP, GOP, table de configuration ACPI,
  carte mémoire, sortie des services de démarrage ; pour le menu de
  démarrage : variables `BootOrder`/`Boot####`, clavier, minuterie,
  `LoadImage`/`StartImage`). Elle est absente du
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

- **`silex-testos`** (`test/testos`, hors `default-members`) : application
  UEFI de test qui joue « l'autre système » dans les scénarios QEMU du menu
  de démarrage (inscription de `Boot0100`, lancement par le chargeur). Même
  version de `uefi`, mêmes fonctionnalités (aucune) ; elle n'est jamais
  livrée avec Silex.

## Bibliothèques de l'espace de travail

Pas des dépendances tierces : crates du dépôt (`lib/*`), sans dépendance
tierce elles-mêmes, testées sur l'hôte et sous Miri par `cargo xtask check`.

- **`silex-arch`** (`lib/arch`) : constantes de la machine (`PAGE_SIZE`,
  `LARGE_PAGE_SIZE`, `TABLE_ENTRIES`, `ADDR_MASK`) et du périphérique de
  test `isa-debug-exit` de QEMU (module `qemu`). Aucune dépendance. Utilisée
  par `silex-boot-info`, `silex-elf`, `silex-paging`, le chargeur, le noyau,
  `silex-testos` et `xtask`.
- **`silex-boot-info`** (`lib/boot-info`) : contrat de démarrage entre le
  chargeur et le noyau ; dépend de `silex-arch`.
- **`silex-elf`** (`lib/elf`) et **`silex-paging`** (`lib/paging`) :
  dépendent de `silex-arch` ; `silex-paging` dépend de `silex-boot-info`
  pour ses tests seulement (`KERNEL_BASE`).
- **`silex-frame-alloc`** (`lib/frame-alloc`) : allocateur de trames
  physiques ; dépend de `silex-arch` (`PAGE_SIZE`) et de `silex-paging`
  (`PhysAddr`).
- **`silex-heap`** (`lib/heap`) : logique du tas du noyau ; dépend de
  `silex-arch` (`PAGE_SIZE`).
- **`silex-uart16550`** (`lib/uart16550`) et **`silex-bootmenu`**
  (`lib/bootmenu`) : aucune dépendance.

## Chaînes d'outils

- **Rust stable `1.96.0`**, figé dans `rust-toolchain.toml` : seul compilateur
  utilisé pour construire et tester le projet.
- **Nightly `nightly-2026-12-06`** (constante `MIRI_TOOLCHAIN` dans
  `xtask/src/check.rs`) : seul usage du nightly, pour exécuter Miri sur les
  crates `lib/*` dans `cargo xtask check`. Miri n'existe que sur nightly ; la
  date est figée pour des vérifications reproductibles. Installation :
  `rustup toolchain install nightly-2026-12-06 --profile minimal --component miri,rust-src`.
  Aucune fonctionnalité nightly n'est utilisée par le code du projet.
