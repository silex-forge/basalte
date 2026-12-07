# Changelog

## 0.0.6 — 2026-12-07 · « Lecture des exécutables ELF64 »

- Nouvelle crate `silex-elf` (`lib/elf`, `no_std`, sans `unsafe`) : lecture d'un
  exécutable ELF64 x86-64 petit-boutiste de type `ET_EXEC`, point d'entrée et
  segments `PT_LOAD` (adresse, taille en mémoire, données, permissions).
- Erreurs typées `ElfError` avec `Display` en anglais, réutilisable par le
  chargeur ; aucune indexation ni arithmétique d'offset pouvant paniquer.
- Premier passage réel de l'étape Miri de `cargo xtask check`.

## 0.0.5 — 2026-12-07 · « Miri au bon endroit »

- `cargo xtask check` : les paquets testés sous Miri sont nommés
  `silex-<dossier>` (et non le nom du dossier) ; la liste des étapes est une
  fonction pure des dossiers `lib/*`, testée.
- `lib/` est résolu depuis la racine de l'espace de travail, pas depuis le
  dossier courant ; l'étape Miri est sautée quand la liste est vide.
- README : état corrigé (le code de l'espace de travail existe).

## 0.0.4 — 2026-12-07 · « Espace de travail »

- Espace de travail Cargo (résolveur 3, édition 2024, Rust 1.96.0 figé) avec
  lints `unsafe` au niveau de l'espace de travail.
- Commande `cargo xtask check` : formatage, clippy, tests, puis Miri sur les
  crates `lib/*` (étape sautée tant qu'il n'y en a aucune), nightly figé.
- `docs/dependencies.md` : aucune dépendance tierce, raison du nightly Miri.

## 0.0.3 — 2026-12-07 · « Cohabiter »

- Conception : le chargeur doit pouvoir lancer les autres systèmes présents
  sur la machine (entrées de démarrage UEFI, menu texte, passage de relais
  par `LoadImage` / `StartImage`).
- Plan du jalon 1.1 : deux tâches ajoutées (logique du menu, intégration et
  scénarios QEMU), renumérotation des versions.

## 0.0.2 — 2026-12-07 · « Plan du jalon 1.1 »

- Plan d'implémentation du jalon 1.1 : espace de travail, chargeur UEFI,
  noyau minimal sur port série, banc de test QEMU, CI et publication.
- Conception : patrons de conception retenus, décisions de nom, de licence et
  de dépôt public.

## 0.0.1 — 2026-12-07 · « Première pierre »

- Document de conception : architecture d'ensemble (micro-noyau à capacités),
  feuille de route en six étapes, détail de l'étape 1 (noyau) en huit jalons.
- README, double licence MIT + Apache-2.0.
