# Dépendances

## Dépendances tierces

Toute dépendance tierce est listée ici avec sa raison. Le noyau, les
bibliothèques et `xtask` n'en ont aucune (hors le nom de `core` sous
`rustc-dep-of-std`, ci-dessous) : la seule, `uefi`, est celle du
chargeur, Galet, parti dans son propre dépôt (voir son
`docs/dependencies.md`).

### Galet — chargeur de démarrage, à la révision de `galet.rev`

- **Raison :** les scénarios QEMU, `build`, `run` et `dist` démarrent le
  noyau par le vrai chargeur de Silex. `xtask` clone Galet à la révision
  épinglée dans `galet.rev` (sous `target/galet/`) et le compile avec les
  crates `basalte-*` de cet arbre à la place de celles de sa dépendance
  git. Ce n'est pas une dépendance de Cargo de ce dépôt : ni `Cargo.toml`
  ni `Cargo.lock` ne la nomment ; le `Cargo.lock` de Galet fige ses
  propres dépendances (dont `uefi`).

### `rustc-std-workspace-core` — fonctionnalité `rustc-dep-of-std` seulement

- **Raison :** exigence A8 de Pyrite (0.11.0) : `basalte-abi`,
  `basalte-arch`, `basalte-heap`, `basalte-manifest` et `basalte-sys`
  deviennent des dépendances de `std` (puis `basalte-elf` et
  `basalte-uspace` en 0.12.0, `basalte-bootimg` en 0.13.0, A21). Le mécanisme de Rust pour cela est
  une dépendance facultative `core = { package =
  "rustc-std-workspace-core" }` sous la fonctionnalité
  `rustc-dep-of-std`, que la construction de `std` remplace
  (`[patch.crates-io]` de `library/Cargo.toml`) par le `core` de ses
  propres sources. Ce n'est pas du code tiers : la crate de crates.io
  (1.0.1, nommée dans `Cargo.lock`) n'est jamais téléchargée ni compilée
  hors de cette fonctionnalité, et sous elle c'est la version des sources
  de la chaîne qui est prise. `cargo xtask std-dep` le vérifie.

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
  par `basalte-boot-info`, `basalte-elf`, `basalte-paging`, le noyau, `xtask`
  et Galet.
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
  chargeur) ; aucune dépendance. Utilisée par le noyau et par Galet.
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
- **`basalte-uart16550`** (`lib/uart16550`) : aucune dépendance.

Galet dépend de `basalte-arch`, `basalte-boot-info`, `basalte-elf`,
`basalte-paging` et `basalte-tsc` : le protocole de démarrage est défini
ici, et un changement de ces crates se voit dans les scénarios QEMU de
Basalte (Galet y est compilé avec elles).

## Chaînes d'outils

- **Rust stable `1.96.0`**, figé dans `rust-toolchain.toml` : seul compilateur
  utilisé pour construire et tester le projet.
- **Nightly `nightly-2026-12-06`** (constante `MIRI_TOOLCHAIN` dans
  `xtask/src/check.rs`) : seul usage du nightly, pour exécuter Miri sur les
  crates `lib/*` dans `cargo xtask check`. Miri n'existe que sur nightly ; la
  date est figée pour des vérifications reproductibles. Installation :
  `rustup toolchain install nightly-2026-12-06 --profile minimal --component miri,rust-src`.
  Aucune fonctionnalité nightly n'est utilisée par le code du projet.
