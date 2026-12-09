# Jalon 1.2 — mémoire du noyau

**Objectif :** le noyau gère lui-même la mémoire : allocateur de trames
physiques, gestion de ses propres tables de pages, tas du noyau.

**Conception :** `docs/design/2026-12-07-silex-os-design.md` (sections 4.6,
4.7, 6.2 jalon 1.2, 6.3).

**Version livrée :** 0.2.0. Chaque commit intermédiaire prend la version de
correctif suivante (0.1.1, 0.1.2, …).

## Contraintes générales

Celles du jalon 1.1 restent en vigueur : Rust stable épinglé, noyau sans
dépendance tierce, `#![forbid(unsafe_code)]` dans les crates de logique,
commentaire `// SAFETY:` sur chaque bloc `unsafe`, tests écrits avant le
code, `cargo xtask check` vert avant chaque commit, manuel et README mis à
jour dans le même commit que ce qu'ils décrivent.

## Décisions

- **Allocateur de trames : buddy binaire**, ordres 0 à 10 (4 Kio à 4 Mio),
  dans une nouvelle crate de logique `lib/frame-alloc` (`basalte-frame-alloc`),
  sans `unsafe`, testée sur l'hôte et sous Miri. Ses métadonnées (un octet
  d'état par trame et les listes libres, chaînées par indice de trame) vivent
  dans un tampon fourni par l'appelant : la crate n'alloue rien et ne lit
  aucune mémoire physique. Raison : fusion et découpage en temps
  logarithmique, pages de 2 Mio disponibles pour la suite, et aucune
  métadonnée écrite dans les trames libres (une trame libre n'est jamais
  lue).
- **Amorçage :** le noyau calcule la taille des métadonnées d'après la plus
  haute adresse `Usable` de la carte, les place dans la première région
  `Usable` assez grande (accès par la projection physique), puis rend à
  l'allocateur chaque région `Usable`, moins les métadonnées. Les trames du
  noyau, de sa pile, de `BootInfo` et des tables de pages ne sont pas
  `Usable` : elles ne lui sont jamais données.
- **Trames mises à zéro à l'allocation** (`alloc_zeroed`), jamais à la
  libération : une trame qui sort de l'allocateur ne laisse rien fuir.
- **Tables de pages du noyau :** le noyau projette et retire des pages dans
  son espace d'adressage avec `basalte-paging`, en prenant ses tables dans
  l'allocateur de trames. Toute projection respecte W^X ; retirer une
  projection invalide le TLB (`invlpg`).
- **Tas du noyau :** région virtuelle fixe `KERNEL_HEAP_BASE` (dans la moitié
  haute, hors du noyau, de sa pile et de la projection physique), agrandie
  à la demande par pages de 4 Kio jusqu'à `KERNEL_HEAP_MAX` (16 Mio pour ce
  jalon). Allocateur par classes de taille (puissances de deux de 16 octets
  à 2 Kio, listes libres par classe) et, au-delà, pages entières. La logique
  de classement vit dans une crate de logique `lib/heap` (`basalte-heap`)
  testée sur l'hôte ; le noyau fournit l'enveloppe `GlobalAlloc`. Une
  allocation impossible renvoie nul : le noyau n'active pas `alloc` avec un
  gestionnaire qui panique en silence — `alloc_error_handler` par défaut,
  panique avec message.
- **Verrou :** un verrou tournant simple autour de l'allocateur de trames et
  du tas (un seul cœur jusqu'au jalon 1.8, interruptions masquées jusqu'au
  jalon 1.3), dans le noyau.
- **Compteurs :** l'allocateur de trames tient le nombre de trames libres et
  totales ; le noyau les écrit sur le port série.

## Sortie série attendue

Après les lignes `paging:` du jalon 1.1 et avant `boot: ok` :

```
frames: <n> free of <m>
heap: ok
```

`frames:` est écrite une fois l'allocateur amorcé. `heap: ok` est écrite
après un autotest fait à chaque démarrage : allouer et libérer des blocs de
plusieurs classes et un bloc de plusieurs pages, vérifier que le nombre de
trames libres est revenu à sa valeur de départ moins les pages gardées par
le tas.

## Preuves

- Tests de l'hôte et Miri : `basalte-frame-alloc` (allocation, libération,
  fusion des compagnons, épuisement, double libération refusée, région non
  alignée, ordre trop grand, tests par propriétés avec un générateur
  déterministe maison) ; `basalte-heap` (classes, réutilisation, alignements
  jusqu'à 4 Kio, épuisement).
- Scénarios QEMU : `boot` attend les deux nouvelles lignes ; nouveau
  scénario `oom` (fonctionnalité de test du noyau qui alloue jusqu'à
  l'épuisement et vérifie un refus propre, puis que tout est rendu) ;
  nouveau scénario `heap-guard` si un débordement du tas au-delà de
  `KERNEL_HEAP_MAX` peut être montré par un refus propre.
- Les scénarios existants passent sans modification de leur sens, avec et
  sans KVM.

## Tâches

1. `basalte-frame-alloc` : crate, tests, implémentation.
2. Amorçage dans le noyau, ligne `frames:`, scénario `boot` mis à jour.
3. Projection et retrait de pages par le noyau (tables prises dans
   l'allocateur), avec tests de l'hôte dans `basalte-paging` pour ce qui
   manque.
4. `basalte-heap`, enveloppe `GlobalAlloc`, autotest, ligne `heap: ok`,
   scénarios `oom` et `heap-guard`.
5. Manuel (guide du développeur : mémoire du noyau ; référence : nouvelles
   lignes et constantes), README, conception (6.1 : nouvelles lignes ;
   6.3 : décisions ci-dessus), feuille de route, version 0.2.0.
