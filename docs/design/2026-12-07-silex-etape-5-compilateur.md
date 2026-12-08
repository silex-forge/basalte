# Silex — étape 5 : le compilateur Rust sur Silex (architecture)

Date : 2026-12-07 · Statut : approuvé le 2026-12-08 · Conception d'ensemble :
[`2026-12-07-silex-os-design.md`](2026-12-07-silex-os-design.md) ·
Index et décisions transversales : [README des spécifications](README.md)
· S'appuie sur : `2026-12-07-silex-etape-3-fichiers-terminal.md`,
`2026-12-07-silex-etape-4-bibliotheque-standard.md` · Suite :
`2026-12-07-silex-etape-6-bureau.md`

Seconde moitié de l'ancienne étape 6 (« autonomie »). Ordre décidé par le
propriétaire : 1, 2, 3, 4 (bibliothèque standard), **5 (compilateur)**,
6 (bureau), 7 (réseau). Priorités du propriétaire pour toute décision,
dans l'ordre : **sécurité, performance, légèreté, qualité, stabilité,
beauté** ; quand deux s'opposent, la première l'emporte et la décision le
dit. Un détail non vérifié est marqué « à vérifier ».

## 1. Intention

Que Silex se construise lui-même. À la fin de l'étape, on édite un
fichier dans le terminal texte de Silex, on le compile avec `rustc` qui
tourne sur Silex, on l'exécute ; puis **Silex construit Silex** : le
noyau, le chargeur et tout l'espace utilisateur, construits sur Silex,
démarrent. C'est la définition du **système minimal viable** (README).
Le bureau (étape 6) se développe ensuite sur Silex même.

## 2. Objectifs, non-objectifs, anti-objectifs

### Objectifs

- `rustc` hébergé sur Silex, avec le moteur de génération de code
  **Cranelift** (`rustc_codegen_cranelift`) ; éditeur de liens en Rust
  **`wild`** (MIT / Apache-2.0 — à vérifier) ; macros procédurales.
- `cargo`, hors ligne, sur des sources vendues.
- Les outils de la boucle d'édition : éditeur de texte `edit` dans le
  terminal, `xtask` sur Silex.
- Entrée et sortie des sources par le disque de données.
- **Silex construit Silex**, prouvé par démarrage ; preuve de
  reproductibilité entre l'hôte et Silex.

### Non-objectifs

- Construire `rustc` lui-même sur Silex (il reste construit sur l'hôte,
  étape 4, route B).
- LLVM sur Silex (C++ : il faudrait une chaîne C++ et une `libc`).
- Réseau, registre de crates, `git` (pas de réseau avant l'étape 7).
- Débogueur.

### Anti-objectifs

- Une couche POSIX générale pour faire tourner la chaîne d'outils.
- Une chaîne d'outils qui reçoit plus que son projet : `rustc` et `cargo`
  ne voient que `/src` (le projet), `/toolchain` (en lecture seule),
  `/target` et `/cache`.

## 3. Architecture

```
  terminal texte (étape 3) ── shell ── run cargo build   (quota : mémoire, cœurs, part)
                                        │ espace de noms : /src (rw), /toolchain (ro),
                                        │                  /target (rw), /cache (rw)
                               ┌────────▼────────┐
                               │      cargo      │── lance (silex-spawn, mêmes préfixes)
                               └──┬───────┬──────┘
                                  │       │ scripts de construction (build.rs), mêmes préfixes
                         ┌────────▼──┐ ┌──▼─────────┐
                         │   rustc   │ │   rustc    │ … (jusqu'à N tâches, 8)
                         │ Cranelift │ │ Cranelift  │
                         │ + rt::dl  │ │            │ charge les macros procédurales (.so)
                         └─────┬─────┘ └────────────┘
                               │ lance
                         ┌─────▼─────┐
                         │   wild    │ ── écrit /target/…/binaire (ELF)
                         └───────────┘
  hôte (machine arrêtée) : xtask disk put/get ⇄ disque de données silexfs
```

## 4. Ce que la chaîne d'outils demande au-delà de l'étape 4

| Besoin | Réponse | État |
|---|---|---|
| Mémoire | `rustc` sur une crate moyenne : des centaines de Mio, jusqu'à quelques Gio pour les plus grosses (à mesurer) ; machine de développement QEMU à **8 Gio** et 8 processeurs ; quota de `cargo` et de ses enfants : 6 Gio, pris sur le quota de la session du terminal | métadonnées des trames du jalon 1.2 à vérifier pour 8 Gio |
| Pile | `rustc` grandit sa pile par la crate `stacker` (`psm`) : sur une plate-forme inconnue, pas de croissance (à vérifier) → fil principal de `rustc` lancé avec **256 Mio** de pile réservée (pages prises à la demande) | à vérifier |
| `rustc` lié dynamiquement à `librustc_driver` | **décision : `rustc` construit statiquement pour Silex** (un seul binaire) ; si `x.py` ne le permet pas (à vérifier), le chargeur dynamique `rt::dl` (ci-dessous) charge `librustc_driver` | à vérifier |
| Macros procédurales | bibliothèques partagées chargées par `rustc` : **`rt::dl`**, petit chargeur ELF dynamique dans `rt` : projection des segments dans une `Memory` écrite puis passée en lecture-exécution par `memory_protect` (W^X tenu), relocations `R_X86_64_RELATIVE`, `64`, `GLOB_DAT`, `JUMP_SLOT`, bloc TLS ; résolution des symboles dans la bibliothèque elle-même et dans une table exportée par `rustc` ; la crate `libloading` reçoit une implémentation Silex sur `rt::dl` | forme exacte des macros procédurales (liées statiquement à `std` ou non) à vérifier |
| Fichiers projetés en mémoire (`memmap2` pour les métadonnées des crates) | correctif : lecture dans un tampon sur Silex | à vérifier dans `rustc_metadata` |
| Serveur de tâches (*jobserver*) entre `cargo` et `rustc` | **décision : pas de serveur de tâches partagé** ; `cargo -j N` borne les processus, chaque `rustc` garde le front-end à un fil (réglage par défaut de la stable, aucune option `-Z` : règle « stable seulement » amendée, étape 4, 9) et reçoit `-C codegen-units` selon N ; la crate `jobserver` reçoit une implémentation Silex « client seul » qui rend N jetons locaux | à vérifier |
| Verrous de fichiers (`cargo`) | `File::lock` rend `Unsupported` (étape 4) ; correctif de `cargo` : verrou ignoré sur Silex, et **une seule construction à la fois par `/target`**, imposée par le shell (le shell refuse un second `cargo` sur le même dossier) | comportement de `cargo` à vérifier |
| Dépendances C de `cargo` (`curl`, `libgit2`, OpenSSL) | **décision : `cargo` construit sans réseau ni `git`** par une série de correctifs (fonctionnalités retirées, `--offline` imposé, sources vendues) ; si ces dépendances ne peuvent pas être retirées sans réécrire `cargo` (étude 5.1), repli : **`sbuild`**, pilote de construction à nous qui lit `Cargo.toml` et `Cargo.lock` (espaces de travail, dépendances par chemin et vendues, fonctionnalités, profils, `build.rs`, `--target`) et lance `rustc` comme `cargo` le ferait | décidé par l'étude 5.1 |
| Assembleur en ligne (`asm!`, `global_asm!`) du noyau et du chargeur | Cranelift les traite en confiant le texte assembleur à un assembleur externe (à vérifier) ; **décision : `silex-as`**, assembleur à nous, réduit au sous-ensemble x86-64 que le projet écrit, sur l'encodeur de la crate `iced-x86` (MIT — à vérifier) | à vérifier |
| Script d'édition de liens du noyau (`linker.ld`, `--orphan-handling=error`) | `wild` : prise en charge des scripts à vérifier ; repli : `xtask` place les sections du noyau par une description en Rust et `wild` reçoit des options simples | à vérifier |
| Chargeur UEFI (PE/COFF) | `wild` produit de l'ELF (à vérifier) ; **décision : `silex-pe`**, conversion ELF → PE32+ par `xtask` (sans dépendance), utilisée **aussi sur l'hôte** pour que les deux chemins soient identiques | — |
| Horodatages des fichiers (`cargo` reconstruit selon les dates) | silexfs garde création et modification en ns (étape 3, 8.3) | — |
| Environnement, dossier courant, processus, tuyaux | étape 4 | — |

## 5. Les outils de la boucle sur Silex

- **`edit`** : éditeur de texte du terminal (`std` + `silex-term`),
  sans mode : ouvrir, enregistrer, chercher, aller à la ligne, annuler,
  sélection au clavier, coloration minimale du Rust (mots-clés, chaînes,
  commentaires) ; UTF-8 ; localisé (étape 3, 14). Fichiers jusqu'à
  16 Mio.
- **`cargo`** (ou `sbuild`), **`rustc`**, **`wild`**, **`silex-as`** :
  livrés dans `/system/toolchain`, donnés en lecture seule.
- **`xtask` sur Silex** : il lance `cargo` par `std::process::Command`
  (variable `CARGO`) ; ses étapes en Rust pur tournent sur Silex :
  construction, rastérisation des icônes, compilation des catalogues et
  du CLDR, jetons du thème, conversion `silex-pe`, assemblage de
  l'**arborescence de démarrage** (fichiers du chargeur, du noyau, de
  l'image initiale) et de l'image du disque de données.
  **Restent sur l'hôte** : QEMU (lancement, scénarios, captures,
  injection), OVMF, le dossier vvfat de la partition de démarrage, la
  vérification complète (`cargo xtask check`, et l'intégration continue
  une fois le dépôt publié, après l'étape 6), les versions livrées (7.4).
- **Échange avec l'hôte** : le disque de données `virtio-blk` que l'hôte
  lit et écrit **machine arrêtée** par `xtask disk put/get` (étape 3,
  8.1) ; un dossier `/exchange` dans l'arbre de l'utilisateur est la
  convention. Pas d'autre canal avant l'étape 7.
- Shell : `run --ns /src=user/projets/silex --ns /target=… cargo build`
  (option `--ns` du shell, nouvelle à cette étape) ; un manifeste
  d'outil (`org.silex.toolchain`) déclare les quotas par défaut.

## 6. Modèle d'exécution

| Composant | Fils | État partagé et protection | Volontairement séquentiel | Mise à l'échelle ; sur un cœur | Tests de concurrence |
|---|---|---|---|---|---|
| `cargo` / `sbuild` | 1 fil d'ordonnancement + processus `rustc` en parallèle | graphe des unités, tenu par le seul fil d'ordonnancement | décision de ce qui est à reconstruire (empreintes, dates) : ordre déterministe | **`-j N` avec `N` = taille de réserve de `rt` (étape 3, 4.6) calculée sur le masque d'affinité et la part de processeur du quota**, jamais le nombre de cœurs de la machine ; mémoire : `cargo` réduit `N` pour que `N × mémoire estimée d'un rustc` tienne dans son quota (estimation = maximum observé dans `/target`, 1 Gio au départ) ; un cœur : `N = 1` | construction du projet entier sous `-smp 1` et `-smp 8`, résultats identiques |
| `rustc` | front-end à un fil (le front parallèle de `rustc` reste désactivé : instable, à revoir par mesure) ; génération de code Cranelift en parallèle par unité de code, `codegen-units` = part du `N` de `cargo` | celui de `rustc` (ses propres verrous, sur N18) | front-end | parallèle par unités de code ; un cœur : correct | tests de `rustc` (`ui`, une sélection) sous `-smp 4` |
| `wild` | parallèle par sa conception (à vérifier) ; borné par la même réserve | celui de `wild` | — | — | binaires comparés à ceux de l'hôte (7.3) |
| `edit` | 1 | aucun | tout | — | — |
| `rt::dl` | sans fil ; appelé sous un verrou de chargement global du processus | table des bibliothèques chargées, sous `Mutex` | le chargement (relocations puis `memory_protect`) | — | Miri sur l'analyse ELF ; tests sur l'hôte |

Les quotas sont la seule borne : une construction ne peut pas affamer le
reste du système (part de processeur, N13 ; mémoire, quota de pages ;
priorité « applications », N16) ; le terminal reste réactif pendant une
construction (preuve 5.4).

## 7. Silex construit Silex

### 7.1 Ce qui est construit

Sur Silex, par `xtask build --target-all`, depuis les sources copiées sur
le disque de données : le noyau (`x86_64-unknown-none`), le chargeur
(`x86_64-unknown-uefi` → par `silex-pe`), tout l'espace utilisateur
(`x86_64-unknown-silex`), avec `rustc` + Cranelift + `wild` + `silex-as`
hébergés sur Silex. L'arborescence de démarrage produite est écrite dans
`/exchange/boot`.

### 7.2 La preuve par démarrage

La machine est arrêtée ; l'hôte extrait `/exchange/boot` (`xtask disk
get`), en fait le dossier vvfat d'une nouvelle machine QEMU et y joue le
scénario de fin de l'étape 3 (`stage3`) et ceux de l'étape 4. QEMU ne
tourne pas dans Silex : cette étape-là reste sur l'hôte.

### 7.3 Ce que cela prouve, ce que cela ne prouve pas

- **Prouve** : Silex contient tout ce qu'il faut pour se reproduire
  (autonomie) ; c'est aussi un test de charge très fort du noyau, de
  `fs`, des processus, des fils, de la mémoire et de `std`.
- **Ne prouve pas** que les binaires sont « plus justes » : un même
  compilateur à la même version, avec le même moteur, produit le même
  genre de binaire où qu'il tourne. **Recompiler sur Silex n'est pas
  nécessaire à la correction** ; c'est la preuve d'autonomie. Cela ne
  prouve rien non plus contre un compilateur piégé (« trusting trust ») :
  la chaîne vient de l'hôte.
- **Reproductibilité** : les mêmes sources, construites par la même
  version de `rustc` avec **Cranelift** et `wild`, avec les mêmes options
  (`--remap-path-prefix`, `codegen-units` fixé, `SOURCE_DATE_EPOCH`,
  ordre des entrées trié), sur l'hôte Linux et sur Silex, donnent des
  **binaires identiques au bit près**, ou chaque différence est expliquée
  par `xtask repro-diff` (section par section) et corrigée ou documentée.
  La comparaison n'a de sens qu'à moteur égal : Cranelift contre
  Cranelift.

### 7.4 Versions livrées : LLVM ou Cranelift

Cranelift optimise moins que LLVM (à vérifier par la mesure de 5.7).
**Décision : les versions livrées restent construites sur l'hôte avec
LLVM** (performance, priorité 2, avant légèreté et qualité de la
chaîne). La sécurité (priorité 1) ne départage pas : les deux chaînes
viennent du même `rustc` construit sur l'hôte (7.3), et « une seule
chaîne » est un gain de simplicité, pas de confiance ; si une protection
appliquée par l'une manquait à l'autre (sondes de pile, par exemple — à
vérifier pour Cranelift), la sécurité l'emporterait sur la performance.
Les images construites sur Silex par Cranelift sont des artefacts de
preuve. On consigne à chaque jalon (CHANGELOG) la comparaison LLVM /
Cranelift (temps de démarrage, latences des scénarios, taille des
binaires). Si Cranelift reste à moins de 10 % sur toutes ces mesures,
les versions livrées passent à la construction sur Silex (gain : une
seule chaîne à tenir) — décision mécanique, sur mesure.

## 8. Ce que cette étape demande au noyau

Rien de nouveau : N17 (TLS), N18 (attente par adresse), N13, N14
(quotas de processeur), `memory_protect` (W^X du chargeur dynamique). La
mémoire physique de 8 Gio est prise en charge par l'allocateur de trames
et les tables du jalon 1.2 sans changement (scénario `big-memory`,
version 0.2.13) ; reste à vérifier au jalon 1.5 : des espaces d'adressage
de plusieurs Gio par processus.

## 9. Sécurité

- La chaîne d'outils ne reçoit que l'espace de noms de son projet ; une
  macro procédurale ou un `build.rs` malveillant (code exécuté à la
  construction) n'a que ces capacités, dans les quotas de la
  construction — **pas le dossier de l'utilisateur, pas le réseau**.
- `rt::dl` respecte W^X ; aucune page n'est jamais à la fois inscriptible
  et exécutable ; il ne charge que depuis `/target` et `/toolchain`.
- Les binaires construits sur Silex ne sont pas exécutés sans
  autorisation de plus que les autres programmes non installés
  (`run --dev`, étape 3).
- Code tiers de la chaîne (`rustc`, Cranelift, `cargo`, `wild`,
  `iced-x86`, `stacker`/`psm`, `memmap2`, `jobserver`, `libloading`,
  crates vendues) : espace utilisateur seulement, licence permissive
  vérifiée avant 5.1 (aucune licence à réciprocité), version figée,
  chaque crate listée et relue dans `docs/dependencies.md` comme toute
  dépendance tierce (étape 6, 7.6).

## 10. Cibles mesurables

| Mesure | Cible |
|---|---|
| `rustc hello.rs` (Cranelift + `wild`) sur Silex | < 1 s sous KVM |
| Construction de tout l'espace utilisateur sur Silex, 8 cœurs, 8 Gio | < 3 × le temps de la même construction Cranelift sur l'hôte (à mesurer) |
| Mémoire de pointe d'une construction de l'espace utilisateur | < 6 Gio (quota) |
| Latence de frappe dans le terminal pendant la construction | p99 < 16 ms |
| Différences de reproductibilité inexpliquées | 0 |

## 11. Jalons

L'étape 4 finit à 0.26.0 ; le jalon 5.N donne 0.(26+N).0.

| Jalon | Version | Contenu | Preuve (scénario QEMU automatique) |
|---|---|---|---|
| 5.1 | 0.27.0 | **Étude de faisabilité** : construire sur l'hôte (`x.py`, hôte `x86_64-unknown-silex`) `rustc` + Cranelift, `wild`, `cargo` ; inventaire chiffré des correctifs ; décisions des « à vérifier » de la section 4. **Repli décidé d'avance** : `sbuild` si `cargo` exige plus de 3 000 lignes de correctifs ; `silex-as` si Cranelift exige un assembleur externe ; si `rustc` lui-même ne peut pas tourner sur Silex sans une couche POSIX, on passe à l'ordre B décidé d'avance (README, 2.3 : bureau en compilation croisée depuis l'hôte, sans changement de code) et le propriétaire en est informé | scénario `rustc-version` : `rustc -vV` affiche `host: x86_64-unknown-silex` ; rapport d'étude consigné dans `docs/` |
| 5.2 | 0.28.0 | `rustc` + Cranelift + `wild` sur Silex, sans macros procédurales | scénario `hello-on-silex` : dans le shell, `rustc hello.rs` puis `./hello` → `Bonjour depuis Silex, compilé sur Silex` ; temps consigné |
| 5.3 | 0.29.0 | `rt::dl`, macros procédurales ; `edit` | scénario `proc-macro` : une crate qui dérive `serde::Serialize` (vendue) se compile et s'exécute sur Silex ; scénario `edit` : frappes injectées → fichier enregistré, vérifié par `xtask disk get` |
| 5.4 | 0.30.0 | `cargo` hors ligne (ou `sbuild`), `build.rs`, espaces de travail, quotas de construction | scénario `cargo-build` : un projet de 3 crates avec `build.rs` et dépendances vendues se construit ; `-j` égal à la réserve calculée ; latence du terminal p99 < 16 ms pendant la construction ; construction refusée au-delà du quota mémoire avec message localisé et code `quota.memory` |
| 5.5 | 0.31.0 | `xtask` sur Silex ; tests des crates de logique exécutés sur Silex | scénario `xtask-on-silex` : `xtask build --user` construit tout l'espace utilisateur ; `cargo test` des crates pures (`silex-heap`, `silex-fs`, `silex-l10n`…) passe sur Silex |
| 5.6 | 0.32.0 | **Silex construit Silex** : noyau, chargeur (`silex-pe`), espace utilisateur | scénario `self-host` : construction sur Silex → `/exchange/boot` → l'hôte démarre cette arborescence dans une nouvelle machine → scénarios `stage3` et `std-tests` réussis |
| 5.7 | 0.33.0 | Reproductibilité et comparaison LLVM / Cranelift | scénario `repro` : empreintes SHA-256 des binaires construits sur l'hôte (Cranelift) et sur Silex identiques, ou liste vide de différences inexpliquées par `xtask repro-diff` ; mesures de 7.4 consignées |

À la fin de l'étape : Silex est un **système minimal viable** — il se
construit lui-même.

## 12. Laissé aux plans

- Liste exacte des correctifs de `rustc`, `cargo`, `wild`, `jobserver`,
  `libloading`, `stacker`.
- Format de `silex-as` (sous-ensemble d'instructions et de directives).
- Contenu de `/system/toolchain` et sa taille sur le disque.

## 13. Risques

| N° | Risque | Parade |
|---|---|---|
| R1 | Les dépendances de `rustc` supposent `unix` ou `windows` partout | inventaire chiffré à 5.1 ; correctifs locaux ; repli d'ordre des étapes décidé d'avance (5.1) |
| R2 | `cargo` non séparable de ses dépendances C | `sbuild` |
| R3 | Cranelift ne traite pas tout l'assembleur du noyau | `silex-as` ; en dernier lieu, le noyau garde son assembleur dans `global_asm!` en fichiers `.s` assemblés par `silex-as` |
| R4 | Mémoire : les grosses crates dépassent 6 Gio | `codegen-units` et `-j` réduits par `cargo` (6) ; machine à 16 Gio pour la preuve 5.6 seulement |
| R5 | Non-reproductibilité (ordre de parallélisme, chemins) | options fixées en 7.3 ; `repro-diff` |
| R6 | Construction trop lente pour développer le bureau sur Silex | mesures consignées ; la compilation croisée depuis l'hôte reste possible à tout moment, mêmes sources |

## 14. Points à vérifier

- `wild` : licence, formats produits (ELF seulement ?), scripts d'édition de liens, bibliothèques partagées, parallélisme, déterminisme.
- `rustc_codegen_cranelift` : prise en charge de `asm!` et `global_asm!`, recours à un assembleur externe, déroulement (`panic = unwind`), cibles `x86_64-unknown-none` et `-uefi`, sondes de pile (7.4).
- Choix du moteur Cranelift sans option instable (`-Zcodegen-backend`) : moteur par défaut de la chaîne reconstruite par `x.py` (réglage de construction), sur l'hôte comme sur Silex.
- Construction statique de `rustc` (sans `librustc_driver` partagé) par `x.py`.
- Forme des macros procédurales (liaison de `std`) et symboles qu'elles importent.
- `stacker` / `psm` sur une plate-forme inconnue ; `memmap2` dans `rustc_metadata`.
- Dépendances C de `cargo` et possibilité de les retirer ; comportement de `cargo` quand le verrou de fichier rend `Unsupported`.
- Crate `iced-x86` : licence, encodeur utilisable en `no_std`.
- Espaces d'adressage de plusieurs Gio par processus (jalon 1.5) ; les
  8 Gio de mémoire physique sont vérifiés depuis 0.2.13.
