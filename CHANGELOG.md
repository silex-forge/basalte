# Changelog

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
