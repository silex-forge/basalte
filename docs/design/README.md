# Silex — spécifications des étapes 2 à 7

Date : 2026-12-07 · Statut : approuvé le 2026-12-08 · Conception
d'ensemble (qui fait foi) :
[`2026-12-07-silex-os-design.md`](2026-12-07-silex-os-design.md) ·
Charte visuelle : dépôt Silex, `docs/design/desktop/charte.md`

Ces documents précisent les étapes qui suivent le noyau, assez pour
qu'on en tire les plans des jalons sans revenir demander une décision.
Ils sont écrits selon les **priorités du propriétaire, dans l'ordre :
sécurité, performance, légèreté, qualité, stabilité, beauté** ; quand
deux s'opposent, la première l'emporte et la décision le dit.

Dans le dépôt Basalte (le noyau), cet index est gardé pour ses décisions
transversales et pour les ajouts au noyau (N1 à N19) que les étapes 2 à 7
demandent ; les documents d'étape eux-mêmes et la charte du bureau sont
dans le dépôt Silex (https://github.com/silex-forge/silex), `docs/design/`.

## 1. Documents

| Étape | Document | Ce qu'on voit à la fin | Versions |
|---|---|---|---|
| 2 | dépôt Silex, `docs/design/2026-12-07-silex-etape-2-pilotes.md` — bus PCI, modèle de pilote, virtio (`blk`, `gpu`, `input`), gestionnaire de périphériques, protocoles | une image à l'écran, clavier et tablette lus, disque lu et écrit | 0.9.0 – 0.14.0 |
| 3 | dépôt Silex, `docs/design/2026-12-07-silex-etape-3-fichiers-terminal.md` — `rt`, chargeur, GPT, silexfs, service de fichiers, bac à sable, console, terminal, shell, autorisations et quotas (forme texte), localisation | un shell qui lit et écrit des fichiers, en français ou en anglais | 0.15.0 – 0.21.0 |
| 4 | dépôt Silex, `docs/design/2026-12-07-silex-etape-4-bibliotheque-standard.md` — `std` pour `x86_64-unknown-silex` | un programme Rust ordinaire tourne sur Silex | 0.22.0 – 0.26.0 |
| 5 | dépôt Silex, `docs/design/2026-12-07-silex-etape-5-compilateur.md` — `rustc` + Cranelift + `wild`, `cargo`, outils, « Silex construit Silex » | Silex se construit lui-même | 0.27.0 – 0.33.0 |
| 6 | dépôt Silex, `docs/design/2026-12-07-silex-etape-6-bureau.md` — compositeur, protocole des fenêtres, boîte à outils, session, bureau, autorisations graphiques, pare-feu (interface), fichiers, terminal | on démarre sur le bureau | 0.34.0 – 0.41.0 |
| 7 | dépôt Silex, `docs/design/2026-12-07-silex-etape-7-reseau-parefeu.md` — `virtio-net`, pile `smoltcp`, prises par capacités, pare-feu, DNS, SSH | on se connecte en SSH depuis l'hôte | 0.42.0 – 0.49.0 |

Le jalon N.M donne une version mineure qui suit la précédente sans trou
(l'étape 1 finit à 0.8.0).

## 2. Ordre des étapes : bibliothèque standard, compilateur, bureau

### 2.1 Nouvelle numérotation

L'ancienne étape 6 (« bibliothèque standard, puis `rustc` ») est coupée
en deux et passe avant le bureau et le réseau, par décision du
propriétaire.

| Ancienne étape (conception d'ensemble, section 5) | Nouvelle étape |
|---|---|
| 1 Noyau | 1 |
| 2 PCI + pilotes virtio | 2 (sans `virtio-net`, déplacé en 7) |
| 3 Fichiers, terminal | 3 |
| 6, première partie : bibliothèque standard (« 6a ») | **4** |
| 6, seconde partie : `rustc` sur Silex (« 6b ») | **5** |
| 4 Compositeur, bureau | **6** |
| 5 Réseau, SSH | **7** |

La section 5 de la conception d'ensemble suit cette numérotation depuis
son amendement du 2026-12-08.

### 2.2 Ce que chaque partie demande

- **4 (ex-6a), bibliothèque standard** : une cible nouvelle ; `std` posée
  sur `rt` (fichiers par l'espace de noms du processus, processus par
  `silex-spawn`, fils, TLS, attente par adresse, temps, environnement ;
  réseau en `Unsupported` jusqu'à 7) ; route de construction : **chaîne
  d'outils reconstruite depuis la stable épinglée** par `x.py`, *nightly*
  et `-Zbuild-std` permis seulement dans la boucle rapide de `std` (règle
  « stable » amendée, section 4).
- **5 (ex-6b), compilateur** : `rustc` hébergé avec Cranelift, `wild`,
  macros procédurales (chargeur dynamique `rt::dl`), `cargo` hors ligne
  (repli `sbuild`), 8 Gio de mémoire, assembleur `silex-as`, conversion
  `silex-pe` ; étude de faisabilité en premier jalon, replis décidés
  d'avance.
- Toutes deux demandent l'étape 3 (fichiers, terminal texte) et **pas le
  bureau**.

### 2.3 Les deux ordres candidats et la décision

| Ordre | Conséquences |
|---|---|
| **A. 1, 2, 3, 4, 5, 6, 7** (std, compilateur, puis bureau) | Silex se construit lui-même avant d'avoir un bureau ; le bureau est développé **sur Silex**, dans le terminal texte, avec `std` ; le bureau attend la partie la moins prévisible (le compilateur) |
| B. 1, 2, 3, 4, 6, 7, 5 (std, bureau, réseau, compilateur) | le bureau arrive plus tôt, écrit avec `std` mais par compilation croisée ; le compilateur, plus risqué, vient en dernier |

Recommandation commune aux deux : la bibliothèque standard juste après
l'étape 3, pour que la boîte à outils et les applications s'écrivent sur
`std` plutôt que sur un environnement restreint. **Décision du
propriétaire : A.** Coût si c'est faux : le bureau attend le compilateur ;
parade : l'étude de faisabilité 5.1 a un repli préparé — si `rustc` ne
peut pas tourner sur Silex sans couche POSIX, B est **proposé au
propriétaire**, qui seul change l'ordre des étapes ; B ne demande aucun
changement de code (les mêmes sources se compilent depuis l'hôte).

### 2.4 Conséquences pour l'étape 2

Le chemin du compilateur demande le disque, une console texte sur le
tampon d'écran et le clavier. **L'étape 2 garde tout son contenu** (chemin
2D complet de `virtio-gpu`, curseur, tablette) : la console en utilise
l'essentiel, et un pilote ne se scinde pas entre deux étapes séparées par
le compilateur (étape 2, section 1).

## 3. Système minimal viable

**Le système minimal viable est le moment où Silex a un compilateur
Rust : la fin de l'étape 5 (version 0.33.0)**, prouvée par « Silex
construit Silex » (le noyau, le chargeur et tout l'espace utilisateur,
construits sur Silex, démarrent) et par la reproductibilité entre l'hôte
et Silex.

- Étapes 2 à 4 : développées sur l'hôte par **compilation croisée**,
  testées sous QEMU.
- Étape 5 : le basculement ; étapes 6 et 7 : **développées sur Silex**
  (éditeur `edit`, `cargo`, `xtask` sur Silex), construites et prouvées
  aussi sur l'hôte par la porte de qualité locale (`cargo xtask check`,
  section 8).
- **Mêmes sources** pour `rt`, `std`, la boîte à outils, les services et
  les applications, qu'on les construise sur l'hôte aujourd'hui ou sur
  Silex : aucune étape de construction propre à l'hôte en dehors de
  celles de `xtask`, qui est en Rust pur.

Étapes de `xtask` et où elles tournent :

| Étape de `xtask` | Sur l'hôte | Sur Silex (à partir de l'étape 5) |
|---|---|---|
| construction (`cargo build` des cibles `none`, `uefi`, `silex`) | oui | oui (`cargo` ou `sbuild`, Cranelift) |
| rastérisation des icônes IconPark (atlas) | oui | oui (Rust pur, sans dépendance) |
| compilation des catalogues (FTL → binaire), pseudo-langue, extraction du sous-ensemble CLDR, dispositions de clavier, jetons du thème | oui | oui |
| conversion ELF → PE du chargeur (`silex-pe`) | oui | oui |
| image du disque de données (silexfs : `disk build/ls/get/put/check`) | oui | oui |
| arborescence de démarrage | oui | oui (écrite dans `/exchange/boot`) |
| lancement de QEMU, scénarios, captures `screendump`, injection d'entrées, mesures | **oui** | non : QEMU ne tourne pas dans Silex ; ce qu'il faudrait : un hyperviseur sur Silex — hors feuille de route |
| dossier vvfat de la partition de démarrage, OVMF | **oui** | non (propres à QEMU) |
| porte de qualité complète (`cargo xtask check`), versions livrées (LLVM) | **oui** | non (décision 7.4 de l'étape 5, révisable sur mesure) |

## 4. Décisions transversales à vérifier en premier

| Décision | Où | Raison | Coût si c'est faux |
|---|---|---|---|
| Ordre 1, 2, 3, 4 (std), 5 (compilateur), 6 (bureau), 7 (réseau) | 2 | le système se prouve en se servant de lui-même ; le bureau s'écrit sur `std` | le bureau attend le compilateur ; repli B décidé |
| Chaîne d'outils reconstruite depuis la stable épinglée + correctifs ; *nightly* seulement pour Miri et la boucle rapide de `std` | étape 4, 9 | rien de *nightly* n'est livré ; l'étape 5 exige de toute façon cette construction | **amende la règle « stable seulement »** : le code du projet reste sur la stable ; la chaîne de la cible Silex est une stable reconstruite et corrigée |
| Versions livrées construites sur l'hôte avec LLVM ; images Cranelift construites sur Silex = preuves | étape 5, 7.4 | performance (priorité 2) ; sans recul de sécurité : les deux chaînes compilent les mêmes sources | deux chaînes à tenir ; bascule mécanique si Cranelift reste à < 10 % |
| Pas d'`async` dans `rt` ni dans les services : fils + boucles d'événements | étape 3, 4.1 et 4.6 | le parallélisme vient des fils ; légèreté, qualité | **amende 4.5 de la conception d'ensemble** ; les enchaînements longs s'écrivent en états |
| Règle d'attente vers le bas, pas de réponse différée ; réponse par le fil qui a reçu (N19) | étape 2, 7.4 ; étape 3, 4.6 | pas d'interblocage entre services ; aucun chemin de réponse égaré | les services ne « gardent » pas un appel en attente d'un événement venu d'en haut |
| Un pilote par processus ; `devmgr` programme MSI-X ; arène DMA de 16 Mio | étape 2 | moindre privilège ; un pilote ne choisit pas ses interruptions | sans IOMMU, un pilote compromis lit toute la mémoire par DMA (limite connue de la conception d'ensemble, 4.6) ; depuis 0.18.0, avec VT-d, il n'atteint que l'arène, et que ses mémoires attachées une fois sa fonction confinée par `memory_attach` ; depuis 0.19.0, blocs DMA hors de l'arène sous le quota du pilote (`memory_create_dma`) |
| `virtio-net` déplacé de l'étape 2 à l'étape 7 | étape 2, 2 | aucun client avant la pile (légèreté) | aucun |
| silexfs, format à nous, copie sur écriture ; échange avec l'hôte par `xtask disk`, machine arrêtée | étape 3, 8 | cohérence après coupure par construction, code court, aucun héritage | pas de montage du disque sur l'hôte ; outils à entretenir |
| Étiquettes sans état du service de fichiers ; révocation par le noyau (N15) | étape 3, 9 et 13 | relance de `fs` transparente ; révocation sans septième objet | 16 bits de numéro d'autorisation |
| Aucune autorité ambiante : chaque application reçoit exactement `config`, `cache`, `data` ; le reste par le sélecteur | étape 3, 9.6 ; étape 6, 9 | bac à sable par construction | les programmes qui supposent `/home` échouent |
| Espace de noms par processus (préfixe → capacité), environnement sans autorité | étape 3, 4.3 ; étape 4 | les chemins de `std` marchent sans racine globale | un outil doit nommer ce qu'il passe à ses enfants |
| Autorisations : courtier `permd`, invites infalsifiables du compositeur, rien d'accordé à l'installation, révocation = destruction | étape 3, 13 ; étape 6, 9 | sécurité visible et vérifiable | fatigue des invites (bornée par 9.8 de l'étape 6) |
| Pare-feu = politique portée par chaque capacité réseau + politique système dans `fwd` | étape 3, 13.7 ; étape 6, 9.9 ; étape 7 | une règle est une autorité non donnée | ne dit que ce que `NetPolicy` sait exprimer |
| Boîte à outils à nous, mode immédiat, rendu par le processeur (GPU plus tard), logique `no_std` + liaison `std` ; aucun code ni aucune dépendance d'une autre boîte à outils | étape 6, 7 | rien d'inutile ; tout se teste sur l'hôte | tout le travail est à nous (widgets de la charte, 13.3) |
| Icônes IconPark multicolores (encre + trois couleurs du schéma) rastérisées à la construction en un masque par emplacement de couleur, teintées à l'affichage | étape 6, 7.7 | changement de schéma de couleurs sans atlas, teinte exacte | 5 tailles seulement (16, 24, 32, 48, 64), facteur d'échelle 1 à l'étape 6 |
| Quotas par application : mémoire, nombre de processeurs, part de processeur, espace disque (`config`, `cache`, `data`), débit réseau | étape 3, 13 ; étape 6, 9 ; étape 7 | une application bornée ne gêne pas les autres | réglages de plus à montrer |
| Localisation de bout en bout (catalogues Fluent réduits, français de référence, anglais complet) | étape 3, 14 ; étape 6, 7.9 | tout le système est localisable dès le départ | un traducteur limité au sous-ensemble |
| Multi-fil partout où c'est possible (5) | toutes | performance sur plusieurs cœurs sans état partagé inutile | plus d'état partagé à prouver ; parades en 5 |
| Pile réseau `smoltcp` à un seul fil propriétaire ; fils de bord par file | étape 7, 6 | **la sécurité l'emporte sur la performance** : pile éprouvée, pas d'état TCP partagé | débit borné par un cœur ; éclats de connexions sur mesure seulement |
| Attente par adresse (*futex*) dans le noyau (N18) | étape 3, 15 ; étape 4, 6 | performance (aucun appel système sans contention) ; variante de `std` la plus éprouvée | un ajout du noyau de plus |

## 5. Règle transversale : multi-fil partout où c'est possible

Exigence du propriétaire. **Chaque brique modulaire du système est
multi-fil partout où elle peut l'être.** Chaque document a, pour chacun
de ses composants, un « Modèle d'exécution » (étape 2, 6.5 ; étape 3, 4.6
et 4.7 ; étape 4, 7 ; étape 5, 6 ; étape 6, 3.4 ; étape 7, 6) qui dit :
ses fils, l'état partagé et sa protection, ce qui reste séquentiel et
pourquoi, sa mise à l'échelle et son comportement sur un cœur, ses tests
de concurrence.

- **Préférence dans l'ordre** : pas de partage (état par fil ou par cœur,
  passage de messages) ; puis structures sans verrou **avec une
  obligation de preuve écrite** (ordre des opérations atomiques, vérifiée
  par l'explorateur d'entrelacements maison `basalte-interleave`, qui
  remplace `loom` — toute mention de `loom` dans les documents d'étape se
  lit ainsi : conception d'ensemble, 4.7, décision 9) ; les verrous
  en dernier, **avec leur ordre** écrit.
- **Séquentiel par choix** quand l'ordre est l'argument de correction ou
  de sécurité : décision d'autorisation (`permd`, `fwd`), attribution
  des capacités (`devmgr`, `session`), validation d'un lot de silexfs,
  routage des entrées et focus du compositeur, démarrage par `init`, pile
  TCP (`smoltcp`). La sécurité et le déterminisme l'emportent sur la
  performance.
- **Noyau** : fils par processus et files d'exécution par cœur (déjà
  prévus) ; en plus : stockage local aux fils (N17), attente par adresse
  privée au processus (N18), plusieurs fils en réception sur un
  `Endpoint` avec réponse par le fil receveur (N19), affinité (N14,
  exigée aussi par les quotas), interruptions dirigées vers un processeur
  (N3). Piles par fil avec page de garde : en espace utilisateur (`rt`),
  sans ajout.
- **`rt`** : `rt::thread`, primitives sur N18, réserve de fils par cœur
  avec vol de travail (files sous verrou court ; Chase-Lev écartée :
  faible gain à notre granularité, preuve coûteuse).
- **Quotas** : une réserve se dimensionne sur **le masque d'affinité et la
  part de processeur reçus**, jamais sur la machine :
  `n = max(1, min(|masque|, ⌈part × |masque|⌉))`. Une application
  multi-fil reste bornée par ses quotas de processeurs (N14) et de part
  (N13) ; `cargo -j` et `std::thread::available_parallelism` suivent la
  même formule.
- **Sécurité** : **aucun fil ne partage de mémoire au travers d'une
  frontière de confiance autrement que par une `Memory` explicite avec un
  protocole défini** ; tout ce qui est lu dans une mémoire partagée avec
  un autre processus est **copié avant d'être validé** (pas de
  vérification puis usage sur un tampon que le pair peut modifier) ; les
  fils d'un même processus sont un seul domaine de confiance.
- **Tests** : `basalte-interleave` (exhaustif, cohérence séquentielle et
  x86-TSO, chaque modèle accompagné d'une variante fausse qu'il doit
  rejeter) sur les crates pures qui contiennent de la
  concurrence (anneaux, réserve, primitives, caches à éclats, instantanés,
  journaux), Miri sur toutes les crates pures, scénarios de charge sous
  QEMU avec `-smp 1`, `-smp 4` et `-smp 8` ; les scénarios graphiques
  donnent **les mêmes sommes de contrôle** quel que soit le nombre de
  cœurs.

## 6. Localisation (transversale)

Tout le système est localisable dès l'étape 3 (étape 3, section 14 ;
étape 6, 7.9). En bref : toute chaîne vue par l'utilisateur vient d'un
catalogue (sous-ensemble de Fluent, clés stables, fonctions typées
générées : un identifiant manquant est une erreur de compilation) ; le
**français est la langue de référence**, l'**anglais est livré complet**
dès le premier jalon localisé (3.6) ; repli langue-région → langue →
anglais → français ; chaque erreur montrée est un couple (code stable,
message localisé) ; les lignes série de diagnostic, les noms de
commandes, les codes des protocoles et les sorties machine ne sont pas
traduits ; service `locale` (langue, formats régionaux, fuseau,
disposition du clavier séparée ; langue propre à une application ;
changement sans redémarrage) ; dispositions de clavier en données
(AZERTY et QWERTY dès 3.5, touches mortes, composition) ; formats
régionaux par un sous-ensemble de CLDR (< 64 Kio) ; boîte à outils
bidirectionnelle et miroir dès le départ, aucune mise en page qui suppose
la longueur d'un texte, pas de phrase par concaténation, crochets de
méthodes de saisie réservés ; textes des invites tirés du catalogue du
système, textes de l'application entre guillemets et attribués. Ajouter
une langue : traduire les catalogues, ajouter sa part de CLDR, une
disposition et une police si besoin — aucun code.

## 7. Ajouts demandés au noyau (pour les jalons 1.4 à 1.8)

| N° | Ajout | Demandé par | Jalon de l'étape 1 |
|---|---|---|---|
| N1 | Modes de cache de la mémoire des périphériques (`UC`, `WC`) par `memory_derive` | étape 2 | 1.4 |
| N2 | Arène DMA de 16 Mio à adresses physiques connues, droit `DMA`, `memory_physical` | étape 2 | 1.4 |
| N3 | Message MSI d'un `Interrupt` (`interrupt_msi_message`), interruption dirigée vers un processeur choisi | étape 2 (et fils par file, 5) | 1.4 (dirigée : 1.8) |
| N4 | Échéances absolues sur `receive`, `reply_receive`, `wait` | étape 2 | 1.6 |
| N5 | Heure réelle : UTC et TSC du même instant dans `BootInfo`, `clock_now(Monotonic \| Utc)` | étapes 2, 3 | 1.5 |
| N6 | Appel reçu puis orphelin → `PeerClosed` pour l'appelant | étape 2 | 1.6 |
| N7 | `handle_info` (type, droits, taille ; étiquette pour le détenteur de `RECEIVE`) | étapes 2, 3 | 1.4 |
| N8 | `process_grant` : préparer les poignées d'un enfant pas encore démarré (et `memory_map` dans ce processus) ; `process_kill` tue aussi les descendants vivants | étape 2 | 1.5 |
| N9 | Projections qui gardent leurs pages après destruction de la `Memory` | étape 2 | 1.4 |
| N10 | Tables ACPI en lecture seule pour `init` | étape 2 | 1.7 |
| N11 | Comptes de ressources (`process_status`, `system_stats`) | étape 3 | 1.4 / 1.5 |
| N12 | Étiquettes de 64 bits ; duplication étiquetée par le détenteur de `RECEIVE` ou de `MANAGE` | étapes 2, 3 | 1.4 |
| N13 | Budget de processeur par groupe | étape 3 | 1.5 |
| N14 | Affinité (`process_set_cpus`) | étape 3 (quotas, réserves de fils) | 1.8 |
| N15 | Révocation par étiquette (`endpoint_revoke`) | étape 3 | 1.6 |
| N16 | Priorité fixée par le créateur (bandes) | étape 3 | 1.5 |
| N17 | Stockage local aux fils : base `FS` à la création, `thread_set_tls`, sauvegarde de `FS_BASE` | étapes 3, 4 | 1.5 |
| N18 | Attente par adresse privée au processus (`futex_wait`, `futex_wake`) | étapes 3, 4 | 1.5 |
| N19 | Plusieurs fils en réception sur un `Endpoint`, réponse par le fil receveur | étape 3 (services multi-fils) | 1.6 |

**Noté pour plus tard, non codé (0.35.0) : arrêter tout un groupe de
processus depuis un terminal.** Un programme `no_std` attaché au
terminal ne lit pas `Ctrl+C` et n'a pas de couche POSIX qui le
traduirait en signal : il ne peut pas être arrêté au clavier. Piste,
d'après l'avis donné pour brush (pty et contrôle des tâches) : le groupe
est un ensemble de poignées de processus tenu par le terminal ou le shell
(aucun objet du noyau), et `Ctrl+C` devient, dans le service du pty, un
`process_kill` de chacune ; ou bien chaque tâche est lancée sous un
processus superviseur (`PROCESS_SUPERVISOR`), dont la mort démonte tout
le sous-arbre. À trancher avec la couche POSIX (pty, POSIX, brush dans
l'ordre des pistes) ; ce qui manquerait au noyau (suspendre et reprendre
un processus, droit dédié) sera chiffré à ce moment-là.

Les étapes 5, 6 et 7 n'ajoutent rien. Limite assumée à l'origine :
battement de 10 ms pour les échéances ; levée en 0.39.0, sur mesure, par
une minuterie ponctuelle (`2026-12-26-echeances-fines.md`). L'étape 5
demande 8 Gio de mémoire physique — tenus depuis 0.2.13 (scénario
`big-memory`) — et des espaces d'adressage de plusieurs Gio par
processus, à vérifier au jalon 1.5.

## 8. Publication et règles permanentes

- **Rien n'est poussé sur GitHub avant que le bureau fonctionne** (fin du
  jalon 6.8). Jusque-là, chaque jalon et chaque commit donnent une
  **version locale** : version SemVer dans tous les manifestes, entrée du
  CHANGELOG, manuel à jour, et la **porte de qualité est locale** :
  `cargo xtask check` vert depuis la racine (formatage, clippy, tests
  hôte, Miri, scénarios QEMU). Pas de poussée, d'étiquette publiée, de
  version GitHub ni de mise à jour des sites vitrines comme obligation
  d'un jalon avant ce point. Une fois le bureau fonctionnel (fin de 6.8,
  puis étape 7), les règles de publication de la conception d'ensemble
  (section 8) s'appliquent.
- Noyau sans aucune dépendance tierce ; en espace utilisateur, crates
  tierces sous licence permissive seulement (MIT, Apache-2.0, BSD, ISC,
  Zlib, 0BSD, Unicode-3.0 ; rien de GPL, LGPL, MPL ni d'inconnu), chacune
  listée et auditée dans `docs/dependencies.md`. Ressources tierces
  (icônes IconPark, polices) : même règle, licence jointe.
- Documents en français avec les accents ; aucune mention des outils qui
  ont servi à rédiger, ni dans les documents, ni dans le code, ni dans
  l'historique.
