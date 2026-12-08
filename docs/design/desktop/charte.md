# Silex : direction artistique et charte graphique du bureau

Version de charte 0.1.0 du 7 décembre 2026, adoptée le 8 décembre 2026. Ce document s'adresse à deux lecteurs : la personne qui écrira la boîte à outils graphique de Silex (rendue sur le processeur) et la personne qui fera évoluer le thème. Les sources versées sont `outils/sources.toml` (couleurs) et `outils/dimensions.toml` (le reste), avec `tokens.toml` qui en est dérivé et que lit la boîte à outils. Les tableaux de contraste plus bas sont générés par `outils/construire.py` et réinjectés ici. Ce script Python est un outil de documentation, pas une étape de construction : au premier jalon du bureau, la dérivation des couleurs, la vérification des contrastes et la préparation des icônes passent dans l'outil de construction du projet (`xtask`, en Rust), pour que Silex se construise sans Python (13.4).

Maquettes : gabarits versés dans `mockups/src/` ; les pages `mockups/*.html` et les captures `mockups/captures/*.png` sont produites par `outils/construire.py` et `outils/capturer.sh` et ne sont pas versées (on les régénère, voir le README de ce dossier). Le texte renvoie aux captures par leur nom ; chaque nom correspond à une page et à une ancre de maquette.

---

## 0. L'intention, en trois phrases

Silex est une pierre taillée : des surfaces minérales neutres, nettes et opaques, coupées à angles vifs, sur lesquelles une seule étincelle de couleur désigne ce qui est actif, choisi ou focalisé. Tout ce que le système affirme (qui est cette fenêtre, ce qu'elle a le droit de faire, ce qu'elle vous demande) est dessiné par le système lui-même, dans un langage visuel qu'une application ne peut pas imiter. L'interface est complète sans animation, sans transparence et sans processeur graphique, lisible par tous et traduisible dans toutes les langues.

## 1. Principes

Cinq principes ; chacun dit ce qu'il interdit. En cas de doute, ils tranchent.

| # | Principe | Ce qu'il interdit |
|---|---|---|
| 1 | **Une seule étincelle.** La couleur d'accent du schéma (`encre`, `accent`) ne marque que l'état : actif, choisi, focalisé, principal. Le reste est neutre. Les icônes portent les trois couleurs du schéma, mais pas les surfaces. | Les fonds colorés décoratifs, les dégradés, deux couleurs d'accent sur un même écran, la couleur d'accent sur un texte qui n'est pas interactif. |
| 2 | **La pierre est opaque.** Toute surface est un aplat opaque, découpé à pans à 45°. Une seule ombre : la « strate », un aplat décalé. | Le flou (y compris d'arrière-plan), la transparence partielle, les dégradés, les ombres floues, les rotations, les échelles fractionnaires, les coins arrondis. |
| 3 | **Le système signe ce qu'il dit.** Barre de titre, demandes d'autorisation, sélecteur de fichiers, indicateurs d'usage et pare-feu sont dessinés dans la couche système du compositeur (par le compositeur, ou par l'application système `picker` pour le sélecteur), à la demande du courtier d'autorisations, avec le cadre `cadre_systeme`, la bande « Silex » et le repère personnel. | Qu'une application dessine sa propre barre de titre, utilise `cadre_systeme`, la bande système ou le bouclier ; qu'un texte fourni par une application apparaisse sans guillemets ni attribution dans une surface système. |
| 4 | **Jamais la couleur seule.** Tout état porte aussi une forme : icône, trait, marque, libellé, graisse. | Un état signalé uniquement par une teinte (vert = permis, rouge = refusé) ; une puce sans icône ; un focus sans anneau. |
| 5 | **Le texte décide de la taille.** Aucune mise en page ne suppose une longueur de texte : les composants grandissent, passent à la ligne ou tronquent avec infobulle, selon la règle de la section 11. | Les largeurs fixes calculées sur le français ; un texte dans une image ou une icône ; les phrases assemblées par concaténation ; « gauche » et « droite » dans les jetons (on dit début et fin). |

---

## 2. Couleur

### 2.1 La base neutre

Une seule base minérale, grise et froide (teinte OKLCH 250), commune à tous les schémas. Les clartés sont fixées dans `outils/sources.toml` ; la chroma est 0,012 en sombre et 0,005 en clair (en clair, plus de chroma bleuit le papier). Le sombre n'est pas noir : son bureau est à L 0,225, pour éviter le contraste brutal et l'effet « console ».

| Jeton | Rôle | Sombre | Clair |
|---|---|---|---|
| `bureau` | fond du bureau, derrière les fenêtres | `#181C21` | `#CDD0D2` |
| `motif` | anneaux conchoïdaux du fond (statiques) | `#1F2329` | `#C3C6C9` |
| `surface` | fond des fenêtres, barres latérales, cartes | `#1F2329` | `#F4F7FA` |
| `champ` | intérieur des champs, listes, terminal | `#191D22` | `#FFFFFF` |
| `eleve` | menus, infobulles, notifications, dialogues | `#282D32` | `#FFFFFF` |
| `survol` | ligne ou bouton survolé | `#32373D` | `#E5E8EB` |
| `systeme` | barres de titre, panneau, bandes système | `#2D3238` | `#E2E5E8` |
| `bordure` | séparateurs, contour des surfaces | `#3F444A` | `#D0D3D6` |
| `bordure_forte` | contour des contrôles (≥ 3:1) | `#7B8187` | `#7B7D80` |
| `strate` | l'ombre unique | `#080D11` | `#9C9FA1` |
| `texte` | texte courant | `#E7EEF5` | `#1B1D1F` |
| `texte_doux` | texte secondaire, légendes | `#B0B7BD` | `#505355` |
| `texte_inactif` | contrôle inactif (exempté WCAG, voir 2.6) | `#6F757B` | `#8A8C8F` |
| `cadre_systeme` | **réservé** : cadre des surfaces système | `#E7EEF5` | `#1B1D1F` |

États, communs à tous les schémas :

| Jeton | Rôle | Sombre | Clair |
|---|---|---|---|
| `danger` | erreur, action destructive, limite atteinte | `#F47B74` | `#B02A2D` |
| `sur_danger` | texte sur `danger` | `#181C21` | `#FFFFFF` |

Il n'y a pas de vert « succès » ni de jaune « avertissement » : un succès est un texte neutre avec l'icône `Character/check` ; un avertissement est un texte neutre avec `Character/attention`. Cela garde l'étincelle unique et évite les paires rouge/vert.

### 2.2 Les schémas de couleur

Un schéma, c'est quatre teintes OKLCH (et leur chroma) : l'accent, puis les trois couleurs des icônes. Tout le reste est dérivé par une règle (2.3). Ajouter un schéma = six lignes dans `outils/sources.toml`, puis reconstruire : les contrastes sont garantis par la construction, qui échoue si un seuil n'est pas atteint.

| Schéma (id) | Idée | Accent h / C | Corps h / C | Traits h / C | Cœur h / C |
|---|---|---|---|---|---|
| **Étincelle** (`etincelle`, par défaut) | l'étincelle orange sur le silex bleu-gris | 68 / 0,165 | 70 / 0,15 | 255 / 0,12 | 250 / 0,06 |
| Malachite (`malachite`) | vert de malachite, veines de cuivre | 158 / 0,13 | 158 / 0,12 | 30 / 0,10 | 60 / 0,08 |
| Chrysocolle (`chrysocolle`) | bleu-vert et quartz jaune | 205 / 0,11 | 205 / 0,10 | 285 / 0,12 | 95 / 0,10 |
| Lapis (`lapis`) | bleu du lapis-lazuli, paillettes de pyrite | 264 / 0,14 | 264 / 0,14 | 275 / 0,12 | 92 / 0,12 |
| Améthyste (`amethyste`) | violet, quartz rose | 305 / 0,13 | 305 / 0,13 | 300 / 0,12 | 350 / 0,08 |
| Graphite (`graphite`) | aucune couleur : pour qui n'en veut pas | 250 / 0 | 0 | 0 | 0 |

Les valeurs dérivées (hexadécimal) :

| Schéma | Thème | `accent` | `encre` = `focus` | `selection` | `sur_accent` | `icone_encre` | `icone_1` | `icone_2` | `icone_3` |
|---|---|---|---|---|---|---|---|---|---|
| Étincelle | sombre | `#FFA838` | `#FFA838` | `#4C3213` | `#221202` | `#F4E9DD` | `#E69825` | `#064180` | `#D1E7FF` |
| Étincelle | clair | `#FFA838` | `#8B5500` | `#FCDBB9` | `#221202` | `#322618` | `#E69825` | `#064180` | `#D1E7FF` |
| Malachite | sombre | `#6CD79D` | `#6CD79D` | `#223F2F` | `#041B0F` | `#E1EFE6` | `#61C28E` | `#6E2920` | `#FFDDC3` |
| Malachite | clair | `#6CD79D` | `#007346` | `#C9EBD6` | `#041B0F` | `#1C2D23` | `#61C28E` | `#6E2920` | `#FFDDC3` |
| Chrysocolle | sombre | `#56D2DF` | `#56D2DF` | `#1D3E41` | `#001A1D` | `#DDEFF1` | `#50BDC9` | `#3E357E` | `#F9E596` |
| Chrysocolle | clair | `#56D2DF` | `#00717A` | `#C5E9ED` | `#001A1D` | `#162D30` | `#50BDC9` | `#3E357E` | `#F9E596` |
| Lapis | sombre | `#9DBDFF` | `#9DBDFF` | `#2B3852` | `#0D1528` | `#E4EBF9` | `#7FA9FF` | `#323981` | `#FFE38C` |
| Lapis | clair | `#9DBDFF` | `#395EB2` | `#D3E2FF` | `#0D1528` | `#212938` | `#7FA9FF` | `#323981` | `#FFE38C` |
| Améthyste | sombre | `#D1A8FF` | `#D1A8FF` | `#3D324B` | `#1A1124` | `#EEE8F6` | `#BE95EC` | `#4D2F77` | `#FFD8E9` |
| Améthyste | clair | `#D1A8FF` | `#754D9E` | `#E8DAFA` | `#1A1124` | `#2C2535` | `#BE95EC` | `#4D2F77` | `#FFD8E9` |
| Graphite | sombre | `#BEBEBE` | `#BEBEBE` | `#383838` | `#161616` | `#EBEBEB` | `#ABABAB` | `#424242` | `#E4E4E4` |
| Graphite | clair | `#BEBEBE` | `#636363` | `#E1E1E1` | `#161616` | `#292929` | `#ABABAB` | `#424242` | `#E4E4E4` |

Preuve visuelle : `mockups/schemas.html` (capture `schemas.png`) montre la même petite scène dans les six schémas, en sombre et en clair ; `composants.html` montre une bande par schéma avec ses pastilles.

### 2.3 La règle de dérivation

Notation : `oklch(L, C, h)`, ramené dans le gamut sRGB en réduisant la chroma par dichotomie. « Ajuster » = déplacer L par pas de 0,01 jusqu'à satisfaire la condition (la construction échoue si la borne est atteinte).

Rôles :
- `accent` : la couleur pleine des boutons principaux et des marques sur fond sombre ;
- `encre` : la couleur d'accent utilisée comme trait ou texte sur les fonds de l'interface ;
- `focus` = `encre` ;
- `selection` : fond d'une ligne choisie ;
- `accent_bord` : contour du bouton principal.

| Jeton | Sombre | Clair |
|---|---|---|
| `accent` | `oklch(0,80, C, h)` | idem |
| `sur_accent` | `oklch(0,20, min(C, 0,04), h)` | idem |
| `accent_survol` | `oklch(0,86, 0,9·C, h)` | `oklch(0,74, C, h)` |
| `encre` | part de L 0,80, monte jusqu'à ≥ 4,5:1 sur `surface`, `champ`, `eleve`, `systeme` | part de L 0,50, descend jusqu'à ≥ 4,5:1 sur ces fonds et `survol`, et ≥ 3:1 sur `bureau` |
| `selection` | `oklch(0,34, 0,35·C, h)`, descend jusqu'à `texte` ≥ 4,5:1 et `encre` ≥ 3:1 | `oklch(0,91, 0,35·C, h)`, monte jusqu'aux mêmes seuils |
| `accent_bord` | = `accent` | = `encre` |
| `focus` | = `encre` | = `encre` |
| `icone_encre` | `oklch(0,94, min(C₁, 0,02), h₁)` | `oklch(0,28, min(C₁, 0,03), h₁)` |
| `icone_1` (corps) | part de L 0,74 en (C₁, h₁), monte jusqu'à ≥ 3:1 contre `icone_2` et contre `surface` | même valeur qu'en sombre |
| `icone_2` (traits intérieurs) | `oklch(0,38, C₂, h₂)` | idem |
| `icone_3` (cœur) | `oklch(0,92, C₃, h₃)` | idem |

Les trois couleurs d'icône sont les mêmes dans les deux thèmes : seule l'encre (le contour) s'inverse. Un dossier a donc la même couleur partout, ce qui aide à le reconnaître.

### 2.4 États sémantiques

| État | Rendu | Ce qui le distingue sans la couleur |
|---|---|---|
| Survol | fond `survol` | le pointeur ; changement de fond |
| Pressé | fond `survol` + contour `texte_doux` | le contour change |
| Focus clavier | anneau de 2 px `focus`, à l'intérieur du contour | l'anneau (forme), toujours présent au clavier |
| Choisi (ligne, élément de menu) | fond `selection` + barre de 3 px `encre` côté début | la barre |
| Actif (fenêtre) | arête de 2 px `encre` en haut, titre en `texte` | l'arête ; inactive : titre en `texte_doux`, pas d'arête |
| Inactif (contrôle) | texte et icône en `texte_inactif`, contour `bordure`, aucune transparence | contour plus faible ; curseur « interdit » ; annoncé « indisponible » |
| Erreur | contour 2 px `danger`, message `danger` sous le champ avec `Character/attention` | l'icône et le message |
| Danger (bouton) | fond `danger`, texte `sur_danger` en gras | le libellé, qui nomme l'action (« Réinitialiser ») |
| En cours d'usage (puce) | puce pleine `accent`, icône `sur_accent` | puce pleine plutôt qu'au trait, et libellé dans la bulle |

### 2.5 Le terminal

Seize couleurs dérivées (teintes fixes : rouge 25, vert 145, jaune 88, bleu 255, magenta 330, cyan 200 ; L 0,76 / vif 0,84 / C 0,12 en sombre ; L 0,50 / vif 0,44 / C 0,14 en clair). `noir`, `blanc`, `blanc_vif` échouent volontairement contre le fond du terminal dans un des deux thèmes : ce sont des couleurs de fond dans les programmes qui les emploient, pas des couleurs de texte. Le terminal n'applique pas l'accent du schéma, sauf au curseur (`accent`).

### 2.6 Contrastes mesurés

Seuils : 4,5:1 pour le texte (WCAG 2.1, 1.4.3), 3:1 pour les contours de contrôles, les anneaux de focus et les éléments graphiques nécessaires à la compréhension (1.4.11). `texte_inactif` est exempté par WCAG (contrôle inactif) ; il reste au-dessus de 3:1 sur `surface` dans les deux thèmes. Le cœur des icônes (`icone_3`) n'est jamais seul porteur de sens ; il n'est donc soumis qu'à l'écart visible avec le corps (tableau ΔE).

<!-- contrastes:début -->
#### Base neutre

| Paire | Usage | Seuil | Sombre | Clair |
|---|---|---|---|---|
| `texte` / `bureau` | texte sur le bureau | 4.5:1 | 14.63 | 10.91 |
| `texte` / `surface` | texte courant | 4.5:1 | 13.49 | 15.72 |
| `texte` / `champ` | saisie, terminal | 4.5:1 | 14.47 | 16.91 |
| `texte` / `eleve` | menus, infobulles | 4.5:1 | 11.87 | 16.91 |
| `texte` / `survol` | ligne survolée | 4.5:1 | 10.26 | 13.75 |
| `texte` / `systeme` | barre de titre, panneau | 4.5:1 | 11.04 | 13.37 |
| `texte_doux` / `surface` | texte secondaire | 4.5:1 | 7.78 | 7.21 |
| `texte_doux` / `champ` | texte d'aide dans un champ | 4.5:1 | 8.35 | 7.75 |
| `texte_doux` / `systeme` | titre de fenêtre inactive | 4.5:1 | 6.37 | 6.13 |
| `texte_doux` / `survol` | texte secondaire survolé | 4.5:1 | 5.92 | 6.30 |
| `bordure_forte` / `surface` | contour de contrôle | 3:1 | 4.01 | 3.84 |
| `bordure_forte` / `champ` | contour de champ | 3:1 | 4.30 | 4.13 |
| `bordure_forte` / `systeme` | contour de puce | 3:1 | 3.28 | 3.26 |
| `texte_inactif` / `surface` | texte inactif (exempté WCAG) | — | 3.39 | 3.14 |
| `danger` / `surface` | texte d'erreur | 4.5:1 | 5.96 | 6.07 |
| `danger` / `champ` | erreur sous un champ | 4.5:1 | 6.40 | 6.53 |
| `sur_danger` / `danger` | bouton destructif | 4.5:1 | 6.47 | 6.53 |

#### Schémas (sombre / clair)

| Schéma | `sur_accent`/`accent` (4,5) | `encre`/`surface` (4,5) | `encre`/`systeme` (4,5) | `encre`/`bureau` (3) | `texte`/`selection` (4,5) | `encre`/`selection` (3) |
|---|---|---|---|---|---|---|
| Étincelle | 9.44 / 9.44 | 8.20 / 5.75 | 6.71 / 4.89 | 8.89 / 3.99 | 10.12 / 12.86 | 6.15 / 4.70 |
| Malachite | 10.13 / 10.13 | 8.90 / 5.52 | 7.29 / 4.69 | 9.65 / 3.83 | 9.86 / 13.15 | 6.51 / 4.61 |
| Chrysocolle | 10.02 / 10.02 | 8.78 / 5.36 | 7.19 / 4.56 | 9.52 / 3.72 | 9.87 / 13.08 | 6.43 / 4.46 |
| Lapis | 9.66 / 9.66 | 8.38 / 5.71 | 6.87 / 4.86 | 9.09 / 3.96 | 10.02 / 12.96 | 6.23 / 4.71 |
| Améthyste | 9.36 / 9.36 | 8.08 / 5.90 | 6.62 / 5.01 | 8.77 / 4.09 | 10.22 / 12.75 | 6.12 / 4.78 |
| Graphite | 9.74 / 9.74 | 8.49 / 5.59 | 6.95 / 4.75 | 9.21 / 3.88 | 10.02 / 12.93 | 6.31 / 4.59 |

#### Icônes trichromes : contrastes (sombre / clair)

Seuil 3:1 (WCAG 1.4.11, éléments graphiques). « min. fonds » = pire cas de `icone_encre` sur `surface`, `champ`, `eleve`, `systeme`, `survol`, `selection`.

| Schéma | `icone_encre` / min. fonds | `icone_2` / `icone_1` | `icone_3` / `icone_2` | `icone_1` / `surface` (3 en sombre) |
|---|---|---|---|---|
| Étincelle | 9.90 / 11.20 | 4.28 / 4.28 | 7.99 / 7.99 | 6.68 / 2.20 |
| Malachite | 9.72 / 11.28 | 4.81 / 4.81 | 8.19 / 8.19 | 7.23 / 2.03 |
| Chrysocolle | 9.73 / 11.19 | 4.70 / 4.70 | 8.27 / 8.27 | 7.11 / 2.06 |
| Lapis | 9.80 / 11.18 | 4.43 / 4.43 | 8.15 / 8.15 | 6.78 / 2.16 |
| Améthyste | 9.97 / 11.13 | 4.37 / 4.37 | 8.17 / 8.17 | 6.54 / 2.25 |
| Graphite | 9.84 / 11.13 | 4.38 / 4.38 | 7.90 / 7.90 | 6.87 / 2.14 |

#### Icônes trichromes : écart visible entre `icone_1` (corps) et `icone_3` (cœur)

ΔE OK × 100 (distance dans l'espace OKLab), en vision normale et sous simulation de daltonisme complet (Machado 2009). Seuil retenu : 10 ; ΔL = écart de clarté, que le daltonisme ne change pas.

| Schéma | Thème | ΔL | normale | protanopie | deutéranopie | tritanopie |
|---|---|---|---|---|---|---|
| Étincelle | sombre | 18 | 26 | 29 | 25 | 25 |
| Étincelle | clair | 18 | 26 | 29 | 25 | 25 |
| Malachite | sombre | 18 | 23 | 13 | 18 | 23 |
| Malachite | clair | 18 | 23 | 13 | 18 | 23 |
| Chrysocolle | sombre | 18 | 24 | 19 | 24 | 24 |
| Chrysocolle | clair | 18 | 24 | 19 | 24 | 24 |
| Lapis | sombre | 18 | 30 | 27 | 32 | 23 |
| Lapis | clair | 18 | 30 | 27 | 32 | 23 |
| Améthyste | sombre | 18 | 21 | 20 | 21 | 18 |
| Améthyste | clair | 18 | 21 | 20 | 21 | 18 |
| Graphite | sombre | 18 | 18 | 18 | 18 | 18 |
| Graphite | clair | 18 | 18 | 18 | 18 | 18 |

#### Terminal (sur `champ`)

| Couleur | Sombre | Clair |
|---|---|---|
| `texte` | 14.47 | 16.91 |
| `noir` | 1.33 | 16.03 |
| `blanc` | 9.04 | 1.87 |
| `noir_vif` | 4.66 | 5.99 |
| `blanc_vif` | 15.54 | 1.27 |
| `rouge` | 7.52 | 6.44 |
| `rouge_vif` | 10.06 | 8.41 |
| `vert` | 8.23 | 5.64 |
| `vert_vif` | 10.82 | 7.31 |
| `jaune` | 7.84 | 6.04 |
| `jaune_vif` | 10.30 | 7.79 |
| `bleu` | 7.89 | 6.05 |
| `bleu_vif` | 10.41 | 7.82 |
| `magenta` | 7.50 | 6.48 |
| `magenta_vif` | 9.79 | 8.50 |
| `cyan` | 8.30 | 5.80 |
| `cyan_vif` | 10.88 | 7.45 |
<!-- contrastes:fin -->

---

## 3. Typographie

### 3.1 Les deux familles

| Rôle | Famille | Licence | Fichier | Taille |
|---|---|---|---|---|
| Interface | **Atkinson Hyperlegible Next** (Braille Institute) | SIL OFL 1.1 | variable, axe `wght` | 112 Kio |
| Chasse fixe (terminal, code, ports, adresses, raccourcis) | **JetBrains Mono** | SIL OFL 1.1 | variable, axe `wght` | 183 Kio |

Pourquoi :
- Atkinson Hyperlegible Next est dessinée pour distinguer les caractères qu'on confond (I l 1, O 0, rn m). C'est précieux dans un système où l'on lit des noms d'applications, des adresses et des empreintes pour décider d'accorder un droit. Son dessin est un peu anguleux et ne ressemble ni à Inter, ni à San Francisco, ni à Segoe : cela va avec la pierre taillée.
- JetBrains Mono a un zéro barré, une grande hauteur d'x, et les filets et blocs (U+2500 à U+259F) dont le terminal a besoin.

Deux graisses seulement : 400 et 600. Pas d'italique dans le premier thème (Atkinson Next existe en italique, non embarqué) ; l'emphase se fait à 600.

### 3.2 L'échelle (px à 1×)

| Jeton | Taille / interligne | Graisse | Usage |
|---|---|---|---|
| `legende` | 12 / 16 | 400 | barre d'état, légendes, en-têtes de tableau, détails techniques |
| `corps` | 14 / 20 | 400 | texte courant, contrôles, lignes |
| `corps_fort` | 14 / 20 | 600 | nom d'application dans la barre de titre, libellé du bouton principal |
| `titre` | 16 / 24 | 600 | titres de section, titre d'une demande |
| `entete` | 20 / 28 | 600 | titre de page (Réglages) |
| `affichage` | 28 / 36 | 600 | états vides, écran d'accueil |
| `code` | 13 / 20 | 400 | terminal |
| `code_petit` | 12 / 16 | 400 | ports, adresses dans les tableaux |

Les chiffres sont tabulaires (`tnum`) dans les tableaux, les jauges, l'horloge et les tailles de fichier.

### 3.3 Écritures couvertes, repli, glyphe manquant

Mesuré sur les fichiers embarqués (`fc-query`) :

| Écriture | Atkinson Hyperlegible Next | JetBrains Mono |
|---|---|---|
| Latin (Europe occidentale et centrale, ~100 langues) | oui | oui |
| Vietnamien | **non** (9 caractères sur 256 du bloc Latin étendu additionnel) | oui |
| Grec, cyrillique | **non** | oui |
| Hébreu, arabe, dévanagari, thaï, CJC | non | non |
| Espace fine insécable U+202F | **absente** | absente |
| Trait d'union insécable U+2011 | absent | absent |

Polices de repli, en paquets séparés installés avec la langue, consultées dans cet ordre (`[police] repli` dans `tokens.toml`) ; tailles mesurées sur des fichiers « Regular » statiques :

| Police | Licence | Couvre | Taille |
|---|---|---|---|
| Noto Sans | OFL 1.1 | latin complet, vietnamien, grec, cyrillique | 609 Kio |
| Noto Sans Hebrew | OFL 1.1 | hébreu | 26 Kio |
| Noto Sans Arabic | OFL 1.1 | arabe | 229 Kio |
| Noto Sans Devanagari | OFL 1.1 | dévanagari | 238 Kio |
| Noto Sans Thai | OFL 1.1 | thaï | 37 Kio |
| Noto Sans CJK (JP, SC, TC, KR) | OFL 1.1 | chinois, japonais, coréen | 18,6 Mio pour la collection complète d'une graisse ; sous-ensemble par région : taille non mesurée |

Règles :
- **Espaces fines.** Le moteur de texte remplace U+202F et U+2009 absents de la police par une avance de 0,2 em sans glyphe. Il ne les supprime jamais et n'affiche jamais de case vide. Même chose pour U+2011, dessiné comme le trait d'union U+002D.
- **Glyphe manquant.** Un caractère qu'aucune police ne couvre s'affiche comme un rectangle au trait de 1 px en `texte_doux`, de la largeur d'un chiffre, avec le code hexadécimal en 6 px s'il y a la place. Jamais un « ? », jamais rien. Le repli se fait par caractère, pas par chaîne.
- **Interligne.** L'interligne de l'échelle est un minimum. Pour les écritures à marques hautes ou empilées (vietnamien, thaï, dévanagari, arabe), le moteur prend `max(interligne du jeton, 1,4 × taille)` (`texte.marge_interligne_min`). Les composants dont la hauteur est fixe (lignes de 32, contrôles de 32) ont 6 px de garde au-dessus et au-dessous du texte de 20 : c'est assez pour 1,4 × 14 = 19,6 px. Le texte n'est jamais rogné verticalement : si une police de repli dépasse, la ligne grandit.

---

## 4. Espace, grille, pans, traits, ombre

### 4.1 Unité

Unité de base : **4 px**. Toute dimension de mise en page (marges, écarts, hauteurs, largeurs) est un multiple de 4 ; les détails (traits de 1, 2 ou 3 px, pans de 2, 4 ou 6 px, poignées) en sont dispensés. Espacements nommés : `xs` 4, `s` 8, `m` 12, `l` 16, `xl` 24, `xxl` 32, `xxxl` 48.

À l'échelle 2×, tout est multiplié par 2, y compris les traits. Il n'y a pas d'autre échelle.

### 4.2 Les pans (au lieu des rayons)

Les coins ne sont pas arrondis : ils sont **taillés à 45°**, comme un éclat de silex. Valeur = longueur du pan sur chaque côté, en px entiers.

| Jeton | Valeur | Où |
|---|---|---|
| `pan.fenetre` | 6 | fenêtres |
| `pan.surface_flottante` | 4 | menus, infobulles, notifications, demandes, dialogues |
| `pan.controle` | 2 | boutons, champs, onglets, puces, jauges |

Un pan de 2, 4 ou 6 px à 45° tombe exactement sur la grille de pixels. Il se dessine sans anticrénelage, comme un escalier régulier, et reste net à 1× comme à 2×.

### 4.3 Traits

| Jeton | px | Usage |
|---|---|---|
| `trait.bordure` | 1 | unique épaisseur de contour et de séparateur |
| `trait.arete_active` | 2 | arête `encre` en haut de la fenêtre active |
| `trait.focus` | 2 | anneau de focus, à l'intérieur du contour |
| `trait.marque_selection` | 3 | barre côté début d'une ligne choisie |

Le cadre des surfaces système (`cadre_systeme`) fait 2 px.

### 4.4 La strate, ombre unique

Une ombre et une seule : la **strate**. C'est un aplat opaque de couleur `strate`, de la même forme que la surface (pans compris), décalé de `strate.fenetre` = 4 px vers le bas pour une fenêtre et de `strate.surface_flottante` = 2 px pour une surface flottante. Elle ne déborde ni à gauche ni à droite et n'a pas de flou. Coût : un polygone plein de plus par surface. Elle évoque la tranche d'une pierre posée, sans imiter la lumière.

### 4.5 Hauteurs

| Jeton | px |
|---|---|
| `panneau_largeur` | 56 |
| `barre_titre` | 36 |
| `barre_outils` | 44 |
| `barre_etat` | 28 |
| `controle` / `controle_compact` | 32 / 24 |
| `ligne` / `ligne_dense` | 32 / 28 |
| `onglet`, `element_menu` | 32 |
| `cible_min` / `cible` | 24 / 32 |
| `barre_defilement` / poignée / poignée survolée | 12 / 6 / 8 |
| `jauge`, `curseur_piste`, `curseur_poignee` | 8, 4, 16 |

Aucune cible de pointeur sous 24 × 24 px (WCAG 2.2, 2.5.8, adopté par avance) ; 32 px par défaut. Les petits boutons-icônes (fermer un onglet, retirer un port) ont une zone sensible de 24 px même si le dessin est plus petit.

---

## 5. Iconographie : IconPark trichrome

### 5.1 Source et licence

Icônes : **IconPark** (ByteDance), licence **Apache-2.0**, compatible avec la licence MIT + Apache-2.0 de Silex. 2 658 dessins sous `source/` (vérifié), sur une grille de 48 unités, trait de 4 unités (vérifié sur les 73 fichiers recopiés : 72 en `viewBox` 48 × 48, `Hardware/dashboard-one` en 49 × 48). Le dernier commit amont, `8dc132da4c85671ba6a5962c87aa2bdafbf158e9`, date du 24 février 2023 : le dépôt est inactif. On **recopie** donc les SVG utilisés dans le dépôt de Silex (`mockups/icons/iconpark/<Catégorie>/<nom>.svg` dans ce dossier, `assets/` au jalon 6.1), tels quels : les 73 copies sont identiques octet pour octet à ce commit (empreintes Git comparées le 7 décembre 2026). On garde `LICENSE` à côté, un fichier `NOTICE` (origine, commit, date de copie, licence, liste des modifications) et une ligne d'attribution dans « À propos » : « Icônes : IconPark, © ByteDance, licence Apache-2.0, modifiées par Silex ». Les SVG d'origine ne sont jamais réécrits : les modifications sont déclarées dans `outils/retouches.toml` et appliquées à la construction (5.2).

IconPark dessine avec quatre couleurs réservées, qu'on remplace :

| Emplacement | Couleur dans le SVG | Partie du dessin | Jeton Silex |
|---|---|---|---|
| A | `black` (trait) | contour extérieur | `icone_encre` |
| B | `#2F88FF` (remplissage) | corps | `icone_1` |
| C | `white` (trait) | traits intérieurs | `icone_2` |
| D | `#43CCF8` (remplissage) | cœur | `icone_3` |

### 5.2 Deux formes

- **Multicolore** : A, B, C, D comme ci-dessus. Pour les objets : dossiers, types de fichiers, applications, appareils, en-têtes de page. Seulement à partir de 24 px.
- **Trait** : A et C en `currentColor` (la couleur du texte voisin), B et D vides. Pour les actions et l'interface : barres d'outils, menus, boutons, puces de capacité, lignes de réglages. Obligatoire sous 24 px.

**Règle des trois couleurs.** Toute icône dessinée en multicolore montre les trois couleurs du schéma (B, C, D) en plus du contour A, et les trois se lisent comme un seul objet : B est la matière de l'objet, D une surface claire **dans** l'objet (le dos d'un dossier, une page, un écran, une lentille), C les détails tracés sur D ou sur B. Jamais trois taches côte à côte.

Les dessins d'IconPark n'emploient pas tous les quatre emplacements : sur les 73 fichiers recopiés, 11 seulement ont un cœur D d'origine, et des 20 icônes dessinées en multicolore dans les maquettes, 4 seulement avaient les trois couleurs. On les complète à la construction, dans cet ordre :

1. **Retouches déclarées** (`outils/retouches.toml`), pour les dessins qui n'ont pas de traits intérieurs C : remplir un élément existant d'un autre emplacement, tracer un élément existant en C, ajouter un trait C ou une surface D. Chaque retouche est nommée et commentée ; elle est la « mention des modifications » qu'exige l'Apache-2.0 (§ 4 b) et figure dans `NOTICE`. Sept icônes en ont : `Office/folder-open`, `Office/notepad`, `Office/picture`, `Office/file-zip`, `Music/voice`, `Travel/earth`, `Build/great-wall`.
2. **Règle du cœur**, automatique, si le dessin n'a toujours pas de D : sous chaque groupe de traits C (éléments à moins de 6 unités les uns des autres), une plaque rectangulaire D, débordant de 4 unités autour du groupe et tenue à 3 unités du bord du corps B qui la contient ; une plaque de moins de 36 unités² est abandonnée.

Résultat : 20 sur 20 avec les trois couleurs (16 retouchées par l'une ou l'autre voie). **La construction échoue** si une icône dessinée en multicolore a moins de trois couleurs du schéma, et elle affiche le compte. Une icône qui ne peut pas porter la règle sans devenir illisible est remplacée par un autre dessin d'IconPark, pas forcée : c'est ainsi que `Hardware/microphone` a cédé la place à `Music/voice` et `Travel/world` à `Travel/earth`.

`icone_3` reste une couleur de matière, jamais un porteur de sens seul (2.6).

Une icône choisie, dans une ligne choisie, reste dans sa forme ; en trait, elle prend `encre`. Une icône inactive est en trait `texte_inactif`. Une icône de danger est en trait `danger`. Une icône ne porte jamais de texte ; les seules lettres admises viennent du monogramme, et du sigle « ZIP » dessiné par IconPark sur `Office/file-zip` (exception connue : le sigle est un dessin, pas un texte traduisible).

### 5.3 Tailles et traits

Pré-rastérisées à la construction, aux seules tailles suivantes, × 1 et × 2. Le trait est multiplié pour tomber sur des pixels entiers.

| Taille | Facteur de trait | Trait obtenu | Contexte |
|---|---|---|---|
| 16 | 0,75 | 1 px | boutons de barre d'outils, menus, puces, lignes de réglages |
| 24 | 1 | 2 px | lignes de liste portant un objet, barre de titre, demandes |
| 32 | 0,75 | 2 px | panneau, lanceur |
| 48 | 1 | 4 px | grille du gestionnaire de fichiers, en-têtes de page, demandes |
| 64 | 0,75 | 4 px | états vides |

20 px est interdit : 4 × 20/48 donne 1,67 px, flou.

Les SVG sont recolorés par substitution des quatre couleurs réservées, après les retouches de 5.2 (voir `outils/construire.py`, fonction `preparer_icone`). Dans la boîte à outils, une icône est rastérisée **une fois** en quatre masques alpha (A, B, C, D) par taille et par échelle, puis teintée au dessin : changer de schéma ne re-rastérise rien.

### 5.4 Correspondance (noms vérifiés dans le dépôt IconPark)

| Concept | Icône | Concept | Icône |
|---|---|---|---|
| Dossier | `Office/folder-close` | Dossier ouvert, app Fichiers | `Office/folder-open` |
| Dossier de code | `Office/folder-code` | Téléchargements | `Office/folder-download` |
| Dossier protégé | `Office/folder-lock` | Documents | `Office/document-folder` |
| Fichier texte | `Office/file-text` | Fichier de code | `Office/file-code` |
| Archive | `Office/file-zip` | Fichier protégé | `Office/file-lock` |
| Image | `Office/picture` | Éditeur de texte | `Office/notepad` |
| Nouveau dossier | `Office/folder-plus` | Cache d'une application | `Office/box` |
| Données d'une application | `Office/file-cabinet` | Journal | `Office/log` |
| Dossier personnel | `Base/home` | Réglages | `Base/setting-two` |
| Configuration | `Base/config` | Caméra | `Base/camera` |
| Rechercher | `Base/search` | Plus d'actions | `Base/more` |
| Arrêter | `Base/power` | Recharger | `Base/refresh` |
| Terminal | `Others/terminal` | Micro | `Music/voice` |
| Processeur | `Hardware/cpu` | Mémoire | `Hardware/memory` |
| Disque | `Hardware/hard-disk` | Système | `Hardware/computer` |
| Serveur, service | `Hardware/server` | Noms de domaine | `Hardware/router` |
| Réseau filaire | `Hardware/ethernet-on` / `ethernet-off` | Tableau de bord | `Hardware/dashboard-one` |
| Internet | `Travel/earth` | Position (plus tard) | `Travel/local` |
| Réseau local | `Connect/network-tree` | Clé, SSH | `Safe/key` |
| Bouclier système | `Safe/protect` | Protection | `Safe/protection` |
| Pare-feu | `Build/great-wall` | Capture d'écran | `Edit/screenshot` |
| Verrou / déverrou | `Edit/lock` / `Edit/unlock` | Agrandir (barre de titre) | `Edit/full-screen` |
| Vue en grille | `Edit/view-grid-card` | Vue en liste | `Office/view-list` |
| Supprimer | `Edit/delete` | | |
| Copier | `Edit/copy` | Réglages fins | `Edit/adjustment` |
| Vider | `Edit/clear` | Filtrer | `Edit/filter` |
| Précédent / suivant | `Arrows/left` / `Arrows/right` | Parent / déplier | `Arrows/up` / `Arrows/down` |
| Chevron d'arbre | `Arrows/right-small`, `Arrows/down-small` | Réinitialiser | `Arrows/undo` |
| Transfert | `Arrows/transfer-data` | Fermer | `Character/close-small` |
| Réduire / ajouter | `Character/minus` / `Character/plus` | Coche | `Character/check`, `Character/check-one` |
| Information | `Character/info` | Attention | `Character/attention` |
| Erreur | `Character/close-one` | Refusé | `Character/forbid` |
| Applications | `Abstract/application-one` | Historique, « tant que » | `Time/history` |
| Notification | `Music/remind` | | |

`Office/folder` existe, mais c'est une chemise en carton et non un répertoire : on ne l'utilise pas, et il n'est pas recopié.

### 5.5 Icône manquante

Une application sans icône reçoit un **monogramme** : une tuile à pans de 4 px, fond `icone_1`, contour `icone_encre`, avec la première lettre de son nom vérifié en `icone_encre`, `corps_fort`. La lettre est prise après normalisation Unicode, en tenant compte des graphèmes (« É » et non « E »). Une icône d'action manquante est une erreur de construction, pas un repli à l'exécution.

### 5.6 Icônes qui indiquent une direction (miroir en RTL)

Se retournent : `Arrows/left`, `Arrows/right`, `Arrows/right-small` (chevron d'arbre replié), `Arrows/undo`, `Arrows/transfer-data`, `Office/log` (lignes alignées au début). Ne se retournent jamais : `Time/history` (une horloge), `Others/terminal` (du code), `Base/search`, `Character/*`, `Arrows/up`, `Arrows/down`, `Arrows/down-small`, et tout logo.

---

## 6. Composants et leurs états

Tous les états sont visibles dans `mockups/composants.html` (captures `composants.png`, les deux thèmes côte à côte).

### 6.1 Fenêtre et barre de titre (dessinées par le compositeur)

- Surface `surface`, pans de 6, contour 1 px `bordure`, strate de 4.
- Barre de titre de 36 px, fond `systeme`, dessinée **par le compositeur**, jamais par l'application. Elle contient :
  - au début, l'icône de 24 px et le nom vérifié de l'application en `corps_fort` ;
  - un filet, puis le titre du document en `texte_doux` ;
  - les puces de capacité (6.13) ;
  - à la fin, réduire, agrandir et fermer, en boutons de 32 × 28 (pas de mode plein écran à l'étape 6).
- Active : arête de 2 px `encre` sur toute la largeur du haut, nom en `texte`.
- Inactive : pas d'arête, nom en `texte_doux`.
- Demande en cours : arête et contour 2 px en `cadre_systeme`, et puce « demande » reliée à la demande par un filet (7.2).
- Fermer survolé : fond `danger`, icône `sur_danger`.
- Le nom vient du manifeste de l'application installée (`system/apps/<id>/`, que seul l'installateur écrit, vérifié par le courtier : spécification de l'étape 3, 13.2), pas de l'application : une application ne peut ni le changer ni se faire passer pour une autre. Un programme non installé est nommé « *nom* (non installé, *empreinte courte*) ». Une application qui affiche une fausse barre de titre dans sa zone cliente n'obtient ni l'arête, ni les puces, ni le cadre système, et sa « fausse barre » se retrouve sous la vraie.

### 6.2 Panneau

Rail vertical de 56 px, côté début de l'écran (gauche en LTR), fond `systeme`, filet `bordure` côté fin. De haut en bas :
- la marque Silex (bouton du lanceur, raccourci Super) ;
- les lanceurs en 32 px multicolores ; une application ouverte porte une marque de 3 × 8 px côté début, en `texte_doux` ; celle au premier plan, une marque de 3 × 24 px en `encre` ;
- un espace ;
- le groupe « en cours d'utilisation » (`pn-usage`) : puces 32 × 32 des ressources sensibles utilisées (micro, caméra, capture d'écran — et position, quand une source de position existera : aucune n'est prévue aux étapes 3 à 7 — : pleines `accent` ; réseau, fichiers : au trait). Une demande en attente ajoute une puce au cadre `cadre_systeme` ;
- les états (réseau filaire, serveur SSH) en trait de 16 ;
- l'horloge (heures et minutes sur deux lignes, `corps_fort`, chiffres tabulaires) et la date courte en `legende`.

Chaque élément a une infobulle qui dit ce qu'il est et son état en mots. Un clic sur le groupe en cours ouvre la bulle « En cours d'utilisation » (7.3).

### 6.3 Lanceur

Surface flottante `eleve`, pans de 4, strate de 2, ancrée au panneau. Champ de recherche en tête (focus à l'ouverture), puis une liste de lignes de 40 px (icône 32 multicolore, nom, ligne de description en `texte_doux`). Navigation aux flèches, Entrée lance, Échap ferme. Pas de grille d'icônes : une liste se lit et se traduit mieux.

### 6.4 Bouton

32 px de haut (24 en compact), pans de 2, contour 1 px `bordure_forte`, fond `champ`, texte `corps`, icône facultative de 16 au début.

| État | Rendu |
|---|---|
| Repos | comme ci-dessus |
| Survol | fond `survol` |
| Pressé | fond `survol`, contour `texte_doux` |
| Focus | anneau intérieur 2 px `focus` |
| Inactif | texte `texte_inactif`, contour `bordure` |
| Principal | fond `accent`, contour `accent_bord`, texte `sur_accent` en 600 ; focus en anneau `sur_accent` ; un seul par vue |
| Danger | fond `danger`, texte `sur_danger` en 600 ; seulement dans le dialogue de confirmation |
| Destructif (hors confirmation) | fond `champ`, contour et texte `danger`, icône au trait `danger` ; ouvre toujours le dialogue de confirmation (« Réinitialiser Terminal… ») |
| Large | pleine largeur, texte aligné au début, passe à la ligne (demandes) |

Largeur : du contenu, au moins `texte.bouton_min` = 64 px et au plus `texte.bouton_max` = 320 px. Au-delà, un bouton de choix (« large ») passe à la ligne et grandit en hauteur ; tout autre bouton tronque avec « … » et infobulle.

### 6.5 Champ de texte

32 px, pans de 2, fond `champ`, contour `bordure_forte`, texte `corps`, indice en `texte_doux`. Icône facultative au début (recherche). États :
- focus : anneau intérieur 2 px `focus` et curseur de 1 px `texte` ;
- erreur : contour 2 px `danger` et message sous le champ (`legende`, `danger`, `Character/attention`) qui dit quoi faire ;
- inactif : texte `texte_inactif`, fond `surface`.

Le libellé est au-dessus ou à côté, jamais seulement dans l'indice.

### 6.6 Ligne de liste et d'arbre

32 px (28 en dense), icône de 24 multicolore pour un objet ou de 16 au trait pour une action, texte `corps`, information secondaire en `texte_doux` poussée en fin de ligne.

| État | Rendu |
|---|---|
| Survol | fond `survol` |
| Choisie | fond `selection`, barre 3 px `encre` côté début, texte en 600 |
| Focus | anneau intérieur 2 px `focus` (se cumule avec « choisie ») |
| Inactive | `texte_inactif` |
| Titre de groupe | `legende` en 600, `texte_doux`, non interactif |

Arbre : retrait de 16 px par niveau, chevron `Arrows/right-small` (replié) ou `Arrows/down-small` (déplié) en 16.

### 6.7 Onglet

32 px, texte `corps` en `texte_doux`, séparateur 1 px `bordure` côté fin. Actif : fond `surface`, arête 2 px `encre` en haut, texte `texte` en 600. Survol : fond `survol`. Focus : anneau. Fermer : `Character/close-small` dans une cible de 24, au survol ou pour l'onglet actif.

Largeur : entre `texte.onglet_min` = 64 et `texte.onglet_max` = 240 px. L'onglet actif garde son libellé entier jusqu'à min(240 px, 60 % de la barre) ; les autres se tronquent avec « … » et infobulle. Quand les onglets ne tiennent plus à 64 px, un bouton de débordement (`Base/more`) en fin de barre liste les autres.

### 6.8 Menu

Surface flottante `eleve`, pans de 4, strate de 2, contour `bordure`. Éléments de 32 px : icône de 16 au trait, libellé, raccourci en `texte_doux` en fin de ligne. Courant : `selection` et barre 3 px `encre`. Inactif : `texte_inactif`. Coché : `Character/check` à la place de l'icône. Sous-menu : chevron `Arrows/right-small` en fin de ligne (retourné en RTL). Destructif : icône et libellé en `danger`, ouvre une confirmation. Séparateur : 1 px `bordure` avec 4 px de marge. Largeur du contenu, au plus `texte.element_menu_max` = 360 px. Au-delà, le libellé tronque avec infobulle ; le raccourci n'est jamais tronqué.

### 6.9 Infobulle

`eleve`, pans de 4, strate de 2, contour `bordure_forte`, texte `legende` en `texte`, au plus 320 px de large, passe à la ligne. Apparaît après 500 ms de survol ou immédiatement au focus clavier ; disparaît avec Échap. Ne contient jamais d'action.

### 6.10 Barre de défilement

Toujours visible quand le contenu déborde (pas de barres qui disparaissent : elles disent qu'il y a plus). 12 px, fond `champ`, filet côté début. Poignée de 6 px `bordure_forte` ; au survol, 8 px `texte_doux` ; saisie, 8 px `encre`. Placée côté fin du contenu.

### 6.11 Dialogue

Surface `eleve`, pans de 4, strate de 2, contour `bordure_forte`, au plus 480 px de large. Titre en `titre` (une question qui nomme l'action : « Réinitialiser Terminal ? »), corps en `corps`, actions alignées en fin de ligne : l'action annulante d'abord, puis l'action, qui nomme le verbe. Pas de voile sur le reste de l'écran (ce serait de la transparence) : la fenêtre parente passe en inactive et cesse de répondre.

Le dialogue de confirmation destructive dit exactement ce qui sera supprimé, avec les tailles, et ce qui ne le sera pas. Ce qui serait perdu sans retour et que l'action ne supprime pas d'ordinaire s'ajoute par une **case à cocher** décochée (« Supprimer aussi les données (3,1 Mo) ») : Réinitialiser vide configuration et cache, garde les données sauf si la case est cochée. Le focus initial est sur « Annuler ».

**Case à cocher** : 16 px dans une cible de 24, pans de 2, contour `bordure_forte` sur `champ` ; cochée : fond `encre`, coche `Character/check` en `champ` ; focus : anneau de 2 px `focus` autour du libellé et de la case ; inactive : `texte_inactif`. Elle sert à un choix qui s'ajoute, jamais à activer un réglage (pour cela : le segment, 6.14).

### 6.12 Notification

Surface `eleve`, pans de 4, strate de 2, 368 px de large, empilées en haut côté fin de l'écran. Icône de 24 multicolore (l'objet concerné), titre en 600, une phrase, au plus une action. Fermer en fin de ligne. Reste affichée tant qu'elle n'est pas fermée si elle porte une action ; sinon 8 s, et jamais pendant que le pointeur est dessus. Elles montrent toujours, en tête et dessiné par le système, le nom vérifié de l'application qui notifie (`legende`, 600) ; le titre et la phrase qui suivent sont du texte de l'application, jamais présenté comme système.

### 6.13 Puce de capacité (indicateur d'autorisation)

Dans la barre de titre et dans le panneau. Dessinée par le compositeur. 24 × 24 dans la barre de titre et 32 × 32 dans le panneau, pans de 2, icône de 16.

| Forme | Sens |
|---|---|
| `seule` : au trait, contour `bordure_forte` | l'application détient cet accès, sans l'utiliser en ce moment |
| `usage` : au trait, contour `texte`, avec libellé court (« Réseau ») | accès en cours d'utilisation (réseau, fichiers) |
| `vif` : pleine `accent`, icône `sur_accent` | ressource sensible en cours d'utilisation : micro, caméra, capture d'écran (position : plus tard, 6.2) |
| `demande` : cadre 2 px `cadre_systeme`, libellé suivi de « ? » | une demande est ouverte, reliée par un filet |

Au survol, une infobulle dit l'accès en mots : « Accès : Projets (lecture et modification) ». Au clic, la bulle « En cours d'utilisation » s'ouvre, filtrée sur cette fenêtre.

### 6.14 Jauge, curseur, compteur, segment, puce de port

- **Jauge** de quota : 8 px, pans de 2, fond `champ`, contour `bordure_forte`, remplissage `encre` depuis le début. Quand elle atteint 90 %, le remplissage passe en `danger`, accompagné du texte « Presque plein ». Toujours suivie de la valeur en mots (« 195 Mo utilisés ») et de ce qui arrive à la limite.
- **Curseur** : piste de 4 px `bordure_forte`, partie faite en `encre`, poignée de 16 px (cible de 24). Flèches ±1 pas, Page ±10 %.
- **Compteur** : − / valeur avec unité / +, chaque bouton de 32. La valeur est éditable au clavier.
- **Segment** : choix exclusif à 2 à 4 options, en remplacement des interrupteurs. Option choisie : `selection` + arête basse 2 px `encre` + 600.
- **Puce de port** : 24 px, `code_petit` (« TCP 22 »), bouton retirer de 24. En erreur : contour `danger` et message.

---

## 7. La sécurité rendue visible

### 7.1 Ce que seul le système dessine

| Surface | Dessinée par | Signes distinctifs |
|---|---|---|
| Barre de titre, arête active, puces | compositeur | position hors zone cliente, nom vérifié |
| Demande d'autorisation, demande du pare-feu | compositeur (couche système), à la demande du courtier d'autorisations | cadre 2 px `cadre_systeme`, bande `systeme` « Silex » + bouclier, repère personnel, filet vers la barre de titre |
| Sélecteur de fichiers | application système `picker`, dans la couche système | idem |
| Bulle « En cours d'utilisation », groupe « en cours d'utilisation » du panneau | compositeur | idem |
| Reste du panneau (marque, lanceurs, états, horloge) | `desktop`, au rôle `shell` du compositeur (spécification de l'étape 6, 8.2 et 9.6) | couche panneau, qu'aucune application ne couvre |

Le **repère** est un mot choisi par la personne à l'installation (« galet » dans les maquettes), affiché à la fin de la bande système. Une application ne le connaît pas et ne peut donc pas l'imiter. On l'apprend en une phrase : « Si vous ne voyez pas votre repère, ce n'est pas Silex qui demande. » La couche système n'apparaît jamais dans une capture d'écran rendue à une application (spécification de l'étape 6, 5.8) : une application autorisée à capturer l'écran n'y lit donc pas le repère.

### 7.2 Demande d'autorisation

Capture `autorisations-demande-{sombre,clair}.png`. Largeur fixe de 400 px, hauteur libre. Elle chevauche le bord de la fenêtre qui demande et y est reliée par un filet de 2 px qui part de la puce « demande ». La fenêtre qui demande passe en état « en demande » : inactive, contour et arête haute de 2 px en `cadre_systeme` (jamais l'arête `accent` d'une fenêtre active : ce n'est pas elle qui a le clavier). Contenu, dans l'ordre :

1. Bande système : bouclier, « Silex », « Demande d'autorisation », repère.
2. Icône de l'application en 48 px, puis le titre : `« Dictaphone » veut utiliser le micro`. Le nom est entre guillemets typographiques de la langue (section 11.5). Sous le titre, précédés du bouclier : version et date d'installation (« Dictaphone 1.2, installée le 3 décembre »). L'identité vient du dossier système où l'application est installée, que `permd` contrôle ; il n'y a pas de signature de paquet à l'étape 6 : on n'écrit donc jamais « signée » ni « vérifiée par signature ».
3. « Raison donnée par l'application », puis la raison entre guillemets, en `texte_doux`, avec un filet de 3 px côté début. C'est le seul texte libre de l'application.
4. La portée : un tableau à deux colonnes (Appareil, Ce qu'elle pourra faire).
5. La conséquence d'un refus, en une phrase.
6. Quatre boutons larges, empilés dans cet ordre : **Refuser** (focus initial), **Cette fois**, **Tant que l'application est ouverte**, **Toujours**. Ce libellé du troisième choix est le seul employé partout (demande, réglages, segment). Le focus initial est sur Refuser, comme le veut la spécification de l'étape 6 : une frappe déjà en cours (Espace dans un texte) ne peut alors rien accorder. Refuser est aussi facile qu'accepter : même taille, premier dans l'ordre.
7. Une ligne qui dit comment répondre : « Échap : refuser. Entrée n'accorde rien : choisissez avec Tab, puis Espace. » `Entrée` ne choisit jamais rien (spécification de l'étape 6, 9.2) ; on n'affiche jamais « Entrée : cette fois ».

Les boutons ne sont armés qu'après `mouvement.delai_demande` = 500 ms **et** seulement si le pointeur a bougé ou qu'une touche a été relâchée après l'apparition : un clic ou une touche préparés d'avance ne peuvent pas accepter. Pendant la demande, la fenêtre qui demande ne reçoit aucune entrée. Une seule demande à la fois à l'écran, sélecteur de fichiers compris : une demande du pare-feu attend que le sélecteur soit fermé, et inversement ; les autres attendent dans le courtier. Fermer la fenêtre qui demande vaut refus.

### 7.3 Indicateurs d'usage

Le panneau montre en permanence ce qui est utilisé (6.2) ; la barre de titre de l'application concernée montre la même puce (6.13). Un clic ouvre la bulle système « En cours d'utilisation ». Chaque ligne contient :
- l'icône de l'application ;
- « Visio utilise la caméra » ;
- le détail : appareil et depuis quand ;
- un bouton **Couper**, qui retire l'accès tout de suite. L'application est prévenue ; elle n'est pas tuée.

### 7.4 Sélecteur de fichiers (la sélection est l'autorisation)

Capture `autorisations-selecteur-*.png`. C'est une surface système, attachée à la fenêtre qui l'a ouverte. Le titre dit pour qui : `Choisir le fichier à ouvrir dans « Éditeur de texte »`. En bas :
- un segment « Accès donné » : Lecture seule / Lecture et modification ;
- une phrase qui dit exactement ce qui sera accordé : « Éditeur de texte pourra lire et modifier ce fichier, et rien d'autre. » ;
- le bouton principal, qui nomme le fichier : « Ouvrir notes-de-reunion.txt ».

Les fichiers que l'application ne sait pas ouvrir sont visibles mais inactifs, avec la raison.

### 7.5 Pare-feu

- **Demande** (`autorisations-parefeu-*.png`) : même cadre, bande « Pare-feu » avec le repère complet, icône `Build/great-wall`, même fenêtre « en demande », même focus sur Refuser et même ligne de réponse. Titre : `« Atelier web » veut recevoir des connexions sur le port 8080 (TCP)`. Puis :
  - la conséquence en mots simples ;
  - un tableau Sens / Port / Portée ;
  - « Détails techniques » repliés (adresses, règle exacte) ;
  - la conséquence d'un refus ;
  - les mêmes quatre choix.
- **Page Pare-feu** (`parametres-parefeu-*.png`) :
  - la politique d'entrée, rappelée en une phrase et non réglable : une connexion entrante est jetée sans réponse, sauf sur un port tenu par une application ou un service qui en a reçu l'autorisation (`listen`, demandée par l'invite ordinaire du pare-feu ; spécification de l'étape 6, 9.9) — il n'y a pas d'application à qui demander pour une connexion non sollicitée ;
  - un tableau des applications et services (Jusqu'où, Se connecter à, Recevoir sur, Débit) ;
  - « Derniers refus », en phrases : « Terminal a voulu joindre 203.0.113.7 sur le port 6667 », le détail technique sur une ligne à part en chasse fixe, et une action (« Autoriser ce port… »).
- **Par application** (`parametres-application-*.png`, section « Réseau et pare-feu ») :
  - la portée (Aucun réseau / Réseau local / Internet) ;
  - le sens (Se connecter, Recevoir des connexions), chacun avec son icône coche ou refus ;
  - les ports en puces modifiables ;
  - le débit maximal avec sa jauge ;
  - les connexions récentes.

### 7.6 Autorisations, quotas et stockage d'une application

Page Réglages › Applications › *nom* (`parametres-application-*.png`). Elle a quatre sections.

- **Autorisations** : micro, caméra, capture d'écran (position : plus tard, 6.2), chacune avec son état (Toujours / Tant que l'application est ouverte / Demander / Refusée), la date du dernier choix, et un menu pour changer. La position n'y figure pas tant qu'elle n'existe pas (6.2).
- **Réseau et pare-feu** : voir 7.5.
- **Stockage** : les trois espaces de l'application, chacun avec sa taille et une phrase qui dit ce qu'il contient :
  - Configuration : ses réglages ;
  - Cache : ce qu'elle peut refaire seule ; le vider ne perd rien ;
  - Données : ce qui serait perdu.

  Puis l'espace accordé (compteur et jauge), et les actions :
  - « Vider le cache (48 Mo) », sans confirmation (rien n'est perdu) ;
  - « Exporter la configuration… », qui ouvre le sélecteur de fichiers pour choisir où l'écrire, et « Importer… », qui le rouvre pour choisir le fichier ;
  - « Réinitialiser… », bouton destructif (contour et texte `danger`), qui ouvre la confirmation (6.11) : configuration et cache vidés, données gardées sauf case cochée ;
  - « Désinstaller *nom*… » (en bas de page, hors maquette), avec la case « Garder mes données » cochée par défaut.

  Sous la section, « Accordé hors de son espace » liste chaque élément accordé par le sélecteur, avec sa portée, sa date et un bouton **Retirer**.
- **Ressources** : mémoire (compteur en Mo et jauge), processeurs (compteur « 2 sur 8 »), part du processeur (curseur en %). Chacune dit ce qui arrive à la limite, par exemple « À la limite, Terminal est ralenti, jamais arrêté. » Les valeurs par défaut sont raisonnables : 512 Mo, 2 processeurs, 50 %, 2 Go de disque, débit illimité. Les cinq quotas d'une application sont donc sur cette page : mémoire, nombre de processeurs et part du processeur dans « Ressources », espace disque dans « Stockage » (espace accordé), débit réseau dans « Réseau et pare-feu » (débit maximal).

### 7.7 Les espaces des applications : dans Réglages, pas dans Fichiers

Fichiers ne détient que les lieux de la personne (capacité `user` : dossier personnel, Documents, Téléchargements, Images, Projets, et ce qu'elle y crée). Il ne voit **pas** les dossiers de configuration, de cache et de données des autres applications, même en lecture : il n'y a dans sa barre latérale ni groupe « Système », ni « Données des applications ».

Gérer ces espaces (tailles, vider le cache, exporter ou importer la configuration, réinitialiser, désinstaller en gardant ou non les données) se fait dans **Réglages › Applications › *nom*** (7.6), qui est une surface système.

Pourquoi :
- Une application de fichiers qui lirait les espaces de toutes les autres détiendrait l'union de leurs secrets (historiques, clés SSH connues) : c'est exactement l'autorité ambiante que les capacités évitent.
- Les modifier à la main casserait l'application ; vider ou réinitialiser passe par Réglages, qui explique et confirme.
- Sauvegarder les données d'une application reste possible : « Exporter la configuration… » écrit un fichier là où la personne le choisit, dans ses propres lieux.

---

## 8. Les trois premières applications

### 8.1 Le bureau (coquille)

Captures `bureau-sombre.png`, `bureau-clair.png`.

```
┌──┬──────────────────────────────────────────────────────────────────────┐
│◆ │                                               ┌ Notification ──────┐ │
│──│  ┌ Fichiers ──────────────────────┐            │ ▣ Copie terminée   │ │
│▣▐│  │ barre de titre (36)            │            └────────────────────┘ │
│▣▐│  │ barre d'outils (44)            │                                   │
│▣ │  │ côté (208) │ grille (48 px)    │   ┌ Terminal (active) ──────────┐ │
│▣ │  │            │                   │   │ ▔▔▔▔ arête encre ▔▔▔▔▔▔▔▔▔▔▔▔ │ │
│  │  │ barre d'état (28)              │   │ onglets (32)                │ │
│  │  └────────────────────────────────┘   │ grille de caractères        │ │
│◎ │                                        │                             │ │
│▤ │      anneaux conchoïdaux (motif)       │                             │ │
│22│                                        └─────────────────────────────┘ │
│41│                                                                         │
└──┴─────────────────────────────────────────────────────────────────────────┘
 56 px : panneau ; ◎ = puce « en cours » ; ▐ = marque d'application ouverte
```

Le fond est `bureau` avec les anneaux d'une cassure conchoïdale, dessinés en `motif` : un tracé statique, pré-rendu, sans image. Il n'y a pas d'icônes sur le bureau.

Placement par défaut : les fenêtres s'ouvrent en cascade de 32 px depuis le coin haut côté début. Une nouvelle fenêtre ne recouvre jamais la barre de titre d'une autre.

### 8.2 Fichiers

```
┌ ▣ Fichiers │ silex                          [⛁] ─ ⛶ ✕ ┐
├──────────────────────────────────────────────────────────┤
│ ‹ › ˄  Dossier personnel › Projets › silex  [⌕ Rechercher] [≡][▦] │
├────────────┬─────────────────────────────────────────────┤
│ Mes fichiers│  ▣      ▣      ▣      ▣                     │
│ ⌂ Dossier…  │ boot   docs  kernel  lib                    │
│ ▤ Documents │  ▣      ▣      ▤      ▤                     │
│ ⇩ Téléch…   │ test  xtask  Cargo… Cargo…                  │
│ ▧ Images    │ ┏━━━┓                                       │
│▐▤ Projets   │ ┃ ▤ ┃ README.md (choisi : cadre encre)       │
│             │ ┗━━━┛                                       │
├────────────┴─────────────────────────────────────────────┤
│ 13 éléments   1 sélectionné : README.md, 4,2 ko  18,6 Go libres │
└──────────────────────────────────────────────────────────┘
```

- Le fil d'Ariane, et non un chemin : il n'y a pas de racine globale « / » dans Silex. On ne montre que les lieux auxquels l'application a accès.
- Deux vues : grille (cases de 104 × 96, icône de 48) et liste (lignes de 32, icône de 24, colonnes Nom, Taille, Modifié).
- Un nom trop long tronque au milieu (« CHANGELO….md ») pour garder l'extension, avec une infobulle.
- La puce de la barre de titre dit à quels lieux Fichiers a accès.
- La barre latérale ne liste que les lieux de la personne ; ni disque système, ni espaces des applications (7.7).

### 8.3 Terminal

```
┌ ▣ Terminal │ ssh dev@10.0.2.2          [◎ Réseau] [⛁] ─ ⛶ ✕ ┐
├─────────────┬──────────────────┬───┬────────────────────────┤
│ projets/silex │ ssh 10.0.2.2  ✕ │ + │                        │
├──────────────────────────────────────────────────────────────┤
│ projets/silex › ls                                          ▐│
│ boot/ docs/ kernel/ …                                        │
│ dev@hote:~$ █                                                │
└──────────────────────────────────────────────────────────────┘
```

- Grille de caractères en `code` (13/20), fond `champ`, marge de 12 px.
- Curseur bloc en `accent`, clignotement désactivable et désactivé si le mouvement est réduit.
- Onglets en haut ; le titre d'un onglet est fourni par le programme (texte non fiable, tronqué à 240 px).
- La puce « Réseau » apparaît dès qu'une connexion est ouverte.
- La grille ne se retourne jamais en RTL.
- Sélection : fond `selection`.
- Un lien est souligné au survol, jamais coloré seul.

---

## 9. Réglages

Fenêtre Réglages : liste des pages côté début (232 px, recherche en tête), page à droite en deux colonnes au-delà de 1 100 px de large, une seule en dessous. En-tête de page : icône de 48 multicolore, titre `entete`, une phrase. Sections : titre `titre`, puis cartes (`surface`, contour `bordure`) faites de rangées de 44 px au moins, où un libellé avec une explication est suivi du contrôle en fin de rangée.

Pages maquettées :
- Applications › Terminal (7.6) ;
- Pare-feu (7.5) ;
- **Langue et région** (`parametres-langue-*.png`), qui contient :
  - **Langue de l'interface** : une liste ordonnée (Français utilisée en premier ; English si un texte manque), avec monter, retirer, « Ajouter une langue », et l'information « Appliqué tout de suite, sans redémarrer les applications » (changement sans redémarrage : spécifications des étapes 3, 14 et 6, 7.9).
  - **Clavier**, réglé à part : disposition, raccourci de changement, champ d'essai.
  - **Langue par application** : un tableau Application / Langue / Modifier (« Comme le système » par défaut).
  - **Formats régionaux** : la région et des exemples vivants (date longue, date courte, heure, nombre, taille de fichier, débit, monnaie, début de semaine, mesures), plus un aperçu de la même chose pour une autre région, sans l'appliquer.

---

## 10. Mouvement

Le mouvement est facultatif : tout est complet et compréhensible sans lui. Réglage « Réduire les animations », qui coupe tout. **À l'étape 6, aucune animation n'est réalisée** (légèreté, priorité 3 ; spécification de l'étape 6, §2 et §13) : tout se comporte comme avec « Réduire les animations » ; le tableau ci-dessous est la cible pour plus tard.

| Quoi | Durée | Comment |
|---|---|---|
| Survol, pression | `court` = 80 ms | changement de fond direct (fondu interdit : ce serait de la transparence) ; en pratique, instantané |
| Ouverture d'un menu, d'une notification | `moyen` = 120 ms | la surface se déroule depuis son ancre (rognage animé, `courbe` = décélération cubique), jamais d'échelle ni d'opacité |
| Fenêtre | 0 | apparaît et disparaît d'un coup |
| Demande d'autorisation | 0 | apparaît d'un coup ; boutons inactifs (état « inactif ») tant qu'ils ne sont pas armés (7.2), puis actifs d'un coup ; plus tard, un trait qui se remplit sous « Cette fois » pourra le dire |

Pas de rebond, pas de ressort, pas de parallaxe, rien qui bouge en permanence, sauf le curseur du terminal (désactivable).

---

## 11. Localisation

Toute l'interface est traduisible. Le français est la première langue montrée, pas une hypothèse de mise en page. La preuve est dans `composants.html`, bande « Localisation » (bas de `composants.png`) : boutons, onglets, rangée de réglage, en-tête de tableau et demande d'autorisation en français, anglais, allemand et pseudo-langue (+40 %, accents empilés, crochets), plus une ligne en japonais.

### 11.1 Longueurs : qui grandit, qui passe à la ligne, qui tronque

| Composant | Règle | Min / max |
|---|---|---|
| Bouton | grandit avec le texte | 64 / 320 px ; au-delà, troncature « … » + infobulle |
| Bouton de choix (demandes, dialogues) | pleine largeur, passe à la ligne, grandit en hauteur | jamais tronqué |
| Onglet | actif entier ; inactifs tronqués + infobulle ; débordement en menu | 64 / 240 px, actif ≤ 60 % de la barre |
| En-tête de tableau | passe à la ligne sur 2 lignes, puis tronque + infobulle | largeur de colonne |
| Élément de menu | grandit ; libellé tronqué au-delà, raccourci jamais | ≤ 360 px |
| Barre de titre | le titre du document cède d'abord (tronqué), puis le nom de l'application | nom de l'application ≥ 96 px |
| Demande d'autorisation | largeur fixe, tout passe à la ligne | 400 px, hauteur libre |
| Rangée de réglage | libellé et explication passent à la ligne ; le contrôle garde sa taille | — |
| Infobulle, notification | passe à la ligne | 320 / 368 px |
| Nom de fichier en grille | 2 lignes, puis troncature au milieu | 104 px |
| Libellé de puce, segment | ne passe pas à la ligne ; le segment passe sous son libellé si la rangée est trop étroite | — |

Toute troncature a une infobulle qui montre le texte entier, et le lecteur d'écran lit toujours le texte entier.

### 11.2 Droite à gauche

Le vocabulaire de la charte et des jetons est **début / fin**, jamais gauche / droite. Les maquettes sont écrites en propriétés logiques CSS (`inset-inline-start`, `padding-inline`, `border-inline-end`) : `dir="rtl"` les retournerait.

| Se retourne en RTL | Ne se retourne jamais |
|---|---|
| sens de lecture et de mise en page de toutes les vues | horloges, durées, `Time/history` |
| côté du panneau (passe à droite) | commandes de lecture média (lecture, avance) |
| barre de sélection, barre de défilement, marques | code, terminal (la grille reste LTR ; le texte RTL dedans est rendu par le moteur bidi, ligne par ligne) |
| chevrons, précédent / suivant, fil d'Ariane (ordre et séparateurs) | numéros de version, adresses IP, ports, empreintes |
| sens de remplissage des jauges et des curseurs | graphiques temporels (le temps s'écoule de gauche à droite dans les deux cas) |
| retrait de l'arbre | logos, monogrammes |
| icônes directionnelles (5.6) | |
| boutons de fenêtre (fermer passe côté début) | |

### 11.3 Écritures

Voir 3.3 : couverture mesurée, polices de repli et leur taille, glyphe manquant, interligne. Les composants à hauteur fixe ont la garde nécessaire ; un texte n'est jamais rogné verticalement.

### 11.4 Texte du système et texte des applications

Les catalogues des applications (nom, raison d'une demande, titres de fenêtre, notifications) sont des **données non fiables**. Dans toute surface système :
- le nom de l'application est le nom vérifié du manifeste de l'application installée (6.1), **entre guillemets** de la langue (« Dictaphone », “Dictaphone”, „Dictaphone“) ;
- le texte libre de l'application (raison) est cité entre guillemets, en `texte_doux`, derrière un filet côté début, sous l'attribution « Raison donnée par l'application » ;
- la phrase du système (« veut utiliser le micro ») vient du catalogue du système, jamais de l'application ;
- une application ne peut injecter ni retour à la ligne, ni caractère de contrôle bidi (U+202A à U+202E, U+2066 à U+2069), ni balisage : le courtier les supprime et isole le texte cité (isolat bidi) pour qu'il ne retourne pas la phrase du système.

### 11.5 Formats et ponctuation

| | Français (France) | Anglais (États-Unis) | Allemand |
|---|---|---|---|
| Date | 7 décembre 2026 | December 7, 2026 | 7. Dezember 2026 |
| Heure | 22:41 | 10:41 PM | 22:41 |
| Nombre | 1 234,5 (espace fine insécable) | 1,234.5 | 1.234,5 |
| Taille | 4,2 ko ; 1,5 Go | 4.2 kB; 1.5 GB | 4,2 kB; 1,5 GB |
| Pourcentage | 50 % (espace insécable) | 50% | 50 % |
| Guillemets | « … » (espaces insécables) | “…” | „…“ |
| `: ; ! ?` | précédés d'une espace fine insécable (U+202F), deux-points d'une espace insécable | sans espace | sans espace |

Tout nombre, date, heure, taille et unité passe par le formateur de la région. Jamais de formatage à la main, jamais de « 1024 » pour un kilo : ko = 1 000 octets ; Kio = 1 024 octets est réservé au détail technique.

---

## 12. Rédaction de l'interface

**Ton.** On vouvoie. Phrases courtes, verbe d'abord, sans jargon. On dit ce qui se passe et ce qu'on peut faire. Pas de point d'exclamation (sauf citation), pas d'humour dans les erreurs, pas d'alarme dans les demandes.

**Capitales.** Seulement en début de libellé et pour les noms propres : « Vider le cache », pas « Vider Le Cache ». Pas de capitales entières.

**Boutons.** Un verbe à l'infinitif qui nomme l'action (« Réinitialiser Terminal… », « Ouvrir notes-de-reunion.txt »), avec des points de suspension si une autre étape suit. Jamais « OK » ni « Oui / Non ».

**Erreurs.** Ce qui s'est passé, pourquoi si c'est utile, et quoi faire, sans accuser : « Ce port est déjà utilisé par Serveur SSH. Choisissez un autre port. » Le code technique va dans « Détails techniques ».

**Autorisations.**
- Titre : *« Application » veut + verbe + objet* (« veut utiliser le micro », « veut recevoir des connexions sur le port 8080 (TCP) »).
- Portée : ce que l'application pourra faire, en mots (« Entendre et enregistrer le son »).
- La conséquence d'un refus est toujours dite, et n'est jamais une menace (« Dictaphone ne pourra pas enregistrer. Vous pourrez changer d'avis dans Réglages. »).
- Les choix sont toujours les mêmes quatre libellés.
- On dit « accès », « autorisation », « micro », « réseau local », « Internet ». On ne dit pas « capacité », « permission », « socket », « bind ».

**Traduction.**
- Pas de phrase construite par concaténation : chaque message est une chaîne entière, avec des paramètres nommés (`{application} veut utiliser {ressource}`), jamais positionnels.
- Les pluriels passent par des règles de pluriel (format ICU MessageFormat ou Fluent) : « {n, plural, one {# fichier copié} other {# fichiers copiés}} ». Le français met le singulier pour 0 et 1.
- Les accords (« Refusée le 2 décembre », caméra au féminin) sont dans la chaîne, pas calculés.
- Aucun texte dans une image ou une icône.
- Chaque chaîne a une note de contexte pour la personne qui traduit (où elle apparaît, longueur visée).

---

## 13. Ce que la charte demande à la boîte à outils

La boîte à outils de Silex est la nôtre, écrite pour Silex et rendue sur le processeur ; un rendu par le processeur graphique pourra venir plus tard sans changer la charte. Elle doit savoir faire ce qui suit, et rien de plus. Quelques idées viennent de l'inspiration déclarée par l'étape 6 (7.1), à titre d'inspiration seulement — aucun code repris, aucune dépendance : la discipline de nommage des jetons par rôle, le fait de ne redessiner que ce qui a changé, et un vocabulaire de widgets compact.

### 13.1 Primitives de dessin nécessaires

| Primitive | Précisions |
|---|---|
| Rectangle plein | coordonnées entières (px physiques) |
| Polygone à pans plein | rectangle aux quatre coins coupés à 45° de *p* px, *p* ∈ {2, 4, 6} × échelle ; pas d'anticrénelage nécessaire |
| Contour de polygone à pans | épaisseur 1, 2 ou 3 px × échelle ; obtenu en remplissant deux polygones emboîtés (extérieur, puis intérieur) |
| Ligne horizontale ou verticale | 1 à 3 px ; aucune ligne oblique hors des pans |
| La strate | le même polygone, rempli en `strate` et décalé de (0, 4) ou (0, 2) × échelle, dessiné avant la surface |
| Texte | façonnage (crénage, ligatures obligatoires, marques combinantes), bidi Unicode avec isolats, repli par caractère sur une liste de polices, chiffres tabulaires (`tnum`), graisses 400 et 600 d'une police variable, rendu en niveaux de gris (pas de sous-pixel : le compositeur peut changer d'écran), troncature « … » au début, au milieu ou à la fin, passage à la ligne selon UAX 14, mesure exacte |
| Icône | quatre masques alpha pré-rastérisés (A, B, C, D) par icône, taille et échelle, teintés au dessin par quatre couleurs (ou deux en forme « trait ») ; c'est le seul alpha du système, et il ne sert qu'au bord des glyphes et des icônes |
| Rognage | rectangle de rognage, et rognage par le polygone à pans de la surface parente |
| Défilement | décalage entier d'une zone rognée ; copie de bloc des pixels déjà dessinés |
| Tracé statique | le motif du bureau : arcs pré-rastérisés une fois par taille d'écran |

Mise en page : rangées et colonnes avec écart, alignement début / centre / fin, taille fixe, du contenu, ou qui remplit, minimum et maximum ; grille à colonnes fixes ; tout en coordonnées logiques début / fin. Le positionnement absolu ne sert qu'au compositeur (fenêtres, surfaces ancrées).

Redessin : seulement quand quelque chose a changé, et seulement la zone changée.

### 13.2 Ce dont elle n'a pas besoin

Ces fonctions sont exclues ; ne pas les écrire garde la boîte à outils petite :
- dégradés ;
- flou, sous toutes ses formes ;
- transparence partielle de surfaces, opacité de groupe, voile de dialogue ;
- rotation, mise à l'échelle et transformation affine (hors l'échelle entière ×2 du compositeur) ;
- courbes et arcs à l'exécution (hors pré-rastérisation des icônes et du motif) ;
- rayons d'arrondi ;
- ombres floues ;
- images matricielles dans l'interface (hors aperçus de fichiers) ;
- animation par images clés ;
- rendu de texte sous-pixel.

### 13.3 Widgets nécessaires aux premières applications et aux surfaces système

| Widget | États | Utilisé par |
|---|---|---|
| Bouton (normal, principal, danger, large, compact, icône seule) | repos, survol, pressé, focus, inactif | partout |
| Champ de texte (ligne, recherche) | repos, focus, erreur, inactif, indice | Fichiers, Réglages, lanceur |
| Ligne de liste / d'arbre | repos, survol, choisie, focus, inactive, titre de groupe ; déplié / replié | Fichiers, Réglages, lanceur, bulles |
| Case de grille (icône + nom) | repos, survol, choisie, focus, coupée | Fichiers |
| Tableau (en-têtes, lignes) | ligne : repos, survol, choisie, focus | Réglages, Fichiers (vue liste) |
| Onglet et barre d'onglets | repos, survol, actif, focus ; débordement | Terminal, Réglages |
| Case à cocher | repos, cochée, focus, inactive | confirmations, Réglages |
| Menu et élément de menu | repos, courant, inactif, coché, sous-menu, destructif ; séparateur | partout |
| Infobulle | — | partout |
| Barre de défilement | repos, survol, saisie | partout |
| Dialogue | — | confirmations |
| Notification | avec ou sans action | coquille |
| Segment (2 à 4 options) | option : repos, survol, choisie, focus, inactive | Réglages, sélecteur |
| Compteur (− valeur +) | repos, focus, limite atteinte | Réglages |
| Curseur | repos, survol, saisi, focus | Réglages |
| Jauge | normale, alerte | Réglages |
| Puce de port (modifiable) | repos, focus, erreur | Réglages |
| Fil d'Ariane | segment courant, survol, focus | Fichiers, sélecteur |
| Grille de caractères | sélection, curseur | Terminal |
| Monogramme | — | partout |
| **Système seulement** : barre de titre, puce de capacité, panneau, bulle d'usage, cadre de demande, filet d'attache, bande système avec repère | voir 6.1, 6.2, 6.13, 7 | compositeur, `picker`, `desktop` (panneau) |

La boîte à outils des applications **n'offre pas** les widgets « système seulement ». Ils vivent dans le compositeur (couche système) et dans l'application système `picker`, qui ont leur propre accès au jeton `cadre_systeme`.

### 13.4 Interface de thème

Le thème est une table plate de couleurs, indexée par les noms de jetons de la section 2 :

```
palette(schéma, thème) = tokens.toml[theme.<thème>.neutre]
                       ∪ tokens.toml[theme.<thème>.etat]
                       ∪ tokens.toml[schema.<schéma>.<thème>]
```

Les noms des trois tables sont disjoints. Les tables sans thème (`espace`, `trait`, `pan`, `strate`, `hauteur`, `icone`, `police`, `texte`, `mouvement`) sont communes à toutes les combinaisons. Le terminal lit en plus `theme.<thème>.terminal`.

Les widgets ne connaissent que des noms de rôle (`surface`, `encre`, `selection`…), jamais une valeur. Changer de schéma ou de thème remplace la table et redessine tout. Aucune icône n'est re-rastérisée : seules les quatre teintes changent.

**Sources versées et outil de documentation.** Les fichiers qu'on verse au dépôt et qu'on modifie à la main sont `outils/sources.toml` (teintes, chromas et clartés des schémas), `outils/dimensions.toml` (le reste) et `outils/retouches.toml` (retouches d'icônes) ; `tokens.toml` en est dérivé, et versé lui aussi pour que la boîte à outils le lise sans rien calculer. `outils/construire.py` est un **outil de documentation** de cette charte (il dérive les jetons, vérifie les contrastes, produit les maquettes) : ce n'est pas une étape de construction de Silex, et le dépôt ne dépend pas de Python. Au premier jalon du bureau, la dérivation (2.3), les contrôles de contraste et la préparation des icônes (5.2) passent dans l'outil de construction du projet, `xtask`, en Rust ; `construire.py` sert alors de référence pour comparer les sorties. Couleurs en `#RRGGBB`, toujours opaques ; dimensions en px à 1×.

---

## 14. Ce que le premier thème laisse de côté

- Fond d'écran image (le motif est le seul fond), et icônes sur le bureau.
- Transparence, flou, ombres floues, dégradés, coins arrondis (définitivement, pas seulement pour ce thème).
- Animations de fenêtre (ouverture, réduction).
- Interrupteur (switch) : remplacé par le segment à deux options, qui nomme les deux états.
- Bouton radio : remplacé par le segment. (La case à cocher, elle, est dans le thème : 6.11.)
- Italique, graisses autres que 400 et 600.
- Échelles fractionnaires (125 %, 150 %).
- Thème à fort contraste dédié : les deux thèmes sont déjà AA ; un thème AAA viendra plus tard en changeant seulement les clartés de `sources.toml`.
- Mise en page RTL maquettée : les règles sont écrites (11.2), pas dessinées.
- Polices de repli embarquées par défaut : elles sont installées avec la langue (exception : l'étape 6 livre d'office celles qu'exigent ses tests de droite à gauche, spécification de l'étape 6, 7.6).

---

## 15. Choix à faire confirmer par le propriétaire

| # | Choix | Ce que coûte un changement plus tard |
|---|---|---|
| 1 | **Pans à 45° au lieu de coins arrondis** | Faible dans le code (une primitive), fort pour l'identité : c'est la signature visuelle. Passer aux rayons ajouterait l'anticrénelage d'arcs à la boîte à outils. |
| 2 | **La strate opaque comme ombre unique** | Faible : un jeton et un appel de dessin. |
| 3 | **Panneau en rail vertical côté début (56 px)** | Moyen : la coquille, la position des bulles et des notifications, et les règles RTL changent ; les applications ne sont pas touchées. |
| 4 | **Atkinson Hyperlegible Next + JetBrains Mono** | Moyen : l'échelle et les gardes de hauteur sont calculées pour ces métriques ; changer de police impose de revoir l'échelle et de recapturer. Atkinson ne couvre ni le grec, ni le cyrillique, ni le vietnamien (repli Noto Sans nécessaire). |
| 5 | **Le repère personnel (mot secret) dans la bande système** | Faible à ajouter ou retirer techniquement ; il faut le demander à l'installation et l'expliquer, ce qui coûte un écran d'accueil. |
| 6 | **Six schémas, Étincelle par défaut, thème sombre par défaut** | Faible : ajouter un schéma = six lignes ; changer la valeur par défaut = une ligne. |
| 7 | **Pare-feu : entrées non prévues toujours refusées, sans réglage ni demande** (il n'y a pas d'application à qui demander) | Faible techniquement ; ajouter un réglage ouvrirait une question à laquelle la personne ne peut pas répondre en connaissance de cause. |
| 8 | **Règle des icônes : multicolore ≥ 24 px, trait en dessous ; tailles 16/24/32/48/64 ; 20 interdit** | Moyen : toute la pré-rastérisation et les gabarits de lignes en dépendent. |
| 9 | **Fichiers ne voit pas les espaces des applications ; leur gestion (tailles, cache, export, réinitialisation) est dans Réglages › Applications** | Moyen : revenir dessus donnerait à Fichiers une capacité de lecture sur tous les espaces, ce qui touche le modèle de capacités, pas seulement l'interface. |
| 10 | **IconPark recopié dans le dépôt (Apache-2.0, amont inactif depuis le 24 février 2023), SVG intacts, retouches déclarées dans `retouches.toml`** | Fort si on change de jeu d'icônes : la table de correspondance, la règle trichrome, les retouches et les captures sont à refaire. Chaque retouche ajoutée est une mention de plus dans `NOTICE`. |
| 11 | **Pas de succès vert ni d'avertissement jaune** | Faible : deux jetons à ajouter ; mais cela rouvre le risque de la paire rouge/vert. |
| 12 | **Ordre et libellés des quatre choix d'autorisation, focus initial sur « Refuser » (aligné sur la spécification de l'étape 6), Entrée sans effet, délai de 500 ms** | Faible dans le code, fort dans l'habitude des personnes une fois livré. |
| 13 | **Polices de repli Noto installées avec la langue (CJC : plusieurs Mio)** | Faible : c'est une question d'empaquetage. |

## 16. Ce qui n'a pas pu être vérifié

- Le rendu réel par la boîte à outils de Silex : les captures viennent de Chromium sans GPU, en CSS limité aux effets autorisés (une vérification dans `construire.py` refuse flou, dégradés, opacité, transformations, rayons, ombres floues, animations, ressources externes, scripts). La netteté des pans et des icônes à 16 et 32 px sur le rastériseur de Silex reste à mesurer.
- La couverture des polices de repli a été mesurée sur les versions installées sur la machine de travail, pas sur une version figée pour Silex.
- La lisibilité des trois couleurs d'icône a été mesurée par calcul (contrastes, ΔE, simulation de daltonisme), pas testée avec des personnes.
- Les retouches d'icônes ont été regardées à 24, 32, 48 et 64 px dans Chromium ; leur rendu par le rastériseur de Silex (masques alpha par emplacement) reste à voir.
- En thème clair, `icone_1` n'atteint pas 3:1 contre `surface` (2,03 à 2,25) : le contour `icone_encre` porte seul la forme ; acceptable selon 1.4.11 tant que le corps n'est jamais seul porteur de sens, à confirmer en revue d'accessibilité.
