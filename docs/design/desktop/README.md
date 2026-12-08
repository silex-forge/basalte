# Bureau de Silex : charte graphique et maquettes

Ce dossier contient la direction artistique et la charte graphique de l'environnement de bureau de Silex (étape 6 de la feuille de route, après la bibliothèque standard et le compilateur ; le bureau est développé sur Silex même), avec des maquettes HTML statiques.

## Contenu

| Chemin | Ce que c'est |
|---|---|
| `charte.md` | La charte, en français : intention, principes, couleurs et schémas, typographie, grille, icônes, composants et états, sécurité visible (demandes, indicateurs, sélecteur, pare-feu, stockage), applications, réglages, mouvement, localisation, rédaction, besoins de la boîte à outils, exclusions, choix à confirmer. |
| `tokens.toml` | Les jetons de conception (couleurs des deux thèmes et des six schémas, dimensions, polices, icônes, règles de longueur, mouvement). **Source versée**, dérivée des fichiers ci-dessous ; c'est ce que lit la boîte à outils. Mode de chargement : en tête du fichier et dans `charte.md` § 13.4. |
| `outils/sources.toml` | **Source versée.** Les entrées de couleur : clartés de la base neutre, teintes et chromas de chaque schéma. On ajoute un schéma ici. |
| `outils/dimensions.toml` | **Source versée.** Géométrie, polices, icônes, règles de longueur, mouvement ; recopié dans `tokens.toml`. |
| `outils/retouches.toml` | **Source versée.** Les retouches déclarées des icônes IconPark (règle des trois couleurs, `charte.md` § 5.2) ; c'est aussi la mention des modifications exigée par l'Apache-2.0. |
| `outils/construire.py` | **Outil de documentation, pas étape de construction.** Dérive les couleurs (OKLCH, contrastes WCAG garantis), écrit `tokens.toml` et `mockups/tokens.css`, injecte les tableaux de contraste dans `charte.md`, applique aux icônes IconPark les retouches et la règle du cœur puis les recolore (échec si une icône multicolore n'a pas ses trois couleurs), assemble les maquettes depuis `mockups/src/` et refuse tout effet CSS que le compositeur sur processeur ne sait pas faire. Python 3.11+, bibliothèque standard seulement. Au premier jalon du bureau, cette dérivation passe dans l'outil de construction du projet (`xtask`, Rust) ; le dépôt de Silex ne dépendra pas de Python. |
| `outils/capturer.sh` | Reconstruit, puis capture chaque maquette en PNG avec Chromium sans interface. |
| `mockups/bureau-sombre.html`, `bureau-clair.html` (générées, non versées) | Le bureau à 1440 × 900 : panneau, Fichiers, Terminal, notification. |
| `mockups/composants.html` (générée) | Tous les composants dans tous leurs états, les deux thèmes côte à côte, une bande par schéma et la bande de localisation (français, anglais, allemand, pseudo-langue, japonais). |
| `mockups/schemas.html` (générée) | La même petite scène dans les six schémas, en sombre et en clair : la preuve de la règle trichrome. |
| `mockups/autorisations.html` (générée) | Demande d'autorisation avec indicateurs d'usage, sélecteur de fichiers, demande du pare-feu (une seule demande à l'écran par scène). |
| `mockups/parametres.html` (générée) | Réglages : une application (autorisations, pare-feu, stockage avec export et réinitialisation, ressources), le pare-feu, langue et région. |
| `mockups/src/` | **Sources versées** : gabarits des maquettes (ne pas ouvrir directement). |
| `mockups/silex.css`, `mockups/tokens.css` | Styles des composants (écrits à la main, versés) et variables générées (non versées). |
| `mockups/captures/` | Les captures PNG de toutes les maquettes, produites par `outils/capturer.sh` ; non versées : elles se régénèrent et ne sont pas reproductibles à l'octet près d'une version de Chromium à l'autre. |
| `mockups/icons/iconpark/` | Les 73 SVG IconPark utilisés, intacts, sous leurs noms d'origine, avec `LICENSE` (Apache-2.0). |
| `mockups/icons/NOTICE` | Origine, commit, date de copie, licence et liste des modifications des icônes. |
| `mockups/fonts/` | Atkinson Hyperlegible Next et JetBrains Mono (polices variables) avec leurs licences SIL OFL et un `NOTICE` d'origine. |

## Voir les maquettes

Les pages ne sont pas versées : les construire d'abord (`python3 -I outils/construire.py`, depuis ce dossier), puis ouvrir les fichiers `mockups/*.html` dans un navigateur. Ils n'ont ni script ni ressource externe.

`autorisations.html` et `parametres.html` contiennent plusieurs scènes de 1440 × 900. On en choisit une par l'ancre de l'adresse :
- `autorisations.html#demande-sombre`, `#demande-clair`, `#selecteur-sombre`, `#selecteur-clair`, `#parefeu-sombre`, `#parefeu-clair` ;
- `parametres.html#application-sombre`, `#application-clair`, `#parefeu-sombre`, `#parefeu-clair`, `#langue-sombre`, `#langue-clair`.

Sans ancre, la page montre la liste des scènes, puis toutes les scènes à la suite.

Ou produire les captures (`sh outils/capturer.sh`, Chromium requis) et les regarder dans `mockups/captures/` :
- `bureau-sombre.png`, `bureau-clair.png` ;
- `autorisations-demande-{sombre,clair}.png`, `autorisations-selecteur-{sombre,clair}.png`, `autorisations-parefeu-{sombre,clair}.png` ;
- `parametres-application-{sombre,clair}.png`, `parametres-parefeu-{sombre,clair}.png`, `parametres-langue-{sombre,clair}.png` ;
- `composants.png` (page longue, les deux thèmes côte à côte), `schemas.png` (six schémas, sombre et clair).

## Reconstruire

```sh
python3 -I outils/construire.py          # jetons, CSS, maquettes, tableaux de la charte
python3 -I outils/construire.py --table  # affiche aussi les tableaux de contraste
sh outils/capturer.sh                    # reconstruit puis recapture tout (Chromium requis)
```

La construction s'arrête en erreur (« DÉFAUT ») si un contraste n'atteint pas son seuil, si une icône dessinée en multicolore n'a pas les trois couleurs du schéma, ou si une maquette utilise un effet interdit : flou, dégradé, opacité, transformation, rayon, ombre floue, animation, ressource externe, script. Elle affiche le compte des icônes à trois couleurs avant et après retouche.

## Provenance et licences

| Élément | Amont | Version | Copié le | Licence | Modifications |
|---|---|---|---|---|---|
| Icônes (73 SVG) | `bytedance/IconPark`, `source/` | commit `8dc132da4c85671ba6a5962c87aa2bdafbf158e9` (24 février 2023, dernier du dépôt) | 7 décembre 2026 | Apache-2.0 (`mockups/icons/iconpark/LICENSE`) | Fichiers intacts (identiques à l'amont, empreintes Git vérifiées). À la construction : recoloration, retouches de `outils/retouches.toml` (7 icônes), règle du cœur (10 icônes). Détail dans `mockups/icons/NOTICE`. |
| Atkinson Hyperlegible Next | `google/fonts`, `ofl/atkinsonhyperlegiblenext/` | 2.001 ; commit `afbb27a87bc4be2b0005e17c144831438e82ab37` (18 novembre 2026) | 7 décembre 2026 | SIL OFL 1.1 | Aucune (licence renommée `OFL-AtkinsonHyperlegibleNext.txt`). |
| JetBrains Mono | `google/fonts`, `ofl/jetbrainsmono/` | 2.211 ; commit `5b2a790a0441798066e4271b1052c4aa2237eeee` (2 décembre 2026) | 7 décembre 2026 | SIL OFL 1.1 | Aucune (licence renommée `OFL-JetBrainsMono.txt`). |

Attribution à afficher dans « À propos » : « Icônes : IconPark, © ByteDance, licence Apache-2.0, modifiées par Silex. »

Le reste de ce dossier suit la licence de Silex (MIT ou Apache-2.0). Le fichier `NOTICE` à la racine du dépôt reprend ces mentions.

## Plus tard

Au premier jalon du bureau (6.1), les icônes et les polices deviennent des ressources du système (`assets/`, avec leurs licences et leurs `NOTICE`), et la dérivation des jetons, le contrôle des contrastes et la préparation des icônes passent dans `xtask`, en Rust. D'ici là, Python et Chromium ne servent qu'à ce dossier : `cargo xtask check` n'en demande aucun.
