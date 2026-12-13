# Jalon 1.7 — `init`, manifeste, surveillance et relance

**Objectif :** `init` devient le premier processus réel : il lit un
manifeste compilé, crée l'`Endpoint` de chaque service, lance les
services de l'image de démarrage avec exactement les capacités déclarées,
les surveille et les relance selon leur politique. Le scénario complet
de la conception (6.1) passe.

**Conception :** [conception d'ensemble](../design/2026-12-07-silex-os-design.md)
(4.1, 4.5 « `init` », 6.1, 6.2 jalon 1.7, 6.3 « Mort d'un processus »,
« Relance sans recâblage », 7 « Supervision ») ;
[README des spécifications](../design/README.md), sections 5
(« séquentiel par choix ») et 7 (N10) ;
étape 2 (dépôt Silex, `docs/design/2026-12-07-silex-etape-2-pilotes.md`), sections 3,
6.3 et 13 (N10) ; étape 3 (dépôt Silex, `docs/design/2026-12-07-silex-etape-3-fichiers-terminal.md`),
section 6 (format du manifeste). Table des appels : [conception d'ensemble](../design/2026-12-07-silex-os-design.md), 4.4.

**Version livrée :** 0.7.0 ; dettes du jalon 1.6 → 0.6.7, tâche k →
0.6.(k + 7) (k = 1 à 5), tâche 6 → 0.7.0, sans tag avant une relecture
indépendante.

**Taille :** au plus 250 lignes de plus dans le noyau (N10) ; `init`
lui-même vise moins de 1 200 lignes (la conception d'ensemble, V2, en
permet 1 500), sa logique pure étant dans `basalte-manifest`.

## Clôture en 0.7.0

Les six tâches sont faites. La séquence complète est `services`, tandis
que `boot` continue à exercer les sondes. `start-failed` couvre un quota
valide sur le papier et impossible à servir sur la machine. Les clients
sont câblés avant la fermeture du point de réception et reçoivent
`PeerClosed`, même si le serveur ne tourne jamais. `init` retire la
projection de l'image quand il ferme sa poignée. Les services de
vérification ne justifient aucune autorité de relance.

L'archive emploie le même binaire `init`, avec le manifeste `dist.silex`.
Le service `status` reçoit le seul écran et le ferme après le dessin.
`dist-boot` contrôle l'écran et le repos, `dist-checks` la fin des
vérifications. Pour K4, la sonde de lecture à zéro exige l'adresse exacte
de l'instruction et le refus des pages inconnues de `process_status`.

Les prévisions ci-dessous restent pour l'historique. Les écarts consignés
et la [conception mise à jour](../design/2026-12-07-silex-os-design.md)
font foi pour le comportement livré.

## Réalignement sur l'état réel (0.6.7)

Ce plan date de 0.3.7 ; le noyau a changé depuis (jalons 1.5 et 1.6,
projet Basalte à part, exigences des autres projets du 2026-12-11). Écarts
au texte d'origine, décidés avant la première tâche :

- **Versions** : la 1.6 a fini en 0.6.6 ; voir « Version livrée ».
- **Noms** : crates `basalte-*` (`basalte-manifest`, `basalte-acpi`,
  `basalte-elf`, `basalte-bootimg`), appels de `basalte-sys` ; le chargeur
  vient de Galet (`galet.rev`), qui ne change pas à ce jalon.
- **Registres de départ** : `rsi` porte déjà l'adresse du tampon de
  messages du fil initial (1.6). Le nombre de relances va dans les bits 0
  à 31 de `rdi` ; les bits 32 à 63 recopient les 32 bits bas du mot de
  départ d'`init` (argument des fonctionnalités de test et protections
  actives, bits 8 à 10), pour que le service de sondes garde les modes du
  noyau de test (`budget`, `bench`, `ipc-bench`…).
- **E4** (géométrie du tampon GOP, étape 2) : le noyau la dépose dans les
  registres de départ d'`init`, `rdx` = `largeur | hauteur << 32`, `r8` =
  `pas | format << 32` (le texte d'E4 prévoyait `rsi` et `rdx` : `rsi` est
  pris). `init` la refuse si elle est incohérente.
- **E6** : genres `boot-image` (pour `devmgr`, refusé à la bande `app`) et
  `registry:<classes>` (`SEND` étiqueté vers l'`Endpoint` du service
  nommé `devmgr`, étiquette = masque de classes) ajoutés au manifeste.
- **E7** : un service qui sort avec le code 3 (`EXIT_DEFINITIVE`) n'est
  pas relancé (`init: <service> exited (3), not restarted`), quelle que
  soit sa politique.
- **K4** (Pyrite A9) : `process_status` rend aussi le `rip` de la faute
  (`r10`) ; `init` l'écrit dans sa ligne de faute.
- **K7** : genre `quota = rest:<pourcentage>` : le pourcentage de ce
  qui reste au compte d'`init` au lancement du service, après les quotas
  fixes, calculé par `init` (la construction vérifie que la somme des
  pourcentages ne dépasse pas 100).
- **V2** (principe P1, audit du 2026-12-11 : `init` gardait toutes ses
  capacités sans limite de durée) : après avoir lancé les services,
  `init` **ferme** chaque capacité de départ qu'aucun service relançable
  ne déclare (et l'image de démarrage dès qu'aucun service ne peut plus
  être relancé) ; à chaque abandon ou sortie définitive, il recalcule et
  ferme ce qui ne sert plus. Il ne garde que de quoi relancer. Ligne
  `init: kept <n> start capabilities, closed <m>` ; le scénario vérifie
  par `handle_info` que les fermées sont mortes. Le calcul est pur, dans
  `basalte-manifest`, testé sur l'hôte. `init` n'a aucune `Endpoint` à
  recevoir : il ne reçoit que des notifications de fin (V2 c).
- **Sondes** : l'`init` de test des jalons 1.5 et 1.6 devient le service
  `probes` (crate `basalte-probes`), lancé par le vrai `init` avec ses
  capacités aux mêmes indices qu'avant (`caps = [device-root, dma,
  framebuffer, irq-root, boot-image, acpi, kernel-log]` → indices 2 à 8 ;
  `kernel-log`, le journal du noyau en lecture seule, depuis 0.6.25) ; tous les
  scénarios qui démarraient l'`init` de test démarrent ce manifeste. Son
  quota est `rest:100%` après les autres services.
- **Dettes de la 1.6 soldées en 0.6.7** : refus d'une poignée dans une
  **réponse** prouvé sous QEMU (ligne `transfer:` allongée), contrôle
  « aucun C » (`cargo xtask no-c`, porte et intégration continue).

## Ce que les étapes suivantes attendent de ce jalon

- Le format binaire du manifeste et sa compilation par `xtask` : l'étape 2
  y ajoute `devmgr` et les genres de capacités matérielles, l'étape 3 la
  forme texte complète (`basalte-manifest`), le démarrage en deux temps et
  le bloc de démarrage.
- La relance sans recâblage : `init` garde l'`Endpoint` de chaque
  service.
- Les tables ACPI de `init` (N10), que `devmgr` reçoit à l'étape 2.

## Contraintes générales

Celles des jalons précédents. `init` est un binaire `no_std` sur
`user/sys`, sans dépendance tierce (base de confiance la plus petite
possible), **à un seul fil par choix** : l'ordre de démarrage et
l'attribution des capacités sont l'argument de correction (README des
spécifications, 5) ; la sécurité et le déterminisme l'emportent sur la
performance, et `init` ne fait presque rien une fois le système lancé.

## Décisions

### Manifeste (`basalte-manifest`, `lib/manifest`)

- **Source texte** : le format de l'étape 3 (6.1), dont ce jalon lit le
  sous-ensemble utile : sections `[nom]`, `source = boot:<entrée>`,
  `after = [...]`, `caps = [...]`, `quota = <n>K|M|G`, `priority =
  kernel|service|session|app`, `budget = <temps>/<période>`, `restart =
  <n>/<durée>` ou `never`, `role = check` (voir plus bas). Le lecteur
  texte vit dans la crate (sans `unsafe`, testé sur l'hôte, y compris par
  des entrées mutées par un générateur déterministe) et ne tourne que
  dans `xtask`.
- **Compilé à la construction** en table binaire validée (étape 3, 6.1) :
  `init` ne contient aucun lecteur de texte. Erreur de construction pour :
  clé ou genre de capacité inconnus, source absente de l'image, cycle
  dans `after`, service sans `restart`, quota inférieur au minimum du
  noyau (4 pages + binaire), somme des quotas supérieure à une borne
  déclarée en tête (`[system] reserve`), plus de 63 services. La table
  est l'entrée `manifest` de l'image de démarrage ; `init` la valide de
  nouveau en la lisant (version, bornes, indices) et s'arrête avec un
  code d'échec si elle est fausse — jamais une panique.
- **Genres de capacités à ce jalon** : `receive` (implicite : l'`Endpoint`
  du service, créée par `init`), `endpoint:<service>` (`SEND` étiqueté
  vers un service, étiquette = numéro du client dans le manifeste),
  `acpi` (N10), `device-root`, `dma`, `irq-root`, `framebuffer` (ces
  quatre-là pour `devmgr` à l'étape 2 ; refusés pour un service de bande
  `app`). L'étape 3 ajoute `fs:…`, `manage:…`, `log`, `registry:…`.
- **Indices** : faute du bloc de démarrage (étape 3), un service reçoit
  ses capacités aux indices 2, 3, … dans l'ordre suivant : son `receive`
  d'abord s'il en a un, puis `caps` dans l'ordre écrit (1 reste le
  processus lui-même). Le fil initial reçoit dans `rdi` le nombre de
  relances déjà faites. L'étape 3 remplace cette convention par les
  capacités nommées du bloc de démarrage.

### Lancement d'un service

- `init` charge l'ELF depuis l'image de démarrage (sa capacité 6) en
  espace utilisateur, avec `basalte-elf` : une `Memory` par segment
  **débitée au compte de l'enfant** (`memory_create(…, charge_to =
  enfant)`, 1.4), copie, relocations, texte projeté RX (scellé), pile de
  64 Kio sous une page de garde, tampon de messages ; adresses tirées par
  `rdrand` (sans `rdrand` : TSC, et `init: weak entropy` une fois).
  Puis `process_create(quota, bande, notif_fin, 1 << i)`,
  `process_set_budget` si déclaré, `process_grant` de chaque capacité
  (droits réduits au strict nécessaire : `RECEIVE` sans `MANAGE` pour le
  `receive`), `thread_create`, `process_start`. Le code de lancement est
  écrit pour être extrait tel quel dans `silex-spawn` à l'étape 3.
- **Ordre** : tri topologique de `after`, calculé à la construction ;
  `init` lance un service quand ceux qu'il suit ont démarré (processus
  lancé — pas encore « prêt » : il n'y a pas de protocole de disponibilité
  à l'étape 1 ; un appel fait trop tôt attend dans la file, l'`Endpoint`
  existant déjà).

### Surveillance et relance

- **Boucle d'événements** : `init` attend sur une seule `Notification`
  de fin, liée à rien, un bit par service (d'où 63 services au plus ;
  le bit 63 sert aux échéances internes). Réveil → `process_status` de
  chaque service dont le bit est levé.
- **Relance sans recâblage** (6.3) : `init` garde l'`Endpoint` de chaque
  service avec tous ses droits ; à la relance, nouveau processus et
  nouveau `process_grant` du `RECEIVE` ; les poignées `SEND` des clients
  ne changent pas, et un appel fait pendant la relance attend le nouveau
  serveur (`init` tenant `RECEIVE`, la file n'est jamais orpheline).
- **Politique `restart = n/durée`** : au plus `n` relances dans une
  fenêtre glissante de `durée` (logique pure dans `basalte-manifest`,
  testée sur l'hôte). Relance immédiate. Au-delà : `init: <service>
  failed, giving up`, et **`init` ferme sa poignée de l'`Endpoint`** :
  plus aucun détenteur de `RECEIVE`, les appelants en file et à venir
  reçoivent `PeerClosed` (6.3) au lieu d'attendre toujours.
- **Lignes** : sur une faute ou une mort tuée, `init: <service> crashed,
  restarting` ; sur une sortie avec un code non nul, `init: <service>
  exited (<code>), restarting` ; une sortie à 0 d'un service n'est pas
  relancée.
- **Mode vérification** : un service `role = check` est un test. Quand
  tous les services `check` se sont terminés avec 0, `init` écrit
  `init: all checks passed` et se termine avec 0 (le noyau arrête alors
  QEMU, 1.5) ; si l'un se termine autrement, `init: check <service>
  failed` et code d'échec. Un manifeste sans service `check` (le système
  réel) ne finit jamais.
- `init` n'a pas de relance : sa mort est la fin du système (1.5).

### Tables ACPI pour `init` (N10)

- `basalte-acpi` apprend à énumérer **toutes** les tables de la XSDT (et la
  DSDT désignée par la FADT) : en-tête lu, longueur bornée à 1 Mio, somme
  de contrôle ; une table malformée est sautée et dite
  (`acpi: table at <adresse> skipped (<raison>)`), jamais une panique ;
  64 tables au plus.
- **Le noyau copie** la RSDP, la XSDT et ces tables dans une `Memory`
  neuve (débitée au compte d'`init`), précédée d'un index (signature,
  adresse physique d'origine, décalage, longueur), et la donne à `init`
  avec `READ` et `MAP` (indice 7 ; `DUPLICATE` en plus depuis 0.6.8,
  voir plus bas). Écart à la lettre de N10
  (« une `Memory` couvrant les pages ») : une projection des pages
  d'origine exposerait aussi la mémoire vive voisine des tables dans les
  mêmes pages ; la copie n'expose rien d'autre. La sécurité l'emporte ;
  coût : quelques dizaines de Kio copiés une fois, et les adresses
  physiques des tables passent par l'index (`basalte-acpi` lit la copie par
  son trait `PhysicalMemory`, sans changement).
- **Tâche ajoutée E4 (0.6.10)**, avant l'`init` réel : l'indice 4
  (`framebuffer`) était vide depuis la 1.4 ; le noyau y pose désormais le
  tampon GOP, dérivé de la racine des périphériques (genre `Device`,
  écriture combinée, `READ`, `WRITE`, `MAP`, `DUPLICATE`), et met sa
  géométrie dans `rdx` et `r8` (ligne `framebuffer: <l>x<h>, stride <p>,
  <rgb|bgr> at index 4`, ou `framebuffer: none (<raison>)`). Sonde
  `framebuffer-rw` dans l'`init` de test. Les tâches 3 à 6 passent donc à
  0.6.25 à 0.6.28 (0.6.11 à 0.6.24 ont servi aux corrections de la
  relecture indépendante, au journal du noyau, à l'écran et au démarrage
  de diagnostic) ; la projection d'une mémoire de périphérique se fait
  par 512 pages au plus (`MAX_MAP_PAGES`), ce que fait la sonde.
- **Écarts des tâches 4 et 5 (0.6.28, faites ensemble : la surveillance
  ne se prouve que par ses scénarios)** :
  - le scénario `boot` **garde les sondes** (son nom et ses attentes ne
    changent pas : aucun scénario existant n'est touché) ; la suite de la
    conception (6.1) est le scénario nouveau `services`, et il n'y a pas
    de scénario `probes` séparé ;
  - `ping` et `pong` sont deux binaires d'une seule crate
    (`user/pingpong`) ; `restart-limit` les compile avec la fonctionnalité
    du même nom (un service ne connaît ni son nom ni son manifeste) ;
  - un service fini pour de bon sans abandon — sortie à 0, ou
    `restart = never` — donne `init: <service> ended`, et `init` ferme
    aussi son `Endpoint` (sans cela ses appelants attendraient toujours) ;
  - horloge illisible : pas de relance (abandon), jamais de boucle sans
    borne ;
  - **prouvé depuis 0.6.31** (non prouvé en 0.6.28) : la ligne `init:
    <service> exited (<code>), restarting` — `pong` relancé une fois sort
    avec le code 7 après sa première réponse, `init` le relance et le
    troisième appel de `ping` aboutit ; la remise en lecture seule du
    RELRO d'un service — `pong` plante en écrivant dans un pointeur
    relogé de ses propres données : si `init` oublie de reprotéger,
    l'écriture passe, `pong` le dit et le scénario échoue (mutation
    tuée).
- **Oublis de 0.6.28 réparés en 0.6.32** (le réalignement les demandait,
  la tâche 4 ne les avait pas faits) :
  - **E7** : sortie avec le code 3 → `init: <service> exited (3), not
    restarted`, abandon (scénario `services`) ;
  - **V2** : `init` construit tous les services, ferme les capacités de
    départ qu'aucun service relançable ne déclare, le dit, **puis**
    démarre les services (ordre voulu : la ligne tombe avant toute ligne
    d'un service, donc à une place fixe) ; à chaque abandon, il recalcule
    et ferme **avant** de fermer l'`Endpoint`. Chaque fermeture est
    vérifiée par `handle_info`. Le masque de `start_caps_needed` passe à
    16 bits : à 8 bits, l'indice 8 (`kernel-log`, 0.6.25) débordait.
    Preuve côté service (« les fermées sont mortes » vues de l'extérieur) :
    impossible, un service ne voit pas la table d'`init` ; la preuve est
    le contrôle d'`init` lui-même et sept mutations tuées ;
  - **K4**, fait en 0.6.33 : les sept registres de retour de
    `process_status` étant pris (le réalignement prévoyait `r10`, qui
    porte la limite du compte), l'appel reçoit un second argument, la
    page : 0, le compte (inchangé) ; 1, la faute (`rsi` adresse de la
    faute, `rdx` instruction fautive). `init` écrit l'instruction
    **comptée depuis l'adresse de chargement** du binaire : l'adresse
    absolue, tirée à chaque lancement, ne servirait à personne et
    n'entre pas dans le journal.
- **Écarts de la tâche 3 (0.6.25)** :
  - **bloc de départ** : un fil créé par `thread_create` ne reçoit que
    `rdi`, et la géométrie du tampon d'écran (E4) ne tient pas dans le mot
    de départ. Plutôt qu'un registre de plus, `init` écrit un **bloc de
    départ** (`basalte_manifest::start`, `BSLTSTRT`, versionné) dans une
    `Memory` d'une page au compte du service, projetée chez lui par une
    poignée sans `WRITE` (il ne peut pas la rendre inscriptible) à une
    adresse déduite de celle du tampon de messages (au-dessus de la pile,
    une page de garde entre les deux). Seul un service qui déclare
    `framebuffer` y lit la géométrie. C'est l'embryon du bloc de démarrage
    de l'étape 3 ; `SERVICE_FIXED_PAGES` passe à 74 ;
  - **ce que l'`init` de test vérifiait du noyau** reste vérifié par
    `init` lui-même : tampon de messages du fil initial neuf, aligné,
    inscriptible ; temps de processeur compté depuis le lancement du fil ;
    géométrie d'E4 cohérente avec la `Memory` de l'indice 4 (incohérente :
    `init` ferme le tampon et le dit ; géométrie sans tampon : arrêt) ;
  - **les sondes paient leur binaire** : l'`init` de test avait son texte
    projeté depuis l'image, hors compte ; `probes` est copié à son compte
    comme tout service. Sur la machine de 7 Mio du scénario `truncate`,
    la marge de 256 pages d'`init` ne laissait plus assez : la marge est
    désormais `min(256, reste / 16)` (`Manifest::rest_pages`) ;
  - **droits donnés** : image et tables ACPI sans `DUPLICATE` (la sonde
    `acpi-ro` exige maintenant exactement `READ` et `MAP`) ; capacité de
    départ absente (arène DMA sur une petite carte) : son indice reste
    mort chez le service, les suivantes gardent le leur ;
  - **fin minimale** dès cette tâche : services `check` tous finis avec 0
    → `init: all checks passed` ; un seul autrement → `init: check
    <service> failed`. La surveillance (relance, abandon, V2, K4, E7)
    reste à la tâche 4 ; un service sans rôle qui finit est seulement dit
    (`init: <service> ended`) ;
  - **non prouvé à cette tâche** : la remise en lecture seule du RELRO
    d'un service (mutant survivant : aucune sonde n'écrit dans son RELRO) ;
    prouvé en 0.6.31 par la faute de `pong` (voir les écarts des tâches 4
    et 5).
- **Écarts de la tâche 2 (0.6.9)** :
  - **mot de départ** : `rsi` vaut 0 pour un fil créé par `thread_create`
    (seul `init` reçoit son tampon de messages dans `rsi`) ; tout tient
    donc dans `rdi` (`StartWord`) : bits 0 à 15, relances faites
    (saturées) ; bits 16 à 31, les 16 bits bas du mot de départ d'`init` ;
    bits 32 à 63, page du tampon de messages que lui projette `init`. Le
    réalignement (relances sur 32 bits, mot d'`init` sur 32 bits) est
    remplacé ;
  - **quota minimal** : 4 pages du noyau + 73 pages fixes par service
    (pile de 256 Kio, soit 64 pages, comme celle d'`init` — le plan
    disait 64 Kio —, tampon de messages d'une page, 8 pages de tables de
    pages) + pages du binaire ; `rest:<n>%` se partage ce qui reste au compte
    d'`init` après les quotas fixes et une marge de 256 pages ;
  - **compilation par xtask** (`xtask/src/manifest.rs`, tests
    `manifest-errors`) écrite mais compilée pour les tests seulement :
    branchée sur l'image de démarrage à la tâche 3, quand `init` lit la
    table (avant, l'entrée ne servirait à rien) ;
  - `restart = never` est accepté (un service `check` ne se relance pas) ;
    un service sans clé `restart` reste une erreur.
- **Écarts de la tâche 1 (0.6.8)** :
  - la copie et l'image de démarrage portent aussi `DUPLICATE` :
    `process_grant` l'exige, et sans lui `init` ne pourrait les donner ni
    à `probes` ni à `devmgr` (E6). Les copies données restent en lecture
    seule (copie scellée, image `ReadOnlyRam`), et `init` les donne sans
    `DUPLICATE` ;
  - une table dans une région `Usable` est sautée (`in usable memory`)
    plutôt que copiée : le filtre est passé par le noyau à
    `basalte_acpi::enumerate`, appliqué dès l'en-tête lu. Une table de la
    RSDP, de la XSDT, de la MADT ou de la MCFG en mémoire distribuable
    reste une panique (`acpi: table at … lies in usable memory`, 1.3) ;
  - toutes les tables copiées sont exclues de la racine des périphériques
    (pas seulement celles que lit le noyau), et l'autotest l'essaie ;
  - scénario `acpi-skip` (noyau `selftest-acpi-skip`, la MCFG tenue pour
    distribuable) : la table sautée est dite, absente de la copie, et
    `basalte_acpi::walk` relit quand même la copie (une entrée de la XSDT
    illisible est passée, sauf la MADT) ;
  - `acpi-reserved` attend aussi la copie et la sonde `acpi-ro` (copie
    lue par la fenêtre temporaire) ; il interdisait toute ligne `acpi: `,
    il n'interdit plus que `acpi: table at ` et `acpi: table window`.

## Sortie série attendue

Le scénario `boot` donne exactement la suite de la conception (6.1),
précédée des lignes du noyau :

```
…
caps: ok
cpu: smep smap, xsave <n> bytes
user: init entered at <n> ms
init: started
ping: sending 1
pong: received 1, replying 2
ping: received 2
init: pong crashed at 0x<n>, restarting
pong: started (restart 1)
init: all checks passed
```

Manifeste du scénario (`user/init/manifests/boot.silex`) : `pong`
(`receive`, `restart = 5/30s`, plante juste après sa première réponse
quand `rdi` vaut 0), `ping` (`endpoint:pong`, `role = check` : appelle
deux fois, vérifie les deux réponses, se termine avec 0). L'ordre est
déterministe sur un cœur : la réponse bascule directement vers `ping`
(1.6), qui écrit sa ligne et rappelle avant que `pong` ne reprenne la
main et ne plante. Les lignes des sondes des jalons 1.5 et 1.6 passent au
scénario `probes`.

## Preuves

- **Hôte et Miri** : `basalte-manifest` (chaque erreur de construction,
  cycle, entrées mutées : jamais de panique ; aller-retour texte → binaire
  → lecture ; fenêtre glissante de relance : `n` relances permises, la
  suivante refusée, permise de nouveau quand la fenêtre a glissé) ;
  `basalte-acpi` (énumération, table sautée, borne de 64, DSDT de la FADT).
- **Scénarios QEMU**, avec et sans KVM :

| Scénario | Ce qu'il prouve | Comment une mise en œuvre fausse échoue |
|---|---|---|
| `boot` (modifié) | la suite de 6.1 : démarrage, mode utilisateur, appels, messages avec transfert de capacité (le `SEND` de `ping`), isolation (la faute de `pong` ne touche ni `ping` ni `init`), relance sans recâblage (le second appel de `ping` aboutit sur la même poignée) | relance qui recrée l'`Endpoint` : le second appel de `ping` rend `PeerClosed` → `ping` sort avec 1 → `init: check ping failed` |
| `probes` (nouveau) | les lignes des jalons 1.5 et 1.6, lancées par un manifeste de sondes | comme aux jalons 1.5 et 1.6 |
| `restart-limit` (nouveau) | `pong` plante à chaque démarrage, `restart = 3/30s` : trois relances, `init: pong failed, giving up`, puis `ping` reçoit `PeerClosed` (`ping: peer closed`) et se termine avec 0 | `init` qui garde l'`Endpoint` après l'abandon : `ping` attend jusqu'au délai ; relances sans borne : `init: pong crashed` plus de 3 fois (`max_count`) |
| `acpi-ro` (dans `probes`) | une sonde qui reçoit `acpi` trouve la MADT dans la copie (même APIC local que le noyau), et sa projection en écriture est refusée (`AccessDenied`) | projection inscriptible permise ou MADT introuvable : `FAILED` |
| `manifest-errors` (tests de `xtask`, sans QEMU) | chaque erreur de manifeste arrête la construction avec un message nommé | construction réussie : test rouge |

## Tâches

1. `basalte-acpi` : énumération des tables ; N10 dans le noyau (copie,
   index, capacité 7 d'`init`).
2. `basalte-manifest` : lecteur du sous-ensemble texte, validation,
   format binaire, fenêtre de relance ; compilation par `xtask`, entrée
   `manifest` de l'image ; tests `manifest-errors`.
3. `init` réel : lecture de la table, lancement des services (ELF en
   espace utilisateur, compte de l'enfant, capacités), ordre `after`.
4. Surveillance, politique de relance, abandon qui ferme l'`Endpoint` ;
   mode vérification.
5. Manifestes `boot`, `probes`, `restart-limit` ; une image de démarrage
   par manifeste dans `xtask` ; scénarios.
6. Manuel (guide de l'administrateur : manifeste, relance, lignes
   d'`init` ; guide du développeur : écrire un service de l'étape 1),
   README, conception (4.5, 6.1, 6.2), version 0.7.0.

## Laissé aux étapes suivantes

- Bloc de démarrage et capacités nommées, démarrage en deux temps, forme
  texte lue sur disque (étape 3).
- `devmgr`, et les capacités matérielles réellement données (étape 2).
- Protocole « service prêt » : non prévu ; l'attente en file suffit.
- Affinité déclarée dans le manifeste (`cpus = …`) : jalon 1.8.

## À vérifier

- Sous OVMF, la DSDT désignée par la FADT est-elle en mémoire
  `AcpiReclaimable` ou `AcpiNvs` (lisible par la projection physique) ?
  Une table hors mémoire vive est sautée et dite, sans échec.
