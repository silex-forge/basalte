# Silex — étape 6 : compositeur, bureau, applications

Date : 2026-12-07 · Statut : approuvé le 2026-12-08 · Conception d'ensemble :
[`2026-12-07-silex-os-design.md`](2026-12-07-silex-os-design.md) ·
Index et décisions transversales : [README des spécifications](README.md)
· Étapes précédentes : `2026-12-07-silex-etape-2-pilotes.md`,
`2026-12-07-silex-etape-3-fichiers-terminal.md`,
`2026-12-07-silex-etape-4-bibliotheque-standard.md`,
`2026-12-07-silex-etape-5-compilateur.md` · Style visuel :
`docs/design/desktop/charte.md` (la charte : couleurs,
schémas de couleur, typographie, icônes, espacements ; ce document ne la
refait pas et ne fixe aucune valeur visuelle)

Ce document s'appuie sur les six objets du noyau, sur les conventions de
protocole de l'étape 2 (section 7) et sur le cœur des autorisations et des
quotas de l'étape 3 (section 13). Un détail d'une spécification externe
dont nous ne sommes pas sûrs est marqué « à vérifier ».

**Place dans la feuille de route** (décision du propriétaire) : le bureau
vient **après** la bibliothèque standard (étape 4) et le compilateur sur
Silex (étape 5). Il est donc écrit **avec `std`** et **développé sur
Silex même**, dans le terminal texte de l'étape 3, avec le compilateur qui
tourne sur Silex (section 7.11).

## 1. Intention

On démarre sur le bureau. Un compositeur petit et de confiance possède
l'écran et les entrées ; les applications dessinent dans leur propre
mémoire et ne voient ni les autres fenêtres, ni les frappes qui ne leur
sont pas destinées. Le bureau (panneau, lanceur, sélecteur de fenêtres,
notifications), le gestionnaire de fichiers et le terminal sont des
applications comme les autres, construites sur une boîte à outils
commune. Le modèle de sécurité se voit : qui est cette fenêtre, ce
qu'elle détient, ce qu'elle utilise en ce moment, et chaque accès
sensible passe par une demande que seul le système peut dessiner.

## 2. Objectifs, non-objectifs, anti-objectifs

### Objectifs

- Compositeur : propriétaire de l'écran et des entrées, surfaces en
  `Memory` partagée, suivi des zones abîmées, rendu par le processeur,
  décorations dessinées par lui (barres de titre infalsifiables), routage
  des entrées et focus, presse-papiers arbitré, curseur matériel, couche
  système pour les invites et les indicateurs.
- Protocole des fenêtres, versionné (`silex-proto-window`).
- Boîte à outils `silex-ui`, à nous : mode immédiat, mise en page,
  texte mis en forme correctement (bidirectionnel compris) en Rust pur,
  icônes IconPark pré-rastérisées en quatre masques teintés à l'affichage,
  thèmes par jetons, plusieurs schémas de couleur (six dans la charte),
  chacun en thème clair et sombre, arbre sémantique
  pour l'accessibilité, localisation de bout en bout.
- Session (`session`) et bureau (`desktop`) : panneau, lanceur,
  sélecteur de fenêtres, notifications.
- Autorisations en interface graphique : invites du compositeur,
  sélecteur de fichiers du système, application **Réglages**
  (autorisations, accès récents, quotas et usage), indicateurs d'usage.
- Gestionnaire de fichiers, terminal graphique (modèle `silex-term` de
  l'étape 3).
- Démarrage sur le bureau en moins de 1 s, moins de 64 Mio au repos.

### Non-objectifs (pour cette étape)

- Plusieurs écrans, haute densité (facteur d'échelle ≠ 1), rotation.
- Accélération graphique (plus tard, 7.10), animations (aucune ; voir 13),
  transparence (aucune : la charte n'emploie ni transparence partielle, ni
  flou, ni coins arrondis ; charte 13.2).
- Glisser-déposer entre applications, presse-papiers autre que du texte.
- Méthodes de saisie (IME : crochets réservés dans le protocole, 7.9),
  lecteur d'écran (pas de son ; l'arbre sémantique est prêt, 7.8),
  langue livrée de droite à gauche (le modèle la gère, 7.9), polices CJK.
- Écran de verrouillage, connexion, plusieurs utilisateurs.
- Corbeille, miniatures, recherche plein texte.
- Pilotes micro et caméra (interfaces seulement, 9.5).

### Anti-objectifs (ce serait un échec même si ça marche)

- Une application qui lit les pixels d'une autre fenêtre, reçoit une
  frappe destinée à une autre, injecte des événements, ou se place
  au-dessus d'une invite du système.
- Des décorations dessinées par l'application (titre falsifiable).
- Un « serveur d'affichage » réseau-transparent à la X11, ou un protocole
  extensible par greffons.
- Une autorisation accordée à l'installation ou au lancement « par
  défaut ».
- Un rendu de SVG au moment de l'exécution.
- Une boîte à outils étrangère avec sa couche de plate-forme.
- Une phrase de l'interface construite par concaténation, ou une mise en
  page qui suppose la longueur d'un texte.

## 3. Architecture

### 3.1 Processus et capacités

```
                 ┌──────────────────────────── init ─────────────────────────┐
                 │ 2e temps (fs) : permd → compositor → session → desktop      │
                 └───┬───────────────┬──────────────┬───────────────┬─────────┘
   registre          │ registre      │ MANAGE ep. de│ fs: resources,│ fs: resources,
   {display,input}   ▼ (aucun)       │ fs, compositor│ ses 3 dossiers│ ses 3 dossiers
               ┌────────────┐  invites│ notifs, net  ▼              ▼
 virtio-gpu ◀──│ compositor │◀────────┤      ┌──────────┐   ┌──────────┐
 virtio-input◀─│ écran,     │ (appel) │      │ session  │──▶│ desktop  │
               │ entrées,   │◀─────── permd ◀│ lanceur, │   │ panneau, │
               │ couche     │  état des flux │ quotas,  │   │ lanceur, │
               │ système,   │                │ thème    │   │ notifs   │
               │ presse-    │◀── enregistre ─┤          │   └────┬─────┘
               │ papiers    │    les clients │ crée     │        │ fenêtres
               └─────▲──────┘                └────┬─────┘        │
                     │ fenêtre (étiquette = client)│ crée, avec   │
         ┌───────────┴──────────┬──────────────────┼──────────────┘
         │                      │                  ▼
   ┌───────────┐        ┌────────────┐      ┌─────────────┐   ┌──────────┐
   │ files     │        │ terminal   │      │ application │   │ picker   │
   │ user (RW) │        │ user (RW), │      │ permd (son  │   │ sélect.  │
   │ (système) │        │ → shell    │      │ identité),  │   │ système, │
   └───────────┘        └────────────┘      │ config,     │   │ user (RO │
                                            │ cache, data,│   │ +marque) │
                                            │ rien d'autre│   └──────────┘
                                            └─────────────┘
```

### 3.2 Couches et sens des appels (règle d'attente vers le bas)

Du bas vers le haut : pilotes < `blocksvc` < `fs` < `fwd` < `compositor` <
`permd` < `session` < `desktop`, `picker`, applications. Le compositeur
n'appelle que les pilotes ; `permd` appelle `fs` et le compositeur
(ouvrir une invite : réponse immédiate ; le choix revient par
notification) ; la session appelle `permd` et le compositeur. Tout ce qui
monte (entrées, réponses de l'utilisateur, fin d'un processus, changement
de thème) passe par des anneaux et des notifications.

### 3.3 Capacités

| Processus | Reçoit | Ne reçoit pas |
|---|---|---|
| `compositor` | registre `{display, input}`, `resources` (polices, schémas de couleur, curseurs ; lecture), son propre dossier `config` (repère personnel, 9.2), étiquettes privilégiées pour `session` et `permd` sur son propre `Endpoint` | aucun fichier de l'utilisateur, aucun moyen de lancer un programme |
| `permd` | `MANAGE` sur les `Endpoint` des services qu'il distribue (`fs`, `compositor` pour la capture et la lecture du presse-papiers, `desktop` pour les notifications, pare-feu `fwd` dès le jalon 6.5, service réseau à l'étape 7), ses trois dossiers, `apps` (lecture), `appdata` (création, quotas, vidage des caches), `fs` administration (marques, domaines), étiquette « invites » du compositeur | l'écran, les entrées |
| `session` | `apps` (lecture), ses trois dossiers (schéma de couleur dans `config`), étiquette « session » du compositeur et de `permd` (`permd` lui rend les trois dossiers de chaque application qu'elle lance), budget pour créer les applications | l'écran ; les fichiers de l'utilisateur ; les dossiers des applications autrement que pour les leur transmettre |
| `desktop` | une connexion au compositeur au rôle `shell` (couches panneau et superposition), étiquette « bureau » de la session (lancer, lister, basculer), `resources` | les fichiers ; les fenêtres des autres (il reçoit une liste : titre, identité, icône — pas les pixels) |
| application | connexion au compositeur (étiquette = son client), poignée `permd` à son identité, **exactement** ses trois dossiers `config`, `cache`, `data` (étape 3, 9.6), `resources`, `fonts`, `locale`, ce que l'utilisateur lui accorde (sélecteur, autorisations) | tout le reste, en particulier `user` |

### 3.4 Modèle d'exécution

Règle transversale (README) : multi-fil partout où c'est possible, sauf
là où l'ordre est l'argument de correction ou de sécurité ; les réserves
de fils se dimensionnent sur le masque d'affinité et la part de
processeur reçus (étape 3, 4.6), jamais sur la machine.

| Composant | Fils | État partagé et protection | Volontairement séquentiel | Mise à l'échelle ; sur un cœur | Tests de concurrence |
|---|---|---|---|---|---|
| compositeur | **1 fil d'entrée** (clavier, tablette : routage, focus, raccourcis réservés, curseur) ; **1 fil de composition par sortie** (une seule sortie à cette étape) ; **réserve de rastérisation** (`rt::pool`) ; `n` fils de service du protocole des fenêtres (N19) | arbre des surfaces : écrit par le seul fil de composition (les fils de service lui envoient les `commit` par un canal MPSC borné) ; le fil d'entrée lit un **instantané immuable** de la géométrie et du focus publié par le fil de composition (échange atomique de pointeur) | **le focus, la couche système et le routage des entrées** : un seul fil, l'ordre des événements et l'impossibilité de voler le focus pendant une invite sont l'argument de sécurité | composition : les rectangles abîmés d'une trame sont découpés en **tuiles de 64 × 64** réparties sur la réserve (au-delà de 16 tuiles ; en deçà, un seul fil, la répartition coûterait plus qu'elle ne rapporte) ; un cœur : tout sur le fil de composition | `loom` sur l'instantané et le canal ; scénarios `comp-*` sous `-smp 1` et `-smp 4` : **mêmes sommes de contrôle** (la rastérisation par tuiles est déterministe : chaque pixel est écrit par une seule tuile) |
| boîte à outils (`silex-ui`) | **fil d'interface** (`ui()`, mise en page, mise en forme du texte) + rastérisation en **bandes horizontales** sur la réserve de l'application quand la zone abîmée dépasse 64 Kpixels | la liste d'affichage est immuable pendant la rastérisation ; chaque bande écrit sa partie du tampon, sans recouvrement ; cache de glyphes **par fil** (pas de verrou ; une copie de plus en mémoire, 1 Mio par fil au plus — la performance l'emporte sur la légèreté) | `ui()`, mise en page et mise en forme : sur le fil d'interface, car le passage immédiat est séquentiel par nature et tient en < 2 ms ; les sortir du fil coûterait en qualité sans gain mesuré. Exception : un texte de plus de 64 Kio (terminal, visionneuse) est mis en forme par paragraphes sur la réserve | bandes proportionnelles à la réserve ; un cœur : rastérisation sur le fil d'interface | Miri et `loom` sur le découpage en bandes ; images de référence identiques à 1 et 4 fils |
| `session` | 1 fil de contrôle + 1 fil de surveillance (notifications de fin des applications) | table des applications sous `Mutex` (ordre : table → aucune autre) | **lancement d'une application** (identité, quotas, dossiers, capacités) : un seul fil, l'ordre est l'argument de sécurité | lancements en série (rares) ; un cœur : identique | scénario `app-crash` sous `-smp 4` |
| `desktop` | fil d'interface + réserve de l'application | celui de la boîte à outils | — | — | scénarios `desktop` sous `-smp 1` et `-smp 4` |
| `permd` (invites graphiques) | comme à l'étape 3 : un fil de décision, lecteurs sur instantané | — | chemin de décision | — | `perm-race` |
| `fwd` | **1 fil de décision** (écriture des règles, enregistrement et révocation des autorisations) + `n` fils de lecture (`policy`, `recent`, `summary`) ; 1 fil de journal | règles : un seul écrivain, instantané immuable publié atomiquement ; journal : anneau MPSC sans verrou (obligation de preuve : réservation d'emplacement par `fetch_add`, publication par drapeau `Release`, vérifiée sous `loom`) | écriture des règles et révocation : l'ordre est l'argument de sécurité | consultations de politique en parallèle ; un cœur : identique | `loom` sur l'anneau du journal et la publication ; scénario `perm-net` sous `-smp 4` |
| `picker` | fil d'interface + 1 fil de lecture des dossiers | réponse du service `fs` passée par canal | le geste de choix (l'accord) | — | scénario `perm-picker` |
| gestionnaire de fichiers | fil d'interface + **fils de lecture des dossiers et de copie** (réserve) : l'interface ne bloque jamais sur le disque | résultats passés par canal ; une copie de fichiers = une tâche, annulable | — | copies parallèles bornées par la réserve | scénario `files` sous `-smp 1` et `-smp 4` |
| terminal graphique | fil d'interface + 1 fil de lecture du programme (session `term`) | grille sous `Mutex` court (lecteur → grille → rendu) | l'analyse VT (séquentielle par nature) | — | scénario `terminal` avec sortie massive |

**Sécurité** : le compositeur copie le contenu d'un message de protocole
(rectangles, titres) **avant** de le valider ; il ne lit les pixels d'une
surface cliente que pour les composer, jamais pour décider (aucune
décision de sécurité ne dépend d'un octet que le client peut modifier
pendant qu'on le lit).

## 4. Démarrage de la session et pannes

### 4.1 Ordre

Manifeste d'`init`, second temps (étape 3, 6.3) : `locale`, `fwd`, `permd`,
`compositor`, `session`, `desktop`. Le compositeur ne dépend que des pilotes et de
`resources` ; il est lancé au plus tôt. `session` restaure le schéma de
couleur et le thème choisis et ne lance **aucune** application au démarrage (pas de
démarrage automatique à cette étape).

### 4.2 Ce que voit l'utilisateur

1. Le menu de démarrage (s'il y a d'autres systèmes), puis tout de suite
   la couleur de fond de la charte (peinte par `init` dans le tampon GOP,
   étape 2, 10.7). Aucun texte de démarrage.
2. Premier rendu du compositeur : le fond du bureau et le curseur.
3. Le panneau du bureau apparaît : le système est prêt
   (`desktop: ready in <n> ms` sur la série).

### 4.3 Pannes et relances

| Ce qui tombe | Qui relance | Ce que voit l'utilisateur |
|---|---|---|
| `virtio-gpu` | `devmgr` | l'image se fige < 100 ms ; le compositeur rouvre l'écran et redessine tout |
| `virtio-input` | `devmgr` | quelques frappes perdues ; touches et boutons enfoncés relâchés |
| `compositor` | `init` | l'image se fige < 300 ms, puis le bureau revient : chaque application (boîte à outils) se reconnecte seule et recrée ses fenêtres, replacées en cascade ; notification « L'affichage a redémarré » ; une invite ouverte est reposée par `permd`. Après 3 échecs en 30 s : console texte de secours (étape 3) |
| `session` | `init` | les applications sont fermées (elles étaient ses enfants ; N8) ; notification « La session a redémarré, vos applications ont été fermées ». C'est pourquoi `session` est petite (< 2 000 lignes) et ne fait rien d'autre |
| `desktop` | `init` | le panneau disparaît < 300 ms puis revient ; les fenêtres ne bougent pas |
| `permd` | `init` | rien, sauf une invite ouverte qui se ferme et se rouvre |
| `fs` | `init` | rien (étiquettes sans état) ; une opération en cours peut échouer une fois |
| une application | personne | sa fenêtre disparaît ; notification « « Nom » s'est arrêté » (ou « a atteint sa limite de mémoire ») avec l'action « Relancer » |

## 5. Compositeur

### 5.1 Écran et entrées

- Ouvre `display` (étape 2, 10.3) : un tampon de balayage (scanout) de
  la taille du mode, partagé avec le pilote ; c'est la sortie de la
  composition, sans tampon intermédiaire.
- Ouvre les `input` : clavier et tablette. Disposition du clavier
  `silex-keymap` (étape 3 ; `fr` par défaut), touches mortes, répétition
  produite par le compositeur (délai 500 ms, 30 par seconde, échéances N4).
- Curseur matériel (`cursor_image`, `cursor_move`) : déplacer le pointeur
  ne recompose rien. Formes de curseur pré-rastérisées dans `resources`.

### 5.2 Surfaces

- Une surface = une `Memory` **allouée par le client** (son quota, N9 :
  le compositeur la projette en lecture seule sans risquer une faute si le
  client la détruit), contenant **deux** tampons ARGB 8888 prémultipliés
  de `largeur × hauteur`, pas = largeur × 4. Taille vérifiée par
  `handle_info` (N7). Au plus 3 surfaces par client (une fenêtre, un menu,
  une bulle), dimensions ≤ celles de l'écran.
- `commit(tampon, zones)` : le compositeur adopte le tampon nommé et
  **rend l'autre dans la réponse** (il compose entre deux appels, sur un
  seul fil : il ne lit jamais l'ancien tampon après avoir adopté le
  nouveau). Le client dessine toujours dans le tampon non adopté ; la
  boîte à outils recopie d'abord les zones changées depuis l'avant-dernier
  rendu (âge du tampon = 2).
- Toute surface est **opaque** (copie rapide) : la charte n'emploie ni
  transparence ni coins arrondis. Les coins d'une fenêtre ou d'un menu
  sont taillés en pans à 45° par le compositeur (charte 4.2), sans alpha
  ni anticrénelage ; les pixels du client hors de cette forme ne sont pas
  montrés.
- Contenu non fiable : le compositeur ne fait que copier ou mélanger des
  pixels ; aucune valeur d'une surface ne pilote quoi que ce soit.

### 5.3 Composition

- **Zones abîmées** : union de rectangles par trame (16 au plus, fusionnés
  au-delà), alimentée par les `commit`, les déplacements de fenêtres, les
  décorations, la couche système.
- Pour chaque rectangle : peinture de l'arrière vers l'avant avec
  élimination des fenêtres entièrement cachées par une fenêtre opaque ;
  copie de lignes ; ombre = la « strate » de la charte (4.4 : aplat opaque
  de la forme de la surface, décalé vers le bas, sans flou), un polygone
  plein de plus par surface.
- Puis `present(rectangles)`. Une trame n'est composée que si quelque
  chose est abîmé **et** que le `present` précédent est revenu : le rythme
  est donné par le travail, pas par une minuterie. Après chaque `present`,
  événement `frame_done` aux clients dont une surface y figurait.
- Au repos : zéro réveil (pas de curseur clignotant dans les décorations,
  pas d'horloge à la seconde — l'horloge du panneau se réveille à la
  minute, 8.2).
- Code de rendu sans `unsafe`, vectorisé par le compilateur (SSE2 de
  base x86_64) ; pas d'intrinsèques à cette étape.

### 5.4 Couches

De bas en haut : `background` (fond du bureau, surface du `desktop`),
`normal` (fenêtres), `panel` (panneau ; zone réservée retirée de l'espace
des fenêtres), `overlay` (lanceur, sélecteur, notifications : rôle `shell`
seulement), `system` (invites, sélecteur de fichiers système, indicateurs
d'usage : compositeur lui-même et rôle `system-ui` de `picker` seulement).
Une application ne peut créer de surface que dans `normal` (et des menus
attachés à sa fenêtre, rognés à l'écran) ; aucune ne peut se mettre au
premier plan sans action de l'utilisateur (un `activate` d'une application
sans entrée récente fait clignoter son entrée dans le panneau au lieu de
lui donner le focus).

### 5.5 Décorations dessinées par le compositeur

- Barre de titre, bordure, ombre, boutons (réduire, agrandir, fermer) :
  dessinés par le compositeur selon la charte, **hors** de la surface du
  client. Le client ne dessine que son contenu.
- La barre de titre montre l'**identité vérifiée** (nom et icône du
  manifeste, transmis par la session à l'enregistrement du client) — en
  premier et dans le style « identité » de la charte —, puis le titre
  choisi par l'application, dans un style distinct et tronqué ; une
  application non installée porte la marque « non installée ». Les
  **puces de capacité** (charte 6.13 ; 12) suivent le titre.
- Une application peut imiter une barre de titre **dans** sa surface ; elle
  ne peut pas dessiner hors d'elle, ni couvrir le panneau ou la couche
  système.
- Gestion des fenêtres : flottantes, placement en cascade, déplacement
  par la barre, redimensionnement par les bords, agrandir, réduire (dans
  le panneau), `Super`+flèches gauche/droite (moitiés d'écran). Le
  compositeur envoie `configure(taille)` ; le client attache une nouvelle
  surface à cette taille ; d'ici là, l'ancienne est montrée rognée ou
  complétée par la couleur de fond de la fenêtre (jeton de la charte).
- Texte des titres : `silex-text` (7.6), seule bibliothèque de texte du
  compositeur ; polices de `resources` uniquement.

### 5.6 Routage des entrées et focus

- Clavier : à la fenêtre qui a le focus, et à elle seule ; focus au clic
  (et au sélecteur de fenêtres). Pendant une invite système, le clavier va
  à l'invite.
- Pointeur : à la surface sous le curseur ; pendant un appui, à la surface
  où l'appui a commencé (saisie implicite, relâchée au relâchement).
  Coordonnées dans le repère de la surface.
- **Raccourcis réservés** interceptés par le compositeur, jamais transmis :
  `Super` (lanceur), `Alt+Tab` (sélecteur), `Super+flèches`,
  `Ctrl+Alt+Retour arrière` (fermer la fenêtre au premier plan de force).
  Les trois premiers sont transmis au `desktop` par son rôle `shell`.
- Chaque événement d'entrée porte un **numéro de série** ; le compositeur
  garde, par client, la dernière série livrée et son heure : c'est la
  preuve d'un geste de l'utilisateur (presse-papiers, activation).

### 5.7 Presse-papiers arbitré

- Copier : `clipboard_set(Memory, longueur)` — texte UTF-8 seulement,
  4 Mio au plus ; le compositeur **copie** dans sa propre mémoire au
  moment de l'appel (le client peut ensuite tout détruire).
- Coller : `clipboard_get(série)` n'est accepté que si `série` est celle
  d'un événement clavier ou pointeur livré à ce client, alors qu'il avait
  le focus, il y a moins de 2 s ; le compositeur rend une copie (une
  seule en cours par client). Lire le presse-papiers sans geste est la
  ressource `clipboard-read` (autorisation, 9.1).
- Événement `clipboard_changed` (sans le contenu) aux clients qui ont le
  focus, pour griser « Coller ».

### 5.8 Capture d'écran

Ressource `screen-capture` (autorisation, « cette fois » = une image) :
le compositeur rend une copie de l'écran **sans la couche système** ;
l'indicateur d'usage (9.6) s'allume pendant une capture continue.

## 6. Protocole des fenêtres `silex-proto-window` (version 1.0)

Appels (client → compositeur, réponse immédiate) :

| Méthode | Effet |
|---|---|
| `hello` | version ; rend l'époque du compositeur (incrémentée à chaque relance) et l'anneau d'événements (`Memory`, `silex-ring`, 64 Kio) ; le client fournit sa `Notification` |
| `create_window(titre, taille voulue, taille minimale)` | identifiant de fenêtre ; le compositeur répond par `configure` |
| `create_popup(parent, position, taille)` | menu ou bulle attachée, fermée si le parent perd le focus |
| `attach(fenêtre, Memory, largeur, hauteur)` | nouvelle surface (opaque ; pans et strate posés par le compositeur) |
| `commit(fenêtre, tampon, zones ≤ 16)` | adopte `tampon`, rend l'autre |
| `set_title`, `set_min_size`, `set_cursor(forme)` | — |
| `activate(série)` | demande le focus (accepté seulement avec une série récente) |
| `destroy(fenêtre)` | — |
| `clipboard_set`, `clipboard_get(série)` | 5.7 |
| `theme` | identifiant du schéma de couleur et du thème (clair ou sombre) courants et `Memory` (lecture seule) de leurs jetons |

Événements (anneau + notification) : `configure(fenêtre, taille, états :
agrandie, focus)`, `close_requested`, `focus(entrée / sortie)`,
`key(code physique, symbole, texte ≤ 16 octets UTF-8, modificateurs,
appui / relâche / répétition, série)`, `pointer(entrée, sortie,
mouvement, bouton, défilement, série)`, `frame_done(fenêtre, heure)`,
`clipboard_changed`, `theme_changed(identifiant)`, `overflow` (anneau
plein : le client relit l'état — focus, taille — par `hello`).

Relance du compositeur : toute requête porte l'époque ; une époque
périmée ou une fenêtre inconnue rend `Restarted` ; la boîte à outils
refait `hello`, recrée ses fenêtres et redessine tout.

## 7. Boîte à outils `silex-ui`

### 7.1 Décision : une boîte à outils à nous, pour Silex

Écrite pour Silex, en Rust stable, sans autre « couche de plate-forme »
que le protocole des fenêtres du compositeur (6). Les crates de logique
sont `no_std` + `alloc` (7.2) ; la liaison `silex-ui-window` et les
applications utilisent `std` (7.11). Aucune
boîte à outils étrangère (pas de `winit`, pas de pont d'accessibilité
d'une autre plate-forme, pas de découverte de polices) : Silex n'est ni
Windows ni Linux.

**Inspiration déclarée** : CPUI (https://cpui.io), dont nous
reprenons des idées, aucun code et aucune dépendance : API en mode immédiat où l'interface
est une fonction de l'état de l'application, rendu par le processeur, rien
de redessiné tant que rien ne change, rectangles abîmés, thèmes par jetons
avec clair et sombre, mise en forme du texte correcte dès le départ.

### 7.2 Crates

Chacune petite, en logique pure, sans `unsafe`, testée sur l'hôte et
sous Miri :

| Crate | Rôle |
|---|---|
| `silex-raster` | dessin 2D dans un tampon ARGB prémultiplié : chemins (droites, quadratiques, cubiques), remplissage par accumulation de couverture signée (non nul, pair-impair), traits (épaisseur, jointures, bouts), polygones à pans à 45° et leurs contours, strate (charte 13.1), mélange des couvertures (glyphes, icônes), découpe |
| `silex-text` | polices, mise en forme, bidirectionnel, coupure des lignes, repli de police, cache de glyphes ; rend des couvertures par `silex-raster` |
| `silex-layout` | modèle de mise en page (7.4) |
| `silex-theme` | jetons de la charte, schémas de couleur, chacun en thème clair et sombre (fichiers générés par `xtask`) |
| `silex-icons` | lecture de l'atlas IconPark et teinte des quatre emplacements (7.7) |
| `silex-ui` | API immédiate, identifiants et état des widgets, focus, entrées, liste d'affichage, zones abîmées, arbre sémantique (7.8) |
| `silex-widgets` | les widgets de 7.5, écrits sur `silex-ui` |
| `silex-ui-window` | liaison au protocole des fenêtres (`user/`, seule crate non pure) : surface, `commit`, événements, presse-papiers, `theme_changed`, `locale` |

Le compositeur n'utilise que `silex-raster`, `silex-text`, `silex-theme`,
`silex-icons` et, pour les invites (9.2), `silex-ui` et `silex-widgets`
dans son propre processus.

### 7.3 Modèle d'exécution

- `impl App { fn ui(&mut self, ui: &mut Ui) }` : l'interface est recalculée
  depuis l'état de l'application **seulement** quand il se passe quelque
  chose (entrée, réponse d'un service, échéance demandée, `theme_changed`,
  changement de langue, `frame_done` si une animation l'a demandé — aucune
  à cette étape). Au repos : aucun réveil.
- `ui()` produit une **liste d'affichage** par widget (identifiant stable :
  site d'appel + clé). La boîte à outils compare à la liste précédente,
  déduit les **rectangles abîmés**, ne rastérise qu'eux, et `commit` avec
  ces rectangles (le tampon non adopté reçoit d'abord les zones changées à
  l'avant-dernier rendu : âge 2).
- État propre aux widgets (défilement, curseur de texte, déroulé d'une
  liste, focus) gardé par la boîte à outils, indexé par identifiant ; l'état
  métier est celui de l'application, seule source de vérité.
- Les tailles mesurées au passage précédent servent à placer ; si une
  taille change, `ui()` est rejoué une fois (au plus deux passages par
  événement).

### 7.4 Mise en page

Lignes, colonnes et piles, à la manière de *flexbox* réduit : taille
fixe, contenu, remplissage ou fraction ; minimum et maximum ; marges et
espacements **en jetons** de la charte ; alignement en **début / fin**,
jamais gauche / droite : en écriture de droite à gauche, la mise en page
entière est mise en miroir (ordre des enfants d'une ligne, icônes
directionnelles, barres de défilement). Le texte s'enroule ou se tronque
avec un signe de troncature ; aucune largeur n'est calculée pour un texte
donné (localisation, 7.9). Pas de CSS, pas de grille générale.

### 7.5 Widgets (ce dont ont besoin les premières applications)

| Widget | Utilisé par |
|---|---|
Liste alignée sur la charte (13.3), qui en fixe l'aspect et les états :

| Widget | Utilisé par |
|---|---|
| `Label`, `Text` (plusieurs lignes, sélectionnable) | tous |
| `Icon` (multicolore ou trait, charte 5.2), `Monogram` (icône manquante) | tous |
| `Button` (normal, principal, danger, large, compact, icône seule) | tous |
| `TextInput` (une ligne, recherche, sélection, presse-papiers) | lanceur, sélecteur, renommage, Réglages |
| `Segment` (2 à 4 options ; remplace interrupteur et boutons radio) | Réglages, sélecteur |
| `Checkbox` | sélecteur (« Se souvenir de ce fichier »), Réglages (« Garder mes données ») |
| `Counter` (− valeur +, unité donnée par le formateur régional : Mo, ports) | quotas, pare-feu |
| `Slider` | part de processeur |
| `Gauge` | usage des quotas, copies |
| `PortChip` (puce de port modifiable) | pare-feu |
| `List` (virtualisée, lignes de liste et d'arbre repliable, titres de groupe, sélection simple ou multiple) | fichiers (barre latérale), Réglages, lanceur, bulles |
| `Table` (en-têtes, colonnes) | fichiers (vue liste), Réglages, connexions récentes |
| `IconGrid` (cases icône + nom) | fichiers (vue grille) |
| `Tabs` (barre d'onglets, débordement) | terminal, Réglages |
| `Menu`, `ContextMenu` (surface `popup`) | fichiers, terminal, Réglages |
| `Tooltip` (toute troncature, charte 11.1) | tous |
| `ScrollArea` (barre toujours visible quand le contenu déborde) | tous |
| `Row`, `Column`, `Stack`, `Spacer`, `Separator` | tous |
| `Dialog` (modale dans la fenêtre, sans voile) | confirmations, propriétés |
| `Notification` (bulle) | `desktop` |
| `TerminalView` (grille de cellules de `silex-term`, sélection) | terminal |
| `Breadcrumb` | gestionnaire de fichiers, sélecteur |

Pas d'interrupteur, de liste déroulante, d'image matricielle ni de badge
(charte 13.2 et 14) ; d'autres widgets s'ajoutent quand une application en
a besoin. Les éléments « système seulement » de la charte (barre de titre,
puces de capacité, panneau d'usage, cadre de demande, bande système avec
repère) ne sont pas dans `silex-widgets` : ils vivent dans le compositeur.
Clavier partout : `Tab` / `Maj+Tab`, flèches dans les listes, `Espace` et
`Entrée`, raccourcis par application.

### 7.6 Texte : candidats, licence, audit

| Besoin | Candidat retenu | Écartés | `no_std` (pour mémoire) |
|---|---|---|---|
| lecture des polices et contours | `skrifa` (MIT / Apache-2.0) | `ttf-parser` (MIT / Apache-2.0) | à vérifier |
| mise en forme (crénage, ligatures, marques combinantes, écritures complexes) | `harfrust` (portage de HarfBuzz ; licence MIT à vérifier) | `rustybuzz` (MIT) | à vérifier |
| rastérisation des glyphes | `silex-raster` (à nous ; un seul rastériseur pour le texte, les formes et les icônes) | `zeno`, `fontdue`, `ab_glyph` | — |
| bidirectionnel (UAX 9) | `unicode-bidi` (MIT / Apache-2.0) | écrire le nôtre | à vérifier |
| graphèmes et mots (UAX 29) | `unicode-segmentation` (MIT / Apache-2.0) | — | à vérifier |
| coupure des lignes (UAX 14) | tables générées par `xtask` depuis la base Unicode, code à nous | `unicode-linebreak` (Apache-2.0) | — |

`skrifa` et `harfrust` partagent la même pile de lecture (`read-fonts`, à vérifier) :
une seule analyse des fichiers de police. Comme `std` existe quand le
bureau s'écrit, ces crates sont utilisées dans leur configuration
ordinaire. **Le compositeur est lui aussi écrit avec `std`** (décidé :
fils, temps et fichiers de `std` ; aucune perte de sécurité, ses
capacités restent les mêmes) : le fonctionnement `no_std` de ces crates
ne compte pour aucun composant. **Politique** (conception d'ensemble 4.7) :
crates tierces en **espace utilisateur seulement**, jamais dans le noyau
ni dans `xtask` ; Rust pur ; licence permissive (MIT, Apache-2.0, Zlib,
BSD) ; version exacte figée ; listées dans `docs/dependencies.md` avec
raison et dépendances transitives (les polices, sous SIL OFL 1.1, y sont
listées de même) ; blocs `unsafe` relevés et relus par le
propriétaire avant l'ajout ; ne reçoivent comme polices que celles du
système ; tests de l'hôte qui leur passent des polices et des textes
mutés au hasard (générateur déterministe) sans panique ni boucle.

- **Polices fournies** (choix de la charte, licence avec elles, dans
  `resources/fonts`, charte 3) : Atkinson Hyperlegible Next (interface)
  et JetBrains Mono (chasse fixe), toutes deux SIL OFL 1.1 ; Atkinson ne
  couvrant ni le grec, ni le cyrillique, ni le vietnamien, le repli Noto
  Sans est livré, ainsi que Noto Sans Hebrew et Noto Sans Arabic pour le
  texte de droite à gauche et ses tests (la charte, 14, installe les
  replis avec la langue : à cette étape ils sont livrés d'office, ≈ 0,9 Mio
  mesuré par la charte) ; pas de CJK à cette étape (taille). Elles sont lues
  une fois par la session dans des `Memory` en lecture seule, partagées
  par tous les processus (capacité `fonts`) ; aucune découverte de police.
- **Repli** par écriture (table de la charte) ; un glyphe absent de toutes
  les polices est un **cadre portant le point de code** en hexadécimal.
- Pas d'optimisation des contours (*hinting*), anticrénelage en niveaux
  de gris, positions au quart de pixel ; cache de glyphes de 1 Mio par
  processus (LRU) ; mise en forme gardée par chaîne et style.

### 7.7 Icônes IconPark

- Jeu : **IconPark** (bytedance/IconPark, Apache-2.0, environ 2 680 SVG
  — nombre à vérifier —, grille 48 × 48, trait de 4), en forme
  **trichrome** (trois couleurs du schéma plus l'encre). Seuls les SVG
  employés (correspondance de la charte, 5.4, plus les types de fichiers
  et les applications) sont **recopiés dans le dépôt** avec le `LICENSE`
  d'IconPark (`assets/iconpark/<Catégorie>/<nom>.svg`), listés dans
  `docs/dependencies.md`, attribués dans `NOTICE` et « À propos » ; pas
  le jeu entier (légèreté).
- Quatre couleurs repères = quatre **emplacements** : trait extérieur
  (`black`), remplissage extérieur (`#2F88FF`), trait intérieur
  (`white`), remplissage intérieur (`#43CCF8`) — vérifié sur les 74 SVG
  recopiés par la charte, qui n'emploient que ces couleurs et `none`. Un
  schéma de couleur de la charte fournit trois couleurs d'icône
  (`icone_1`, `icone_2`, `icone_3`) et l'encre (`icone_encre`), associées
  aux quatre emplacements (charte 5.1) ; la forme « trait » (charte 5.2)
  teint les emplacements de trait en `currentColor` et laisse les
  remplissages vides.
- **Rastérisation à la construction seulement, par `xtask`, jamais à
  l'exécution** : lecteur du sous-ensemble de SVG qu'emploie IconPark
  (crate `silex-svg-subset`, `no_std`, à nous : `path`, `rect`, `circle`,
  `ellipse`, `line`, `polyline`, `polygon`, `g`, attributs de trait et de
  remplissage — liste exacte à vérifier sur le jeu ; un élément inconnu
  fait échouer la construction en nommant l'icône) et `silex-raster`.
  `xtask` reste sans dépendance tierce.
- **Jusqu'à quatre masques de couverture par icône et par taille, un par
  emplacement.** Les éléments sont peints dans l'ordre du SVG ; le
  résultat étant linéaire en les couleurs, on range pour chaque pixel le
  **poids** de chaque emplacement (8 bits, somme ≤ 255 = opacité). À
  l'affichage : `couleur = Σ poids(e) × couleur(e)` (prémultiplié) — exact
  pour toutes couleurs, même quand un trait intérieur recouvre un
  remplissage. Un emplacement inutilisé n'a pas de masque.
- **Tailles** : 16, 24, 32, 48, 64 pixels (charte 5.3 ; 20 interdit),
  facteur d'échelle 1 à cette étape (les masques × 2 viendront avec la
  haute densité) ; le trait est multiplié par le facteur de la charte
  (0,75 ou 1) pour tomber sur des pixels entiers.
- **Atlas** (`resources/icons/iconpark.atlas`) : en-tête (signature,
  version, tailles, nombre d'icônes, somme de contrôle) ; index trié par
  empreinte FNV-1a 64 bits du nom (32 octets par icône : empreinte,
  décalage et longueur par taille, masque des emplacements présents) ;
  puis les masques présents, compressés par plages (RLE par ligne). Noms
  lisibles dans une table à part, pour les outils.
- **Chargement paresseux** : l'index (32 octets par icône, quelques Kio)
  partagé comme les polices ; chaque icône lue à sa première demande, à
  la taille demandée. Cache par processus : masques décompressés (LRU) et
  images teintées du schéma courant.
- **Mémoire** : une icône à 24 px à trois emplacements ≈ 1,7 Kio, à 48 px
  ≈ 6,9 Kio ; bureau au repos (≈ 120 icônes à 24 et 48 px) ≈ 1 Mio de
  masques + ≈ 1,3 Mio d'images teintées ; gestionnaire de fichiers
  (≈ 40 icônes) < 0,5 Mio. Atlas sur disque : à mesurer (seules les
  icônes recopiées y sont).
- **Changement de schéma de couleur** : aucun nouvel atlas ; images
  teintées jetées, redessin.

### 7.8 Thèmes et accessibilité

- **Jetons** : ceux de la charte (`tokens.toml` : couleurs, pans,
  traits, strate, espacements, hauteurs, tailles de texte, couleurs
  d'icônes, encre), compilés par `xtask` en une énumération Rust (`Token`)
  et en un fichier binaire par schéma et thème
  (`resources/themes/<schéma>-clair.tokens`, `-sombre.tokens` ; palette
  = neutres du thème ∪ états du thème ∪ couleurs du schéma, charte 13.4).
  Un widget ne contient aucune valeur littérale.
- **Propagation d'un changement** : Réglages → `session.set_theme(schéma,
  thème)` (dans `config` de la session) → `compositor.set_theme(schéma,
  thème)` : le
  compositeur redessine ses décorations et envoie `theme_changed` à tous
  ses clients ; `silex-ui-window` relit les jetons (`theme`), jette les
  images teintées et rejoue `ui()` avec tout l'écran abîmé. Cible : écran
  redessiné en moins de 100 ms (16).
- **Arbre sémantique dès le premier jour** : chaque widget émet, en plus de
  sa liste d'affichage, un nœud (rôle, nom accessible, valeur, états,
  rectangle, actions possibles, relations, sens d'écriture). L'arbre est
  tenu à jour à chaque passage. Aucun lecteur d'écran n'existe encore
  (pas de son) ; l'arbre sert dès maintenant aux **tests** (dans les
  builds de test, `silex-ui-window` peut l'écrire sur la série :
  `ui-tree: button "Autoriser" enabled focused`), et un protocole
  d'accessibilité pourra le publier plus tard sans changer les widgets.
  Restent garantis dès maintenant : navigation complète au clavier,
  contraste et tailles de la charte.

### 7.9 Localisation dans la boîte à outils

Mécanisme commun de l'étape 3 (section 14 : catalogues, `silex-l10n`,
service `locale`). Ce qu'il impose à l'interface :

- UTF-8 partout ; mise en forme complète (7.6) ; **texte bidirectionnel
  et mise en page miroir dans le modèle dès le départ** (7.4), même si les
  premières langues livrées s'écrivent de gauche à droite — la police
  arabe et hébraïque fournie sert aux tests.
- Coupure des lignes selon UAX 14 ; troncature visible ; **aucune mise en
  page qui suppose la longueur d'un texte** (la pseudo-langue allonge de
  40 %) ; **aucune phrase construite par concaténation** : un message est
  une entrée de catalogue avec ses arguments.
- Formats régionaux (nombres, tailles, dates, heures) par `silex-l10n` ;
  changement de langue ou de région → rejouer `ui()`, sans redémarrage.
- **Méthodes de saisie** (IME) : plus tard ; le protocole des fenêtres
  réserve dès la version 1.0 les événements `text_preedit` et
  `text_commit` et la requête `set_text_input_area` (ignorés par le
  compositeur 1.0), pour qu'une méthode de saisie se branche sans changer
  `TextInput`.

### 7.10 Le processeur graphique plus tard

Ce qui reste neutre pour qu'un chemin GPU (`virtio-gpu` 3D, puis de vrais
pilotes) s'ajoute sans changer les applications :

- le **genre de tampon** d'une surface est un champ de `attach` : `shm`
  (une `Memory`, seul genre en 1.0) ; un genre `gpu` (ressource du pilote)
  s'ajoutera par une mineure du protocole ;
- `commit` et reprise du tampon précédent, zones abîmées, `configure`,
  `frame_done`, événements : indépendants du genre de tampon ;
- format de pixel unique et explicite (ARGB 8888 prémultiplié, sRGB),
  facteur d'échelle porté par `configure` (toujours 1 en 1.0) ;
- dans le compositeur, la composition est derrière un trait `Renderer`
  (rendu processeur aujourd'hui) ; dans la boîte à outils, la
  rastérisation est derrière la liste d'affichage : un rendu GPU de la
  liste d'affichage remplacera `silex-raster` sans toucher aux widgets.

### 7.11 Écrit avec `std`, développé sur Silex

Ce que change le fait que `std` et le compilateur existent avant le
bureau :

- **`std` permis** pour `silex-ui-window`, le compositeur, la session, le
  bureau et les applications : `std::fs` sur les capacités (espace de
  noms par processus, étape 4), fils, `HashMap`, temps. Les crates de
  logique (`silex-raster`, `silex-text`, `silex-layout`, `silex-theme`,
  `silex-icons`, `silex-ui`, `silex-widgets`, `silex-l10n`) restent
  `no_std` + `alloc` : elles servent aussi à la console de l'étape 3 et
  aux outils de construction, et se testent sous Miri sans rien de plus.
- **Crates tierces** : la contrainte `no_std` tombe pour la pile de texte
  (7.6) ; la politique de licence et d'audit ne change pas (Rust pur,
  licence permissive, version figée, `unsafe` relu, sources **vendues**
  dans le dépôt : il n'y a pas de réseau sur Silex avant l'étape 7).
- **Boucle d'édition, construction, exécution sur Silex** : l'éditeur
  `edit` dans le terminal texte, `cargo` (ou le pilote de construction de
  repli, étape 5), `xtask` lancé sur Silex ; un programme d'interface est
  lancé depuis le shell texte (`run --dev`) et s'affiche par le
  compositeur dès que celui-ci existe (jalon 6.2 ; avant lui, la
  démonstration 6.1 dessine par le protocole `display` en reprenant
  l'écran à la console, puis le lui rend à la sortie).
- **Entrée et sortie des sources** : par le disque de données
  (`virtio-blk`) que l'hôte lit et écrit hors ligne (`xtask disk put/get`,
  étape 3, section 8), machine arrêtée ; aucun autre canal avant le
  réseau.
- **Ce qui reste sur l'hôte** : la porte de qualité locale (`cargo xtask
  check`), les scénarios QEMU (captures, injection d'entrées, mesures),
  et la construction des versions livrées (LLVM, étape 5, 7.4). Chaque jalon de cette
  étape est donc prouvé comme les autres : construit, puis exécuté sous
  QEMU par un scénario automatique.

### 7.12 Stratégie de test

Comme partout dans le projet : la logique pure (mise en page, état des
widgets, liste d'affichage et zones abîmées, mise en forme et coupure du
texte, rastériseur comparé à des images de référence calculées, teinte des
icônes, arbre sémantique) est testée sur l'hôte et sous Miri ; le reste
est prouvé par les scénarios QEMU (captures et lignes `ui-tree:`).

## 8. Session et bureau

### 8.1 `session`

- Lance les applications (seule à créer des processus d'interface) :
  identité par `permd.register` (étape 3, 13.2), quotas (manifeste, puis
  réglages de l'utilisateur gardés par `permd`), ses trois dossiers
  `config`, `cache`, `data` (obtenus de `permd`, qui les crée avec leurs
  domaines à la première exécution ; étape 3, 9.6), connexion au
  compositeur étiquetée par le numéro de client, enregistrement du client
  auprès du compositeur (nom, icône, installée ou non). Une application
  `single_instance` déjà ouverte est mise au premier plan au lieu d'être
  relancée.
- Superviser : notification de fin de chaque application ; à la fin,
  `compositor.client_gone`, notification de l'utilisateur, traduction des
  codes de sortie.
- Une application lancée depuis le terminal par le shell reste un enfant
  du shell, sans fenêtre (pas de connexion au compositeur) : seule la
  session ouvre des fenêtres. Le shell peut demander à la session de lancer
  une application graphique (`open <id>`).
- Après une relance du compositeur, la session lui réenregistre ses
  clients (`sync_clients`).
- Thème : 7.8 ; langue : service `locale` (étape 3, 14.3), dont la session transmet la capacité à chaque application.

### 8.2 `desktop`

Une seule application au rôle `shell` (le rôle donne les couches
`background`, `panel`, `overlay` et les raccourcis réservés) :

- **Fond du bureau** (couche `background`) : selon la charte.
- **Panneau** : bouton du lanceur, applications ouvertes (identité,
  focus, clignotement d'une demande d'attention), horloge (heure UTC
  + fuseau fixé dans les réglages, réveil à la minute : N5, N4), zone des
  indicateurs d'usage (dessinée par le compositeur dans la couche
  `system`, pas par le bureau : 9.6).
- **Lanceur** (`Super`) : liste des applications installées (manifestes
  lus par la session ; une liste, pas une grille : charte 6.3), recherche
  par nom au clavier.
- **Sélecteur de fenêtres** (`Alt+Tab`) : vignettes **non** — liste
  d'identités et de titres (le bureau ne voit pas les pixels des autres).
- **Notifications** : servies par le `desktop` (protocole
  `silex-proto-notify`) ; une application ne peut en envoyer qu'avec
  l'autorisation `notifications` ; chaque bulle porte l'identité vérifiée
  (étiquette de la poignée), 5 par minute par application au plus ; durée
  et forme de la bulle selon la charte (6.12 : 8 s, ou jusqu'à fermeture
  si elle porte une action, jamais retirée sous le pointeur).

## 9. Autorisations et quotas en interface graphique

Le cœur est celui de l'étape 3 (section 13) : manifeste d'application,
identité calculée par `permd`, `request` / `collect`, durées, mémoire des
décisions dans `appdata/org.silex.permd/data`, révocation par le noyau (N15), quotas
appliqués par le noyau et les services. L'étape 6 change l'interface, pas
le modèle.

### 9.1 Ressources

| Ressource | Service qui sert la poignée | Portée | Étape du service |
|---|---|---|---|
| `files` | `fs` (sélecteur, 9.3) | un fichier ou un dossier choisi, lecture ou lecture-écriture | 3 |
| `network` | service réseau (`netsvc`), politique tenue par le pare-feu (9.9) | `NetPolicy` : direction, protocoles, ports, portée, débit (étape 3, 13.7) | 7 (doublure de test ici) |
| `microphone`, `camera` | service audio, service caméra | un flux ; périphérique choisi | après l'étape 7 (interfaces ici) |
| `clipboard-read` | compositeur | lire sans geste | 6 |
| `notifications` | `desktop` | envoyer des bulles | 6 |
| `screen-capture` | compositeur | une image, ou un flux | 6 |
| `input-devices` | — | réservé au système, jamais accordé à une application à cette étape | — |
| `launch:<id>` | session | lancer l'application `<id>` ou lui ouvrir un fichier | 6 |

Rien n'est accordé à l'installation ni au lancement ; les trois dossiers
`config`, `cache`, `data` ne sont pas une autorisation (ils sont à
l'application) ; tout autre fichier passe par le sélecteur (9.3).

### 9.2 Invites du compositeur : le chemin de confiance

- `permd` ouvre l'invite par `compositor.prompt(client, ressource,
  portée, raison, choix)` (étiquette « invites », que seul `permd`
  détient) ; le compositeur la **dessine lui-même** dans la couche
  `system` : identité vérifiée (icône, nom, « non installée » le cas
  échéant), ressource et portée en mots simples **tirées du catalogue du
  système** dans la langue de l'utilisateur, raison tirée du catalogue de
  l'application, montrée entre guillemets et attribuée (« Raison donnée
  par l'application : « … » », sans caractères de contrôle
  bidirectionnels), puis les quatre choix de la charte (7.2), empilés
  dans cet ordre : « Refuser », « Cette fois », « Tant que l'application
  est ouverte » (durée « pendant l'exécution » de l'étape 3, 13.5),
  « Toujours ». Le choix revient à `permd` par un anneau et une
  notification.
- **Infalsifiable** : une application peut dessiner une imitation dans sa
  fenêtre, mais (a) l'invite réelle est attachée à la fenêtre de
  l'application, qui passe en inactive (pas de voile : charte 6.11), avec
  un cadre `cadre_systeme` et une position que seule la couche système
  peut avoir (déborde sur la barre de titre infalsifiable de la fenêtre,
  filet vers la puce « demande ») ; (b) la bande système porte le
  **repère personnel** (charte 7.1) : un mot choisi par l'utilisateur,
  gardé dans le dossier `config` du compositeur, jamais transmis à une
  application, qui ne peut donc pas l'imiter ; (c) une imitation
  n'accorde rien.
- **Impossible à couvrir** : la couche `system` est au-dessus de tout ;
  aucune application n'y a accès ; pendant l'invite, la fenêtre demandeuse
  ne reçoit aucune entrée.
- **Impossible à piloter** : aucun protocole n'injecte d'entrées ; les
  boutons ne sont armés qu'après 500 ms et seulement si le pointeur a
  bougé ou qu'une touche a été relâchée après l'apparition (contre le clic
  piégé) ; le focus initial est sur « Refuser » et `Entrée` n'accorde
  jamais par défaut (la sécurité l'emporte : une frappe en cours dans une
  autre fenêtre ne peut pas accorder ; la charte, 7.2, est à aligner).
- Une seule invite à la fois à l'écran ; les autres attendent dans
  `permd`.

### 9.3 Sélecteur de fichiers du système (*powerbox*)

- `picker` : application système (identité `org.silex.picker`, rôle
  `system-ui`), détient `user` en lecture et l'étiquette de marquage de
  `fs` par `permd`. Sa fenêtre est dans la couche `system`, cadre du
  compositeur « Choisir pour « Nom de l'application » ».
- Une application qui veut un fichier fait `request(files, {ouvrir |
  modifier | enregistrer, types})` : **il n'y a pas d'invite** — choisir
  dans le sélecteur est l'accord. Annuler = refus, non mémorisé.
- Le sélecteur rend, par `permd`, une poignée du seul fichier (ou dossier)
  choisi, marquée d'un numéro d'autorisation (révocable, N15), droits :
  ceux du segment « Accès donné » du sélecteur (charte 7.4 : « Lecture
  seule » / « Lecture et modification »), présélectionné d'après la
  demande (lecture pour « ouvrir », lecture-écriture pour « modifier » et
  « enregistrer » — le fichier est alors créé par le sélecteur) ;
  l'utilisateur peut réduire l'accès, jamais l'élargir au-delà de la
  demande.
- « Se souvenir de ce fichier » (case du sélecteur) = durée « toujours » :
  l'application reçoit un jeton opaque à garder dans `data` et le
  présente à `restore` aux exécutions suivantes.
- Ouvrir un fichier depuis le gestionnaire de fichiers (double-clic,
  « Ouvrir avec ») est le même geste : la session lance l'application et
  lui donne ce fichier (10).

### 9.4 Application Réglages

`org.silex.settings`, application système (étiquette d'administration de
`permd`, étiquette « réglages » de la session) :

- **Autorisations** : par application (décisions par ressource et portée,
  durée ; « Révoquer », « Oublier les décisions ») et par ressource (qui
  y a accès) ; **accès récents** (100 derniers par application : heure,
  ressource, portée, accordé ou refusé).
- **Quotas et usage** : par application, mémoire (pages débitées / quota,
  N11), part de processeur (temps consommé, mises en attente pour budget
  épuisé, N11), processeurs, disque (usage et limite de `config`, `cache`,
  `data`, et total), débit réseau (étape 7). Les réglages prennent effet au
  prochain lancement pour la mémoire et le disque (pas de réduction sous
  l'usage courant), tout de suite pour le budget et l'affinité (N13, N14 :
  `MANAGE` sur le processus, par la session).
- **Stockage** : par application, « Vider le cache », « Exporter la
  configuration » (vers un fichier choisi dans le sélecteur), « Importer »,
  « Réinitialiser » (vide `config` et `cache`, garde `data` sauf case
  cochée), « Désinstaller » (case « Garder mes données », cochée par
  défaut) ; liste des données orphelines d'applications désinstallées
  (supprimer, exporter) ; identités de développement et programmes non
  installés (étape 3, 9.6).
- **Réseau et pare-feu** : 9.9.
- **Apparence** : schéma de couleur, clair / sombre (7.8).
- **Langue et région** : langues préférées, formats régionaux, fuseau,
  langue propre à une application (service `locale`, étape 3, 14.3).
- **Clavier** : disposition (réglage séparé de la langue, service `locale`), délai et vitesse de répétition.

### 9.5 Réseau, micro, caméra : interfaces fixées maintenant

- Réseau : section 9.9 (pare-feu intégré) et étape 3, 13.7. Un service
  **doublure** `net-stub` (build de test) joue le service réseau à cette
  étape (`connect` vers un écho local sur des ports simulés), et applique
  déjà la politique lue chez `fwd`, pour prouver la chaîne demande →
  invite → poignée → refus ou succès → révocation.
- Micro, caméra : `request(microphone | camera, {périphérique: défaut})`
  ; le service système correspondant (à venir) détiendra la classe du
  registre (étape 2, 15.2), fabriquera par `permd` des poignées de flux
  marquées, et signalera à `permd` `stream_opened(autorisation)` /
  `stream_closed(autorisation)`. Le protocole des flux (anneaux d'échantillons
  ou d'images) sera défini avec les pilotes ; celui du courtier est figé
  ici (`silex-proto-perm` 1.0).

### 9.6 Indicateurs d'usage

Dessinés **par le compositeur**, dans la couche `system`, à un endroit fixe
du panneau (que le bureau ne peut pas couvrir) : un indicateur par
ressource sensible active — micro, caméra, capture d'écran continue,
écoute réseau — tant qu'un flux est ouvert (`permd` → compositeur), sous
la forme des puces de capacité de la charte (6.13 : `vif` pour les
capteurs, `usage` au trait pour un accès réseau ou fichier en cours) ; la
même puce paraît dans la barre de titre de l'application. Un clic ouvre
la bulle « En cours d'utilisation » (charte 7.3), qui montre quelles
applications l'utilisent et permet de révoquer (« Couper »). Ils
sont obligatoires : un flux ne s'ouvre pas si le compositeur ne confirme
pas l'affichage de l'indicateur (pas de compositeur, pas de micro).

### 9.7 Quotas visibles

En plus de Réglages : une application qui atteint son quota de mémoire se
termine (`OUT_OF_MEMORY`) et la notification le dit, avec « Ouvrir les
réglages » ; une application ralentie par son budget porte, dans son
entrée du panneau, un indicateur discret (série N11 de mises en attente).

### 9.8 Contre la fatigue des invites

On ne demande qu'au moment de l'usage, jamais au lancement ; jamais pour
ce que le sélecteur rend implicite (fichiers) ; une invite à la fois ;
ressources groupées (`files` couvre ouvrir et enregistrer) ; refus
mémorisé au second refus ; 3 refus en 1 minute coupent les demandes
jusqu'au prochain lancement ; « Toujours » proposé, jamais présélectionné.

### 9.9 Pare-feu intégré

Exigence du propriétaire : les droits réseau descendent jusqu'aux ports,
et le pare-feu fait partie du système. Il n'est pas un filtre de paquets
ajouté par-dessus : **une règle n'est pas « jeter les paquets du
processus x », mais « cette application n'a jamais reçu l'autorité »**.
La pile et le moteur sont à l'étape 7
(`2026-12-07-silex-etape-7-reseau-parefeu.md`) ; l'étape 6 livre la partie
courtier et interface, contre la doublure `net-stub`.

- **Deux couches.**
  1. *Capacités* : aucun processus n'atteint la pile sans une poignée
     fabriquée pour lui, qui porte sa `NetPolicy` (direction, protocoles,
     plages de ports, portée, débit, taux de nouvelles connexions ; étape 3,
     13.7). Le service réseau l'applique à la création d'une prise, au
     `bind`, au `connect` et à chaque envoi.
  2. *Politique du système*, pour ce que les capacités ne disent pas : 
     politique entrante par défaut (tout est jeté sauf vers un port
     qu'une capacité `listen` détient — et jeté sans réponse, pas de `RST`),
     règles des services du système (déclarées dans le manifeste d'`init`,
     section `[network]` comme pour une application, sans invite),
     règles par interface (`lo`, chaque carte), journal des refus, limite
     du taux de nouvelles connexions entrantes et sortantes (globale et par
     application).
- **Service `fwd`** (pare-feu) : détient le magasin des règles (ses trois
  dossiers : règles du système dans `config`, journal dans `cache`),
  enregistre les politiques que `permd` lui donne sous chaque numéro
  d'autorisation, les sert au service réseau, garde le journal (refus,
  connexions récentes par application), et prévient le service réseau
  d'une révocation. Couches : `fs` < `fwd` < service réseau < `permd`
  (`permd` appelle `fwd` ; le service réseau appelle `fwd` ; `fwd`
  n'appelle personne au-dessus de `fs`).
- **Protocole `silex-proto-netpolicy`** (version 1.0) :

| Méthode | Appelant | Effet |
|---|---|---|
| `register(autorisation, identité, NetPolicy)` | `permd` | enregistre la politique d'une autorisation |
| `revoke(autorisation)` | `permd` | oublie la politique ; prévient le service réseau |
| `policy(autorisation)` | service réseau | rend la politique (mise en cache) |
| `system_rules` / `set_system_rules` | service réseau / Réglages (administration) | politique du système |
| `log(événement)` | service réseau | refus, connexion acceptée ou fermée (direction, protocole, adresse et port distants, nom DNS s'il est connu, octets) |
| `recent(identité, curseur)` | Réglages | connexions et refus récents d'une application |
| `summary(identité)` | Réglages | ports et portées détenus, débit consommé |

- **Invite** : quand une application demande une politique qui n'est pas
  couverte par ses décisions (nouveau port, nouvelle portée, `listen`),
  le compositeur montre l'invite de 9.2 en mots simples : « « Nom » veut
  se connecter à internet, TCP, port 443 », « … veut recevoir des
  connexions du réseau local sur le port 8080 ». Une demande à portée
  `internet` sur tous les ports est montrée comme telle, en avertissement.
- **Réglages → Réseau et pare-feu** : par application, les ports et portées
  détenus (avec leur durée), le débit consommé, les connexions récentes et
  les refus (`recent`) ; « Révoquer » par règle ; politique du système
  (entrante par défaut, services du système, interfaces, taux) en lecture,
  modifiable avec confirmation ; journal des refus.
- **Révocation** : N15 ferme les poignées ; `fwd` prévient le service
  réseau, qui ferme toutes les prises créées sous ce numéro : `RST` pour
  TCP, prise fermée pour UDP, `listen` arrêté. L'application voit `Revoked`
  sur ses opérations suivantes, jamais une faute.
- **Indicateur** : une application qui écoute un port allume l'indicateur
  « écoute réseau » (9.6).

## 10. Gestionnaire de fichiers

`org.silex.files`, application système : détient `user` (lecture-écriture)
— visible comme tel dans Réglages (« Accès à vos fichiers, application
système »).

- Navigation dans `user` (arborescence latérale des dossiers usuels, vue
  en grille d'icônes ou en liste, fil d'Ariane qui ne remonte pas
  au-dessus de `user`) ; icônes par type de fichier (table extension →
  icône IconPark, dans `resources`).
- Opérations : nouveau dossier, renommer, copier, couper, coller (dans
  l'application ; le presse-papiers du système ne porte que du texte),
  supprimer (avec confirmation ; pas de corbeille), propriétés (taille,
  dates, domaine et usage).
- Ouvrir : par type, l'application associée (déclarée dans les
  manifestes) ; « Ouvrir avec » liste les applications qui déclarent le
  type. La session lance l'application et lui passe la poignée du seul
  fichier, marquée « pendant l'exécution ».
- Copies longues : par blocs de 1 Mio, avec barre de progression et
  annulation ; jamais d'appel de plus de 1 Mio (règle d'attente : `fs`
  répond vite).

## 11. Terminal graphique

`org.silex.terminal`, application système : détient `user`
(lecture-écriture) et `apps` (lecture), qu'il donne au shell qu'il lance.

- Modèle : `silex-term` (étape 3) ; rendu par la boîte à outils (police à
  chasse fixe de la charte, jetons des 16 couleurs ANSI du thème
  courant, charte 2.5) ; historique 5 000 lignes.
- Serveur `silex-proto-term` pour le shell et ses programmes (étape 3,
  11.3) : rien ne change pour eux entre la console et le terminal.
- Sélection à la souris, `Ctrl+Maj+C` / `Ctrl+Maj+V` par le presse-papiers
  du compositeur, collage encadré (2004) si le programme l'a demandé.
- Le terminal se redimensionne avec sa fenêtre (événement de taille du
  protocole `term`).
- Onglets (charte 8.3) : un shell par onglet, dans le même processus ;
  plusieurs fenêtres de terminal = plusieurs processus.

## 12. Rendre la sécurité visible

1. **Identité** dans chaque barre de titre, dessinée par le compositeur ;
   « non installée » pour un programme lancé depuis un fichier.
2. **Puces de capacité** dans la barre de titre (charte 6.13) : une par
   accès détenu (`seule`, `usage`, `vif`, `demande`) ; un clic ouvre la
   bulle « En cours d'utilisation » filtrée sur la fenêtre, d'où l'on
   passe à la page de l'application dans Réglages.
3. **Indicateurs d'usage** (9.6) pour les ressources sensibles.
4. **Invites** systématiques et reconnaissables (9.2).
5. **Réglages** : par application et par ressource, accès récents, quotas
   et usage.
6. Les applications système (fichiers, terminal, sélecteur, réglages,
   bureau) sont listées comme telles avec ce qu'elles détiennent.

## 13. Ce que cette étape demande au noyau

Aucun ajout nouveau. Elle s'appuie sur N1 (tampons en `WC`), N4
(répétition des touches, horloge du panneau, délais), N5 (heure), N7,
N8, N9 (surfaces des clients, polices partagées), N17 à N19 (fils, 3.4), N11 (usage dans
Réglages), N12, N13 et N14 (budget et affinité ajustés en cours
d'exécution par la session), N15 (révocation), N16 (bandes de priorité :
compositeur au-dessus des applications). Résolution des échéances : le
battement de 10 ms du jalon 1.3 suffit, parce que le compositeur est
rythmé par ses `present` et non par une minuterie et qu'il n'y a pas
d'animation ; si des animations arrivent, il faudra une minuterie
ponctuelle (TSC-deadline ou minuterie de l'APIC en mode ponctuel), qui
amenderait 1.3.

## 14. Décisions

| Décision | Raison | Coût si c'est faux |
|---|---|---|
| Boîte à outils à nous, rendue par le processeur (GPU plus tard, 7.10), logique `no_std` + liaison `std`, sans couche de plate-forme (décision du propriétaire ; une seule inspiration déclarée, 7.1, sans code ni dépendance) | Silex n'est ni Windows ni Linux ; rien d'inutile embarqué | tout le travail est à nous : on se limite aux widgets de 7.5 |
| Mode immédiat, liste d'affichage comparée, rien recalculé au repos | interface = fonction de l'état ; zones abîmées sans arbre retenu à tenir à jour | `ui()` rejoué à chaque événement : coût mesuré dès 6.1 |
| `skrifa` + `harfrust` + `silex-raster` | mise en forme correcte dès le départ ; une pile de lecture ; un seul rastériseur | licences et dépendances à vérifier ; repli `ttf-parser` + `rustybuzz` |
| Arbre sémantique produit dès le premier jour | l'accessibilité ne se rajoute pas après coup ; sert aux tests | un peu de travail par widget, sans lecteur d'écran pour l'instant |
| Bidirectionnel et miroir dans le modèle dès le départ | une langue de droite à gauche n'exigera pas de refonte | tests de droite à gauche à tenir sans langue livrée |
| Polices et index d'icônes partagés en `Memory` en lecture seule | pages partagées : tient la cible mémoire | — |
| Surfaces allouées par le client, deux tampons, le `commit` rend l'autre | quota du client ; pas d'événement « relâché » ; pas de déchirement | 2 × la taille de chaque fenêtre en mémoire |
| Composition directe dans le tampon du pilote, rythmée par `present` | aucune copie, aucun réveil au repos | pas de rythme régulier pour de futures animations |
| Genre de tampon dans `attach`, composition derrière `Renderer`, rendu derrière la liste d'affichage | ajout du GPU sans toucher aux applications | — |
| Décorations et invites dessinées par le compositeur, identité vérifiée en tête | titres et invites infalsifiables | le compositeur embarque le texte et quelques widgets |
| Aucune surface translucide ; pans à 45° et strate opaque (charte) | rendu rapide, copie de lignes seulement | pas d'effets de verre |
| IconPark trichrome, seules les icônes employées recopiées, rastérisé à la construction en 4 masques de poids (encre + 3 couleurs du schéma) | changement de schéma sans atlas ; teinte exacte ; dépôt léger | 5 tailles (charte 5.3) à 1× seulement à cette étape |
| Thème par jetons, `theme_changed` à tous les clients | une seule source de valeurs ; changement sans redémarrage | chaque application redessine (fait par la boîte à outils) |
| Une seule `session` qui crée toutes les fenêtres | identité et quotas toujours posés par un tiers de confiance | panne de la session = applications fermées |
| Chaque application ne reçoit que `config`, `cache`, `data` ; le reste par le sélecteur | bac à sable par construction ; aucun espace de noms ambiant | une application qui veut « tout » le disque passe par l'utilisateur, à chaque fichier ou dossier |
| Pare-feu = politique portée par chaque capacité réseau + politique du système dans `fwd` | une règle est une autorité non donnée, pas un filtre ; une seule source de vérité | la politique ne dit que ce que `NetPolicy` sait exprimer |
| Presse-papiers copié par le compositeur, collage sur geste | pas d'espionnage du presse-papiers | 4 Mio de texte au plus |
| Le sélecteur est l'accord pour les fichiers | pas d'invite inutile | — |
| Indicateurs obligatoires, dessinés par le compositeur | l'usage d'un capteur ne peut pas être caché | un flux échoue si le compositeur est absent |
| Textes des invites tirés du catalogue du système ; textes de l'application entre guillemets et attribués | une application ne peut pas réécrire ce que dit le système | — |
| Bureau écrit avec `std` et développé sur Silex (ordre du propriétaire : bibliothèque standard, compilateur, puis bureau) | dépendances ordinaires permises ; le système se prouve en se servant de lui-même | le bureau attend la partie la moins prévisible (le compilateur) ; repli : compilation croisée depuis l'hôte, sans changement de code |
| Pas de démarrage automatique d'applications | démarrage rapide, rien d'implicite | — |

## 15. Sécurité

### 15.1 Ce que peut un composant compromis

| Composant | Peut | Ne peut pas |
|---|---|---|
| compositeur | tout voir et tout taper : écran, frappes, presse-papiers ; mentir dans les invites (il est de confiance pour elles) | lire les fichiers, lancer un programme, fabriquer une autorisation (c'est `permd`), accéder au réseau |
| `permd` | accorder ou révoquer toute autorisation | voir l'écran, taper, lire les fichiers de l'utilisateur hors de ce qu'il marque |
| `fwd` | changer la politique réseau de tous | ouvrir une prise lui-même, voir les données des connexions |
| `session` | lancer des applications avec des quotas choisis, leur donner leurs trois dossiers | lire les fichiers de l'utilisateur, accorder une autorisation |
| `locale` | changer la langue et le clavier de tous (pénible, pas dangereux : les codes d'erreur restent) | toucher aux textes du système ailleurs que par les catalogues livrés |
| `desktop` | afficher de fausses notifications sous son propre nom, lancer des applications (sans autorisations) | voir le contenu des fenêtres, lire les frappes des autres, dessiner dans la couche système |
| `picker` | lire tout `user`, choisir à la place de l'utilisateur | écrire hors du fichier qu'il crée pour « enregistrer » |
| gestionnaire de fichiers, terminal | tout `user` | écrire `system`, les dossiers `appdata` des applications, le réseau |
| application | ce qu'on lui a donné, dans ses quotas | voir ou piloter les autres fenêtres ; lire le presse-papiers sans geste ; se placer au-dessus d'une invite ; envoyer une notification sans autorisation ; usurper une identité ; sortir de ses trois dossiers |

Un défaut de la pile de texte (crates tierces comprises) est un défaut
dans chaque processus qui l'utilise : il donne au plus les capacités de
ce processus. Les polices viennent toujours du système ; le texte, lui,
peut venir d'une application ou d'un fichier : la mise en forme et le
bidirectionnel sont exercés par des tests aléatoires sur l'hôte.

### 15.2 Ce qu'une application malveillante peut encore faire

- **Déni de service dans ses quotas** : consommer sa part de processeur
  (bornée, N13), sa mémoire, son disque ; ouvrir et fermer des fenêtres
  (3 surfaces au plus), saturer l'anneau du compositeur (sa propre file
  seulement) ; faire travailler le compositeur par des `commit` plein
  écran incessants — parade : le compositeur ne traite pas plus d'un
  `commit` par fenêtre et par trame (les suivants remplacent).
- **Canaux cachés** : temps de composition, charge du processeur, usage du
  disque, pages partagées des polices (lecture seule). Non traités.
- **Tromper l'utilisateur** : imiter dans sa fenêtre une invite, un
  sélecteur ou une autre application ; montrer un titre trompeur (mais
  après l'identité vérifiée) ; demander au moment le plus favorable ;
  glisser des caractères bidirectionnels dans son nom ou sa raison (retirés,
  14.7 de l'étape 3). Parades : identité en tête de la barre de titre,
  cadre propre à la couche système, et une imitation n'accorde rien.
- **Fatigue des invites** : bornée par 9.8.

### 15.3 Relance des services et autorisations

Les autorisations sont des poignées du noyau : elles survivent à la
relance du compositeur, du bureau et de `permd` (journal des autorisations
vivantes, étape 3, 13.6). Une relance de la session ferme les applications,
donc leurs autorisations « pendant l'exécution ». Les révocations faites
par le noyau restent faites. Une invite interrompue est reposée. Une
relance de `fwd` relit ses règles ; le service réseau garde la politique
en cache et la redemande.

## 16. Cibles mesurables

Sous QEMU + KVM, 1280 × 800 ; mesurées par `xtask` à chaque jalon.

### 16.1 La cible de 64 Mio, réexaminée

Avec notre propre boîte à outils, rien n'est embarqué au-delà du besoin :
pas de bibliothèque de plate-forme, des binaires statiques de quelques
Mio, polices et index d'icônes partagés, pages de code partagées entre
instances d'un même binaire (la session garde les segments en lecture
seule et exécutables d'un binaire déjà chargé et les projette dans la
nouvelle instance). Au repos, une seule application d'interface tourne :
le `desktop` ; le fond du bureau est sa surface `background` (5.4) :
aplat `bureau` et motif conchoïdal pré-rastérisé une fois par taille
d'écran (charte 8.1 ; ni dégradé ni image). **La cible « bureau au
repos < 64 Mio » est gardée** ; rien ne montre qu'elle soit hors
d'atteinte. Le jalon 6.1 mesure le premier processus réel ; un écart est
consigné et expliqué dans le CHANGELOG, pas masqué.

| Poste | Mio |
|---|---|
| Noyau, métadonnées des trames, tas | 6 |
| Arène DMA (dont tampon d'écran 4 Mio) | 16 |
| `devmgr` et pilotes | 4 |
| `blocksvc`, `fs` (cache 8 Mio) | 12 |
| `permd`, `fwd`, `session`, `locale` | 4 |
| compositeur (texte, glyphes, ombres, fond) | 10 |
| polices partagées | 3 |
| `desktop` (panneau, icônes, catalogues) | 5 |
| **Total** | **60** |

### 16.2 Cibles

| Mesure | Cible |
|---|---|
| Entrée du noyau → `desktop: ready` (panneau affiché) | < 1 s (hors micrologiciel) |
| Mémoire utilisée au repos | < 64 Mio |
| Application simple (une fenêtre, texte, boutons) | < 6 Mio, binaire compris |
| Mémoire avec gestionnaire de fichiers et terminal ouverts | < 96 Mio (indicatif) |
| Passage `ui()` + rastérisation après un clic sur un bouton | < 2 ms |
| Composition plein écran | < 4 ms ; zone de 100 × 100 < 0,2 ms |
| Frappe → caractère à l'écran dans le terminal | < 16 ms |
| Mouvement de la tablette → curseur | < 2 ms |
| Déplacement d'une fenêtre | 60 trames par seconde sans perte |
| Lancement du gestionnaire de fichiers → première image | < 200 ms |
| Changement de schéma de couleur ou de langue → tout redessiné | < 100 ms |
| Invite : demande → invite affichée | < 50 ms |
| Latence du terminal pendant qu'une application à 20 % de budget boucle | p99 < 16 ms |
| Au repos : réveils du `desktop` | ≤ 1 par minute (horloge) |
| Taille : compositeur < 6 000 lignes ; `silex-ui` + `silex-widgets` < 10 000 ; `silex-text` < 4 000 ; `session` < 2 000 | — |

## 17. Jalons

Le jalon 6.N donne la version 0.(33+N).0 (l'étape 5, le compilateur sur Silex, finit à 0.33.0).
Le développement se fait sur Silex (7.11) ; la construction de référence
de chaque jalon et ses scénarios QEMU tournent sur l'hôte, par la porte
de qualité locale (`cargo xtask check`). Les jalons 6.1 à 6.8 sont des
versions **locales** (commit et entrée du CHANGELOG) :
rien n'est envoyé sur GitHub tant que le bureau ne fonctionne pas ; le
premier envoi (avec intégration continue, étiquettes et versions
publiées) suit la preuve de 6.8. Chaque jalon dit aussi « construit sur Silex » : `xtask build`
lancé dans le terminal texte de Silex produit les mêmes binaires que
l'hôte avec Cranelift (étape 5, preuve de reproductibilité).

| Jalon | Version | Contenu | Preuve (scénario QEMU automatique) |
|---|---|---|---|
| 6.1 | 0.34.0 | **Faisabilité de notre pile** : `silex-raster`, `silex-text` (polices, mise en forme, bidirectionnel), `silex-layout`, `silex-ui`, premiers widgets (`Label`, `Button`), arbre sémantique ; affichage direct par le protocole `display` (compositeur pas encore là) | scénario `ui-feasibility` : une fenêtre avec un texte mis en forme (accents, ligature, un mot arabe) et un bouton ; capture (somme, sondes) ; clic injecté → `ui-tree: button "Compter" … ` puis texte changé (nouvelle somme) ; mesures consignées : mémoire du processus, binaire, première image, temps `ui()` + rastérisation après le clic (< 2 ms), rectangle abîmé limité au texte changé |
| 6.2 | 0.35.0 | Compositeur minimal : écran, entrées, surfaces, zones abîmées, couches, curseur, focus au clic ; `silex-proto-window` ; `silex-ui-window` | scénario `comp-basic` : deux clients ; clic injecté sur le second → il passe devant (sondes) ; frappes livrées au seul client focalisé |
| 6.3 | 0.36.0 | Décorations, déplacement, redimensionnement, agrandir, fermer, raccourcis réservés, répétition des touches ; jetons, schémas de couleur, atlas IconPark, `theme_changed` ; tous les widgets de 7.5 ; application `gallery` | scénario `comp-decor` : somme de fenêtres décorées ; glisser la barre de titre déplace la fenêtre ; bouton fermer → `close_requested` ; scénario `ui-gallery` : somme pour chaque schéma, clair et sombre ; changement de schéma en cours d'exécution → même somme que le démarrage dans ce schéma ; tests de l'hôte : chaque icône IconPark recopiée se rastérise à chaque taille, la teinte par poids égale le rendu direct du SVG recoloré |
| 6.4 | 0.37.0 | `session`, `desktop`, démarrage sur le bureau, pannes du tableau 4.3 | scénario `desktop` : `desktop: ready in <n> ms` (< 1 000) et `measure: memory <n> KiB` (< 65 536) ; sondes du panneau ; `Super`, nom, `Entrée` → `gallery` s'ouvre ; `Alt+Tab` ; scénario `comp-restart` : compositeur tué → fenêtres revenues, notification ; scénario `app-crash` |
| 6.5 | 0.38.0 | Autorisations en interface : invites du compositeur, `picker`, indicateurs, Réglages (autorisations, quotas, stockage, réseau et pare-feu, langue et région), puces de capacité, repère personnel, `fwd` et `silex-proto-netpolicy`, `net-stub`, quotas réglables, bac à sable | scénario `perm-net` : `net-test` demande `connect tcp 443 internet` → invite (capture), « Refuser » → `net-test: denied` ; relance, « Tant que l'application est ouverte » → `net-test: echo ok` sur 443 ; port 80 → `net-test: port 80 refused` et `fwd: refused org.silex.nettest tcp 80` ; révocation dans Réglages → `net-test: revoked`, connexion fermée, fenêtre restée ; scénario `perm-cover` : `evil-test` tente de se placer et de focaliser pendant l'invite → l'invite reste au-dessus et focalisée, ses clics avant 500 ms ignorés ; scénario `perm-picker` ; scénario `sandbox-gui` : capacités = `config cache data resources fonts locale` + fenêtre + `permd`, aucun fichier de `user` sans sélecteur ; scénario `indicator` ; scénario `quota-gui` : `spin` à 20 %, latence du terminal p99 < 16 ms ; `hog` à 64 Mio → notification, les autres répondent |
| 6.6 | 0.39.0 | Terminal graphique, presse-papiers | scénario `terminal` : `ls` tapé (lignes miroir sur la série en build de test) ; copier dans le terminal, coller dans `gallery` ; coller sans geste refusé |
| 6.7 | 0.40.0 | Gestionnaire de fichiers, « Ouvrir avec » ; localisation de toutes les applications | scénario `files` : navigation, nouveau dossier, renommage (vérifié par `xtask disk ls` après arrêt), double-clic sur un texte → `viewer` l'affiche, avec ses seules capacités ; scénario `ui-locale` : démarrage en `en`, Réglages → `fr` → sans redémarrage, le panneau, Réglages et une invite passent en français (lignes `ui-tree:` attendues dans chaque langue) ; scénario `ui-pseudo-locale` : en `qps-ploc`, l'arbre sémantique ne montre aucun texte coupé sans signe de troncature ni aucun widget hors de sa fenêtre ; scénario `ui-rtl` : `gallery` en pseudo-langue de droite à gauche → mise en page miroir (sondes) |
| 6.8 | 0.41.0 | Robustesse et cibles : pannes injectées de chaque composant, mesures finales, manuel | scénario `stage6` : démarrage sur le bureau, gestionnaire de fichiers et terminal ouverts, pannes successives (pilote d'écran, compositeur, bureau, application), retour à un écran de même somme ; mesures de 16 consignées |

À la fin de l'étape : on démarre sur le bureau.

## 18. Laissé aux plans

- Dispositions binaires (événements, atlas, jetons, liste d'affichage),
  numéros des méthodes.
- Tout ce qui est visuel : la charte (dont polices exactes et table de
  repli par écriture).
- Liste des icônes associées aux types de fichiers et aux applications.
- Découpage exact des crates (indicatif : `lib/{raster,text,layout,theme,
  icons,ui,widgets,svg-subset}`, `lib/proto/{window,notify,netpolicy,
  locale}`, `user/{ui-window,compositor,session,desktop,picker,settings,
  files,terminal,gallery,viewer,fwd}`, doublures de test
  `user/test/{net-stub,mic-stub,evil-test,spin,hog}`).
- Textes des invites et des notifications (catalogues `fr` et `en`, ton
  relu avec la charte).

## 19. Risques

| N° | Risque | Parade |
|---|---|---|
| R1 | Écrire notre boîte à outils prend plus longtemps que prévu | widgets de 7.5 seulement ; jalon 6.1 sur deux widgets ; les applications n'utilisent que ce qui existe |
| R2 | `skrifa` ou `harfrust` ne conviennent pas (licence, dépendances, qualité) | vérifié au début de 6.1 ; repli `ttf-parser` + `rustybuzz` ; en dernier recours, mise en forme réduite (crénage seul) à nous, interface inchangée |
| R3 | La cible de 64 Mio est dépassée | budget de 16.1 suivi à chaque jalon ; mesure dès 6.1 |
| R4 | La cible de 1 s est dépassée (polices, première mise en forme) | polices partagées chargées une fois par la session ; mesure par composant dès 6.4 |
| R5 | Rejouer `ui()` à chaque événement coûte trop dans les grandes listes | listes virtualisées ; mesure dans `gallery` avec 10 000 lignes |
| R6 | Le sous-ensemble SVG ne couvre pas tout IconPark | la construction liste les icônes refusées ; extension du lecteur ou liste d'exclusion versionnée |
| R7 | Panne de la session = applications perdues | session minimale, testée par injection de pannes |
| R8 | Invites trop fréquentes | mesure dans les scénarios ; règles de 9.8 revues |
| R9 | Le rendu logiciel est trop lent en émulation (machine sans KVM) | les cibles valent sous KVM ; sans KVM, les scénarios ne vérifient que l'exactitude |
| R10 | Développer sur Silex est lent (Cranelift, disque, pas de réseau) | mesures de l'étape 5 ; la compilation croisée depuis l'hôte reste possible à tout moment, mêmes sources |

## 20. Points à vérifier

- Licences exactes et dépendances transitives de `skrifa`, `harfrust`, `unicode-bidi`, `unicode-segmentation` (et des replis `ttf-parser`, `rustybuzz`) ; partage effectif de `read-fonts` entre `skrifa` et `harfrust`.
- Couverture des polices choisies par la charte (latin, grec, cyrillique, arabe, hébreu).
- Éléments et attributs SVG réellement employés par IconPark (`mask`, `clipPath`, `stroke-dasharray`, transformations) ; présence des quatre couleurs repères dans tous les fichiers ; obligations `NOTICE` d'IconPark.
- Comportement de `input-send-event` de QEMU pour les clics et glissements sur `virtio-tablet`.
- Stabilité au pixel près des captures entre KVM et TCG pour du texte anticrénelé (calcul attendu déterministe).
