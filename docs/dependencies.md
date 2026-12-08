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

## Ressources tierces (conception du bureau)

Aucune n'est encore livrée dans le système : elles servent la charte et
les maquettes du bureau (`docs/design/desktop/`). Elles deviendront des
ressources du système au jalon 6.1 (`assets/`, avec leurs licences). Les
mentions sont réunies dans le fichier `NOTICE` à la racine du dépôt.

### Icônes IconPark — 73 SVG

- **Origine :** https://github.com/bytedance/IconPark, dossier `source/`,
  commit `8dc132da4c85671ba6a5962c87aa2bdafbf158e9` (24 février 2023,
  dernier commit du dépôt), copié le 7 décembre 2026 ; chaque copie est
  identique octet pour octet à l'amont (empreintes Git comparées).
- **Licence :** Apache-2.0, Copyright 2019-present Bytedance Inc. ; texte
  complet dans `docs/design/desktop/mockups/icons/iconpark/LICENSE`. Le
  dépôt amont n'a pas de fichier `NOTICE`.
- **Modifications (Apache-2.0, § 4 b) :** les SVG versés sont intacts ;
  les images affichées en sont dérivées à la construction — recoloration
  par le schéma de couleurs, retouches de sept dessins déclarées dans
  `docs/design/desktop/outils/retouches.toml`, règle du cœur de la charte
  (5.2). Détail dans `docs/design/desktop/mockups/icons/NOTICE`.
  Attribution prévue dans « À propos » : « Icônes : IconPark, © ByteDance,
  licence Apache-2.0, modifiées par Silex. »
- **Raison :** jeu d'icônes à emplacements de couleur (encre et trois
  couleurs du schéma) ; rastérisé à la construction en un masque par
  emplacement, teinté à l'affichage (étape 6, 7.7).
- **Audit :** SVG vérifiés par `outils/construire.py` (aucune ressource
  externe, aucun script) ; à refaire à chaque ajout.

### Atkinson Hyperlegible Next 2.001 (police variable, `wght`)

- **Origine :** https://github.com/google/fonts, dossier
  `ofl/atkinsonhyperlegiblenext/`, commit
  `afbb27a87bc4be2b0005e17c144831438e82ab37` (18 novembre 2026), copiée
  le 7 décembre 2026, sans modification.
- **Licence :** SIL Open Font License 1.1, Copyright 2020-2024 The
  Atkinson Hyperlegible Next Project Authors
  (`docs/design/desktop/mockups/fonts/OFL-AtkinsonHyperlegibleNext.txt`).
- **Raison :** police de l'interface du bureau (charte, typographie) :
  lisibilité.

### JetBrains Mono 2.211 (police variable, `wght`)

- **Origine :** https://github.com/google/fonts, dossier
  `ofl/jetbrainsmono/`, commit `5b2a790a0441798066e4271b1052c4aa2237eeee`
  (2 décembre 2026), copiée le 7 décembre 2026, sans modification.
- **Licence :** SIL Open Font License 1.1, Copyright 2020 The JetBrains
  Mono Project Authors (`docs/design/desktop/mockups/fonts/OFL-JetBrainsMono.txt`).
- **Raison :** police à chasse fixe du terminal graphique et du code.

### Dépendances annoncées par les documents d'étape

Inscrites ici au jalon qui les introduit, pas avant, chacune avec sa
licence vérifiée et l'état de son audit : celles que les documents
d'étape marquent encore « à vérifier » (`sha2`, données CLDR et police de
console à l'étape 3 ; `unwinding` à l'étape 4 ; dépendances de `rustc`,
de `cargo`, `wild`, Cranelift, `iced-x86` à l'étape 5 ; `smoltcp` et
crates de cryptographie SSH à l'étape 7) sont vérifiées à ce moment-là.

## Outils de conception

- **Python 3.11 ou plus** (bibliothèque standard seulement) et
  **Chromium** : outils de la charte du bureau
  (`docs/design/desktop/outils/construire.py`, `capturer.sh`), outils de
  documentation et non étapes de construction ; ni l'un ni l'autre n'est
  requis par `cargo xtask check`. La dérivation passe dans `xtask` au
  jalon 6.1.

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
- **`silex-trap`** (`lib/trap`) : exceptions et interruptions sans
  matériel (cadre de trappe, décodage, descripteurs) ; aucune dépendance.
  Utilisée par le noyau.
- **`silex-acpi`** (`lib/acpi`) : lecture vérifiée des tables ACPI ;
  aucune dépendance. Employée par le noyau à partir du jalon 1.3.
- **`silex-tsc`** (`lib/tsc`) : fréquence du TSC (CPUID, mesure du
  chargeur) ; aucune dépendance. Utilisée par le chargeur.
- **`silex-abi`** (`lib/abi`) : interface figée entre le noyau et l'espace
  utilisateur (appels, erreurs, droits, poignées) ; aucune dépendance.
  Employée par le noyau à partir du jalon 1.4.
- **`silex-quota`** (`lib/quota`) : comptes de pages ; dépend de
  `silex-abi` (codes d'erreur).
- **`silex-slab`** (`lib/slab`) : objets du noyau par compte ; dépend de
  `silex-abi` et `silex-quota`. Sa fonctionnalité `sim` (machine simulée,
  avec `alloc`) ne sert qu'aux tests de l'hôte.
- **`silex-cap`** (`lib/cap`) : objets du noyau et capacités ; dépend de
  `silex-abi`, `silex-apic` (messages MSI), `silex-memobj`, `silex-quota`
  et `silex-slab` (ce dernier avec `sim` pour
  ses seuls tests). Employée par le noyau à partir du jalon 1.4, avec
  `silex-abi` et `silex-quota`.
- **`silex-memobj`** (`lib/memobj`) : objets `Memory` (genres, dérivation,
  cache, arbre des pages, exclusions) ; dépend de `silex-abi` et de
  `silex-slab` (traits de la mémoire vue par mots). Employée par
  `silex-cap` et par le noyau (lecture des entrées de table dans son
  autotest).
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
