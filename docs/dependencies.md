# Dépendances

## Dépendances tierces

Toute dépendance tierce est listée ici avec sa raison. Le noyau et `xtask`
n'en ont aucune.

### `uefi` 0.42.0 — chargeur (`basalte-boot`) et outil de test (`basalte-testos`)

- **Raison :** interface UEFI du chargeur (table système, services de
  démarrage, système de fichiers de l'ESP, GOP, table de configuration ACPI,
  carte mémoire, sortie des services de démarrage ; pour le menu de
  démarrage : variables `BootOrder`/`Boot####`, clavier, minuterie,
  `LoadImage`/`StartImage`). Elle est absente du
  système une fois le noyau lancé : rien de cette crate ne s'exécute après le
  passage de relais.
- **Fonctionnalités :** aucune (`default-features = false`) — ni allocateur
  global, ni journal, ni gestionnaire de panique fournis par la crate.
- **Dépendances transitives** (`cargo tree -p basalte-boot --target
  x86_64-unknown-uefi`) : `uefi-raw` 0.18.0, `uguid` 2.2.1, `bitflags`
  2.13.2, `log` 0.4.35, `ptr_meta` 0.3.2, `ucs2` 0.3.3 (→ `bit_field`
  0.10.4) ; macros procédurales, exécutées à la compilation seulement :
  `uefi-macros` 0.20.0, `ptr_meta_derive` 0.3.2, `syn` 3.0.10, `quote`
  1.0.47, `proc-macro2` 1.0.107, `unicode-ident` 1.0.27.

- **`basalte-testos`** (`test/testos`, hors `default-members`) : application
  UEFI de test qui joue « l'autre système » dans les scénarios QEMU du menu
  de démarrage (inscription de `Boot0100`, lancement par le chargeur). Même
  version de `uefi`, mêmes fonctionnalités (aucune) ; elle n'est jamais
  livrée dans l'archive de `cargo xtask dist`.

## Ressources tierces

Aucune : ce dépôt ne contient que du code et des documents écrits pour le
projet. Les ressources tierces de la conception du bureau (icônes
IconPark, polices Atkinson Hyperlegible Next et JetBrains Mono) et leurs
outils sont restés dans le dépôt Silex, `docs/design/desktop/`, avec
leurs licences ; les dépendances que les documents d'étape 2 à 7
annoncent y sont aussi suivies.

## Bibliothèques de l'espace de travail

Pas des dépendances tierces : crates du dépôt (`lib/*`), sans dépendance
tierce elles-mêmes, testées sur l'hôte et sous Miri par `cargo xtask check`.

- **`basalte-arch`** (`lib/arch`) : constantes de la machine (`PAGE_SIZE`,
  `LARGE_PAGE_SIZE`, `TABLE_ENTRIES`, `ADDR_MASK`) et du périphérique de
  test `isa-debug-exit` de QEMU (module `qemu`). Aucune dépendance. Utilisée
  par `basalte-boot-info`, `basalte-elf`, `basalte-paging`, le chargeur, le noyau,
  `basalte-testos` et `xtask`.
- **`basalte-boot-info`** (`lib/boot-info`) : contrat de démarrage entre le
  chargeur et le noyau ; dépend de `basalte-arch`.
- **`basalte-elf`** (`lib/elf`) et **`basalte-paging`** (`lib/paging`) :
  dépendent de `basalte-arch` ; `basalte-paging` dépend de `basalte-boot-info`
  pour ses tests seulement (`KERNEL_BASE`).
- **`basalte-frame-alloc`** (`lib/frame-alloc`) : allocateur de trames
  physiques ; dépend de `basalte-arch` (`PAGE_SIZE`) et de `basalte-paging`
  (`PhysAddr`).
- **`basalte-heap`** (`lib/heap`) : logique du tas du noyau ; dépend de
  `basalte-arch` (`PAGE_SIZE`).
- **`basalte-trap`** (`lib/trap`) : exceptions et interruptions sans
  matériel (cadre de trappe, décodage, descripteurs) ; aucune dépendance.
  Utilisée par le noyau.
- **`basalte-acpi`** (`lib/acpi`) : lecture vérifiée des tables ACPI ;
  aucune dépendance. Employée par le noyau à partir du jalon 1.3.
- **`basalte-tsc`** (`lib/tsc`) : fréquence du TSC (CPUID, mesure du
  chargeur) ; aucune dépendance. Utilisée par le chargeur.
- **`basalte-abi`** (`lib/abi`) : interface figée entre le noyau et l'espace
  utilisateur (appels, erreurs, droits, poignées) ; aucune dépendance.
  Employée par le noyau à partir du jalon 1.4.
- **`basalte-quota`** (`lib/quota`) : comptes de pages ; dépend de
  `basalte-abi` (codes d'erreur).
- **`basalte-slab`** (`lib/slab`) : objets du noyau par compte ; dépend de
  `basalte-abi` et `basalte-quota`. Sa fonctionnalité `sim` (machine simulée,
  avec `alloc`) ne sert qu'aux tests de l'hôte.
- **`basalte-cap`** (`lib/cap`) : objets du noyau et capacités ; dépend de
  `basalte-abi`, `basalte-apic` (messages MSI), `basalte-memobj`, `basalte-quota`
  et `basalte-slab` (ce dernier avec `sim` pour
  ses seuls tests). Employée par le noyau à partir du jalon 1.4, avec
  `basalte-abi` et `basalte-quota`.
- **`basalte-memobj`** (`lib/memobj`) : objets `Memory` (genres, dérivation,
  cache, arbre des pages, exclusions) ; dépend de `basalte-abi` et de
  `basalte-slab` (traits de la mémoire vue par mots). Employée par
  `basalte-cap` et par le noyau (lecture des entrées de table dans son
  autotest).
- **`basalte-uart16550`** (`lib/uart16550`) et **`basalte-bootmenu`**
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
