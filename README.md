# Silex

[![CI](https://github.com/yrbane/silex/actions/workflows/ci.yml/badge.svg)](https://github.com/yrbane/silex/actions/workflows/ci.yml)

Un système d'exploitation écrit de zéro en Rust : micro-noyau à capacités,
léger, rapide, sans couche de rétrocompatibilité.

**État : 0.0.70 — jalon 1.1 en cours.** Silex démarre sous QEMU : le
chargeur UEFI propose dans un menu les autres systèmes connus du
micrologiciel (et sait les lancer), puis charge le noyau, qui affiche sur le port série sa bannière, la
mémoire utilisable et le résultat de ses contrôles de pagination, puis
arrête la machine. `cargo xtask check`
enchaîne formatage, clippy, tests, vérification du manuel, Miri et les
scénarios QEMU ; `cargo xtask bump <X.Y.Z>` change la version partout où
elle est écrite (hors `CHANGELOG.md`) ; `cargo xtask
build|run|test|dist` exige QEMU et OVMF (`SILEX_OVMF_CODE` /
`SILEX_OVMF_VARS` pour indiquer un OVMF hors des emplacements usuels,
`SILEX_TEST_TIMEOUT` pour le délai en secondes, `SILEX_NO_KVM=1` pour
imposer l'émulation TCG même quand KVM est utilisable ; une valeur de ces
variables qui n'est pas de l'Unicode valide est refusée, sauf pour les
chemins d'OVMF, lus tels quels). `cargo xtask test
--slow` lance les seuls scénarios lents, exclus de `test` et de `check` :
`watchdog` (environ 6 minutes) vérifie que le menu, arrêté, n'est pas
interrompu par le chien de garde du firmware (5 minutes) ; l'intégration
continue (`.github/workflows/ci.yml`) le lance après `check`. `cargo xtask test <nom>…` ne lance que les
scénarios nommés (lents compris) et `cargo xtask test --list` les énumère ;
`cargo xtask check --changed [<git-ref>]` ne lance que ce que les fichiers
modifiés peuvent toucher : c'est une boucle rapide, `cargo xtask check`
complet reste exigé avant chaque commit. Le document de conception décrit l'architecture, la feuille de route
et le détail de la première étape (le noyau) :

- [Conception d'ensemble et étape 1](docs/design/2026-12-07-silex-os-design.md)

## Manuel

Le [manuel HTML](docs/manual/index.html) réunit les guides de l'utilisateur,
de l'administrateur et du développeur, ainsi qu'une référence des messages,
commandes et variables ; il s'ouvre directement dans un navigateur, sans
ressource externe.

## Objectif

Démarrer sur un bureau graphique avec gestionnaire de fichiers, terminal,
réseau, SSH et compilateur Rust — le tout dans des processus isolés qui ne
peuvent agir que sur ce qu'on leur a explicitement confié.

## Feuille de route

| Étape | Contenu | État |
|---|---|---|
| 1 | Noyau : mémoire, fils, messages, capacités | en cours (jalon 1.1) |
| 2 | Bus PCI et pilotes virtio | à faire |
| 3 | Système de fichiers, terminal | à faire |
| 4 | Compositeur, bureau, gestionnaire de fichiers | à faire |
| 5 | Pile réseau, SSH | à faire |
| 6 | Bibliothèque standard Rust, `rustc` | à faire |

L'étape 1 est découpée en huit jalons ; le jalon 1.N donne la
version 0.N.0 :

| Jalon | Contenu | État |
|---|---|---|
| 1.1 | Espace de travail, `xtask`, chargeur UEFI et menu de démarrage, noyau qui écrit sur le port série, banc de test QEMU | en cours (versions 0.0.x, publié en 0.1.0) |
| 1.2 | Allocateur de pages physiques, tables de pages, tas du noyau | à faire |
| 1.3 | GDT, IDT, exceptions, APIC local, minuterie | à faire |
| 1.4 | Objets du noyau, table de capacités, quotas | à faire |
| 1.5 | Mode utilisateur, appels système, processus, ordonnanceur | à faire |
| 1.6 | Messages, mémoire partagée, notifications, interruptions | à faire |
| 1.7 | `init`, manifeste, surveillance et relance | à faire |
| 1.8 | Plusieurs cœurs (SMP) | à faire |

## Limites connues

- Validé sous QEMU et OVMF seulement ; le chargeur n'est pas signé et ne
  démarre donc pas sur une machine où Secure Boot est activé.
- Disques clonés : une entrée de démarrage en forme courte (nœud « Hard
  Drive » puis fichier, comme l'écrivent Windows et `efibootmgr`) est
  lancée depuis la première partition qui porte le même nœud (même GUID ou
  même signature MBR, mêmes numéro, début et taille). Deux disques copiés
  bloc à bloc ont des partitions identiques : c'est alors la première
  trouvée par le firmware qui démarre, peut-être celle de l'autre disque.
- Pagination à 5 niveaux : un firmware qui l'a activée (`CR4.LA57`) est
  refusé (`boot: error: unsupported paging mode`), le chargeur ne
  construisant que des tables à 4 niveaux. Ce refus est prouvé par le
  scénario `la57`, qui marque `LA57` dans le `CR4` lu (l'OVMF de QEMU
  n'active jamais ce mode) ; la lecture matérielle de `CR4` sur un firmware
  réellement en 5 niveaux n'est pas éprouvée.
- Reconnaissance de Silex dans le menu : une entrée est prise pour Silex
  si elle désigne son fichier (en général `\EFI\BOOT\BOOTX64.EFI`) sur sa
  partition. Deux cas restent imparfaits :
  - une entrée sans nœud « Hard Drive » (sans partition) dont le fichier
    est celui de Silex est cachée comme si c'était Silex, même si elle
    désigne un autre support ;
  - si le firmware ne donne pas la partition du chargeur, une entrée qui
    désigne ce fichier sur une partition est proposée : Silex peut alors
    figurer dans son propre menu (le choisir relance Silex).

## Licence

Double licence, au choix : [MIT](LICENSE-MIT) ou
[Apache-2.0](LICENSE-APACHE).
