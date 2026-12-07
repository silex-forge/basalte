# Silex

Un système d'exploitation écrit de zéro en Rust : micro-noyau à capacités,
léger, rapide, sans couche de rétrocompatibilité.

**État : 0.0.10 — jalon 1.1 en cours.** Les briques de la chaîne de
démarrage sont construites et testées sur l'hôte (`cargo xtask check` :
formatage, clippy, tests, Miri) ; rien ne démarre encore. Le document de conception décrit l'architecture, la feuille de route et le détail de la
première étape (le noyau) :

- [Conception d'ensemble et étape 1](docs/design/2026-12-07-silex-os-design.md)

## Objectif

Démarrer sur un bureau graphique avec gestionnaire de fichiers, terminal,
réseau, SSH et compilateur Rust — le tout dans des processus isolés qui ne
peuvent agir que sur ce qu'on leur a explicitement confié.

## Feuille de route

| Étape | Contenu | État |
|---|---|---|
| 1 | Noyau : mémoire, fils, messages, capacités | à faire |
| 2 | Bus PCI et pilotes virtio | à faire |
| 3 | Système de fichiers, terminal | à faire |
| 4 | Compositeur, bureau, gestionnaire de fichiers | à faire |
| 5 | Pile réseau, SSH | à faire |
| 6 | Bibliothèque standard Rust, `rustc` | à faire |

## Licence

Double licence, au choix : [MIT](LICENSE-MIT) ou
[Apache-2.0](LICENSE-APACHE).
