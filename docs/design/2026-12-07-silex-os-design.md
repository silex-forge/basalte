# Silex OS — conception d'ensemble et étape 1 (noyau)

Date : 2026-12-07 · Statut : approuvé le 2026-12-07, amendé le 2026-12-08
(ordre des étapes, autorisations, quotas, pare-feu, localisation,
multi-fil, publication), puis au fil du travail du noyau

> **Dans le dépôt Basalte (2026-12-09, version 0.5.12).** Le noyau de
> Silex est devenu un projet à part, **Basalte**, qui porte l'étape 1 de
> ce document : ses crates s'appellent `basalte-*` (anciennement
> `silex-*`), ses variables d'environnement `BASALTE_*`. Le système vu
> par l'utilisateur garde le nom Silex (menu de démarrage, dossier
> `\silex\` de la partition EFI, bannière du noyau). Les documents des
> étapes 2 à 7 et la charte du bureau sont dans le dépôt Silex
> (https://github.com/silex-forge/silex), `docs/design/`.

## 1. Intention

Avoir un système d'exploitation complet, ultra léger et ultra
performant, moderne, débarrassé des couches de rétrocompatibilité des vieux
systèmes. Il doit respecter nos exigences de qualité (TDD, SOLID, DRY, KISS,
YAGNI, versionnage SemVer + CHANGELOG), être très modulaire et très sécurisé.

Au démarrage on arrive sur un bureau graphique, avec : gestionnaire
de fichiers, terminal, réseau, compilateur Rust, SSH. Avant d'avoir un
bureau, Silex se construit lui-même : le bureau est développé sur Silex.

Chaque application est enfermée : elle ne voit que ses propres dossiers,
n'obtient le micro, la caméra, le réseau, les fichiers ou toute ressource
semblable qu'avec l'accord explicite de l'utilisateur, et reste bornée
par des quotas (mémoire, processeurs, part de processeur, disque, débit
réseau). Tout le système est localisable, et chaque brique est multi-fil
partout où elle peut l'être.

**Priorités des décisions, dans l'ordre : sécurité, performance,
légèreté, qualité, stabilité, beauté.** Quand deux s'opposent, la
première l'emporte, et la décision le dit.

Le système s'appelle **Silex**.

## 2. Objectifs, non-objectifs, anti-objectifs

### Objectifs

- Un micro-noyau à capacités écrit de zéro en Rust (voie A).
- Tout ce qui n'est pas mémoire / ordonnancement / messages / capacités vit
  dans des processus utilisateur isolés (pilotes, fichiers, réseau, fenêtrage,
  SSH).
- Aucune autorité ambiante : un processus ne peut agir que sur les objets dont
  il détient une capacité. Pas de root, pas d'espace de noms global.
- Un service qui plante est relancé sans faire tomber le système.
- **Autorisations explicites** : une application démarre sans autorité ;
  le micro, la caméra, le réseau, les fichiers hors de ses dossiers et
  toute ressource semblable lui sont donnés par l'utilisateur, au moment
  où elle les demande, sous forme de capacités remises par un courtier de
  confiance après une invite que l'application ne peut ni dessiner ni
  imiter (4.6).
- **Quotas par application** : mémoire, nombre de processeurs, part de
  processeur, espace disque, débit réseau (4.6).
- **Droits réseau jusqu'au port**, par application ou par service, et un
  pare-feu intégré au système : une règle est une capacité donnée ou non
  (4.6).
- **Bac à sable** : chaque application a ses dossiers `config`, `cache` et
  `data` ; tout le reste passe par le sélecteur de fichiers du système.
- **Localisable de bout en bout** : aucune chaîne vue par l'utilisateur
  n'est écrite dans le code (4.7).
- **Multi-fil** partout où c'est possible, dans chaque brique (4.7).
- **Silex construit Silex** à la fin de l'étape 5 : le noyau, le chargeur
  et tout l'espace utilisateur, construits sur Silex, démarrent.
- Chaque étape livre un système qui démarre et qui est testé automatiquement
  dans QEMU.

### Cibles mesurables

Mesurées sous QEMU + KVM sur la machine de développement, à l'étape indiquée :

| Mesure | Cible | Étape |
|---|---|---|
| Taille du noyau | < 10 000 lignes de Rust, hors tests | 1 |
| Aller-retour d'un message entre deux processus | < 1 µs | 1 |
| Démarrage jusqu'au premier processus utilisateur | < 100 ms | 1 |
| Démarrage jusqu'au bureau | < 1 s | 6 |
| Mémoire utilisée, bureau au repos | < 64 Mo | 6 |

Ce sont des cibles, pas des critères de livraison bloquants : chaque étape les
mesure et les consigne dans le CHANGELOG, avec l'explication d'un écart.
L'aller-retour de 1 µs est jugé sur un processeur immunisé contre
Meltdown, toutes les autres protections actives (`ipc-bench`, jalon 1.6,
décisions 35 et 47 de 6.3 et 4.6) ; le chiffre du mode isolé est consigné
sans cible. La taille du noyau est projetée jalon par jalon en 6.3.
Chaque document d'étape ajoute ses propres cibles.

### Non-objectifs (pour l'instant)

- Matériel réel : on vise QEMU (machine `q35`, firmware OVMF, périphériques
  virtio). Le matériel réel viendra après l'étape 7.
- Autres architectures que x86_64. Le code dépendant du processeur est isolé
  pour qu'un portage aarch64 reste possible, mais il n'est pas écrit.
- Faire tourner des programmes Linux ou POSIX existants.
- GPU accéléré (la boîte à outils dessine sur le processeur ; le rendu par
  le GPU viendra plus tard, sans changer les widgets), son, USB, Wi-Fi,
  Bluetooth. Le modèle d'autorisations couvre dès maintenant le micro et
  la caméra, pour que leurs pilotes, le jour venu, n'ajoutent aucune
  règle.
- IOMMU (VT-d) à l'étape 1 — voir « Limite connue » en 4.6.

### Anti-objectifs (ce serait un échec même si ça marche)

- Démarrage BIOS, mode 16/32 bits, PIC 8259, PIT, VGA texte, ports PS/2.
- POSIX au cœur du système : pas de `fork`, pas de signaux, pas d'UID/GID,
  pas de `ioctl`, pas de chemin global `/`.
- Un pilote ou un service exécuté dans le noyau « pour aller plus vite ».
- De la cryptographie écrite maison (on utilise des crates Rust auditées).
- Du code `unsafe` dispersé et non justifié.
- Du C ou du C++ dans le système livré.
- Une autorisation accordée en silence : à l'installation, par défaut, ou
  par une invite qu'une application pourrait dessiner ou imiter.
- Une application qui voit le système de fichiers au-delà de ses dossiers
  sans passer par le sélecteur.
- Une dépendance tierce dans le noyau ; en espace utilisateur, une crate
  ou une ressource (icônes, polices) sous licence non permissive, non
  listée ou non auditée.
- Une chaîne de caractères vue par l'utilisateur écrite en dur dans le
  code.

## 3. Approches considérées

| | A. Micro-noyau à capacités | B. Monolithique modulaire | C. Partir de Redox |
|---|---|---|---|
| Isolation | par l'architecture | par discipline | par l'architecture |
| Héritage | aucun | aucun | POSIX, libc, schémas |
| Vitesse d'écriture | la plus lente | moyenne | la plus rapide |
| Qualité du code | la nôtre partout | la nôtre partout | héritée |

**Choix : A.** C'est la seule voie où modularité et sécurité sont
garanties par la structure. B ne tient l'isolation que par discipline, C
réintroduit l'héritage que l'on veut supprimer.

Linux + espace utilisateur Rust a été écarté d'emblée : c'est précisément la
lourdeur que le projet veut fuir.

## 4. Architecture d'ensemble

### 4.1 Vue en couches

```
┌──────────────────────────────────────────────────────────────┐
│ Applications : bureau, fichiers, terminal, ssh, rustc        │
├──────────────────────────────────────────────────────────────┤
│ Services : compositeur · fichiers · réseau · pare-feu ·      │
│            autorisations · langue · gestionnaire de          │
│            périphériques · pilotes virtio (disque, réseau,   │
│            écran, entrées) · bus PCI                         │
├──────────────────────────────────────────────────────────────┤
│ init : premier processus, détient toutes les capacités       │
│        et les distribue selon un manifeste                   │
╞══════════════════════════════════════════════════════════════╡
│ Noyau : mémoire · fils d'exécution · messages · capacités    │
├──────────────────────────────────────────────────────────────┤
│ Chargeur UEFI                                                │
└──────────────────────────────────────────────────────────────┘
```

### 4.2 Objets du noyau

Le noyau ne connaît que ces objets. Un processus les manipule uniquement par
des **poignées** (indices dans sa table de capacités), chacune portant des
**droits** qui ne peuvent qu'être réduits, jamais augmentés.

| Objet | Rôle |
|---|---|
| `Process` | un espace d'adressage + une table de capacités |
| `Thread` | un fil d'exécution dans un processus |
| `Memory` | un ensemble de pages physiques, projetable dans un espace d'adressage ; sert aussi à la mémoire partagée et à la mémoire des périphériques |
| `Endpoint` | point de rendez-vous pour les messages (appel / réponse) |
| `Notification` | signal asynchrone sans contenu (bits) ; sert aux interruptions et aux réveils |
| `Interrupt` | droit de recevoir une interruption matérielle sur une `Notification` |
| `IoPorts` | plage bornée de ports d'entrée-sortie x86 (jalon 1.9) |

Droits : `READ`, `WRITE`, `EXECUTE`, `MAP`, `SEND`, `RECEIVE`, `DUPLICATE`,
`TRANSFER`, `MANAGE`, `DMA` (porté seulement par l'arène DMA et ce qui en
est dérivé : la `Memory` en donne les adresses physiques, N2).

`MANAGE` autorise à détruire l'objet (ou tuer le processus) et à le
configurer (lier une notification, fixer un quota).

**Nombres figés (plans des jalons 1.4 à 1.8).** Les types, les droits, les
genres et les indices de départ ci-dessous sont définis une fois dans
`basalte-abi` (`lib/abi`) et ne changent plus pendant l'étape 1.

Types (`ObjectType`, `u8`) : 1 `Process`, 2 `Thread`, 3 `Memory`,
4 `Endpoint`, 5 `Notification`, 6 `Interrupt`, 7 `IoPorts` (0.7.1).

| Bit | Droit (`Rights`, `u16`) | `Process` | `Thread` | `Memory` | `Endpoint` | `Notification` | `Interrupt` | `IoPorts` |
|---|---|---|---|---|---|---|---|---|
| 0 | `READ` | `process_status` | `handle_info` | projeter en lecture | — | — | racine : `system_stats` | lire un octet |
| 1 | `WRITE` | — | — | projeter en écriture | — | — | — | écrire un octet |
| 2 | `EXECUTE` | — | — | projeter en exécution (scelle) | — | — | — | — |
| 3 | `MAP` | projeter dans son espace ; fils en soi | — | être projetée | — | — | — | — |
| 4 | `SEND` | — | — | — | `call` | `notify`, cible d'une interruption | — | — |
| 5 | `RECEIVE` | — | — | — | `receive`, étiquettes, liaison | `wait`, liaison | `interrupt_bind`, `interrupt_ack` | — |
| 6 | `DUPLICATE` | dupliquer | dupliquer | dupliquer, dériver | dupliquer | dupliquer | dupliquer | dupliquer |
| 7 | `TRANSFER` | donner par message | idem | idem | idem | idem | idem | donner par message |
| 8 | `MANAGE` | tout (tuer, accorder, démarrer, budget, cœurs, fils) | tuer | détruire, compte d'un enfant | détruire, révoquer, étiqueter | détruire | message MSI, détruire, déclencher ; racine : créer | détruire, dériver depuis la racine |
| 9 | `DMA` | — | — | `memory_physical` (arène et dérivées) | — | — | — | — |

Un droit sans sens pour le type est refusé (`InvalidArgument`). Le
créateur reçoit tous les droits du type ; `DMA` n'existe que sur l'arène
et ce qui en est dérivé ; la poignée d'indice 1 de chaque processus
(lui-même) n'a que `READ` et `MAP`.

Genres : une `Memory` est `Anonymous` (mémoire vive, trames prises à la
première utilisation, débitées à la création), `Window` (sous-plage d'une
`Anonymous`), `Arena` (DMA, contiguë), `Device` (fenêtre physique hors
mémoire vive, `UC` ou `WC`) ou `ReadOnlyRam` (image de démarrage, copie
des tables ACPI) ; une `Interrupt` est `Root` (réserve des vecteurs 33 à
239), `Vector` (MSI) ou une ligne ISA (broche de l’IOAPIC).

Capacités de départ d'`init`, à indices figés : 1 lui-même (`READ`,
`MAP`) ; 2 racine des périphériques ; 3 arène DMA ; 4 tampon d'affichage
(`Device`, `WC` permis ; case vide sans GOP) ; 5 racine des
interruptions ; 6 image de démarrage, 7 copie des tables
ACPI, 8 journal du noyau. Ces trois dernières mémoires sont en lecture
seule avec `READ`, `MAP` et `DUPLICATE` ; l'image de démarrage porte en
plus `EXECUTE` et `TRANSFER` depuis 0.17.0 (image partagée, 4.4). Les
services les reçoivent sans `DUPLICATE` ni `TRANSFER`, sauf l'image
déclarée `boot-image+give`. L'indice 9 est la racine des ports, avec le seul droit
`MANAGE`. Les indices 2 à 9 restent réservés même après fermeture.

**Espace de capacités.**

- *Une table par processus*, sans racine globale ni nom : un répertoire
  d'une page (512 pointeurs) et des pages de 64 cases de 64 octets, prises
  à la demande et débitées au processus. 32 767 poignées au plus
  (`TableFull`).
- *Poignée = `u32`* : indice (bits 0–14, 0 jamais valide), génération de
  la case (bits 15–31). La génération augmente à chaque vidage ; une case
  est retirée pour toujours à la génération maximale : une valeur périmée
  ne désigne jamais un autre objet.
- *Case* : pointeur vers l'objet, étiquette `u64`, droits, type,
  génération, deux liens. **Les liens chaînent toutes les poignées d'un
  même objet.** Cette liste unique donne le compte de références,
  `object_destroy` (vider la liste), la fermeture de la dernière poignée et
  `endpoint_revoke` (filtrer la liste par étiquette). Aucune poignée ne
  survit à son objet ; un objet peut donc être rendu dès sa mort.
- *Coûts* : fermer, dupliquer, transférer : O(1). Détruire un objet :
  O(1) par appel depuis 0.5.3 (au plus 64 poignées vidées, les autres
  aussitôt refusées puis vidées par la liste de travail du démontage) ;
  au total O(poignées de l'objet), environ 20 ns chacune (mesuré au jalon 1.4,
  consigné dans le journal). Révoquer par étiquette : O(poignées de
  l'`Endpoint`). Le noyau n'étant pas préemptible, ces coûts sont aussi
  des latences d'interruption ; chaque poignée étant payée par le quota de
  son détenteur, ils sont bornés par la mémoire. Mort d'un processus :
  démontage incrémental par pas de 64 unités.
- *Réduction seulement* : toute duplication, dérivation, transfert ou
  octroi prend un ensemble de droits inclus dans celui de la source ;
  demander plus est une erreur, jamais une réduction silencieuse.
- *Étiquettes* : posées seulement par un détenteur de `RECEIVE` ou
  `MANAGE` de l'`Endpoint`, sur une poignée qui n'a plus que `SEND`,
  `DUPLICATE`, `TRANSFER` ; recopiées par toute duplication ou tout
  transfert ; lisibles par `handle_info` sur preuve.
- *Objets* : sur des pages de slab propres à chaque compte, prises dans
  l'allocateur de trames et débitées ; jamais sur le tas du noyau.

**Identifier les clients.** Une poignée `SEND` sur un `Endpoint` peut porter
une **étiquette** de 64 bits choisie au moment où la poignée est fabriquée,
par `handle_duplicate`, et seulement par le détenteur de `RECEIVE` ou de
`MANAGE` sur cet `Endpoint` (N12) : un serveur, ou `init` et le courtier
d'autorisations pour les services qu'ils lancent. Le noyau remet cette
étiquette au serveur à chaque message reçu : c'est ainsi qu'un serveur
sait quel client ou quel objet est concerné, sans garder d'état (le
service de fichiers y code l'objet et les droits). L'étiquette ne peut pas
être modifiée par le client. `handle_info` rend le type, les droits et la
taille d'une poignée, et son étiquette à qui détient `RECEIVE` sur le même
`Endpoint` (N7) : comme le noyau ne peut pas chercher en O(1) une telle
poignée dans la table de l'appelant, l'appelant la **prouve** en passant
en second argument une poignée `RECEIVE` ou `MANAGE` de la même
`Endpoint` ; sans preuve, l'étiquette rendue vaut 0 et le bit « étiquette
cachée » est levé.

**Attendre plusieurs sources.** Une `Notification` peut être liée à un
`Endpoint`. Un `receive` sur cet `Endpoint` se réveille alors soit pour un
message, soit pour la notification, signalée par le bit `NOTIFICATION` du
mot `info` (4.3) : toutes les étiquettes restent libres. Un pilote attend
ainsi ses requêtes et ses interruptions avec un seul fil.

**Notification orpheline (0.35.0, demande P1 de Pyrite).** Une
`Notification` compte ceux qui peuvent la signaler : les poignées qui
portent `SEND`, toutes tables confondues (le compte monte à l'insertion
d'une poignée, descend à son retrait, comme celui des détenteurs de
`RECEIVE` d'un `Endpoint`), et les tenues du noyau qui la signaleront
(notification de fin d'un processus ou d'un fil, vecteur lié par
`interrupt_bind`). Un transfert par message inscrit la poignée chez le
receveur avant de la retirer chez l'émetteur : le compte ne passe jamais
par 0 ; un message non livré garde la poignée chez l'émetteur. Quand le
compte passe de 1 à 0, la notification est **orpheline pour toujours**
(le compte ne remonte pas : `SEND` ne naît que d'une poignée qui l'a).
Tous ses fils en attente sont réveillés, un par pas de la liste de
travail du démontage, chacun avec les bits présents et `NOTIFY_ORPHANED`
(bit 63) ; ensuite tout `wait` rend aussitôt `NOTIFY_ORPHANED` et les
bits présents (effacés), l'échéance 0 comprise. Le bit 63 est réservé :
`notify`, `interrupt_bind`, la fin d'un fil et celle d'un processus le
refusent (`InvalidArgument`). Liée à un `Endpoint`, l'orpheline est
rendue une seule fois par `receive` (bit `NOTIFICATION` et
`NOTIFY_ORPHANED`), puis plus rien : la liaison reste, aucun bit ne peut
plus venir ; lier une orpheline est refusé (`BadState`). `handle_info`
d'une poignée de `Notification` rend dans la taille le nombre de ceux qui
peuvent la signaler (tenues du noyau comprises : un seul détenteur
`SEND` n'est sûr que si la taille vaut 1), et le bit `INFO_ORPHANED` (25)
dans le mot.

**Plusieurs fils sur un `Endpoint`.** Plusieurs fils d'un même processus
peuvent attendre dans `receive` sur le même `Endpoint` ; ils sont servis
dans l'ordre d'arrivée, chacun a son propre emplacement de réponse, et
`reply` ne vaut que pour le dernier appel reçu par ce fil (N19). Un
service multi-fil répond donc toujours par le fil qui a reçu.

**Fils.** `thread_create` prend la base `FS` initiale du fil ;
`thread_set_tls` la change ; le noyau sauve et restaure `FS_BASE` à chaque
changement de contexte (N17). L'attente par adresse (`futex_wait`,
`futex_wake`, clé = espace d'adressage et adresse) est privée au
processus (N18) : les verrous de `rt` et de `std` ne font aucun appel
système sans contention.

**Durée de vie et révocation.** Les objets sont comptés par référence : un
objet disparaît quand sa dernière poignée est fermée et qu'aucune
référence interne (projection, fil, liaison) ne le tient ; le compte est
la liste des poignées de l'objet (espace de capacités, ci-dessus). Il n'y a pas d'arbre de
dérivation. La révocation se fait de trois façons : tuer un processus
(`process_kill`, droit `MANAGE`), détruire un objet (`object_destroy`,
droit `MANAGE`), ce qui invalide toutes les poignées qui le désignent, ou
fermer d'un coup toutes les poignées `SEND` d'un `Endpoint` dont
l'étiquette répond à un masque (`endpoint_revoke`, droit `MANAGE`, N15) :
c'est ainsi qu'une autorisation retirée disparaît partout, y compris dans
les messages en file. Détruire une `Memory` invalide ses poignées mais pas
les projections existantes ; les pages sont rendues au dernier retrait
(N9).

Précisions du jalon 1.6 (0.6.0). Le receveur d'un message (serveur pour
un appel, client pour une réponse) déclare dans son tampon combien de
poignées il accepte, aucune par défaut ; au-delà, le message échoue chez
son émetteur (`AccessDenied`, 0.6.4) : un client ne remplit pas la table
d'un serveur. Une notification liée passe avant les
appels en file ; `wait` sur elle rend `BadState`. `endpoint_revoke` ne
vise que les poignées `SEND` sans `RECEIVE` ni `MANAGE` (étiqueter réduit
aux droits `TAGGED` : une poignée de serveur n'est jamais visée) ; il est
**borné et repris** comme `object_destroy` : filtre posé sur l'`Endpoint`
dès le premier appel (poignées visées introuvables partout), au plus 64
entrées par appel, `rsi` = 1 tant qu'il reste à faire ; une poignée
portée par un appel en file est vidée dans la table de l'appelant et la
livraison échoue (`InvalidHandle`). Depuis 0.6.2 (relecture finale du
jalon) : les appels faits par une poignée visée, en file ou livrés et
en attente de réponse, sont annulés (`InvalidHandle` pour l'appelant) ;
pendant la révocation, aucune poignée visée ne se crée ni ne se transfère
(`Busy`), aucun appel visé n'est livré ; un autre filtre fait avancer la
révocation en cours au lieu d'être refusé (elle appartient à l'objet :
tout détenteur de `MANAGE` achève celle d'un révocateur mort).
**Interruptions** : chaque vecteur a une porte d'un
mot (libre, armée, signalée, en attente) changée par compare-échange
dans le gestionnaire, sans verrou ; un signal au plus par acquittement,
aucune interruption perdue (prouvé par `basalte-interleave` en SC et en
x86-TSO ; les deux atomiques du premier plan perdaient une interruption
même en SC) ; les fils sont réveillés plus tard, sous le verrou du noyau,
à la sortie d'une interruption venue de l'anneau 3 ou au tour suivant de
l'élection. Un vecteur sans objet lié compte ses interruptions comme
parasites.

**Quotas du noyau.** Aucune création n'est gratuite. Chaque `Process` a un
quota en pages, fixé par son créateur et prélevé sur le quota de ce dernier.
Tout objet du noyau créé par un processus (mémoire, fils, endpoints, tables de
pages) est débité de son quota ; le dépassement renvoie une erreur. `init`
reçoit toute la mémoire libre comme quota initial. Le noyau porte aussi,
fixés par le créateur avant le démarrage et jamais au-delà des siens :
un **budget de processeur** par groupe (temps par période,
`process_set_budget`, N13 : la part de processeur d'une application), un
**masque d'affinité** (`process_set_cpus`, N14 : son nombre de
processeurs) et une **priorité** par bandes — noyau, services, session,
applications (N16). `process_status` et `system_stats` rendent les comptes
(pages débitées, temps de processeur consommé, attentes pour budget
épuisé ; trames libres, temps de repos par cœur, N11). Les quotas de
disque et de débit réseau ne sont pas dans le noyau : ils appartiennent
aux services qui possèdent ces ressources (4.6).

Précisions des plans des jalons 1.4 à 1.8 : l'unité du quota est la page
de 4 Kio ; un compte tient sa limite, ses pages débitées et les pages
réservées à ses enfants, et l'invariant `débitées + réservées ≤ limite`
vaut pour chaque compte. `memory_create(…, compte)` débite le compte d'un
autre processus quand l'appelant y a `MANAGE` (un lanceur paie le code de
l'enfant avec le quota de l'enfant). Les pages d'une `Memory` ordinaire
sont **débitées à la création** et prises à la première utilisation :
jamais de surréservation, et l'invariant global « trames libres ≥ pages
promises non prises » garantit qu'une faute de page n'en manque jamais.

**Quota d'un mourant rendu aussitôt (0.35.0, constat de Pyrite).** Un
processus qui meurt (fermé sans avoir démarré, tué, fini) rend à son
parent, dès qu'il est marqué mourant, la part de son quota qu'il n'a ni
prise ni réservée ; ce qu'il tient revient par pas avec son démontage,
comme avant. Jusqu'à 0.34.0, tout attendait le démontage : un parent
qui créait puis fermait un enfant jamais démarré voyait son compte
`reserved` intact au retour de `handle_close` (essai de 0.35.0 :
`reserved` à 256 sur 4090 juste après la fermeture), et un `process_create`
suivant pouvait être refusé. Le constat « jamais rendu » de Pyrite n'est
pas reproduit : le quota revenait, au démontage.

**Tables de pages réservées à la projection (0.35.0).** Une projection
paresseuse (mémoire anonyme ou fenêtre) prend ses tables de pages à
`memory_map`, pas à la faute : une projection que le compte ne peut pas
payer est refusée (`QuotaExceeded`, rien gardé), et une faute ne prend
plus que sa trame. Avant, une table manquante à la faute, compte épuisé,
donnait une faute de page au quota, parfois à la première instruction
d'un processus. La longueur d'une telle projection est bornée à 1 Gio
(`MAX_LAZY_MAP_PAGES`, 512 tables de niveau 1 au plus, 2 Mio de tables) ;
retirer une partie de la projection garde les tables du reste, retirer
le tout les rend. Reste : la page de l'horloge prend sa table à la
première lecture.

**Fin d'un prêteur (0.10.2).** Un objet reste débité à son créateur tant
qu'un autre le tient (poignée ou projection) : une mémoire confiée à un
service (la « fenêtre » d'un client du disque), une `Endpoint`, l'enregistrement
d'un enfant encore vivant. Avant 0.10.2, un processus mort ne passait
`Dead` qu'à compte vide : la mort d'un prêteur dont la mémoire était
tenue n'était jamais signalée, et son superviseur ne le relançait pas.
Désormais un mourant passe `Dead` dès son démontage fini et les fins
qu'il entraîne menées par le noyau seul (ses mémoires anonymes en
libération, ses enfants tués : compteur `P_ENDING`) ; la notification
suit. Ce que d'autres tiennent encore lui reste débité : sa limite est
réduite à ce reste (débité + réservé), le surplus rendu aussitôt à la
réserve de son créateur, et chaque page rendue plus tard remonte de même
(en chaîne jusqu'au premier ancêtre vivant) ; son enregistrement n'est
rendu que compte vide et plus tenu. Les pages prêtées ne sont ni rendues
ni réutilisées tant qu'une projection les montre ; aucun tiers ne les
reçoit : toute opération neuve sur une `Memory` dont le payeur (ou celui
de la source d'une fenêtre) est mourant ou mort est refusée par
`PeerClosed` — projection, tampon de messages, dérivation, double,
`process_grant`, envoi dans un message, adresse physique. La décrire, la
fermer et retirer ses projections restent permis.

**Restitution progressive au quota (0.12.0, constat A20 de Pyrite).** La
mémoire d'un objet détruit ne revient pas au compte à l'instant de la
destruction. Une `Memory` anonyme morte entre dans la liste de travail du
cœur ; chaque pas du démontage rend une page (remise à zéro et, si elle
était scellée, inscriptible de nouveau). Le cœur sert
`REAP_STEP` = 64 unités par battement de 10 ms quand il a des fils à
élire, sans borne quand il se repose. Le compte n'est remboursé qu'à la
fin d'une mémoire : ses pages et ses nœuds d'un coup, avec son
enregistrement. Un processus qui crée et détruit vite (200 fils de
264 Kio, pile et bloc local, en rafale) peut donc voir `QuotaExceeded` un
moment alors que sa consommation vivante est faible : jusqu'à environ
6 400 pages, soit 25 Mio, sont rendues par seconde sur un cœur occupé.
Rendre au quota avant que les trames soient libres ferait promettre au
compte plus de mémoire physique que sa limite, et rendre tout d'un coup
sous le verrou du noyau casserait la borne du travail par appel : la
restitution reste progressive. À un programme de s'y prendre : garder
la projection d'un fil fini pour le suivant (ce que fait `std` de
Pyrite), ou attendre et recommencer sur `QuotaExceeded` ; `process_status`
dit le débité courant.
Le quota, le budget, la bande et le masque d'un processus se fixent avant
son démarrage et ne changent plus : un nouveau réglage vaut au lancement
suivant. La bande « noyau » (0) est réservée à `init` et à ce qu'il y
place, le noyau n'ayant aucun fil. Les enfants d'un processus qui sort
normalement sont rattachés à son parent (`process_kill`, lui, tue les
descendants).

**Mémoire des périphériques.** `init` reçoit une capacité `Memory` couvrant
les plages physiques hors RAM (hors pages de l'APIC local). `memory_derive`
en extrait une sous-plage, avec des droits réduits et un mode de cache —
`UC` par défaut, `WC` permis pour un tampon d'affichage (N1) — pour la
donner à un pilote. Le noyau réserve au démarrage une **arène DMA** de
16 Mio à adresses physiques connues, donnée à `init` avec le droit `DMA`
(N2), et lui donne en lecture seule une copie des tables ACPI (N10).
La racine des périphériques est une `Memory` de genre `DeviceRoot` qui
couvre `[0, 2^MAXPHYADDR)` moins une liste d'exclusions tenue par le
noyau : toute région de la carte qui n'est pas de la MMIO déclarée
(mémoire vive, régions du micrologiciel — genres `Firmware` et
`FirmwareReserved` de `BootInfo` version 9 —, données du chargeur,
noyau), la page de l'APIC local, celles des IOAPIC et celles des tables
ACPI lues ; l'arène DMA l'est par sa région `Usable`. Seules restent
dérivables les régions `Reserved` (types UEFI
`EfiMemoryMappedIO` et `EfiMemoryMappedIOPortSpace`), les adresses
absentes de la carte et, dans `FirmwareReserved`
(`EfiReservedMemoryType`), l'ECAM que désigne positivement la table
ACPI MCFG (0.4.12, 6.3) ; jamais une région réservée par défaut. Sa poignée ne porte que `DUPLICATE`,
`TRANSFER` et `MANAGE` : elle ne se projette jamais elle-même ; ses
dérivées (`Device`) reçoivent les droits demandés parmi `READ`, `WRITE`,
`MAP`, `DUPLICATE`, `TRANSFER`, `MANAGE`. Le contrôle des exclusions est
fait à chaque dérivation et à chaque trame de périphérique donnée à une
table de pages (correction 0.4.1, 6.3).

**Ports.** Une plage de type `IoPorts` se dérive uniquement de la racine.
Les bornes ne changent plus. Un appel de lecture ou d'écriture transfère
un seul octet, après contrôle du droit et du numéro absolu, sans IOPL ni
accès direct en anneau 3. Sont réservés les PIC, le PIT et la commande de
sa voie 2, COM1, la sortie de QEMU, les ports de configuration PCI autour
de 0xCF9 et le registre de réinitialisation de la FADT.

**Interruptions.** Le noyau masque chaque broche de chaque IOAPIC de la
MADT au démarrage et relit son masque. Ses pages sont exclues de la racine
des périphériques. Depuis 0.7.1 le noyau les garde projetées pour les
lignes ISA. `interrupt_create_line` réserve l'entrée globale indiquée par
la MADT avec sa polarité et son déclenchement. Une seule réservation par
broche, jamais la ligne 0 ou 2 ni un alias. La broche reste masquée
jusqu'à la liaison, puis de chaque livraison à son acquittement.
La dernière fermeture masque la broche et rend le vecteur.

Pour MSI et MSI-X, `interrupt_create`
(sur une capacité racine détenue par `init`) réserve un vecteur, dirigé
vers un processeur choisi à la création (cœur 0 jusqu'au jalon 1.8), et
renvoie un objet `Interrupt` ; `interrupt_msi_message` en rend l'adresse
et la donnée MSI au détenteur de `MANAGE` (N3). C'est le gestionnaire de
périphériques qui programme la table MSI-X : un pilote ne choisit pas ses
interruptions. À l'étape 1, l'objet est construit et testé avec une
interruption déclenchée par logiciel (`interrupt_trigger`, appel de
développement) ; le premier périphérique réel arrive à
l'étape 2. La « capacité racine » est une `Interrupt` de genre `Root` :
`MANAGE` y crée des vecteurs (33 à 239 ; 249 avant 0.6.13 : aucun dans la
classe de priorité de la minuterie), `READ` seul donne `system_stats`.
Un message MSI vers un cœur d'identifiant APIC supérieur à 255 est refusé
(`NotSupported`) faute de remappage des interruptions.

**Silences et contradictions tranchés par les plans (4.2).** Chaque ligne
donne la décision et son coût si elle est fausse.

| # | Silence ou contradiction | Décision | Coût si c'est faux |
|---|---|---|---|
| 5 | « capacité racine détenue par `init` » pour `interrupt_create`, « capacité donnée à `init` » pour `system_stats` : de quel type ? | une `Interrupt` de genre `Root` : `MANAGE` crée des vecteurs, `READ` seul donne `system_stats` (partageable sans pouvoir sur le matériel) ; aucun type supplémentaire pour les statistiques | une surveillance qui veut les statistiques reçoit une poignée réduite d'un objet matériel : peu lisible, pas dangereux |
| 6 | N7 : `handle_info` rend l'étiquette « quand l'appelant détient `RECEIVE` sur la même `Endpoint` » — invérifiable en O(1) | second argument `preuve`, une poignée `RECEIVE`/`MANAGE` de la même `Endpoint` | un argument de plus |
| 10 | 6.3 : tas du noyau de 16 Mio ; 4.2 : objets créés par les processus | objets sur des pages de slab propres à chaque compte, prises dans l'allocateur de trames ; le tas ne sert plus qu'au démarrage | si les objets étaient sur le tas, un processus à 128 Mio de quota l'épuiserait à lui seul (déni de service) |
| 11 | tout objet est débité « de son créateur » ; un lanceur (`silex-spawn`) crée la mémoire de l'enfant | `memory_create(…, compte)` : `MANAGE` sur un processus permet de débiter son compte | sans cela, le code d'une application serait payé par le shell qui la lance |
| 12 | Étapes 4 et 5 : « pages prises à la demande », pile de 256 Mio ; rien sur la pagination à la demande ni son effet sur les quotas | trames prises à la première utilisation, **débitées à la création** : jamais de surréservation | une réservation de 256 Mio coûte 256 Mio de quota même inutilisée (cargo -j 8 : 2 Gio de piles) ; accepté (sécurité : pas de mort subite par manque de trame) |
| 16 | Étape 3, 13.8 : quotas « ajustables par l'utilisateur » ; 4.2 : fixés par le créateur avant le démarrage | aucun appel pour changer le quota, le budget, la bande ou le masque d'un processus lancé ; le réglage vaut au lancement suivant | l'utilisateur relance l'application pour qu'un nouveau quota s'applique |
| 17 | N14 ne dit pas si l'affinité se fixe avant le démarrage | avant le démarrage, comme le budget et la bande | idem |
| 20 | N10 : « une `Memory` couvrant les pages » des tables ACPI | copie des tables dans une `Memory` neuve, avec un index | quelques dizaines de Kio ; une projection des pages d'origine aurait exposé la mémoire vive voisine |
| 22 | racine des périphériques « hors RAM » ; la carte de `BootInfo` range sous `Reserved` à la fois la MMIO (ECAM) et le code du micrologiciel | `BootInfo` v7 (la v6 est prise par 0.3.2) : genre `Firmware` (services d'exécution UEFI), exclu ; `Reserved` reste dérivable. v8 (0.4.1) : `EfiReservedMemoryType` et les types inconnus passent dans `Firmware` ; seule la MMIO déclarée (types 11 et 12) reste `Reserved`. v9 (0.4.12) : `EfiReservedMemoryType` devient `FirmwareReserved`, exclu sauf l'ECAM que désigne la MCFG | un micrologiciel qui range de la MMIO sous un genre « runtime » la rend inaccessible |
| 29 | révocation par destruction « invalide toutes les poignées » sans coût dit | liste des poignées de chaque objet ; coût O(poignées) écrit | une destruction d'un objet très partagé ajoute de la latence aux interruptions (≈ 0,2 ms pour 10 000 poignées) |
| 30 | N8 : `process_kill` tue les descendants ; que deviennent les enfants d'un processus qui sort normalement ? | rattachés à son parent | aucun |
| 32 | bande « noyau » (N16) alors que le noyau n'a aucun fil | bande 0 réservée à `init` et à ce qu'il y place | aucun |
| 36 | message MSI vers un cœur d'identifiant APIC > 255 : non dit | refusé (`NotSupported`) sans remappage des interruptions | machines de plus de 255 cœurs (hors périmètre) |
| 37 | « interruption déclenchée par logiciel » sans appel | `interrupt_trigger` (73), en développement seulement | aucun |
| 41 | Étape 3, 4.6 et 13.8 : la réserve de fils se dimensionne sur « le masque et la part reçus » ; aucun appel ne rend son propre masque | le masque, la part et le quota reçus sont écrits par le lanceur dans le bloc de démarrage (étape 3) ; aucun appel du noyau pour les relire | un processus lancé hors de `silex-spawn` ne connaît pas son masque |

### 4.3 Messages

- **Appel synchrone** : `call(endpoint, message)` bloque l'appelant jusqu'à la
  réponse ; le serveur fait `receive` puis `reply`. Le noyau bascule
  directement de l'appelant au serveur sans repasser par l'ordonnanceur
  (chemin rapide). `receive`, `reply_receive` et `wait` prennent une
  échéance absolue optionnelle et rendent `TimedOut` (N4, résolution : le
  battement de la minuterie). Si le processus qui a reçu un appel meurt
  avant d'y répondre, l'appelant est réveillé avec `PeerClosed` (N6).
- **Attente vers le bas seulement** : un service n'attend jamais, pour
  répondre, un événement venu d'un service placé au-dessus de lui, et ne
  garde pas d'appel en suspens ; la réponse part du fil qui a reçu
  (N19). Pas d'interblocage entre services, aucun chemin de réponse
  égaré.
- Un message = quelques mots dans les registres + un tampon court (≤ 256
  octets) + jusqu'à 4 poignées transférées.
- Les données volumineuses passent par un objet `Memory` partagé, jamais par
  copie de message, avec un protocole défini. **Tout ce qui est lu dans une
  mémoire partagée avec un autre processus est copié avant d'être
  validé** : jamais de vérification puis d'usage sur un tampon que le pair
  peut encore modifier.
- **Notifications** pour tout ce qui est asynchrone (interruptions, « des
  données sont prêtes »).
- **Mesuré au jalon 1.6** (0.6.0, `ipc-bench`, KVM, Intel Core Ultra 9
  285H, profil « performance ») : aller-retour de 8 octets sans poignée
  entre deux processus, médiane de 100 000 appels, **1 502 ns** en
  `kpti off` (toutes les autres protections actives, IBPB compris) ;
  1 839 ns en mode isolé. La cible de 1 µs est **manquée** et consignée :
  IBPB (≈ 300 ns par aller-retour) est gardé, la sécurité passant avant
  la performance, et l'aller-retour resterait au-dessus de 1 µs sans lui
  (≈ 1 090 ns). Coûts détaillés dans le guide du développeur de Basalte
  (« Aller-retour d'un message »). À remesurer au jalon 1.8.
- **Disposition (figée par les plans, jalon 1.6).** Quatre mots dans les
  registres. Mot `info` : bits 0–8 longueur (≤ 256), 9–11 nombre de
  poignées (≤ 4), 12 `DEADLINE`, 13 `NOTIFICATION` (sortie), 16–47
  étiquette du protocole ; le reste à 0. Le tampon court est une **page
  de messages par fil**, déclarée à `thread_create` et lue ou écrite par
  le noyau dans la projection physique : 0–255 données, 256–271 poignées
  `[u32; 4]`, 272–279 masques de droits `[u16; 4]`, 280–287 échéance de
  `reply_receive`, 288–4095 à `rt`.

**Silences et contradictions tranchés par les plans (4.3).**

| # | Silence ou contradiction | Décision | Coût si c'est faux |
|---|---|---|---|
| 7 | 4.2 : réveil par la notification liée signalé par une « étiquette réservée », alors que les étiquettes sont des `u64` libres (N12) | bit `NOTIFICATION` dans `info` ; toutes les étiquettes restent libres | aucun |
| 13 | « un tampon court » sans dire où | une page de messages par fil, déclarée à `thread_create`, lue et écrite par le noyau dans la projection physique | une page par fil |
| 14 | « quelques mots dans les registres » | quatre mots | un protocole qui en voudrait plus passe par le tampon |
| 15 | Étape 4 : `join` par « une `Notification` de fin de fil » ; aucun appel ne la donne | `ThreadSpec.end_notification`, signalée quand le fil ne touche plus sa pile | aucun |
| 23 | 6.3 : `PeerClosed` quand plus aucun détenteur de `RECEIVE` ; 6.3 : `init` garde l'`Endpoint` de chaque service ; N6 : appel reçu puis orphelin | les trois tiennent ensemble : pendant une relance, `init` tient `RECEIVE`, les appels attendent ; `PeerClosed` pour un appel déjà reçu ; quand `init` abandonne un service, il ferme sa poignée et la file reçoit `PeerClosed` | aucun |
| 34 | `interrupt_ack` pour une interruption MSI (sur front) : sens non dit | protocole « armé / en attente » : au plus un signal entre deux acquittements, aucune perte | aucun |

### 4.4 Appels système

Quarante (quarante-deux avec les deux de développement), par
l'instruction `syscall` ; la table complète, figée par les plans des
jalons 1.4 à 1.8, suit la liste par familles. Les numéros N renvoient au
[README des spécifications](README.md), section 7 :

- poignées : `handle_close`, `handle_duplicate` (avec réduction de droits et
  étiquette de 64 bits, N12), `handle_info` (N7), `object_destroy`
- mémoire : `memory_create`, `memory_derive` (avec mode de cache, N1),
  `memory_map` (aussi dans un processus pas encore démarré, N8),
  `memory_unmap`, `memory_protect`, `memory_physical` (adresse physique
  d'une page de l'arène DMA, droit `DMA`, N2)
- processus et fils : `process_create` (avec quota et priorité, N16),
  `process_grant` (N8), `process_set_budget` (N13), `process_set_cpus`
  (N14), `process_start`, `process_exit`, `process_kill` (qui tue aussi
  les descendants vivants, N8), `process_status`
  (comptes, N11), `thread_create` (avec base `FS`, N17), `thread_set_tls`
  (N17), `thread_exit`, `thread_yield`
- messages : `endpoint_create`, `endpoint_revoke` (N15), `call`, `receive`,
  `reply`, `reply_receive` (échéances, N4)
- notifications : `notification_create`, `notification_bind`, `notify`,
  `wait` (échéance, N4)
- attente par adresse : `futex_wait`, `futex_wake` (N18)
- matériel : `interrupt_create`, `interrupt_bind`, `interrupt_ack`,
  `interrupt_msi_message` (N3)
- divers : `clock_now` (`Monotonic` ou `Utc`, N5), `system_stats` (sur une
  capacité donnée à `init`, N11), `debug_write` (sortie série, uniquement
  en build de développement), `interrupt_trigger` (développement)

Il n'y a pas d'appel « ouvrir un fichier » ni « ouvrir une socket » : ce sont
des messages envoyés à des services.

**Convention.** Numéro dans `rax` ; arguments dans `rdi`, `rsi`, `rdx`,
`r10`, `r8`, `r9` (`rcx` et `r11` sont écrasés par l'instruction) ; au
retour, `rax` = code d'erreur (0 = succès) et les résultats dans `rdi`,
`rsi`, `rdx`, `r10`, `r8`, `r9`. Un numéro inconnu rend `UnknownSyscall`.
Les numéros sont groupés par dizaine et ne changent plus : un appel retiré
laisse son numéro vide.

| N° | Appel | Entrées | Sorties | Droits exigés | Jalon |
|---|---|---|---|---|---|
| 1 | `handle_close` | h | — | — (une poignée vide de son objet rend `InvalidHandle`) | 1.4 |
| 2 | `handle_duplicate` | h, droits, étiquette, drapeaux (bit 0 `SET_TAG`) | `rdi` nouvelle poignée | `DUPLICATE` ; `SET_TAG` : `Endpoint` avec `RECEIVE` ou `MANAGE` | 1.4 |
| 3 | `handle_info` | h, preuve (0 = aucune) | `rdi` type (bits 0–7), droits (8–23), drapeaux (24–31 : bit 24 « étiquette cachée ») ; `rsi` taille en octets (`Memory`) ; `rdx` étiquette | — ; étiquette si la preuve porte `RECEIVE`/`MANAGE` sur la même `Endpoint` | 1.4 |
| 4 | `object_destroy` | h | — | `MANAGE` | 1.4 |
| 10 | `memory_create` | pages, drapeaux (0), compte (`Process`, 0 = soi) | `rdi` h | `MANAGE` sur le compte désigné | 1.4 |
| 11 | `memory_derive` | h, décalage (pages), pages, droits, cache (0 `UC`/défaut, 1 `WC`) | `rdi` h | `DUPLICATE` ; `WC` sur `Device` seulement | 1.4 |
| 12 | `memory_map` | proc, mem, adresse, décalage (pages), pages (≤ `MAX_MAP_PAGES` = 512 en 1.4 ; en 1.5, longueur libre pour une mémoire anonyme ou une fenêtre, dont aucune entrée n'est écrite : pages prises à la faute ; depuis 0.35.0, ≤ `MAX_LAZY_MAP_PAGES` = 512 × 512 (1 Gio) pour celles-ci, leurs tables de pages réservées à la projection (`QuotaExceeded` sinon, rien gardé), si bien qu'une faute ne prend plus que la trame ; ≤ 512 pour les autres genres, présents dès le retour), accès (R 1, W 2, X 4) | — | `MAP` sur les deux, et `MANAGE` sur proc s'il n'est pas l'appelant ; accès ⊆ `READ`/`WRITE`/`EXECUTE` de mem | 1.4 (X : 1.5) |
| 13 | `memory_unmap` | proc, adresse, pages (≤ 512 en 1.4 ; en 1.5, longueur libre, travail borné à 512 entrées, pages traitées rendues) | — | `MAP` sur proc ; `MANAGE` si proc n'est pas l'appelant et qu'une projection est coupée (0.4.71) | 1.4 |
| 14 | `memory_protect` | proc, adresse, pages (≤ 512 en 1.4 ; en 1.5, comme `memory_unmap`), accès | — | `MAP` sur proc ; `MANAGE` si proc n'est pas l'appelant et qu'une projection est coupée (0.4.71) ; ≤ droits de la projection | 1.4 (X : 1.5) |
| 15 | `memory_physical` | h | `rdi` adresse physique | `DMA` | 1.4 |
| 20 | `process_create` | quota (pages), bande avec option `PROCESS_SUPERVISOR` (bit 8, démontage du sous-arbre à toute fin), notification de fin (0 = aucune), bits | `rdi` h | bande ≥ celle de l'appelant ; `SEND` sur la notification | 1.4 (notification : 1.5) |
| 21 | `process_grant` | proc, h, droits | `rdi` indice chez l'enfant | `MANAGE` sur proc (`Created`) ; `DUPLICATE` sur h ; h ne désigne pas un autre processus `Created` (`BadState`, 0.4.69) | 1.5 |
| 22 | `process_start` | proc | — | `MANAGE` | 1.5 |
| 23 | `process_exit` | code | (ne revient pas) | — | 1.5 |
| 24 | `process_kill` | proc | — | `MANAGE` | 1.5 |
| 25 | `process_status` | proc | `rdi` état (0–7), cause (8–15), vecteur (16–23), octet bas du code d'erreur de l'exception (24–31, depuis 0.4.52) ; `rsi` code ou adresse de faute ; `rdx` pages débitées ; `r10` limite ; `r8` ns de processeur ; `r9` mises en attente pour budget | `READ` | 1.4 (pages) / 1.5 |
| 26 | `process_set_budget` | proc, temps (ns), période (ns) | — | `MANAGE` (`Created`) ; appelant dans le groupe racine | 1.5 |
| 27 | `process_set_cpus` | proc, masque | — | `MANAGE` (`Created`) ; masque ⊆ celui de l'appelant | 1.8 |
| 28 | `thread_create` | proc, pointeur vers `ThreadSpec` | `rdi` h du fil | `MAP` si proc est l'appelant, `MANAGE` sinon | 1.5 |
| 29 | `thread_set_tls` | base | — | — | 1.5 |
| 30 | `thread_exit` | — | (ne revient pas) | — | 1.5 |
| 31 | `thread_yield` | — | — | — | 1.5 |
| 32 | `thread_set_fault_handler` | entrée, pile (0, 0 : retiré) | — | fil courant ; adresses utilisateur, pile ≥ 16 ; pris une fois (0.12.0) | 4.4 |
| 40 | `endpoint_create` | — | `rdi` h | — | 1.4 |
| 41 | `endpoint_revoke` | ep, masque, valeur | `rdi` nombre fermé ; `rsi` = 1 : à reprendre (64 cases par appel) | `MANAGE` ; ou `RECEIVE` si masque et valeur portent `SERVER_TAG` (0.14.0) | 1.6 |
| 42 | `call` | ep, info, mr0, mr1, mr2, mr3 | `rsi` info ; `rdx`, `r10`, `r8`, `r9` mr0–mr3 | `SEND` | 1.6 |
| 43 | `receive` | ep, échéance (ns) | `rdi` étiquette ; `rsi` info ; `rdx`…`r9` mr0–mr3 | `RECEIVE` | 1.6 |
| 44 | `reply` | info, mr0, mr1, mr2, mr3 | — | appel en attente de réponse sur ce fil | 1.6 |
| 45 | `reply_receive` | ep, info, mr0, mr1, mr2, mr3 (échéance dans le tampon si `info.DEADLINE`) | comme `receive` | `RECEIVE` | 1.6 |
| 50 | `notification_create` | — | `rdi` h | — | 1.5 |
| 51 | `notification_bind` | notif, ep | — | `RECEIVE` sur les deux | 1.6 |
| 52 | `notify` | notif, bits (bit 63 `NOTIFY_ORPHANED` refusé depuis 0.35.0) | — | `SEND` | 1.5 |
| 53 | `wait` | notif, échéance (ns) | `rdi` bits (pour une orpheline, aussitôt, avec `NOTIFY_ORPHANED`, 0.35.0) | `RECEIVE` | 1.5 |
| 55 | `futex_wait` | adresse, valeur (`u32`), échéance (ns) | — | — | 1.5 |
| 56 | `futex_wake` | adresse, n | `rdi` réveillés | — | 1.5 |
| 60 | `interrupt_create` | racine, cœur | `rdi` h | `MANAGE` sur la racine | 1.4 (cœur ≠ 0 : 1.8) |
| 61 | `interrupt_bind` | irq, notif, bits | — | `RECEIVE` sur irq, `SEND` sur notif | 1.6 |
| 62 | `interrupt_ack` | irq | — | `RECEIVE` | 1.6 |
| 63 | `interrupt_msi_message` | irq | `rdi` adresse ; `rsi` donnée | `MANAGE` | 1.4 |
| 64 | `interrupt_create_line` | racine, ligne ISA | `rdi` h | `MANAGE` sur la racine | 1.9 |
| 65 | `ioports_derive` | racine, premier port, nombre | `rdi` h | `MANAGE` sur la racine des ports | 1.9 |
| 66 | `ioports_read` | h, port absolu | `rdi` octet | `READ` | 1.9 |
| 67 | `ioports_write` | h, port absolu, octet | — | `WRITE` | 1.9 |
| 70 | `clock_now` | genre (0 `Monotonic`, 1 `Utc`) | `rdi` ns | — | 1.5 |
| 71 | `system_stats` | racine des interruptions, cœur | `rdi` trames libres ; `rsi` trames totales ; `rdx` ns de repos du cœur ; `r10` cœurs en service | `READ` sur la racine | 1.5 |
| 72 | `debug_write` | pointeur, longueur (≤ 4 096) | — | fonctionnalité `debug-syscalls` | 1.5 |
| 73 | `interrupt_trigger` | irq, quand (0 aussitôt, 1 au prochain repos du cœur) | — | `MANAGE` ; fonctionnalité `debug-syscalls` | 1.6 |

**Horloge sans appel (A24, 0.15.0).** `clock_now(0)` coûte un appel :
0,18 µs sous KVM sans KPTI, près de 8 µs sous émulation avec KPTI sans
PCID (mesures de Pyrite). Le noyau publie donc l'horloge dans une page,
à la manière du vDSO :

- **Emplacement.** `CLOCK_PAGE` = `USER_END`, la dernière page sous le
  trou canonique. Elle est hors de ce qu'un processus projette :
  `memory_map`, `memory_protect` et `memory_unmap` ne l'atteignent pas.
  Elle se projette à la première lecture (`user_fault`), en lecture
  seule et jamais exécutable. La raison qui tenait cette page hors des
  projections (un `sysret` vers l'adresse non canonique suivante) ne
  vaut que pour du code qui s'y exécute.
- **Ce qui est payé.** Aucun enregistrement : seules les tables qui y
  mènent sont débitées au processus, et elles reviennent avec les
  autres à son démontage. La trame est gardée par le noyau à vie.
- **Contenu.** Une séquence (paire quand la page est stable), des
  drapeaux, le TSC à l'entrée du noyau, et les trois mots de la
  conversion `TscScale` (dans `basalte-abi` depuis 0.15.0).
  `basalte_abi::clock_read` en tire exactement `clock_now(0)` au même
  TSC ; `basalte_sys::clock_monotonic` l'emploie. La page est écrite une
  fois, avant le premier processus ; la séquence est la règle pour un
  futur réétalonnage.
- **Repli.** `CLOCK_TSC` dit que la page donne l'horloge. Sans lui, ou
  si la séquence reste impaire après `CLOCK_TRIES` lectures, la lecture
  passe par `clock_now(0)`. Le repli ne dépend **pas** de l'invariance
  du TSC : `clock_now` lit le même TSC, se replier n'améliorerait rien,
  et l'émulation (TCG), là où l'appel coûte le plus, n'annonce jamais un
  TSC invariant. `CLOCK_INVARIANT` est publié comme renseignement
  (`CPUID` 0x8000_0007, `EDX` bit 8).
- **Sécurité.** Aucune donnée propre à un processus : la même trame est
  projetée partout, avec une origine et une échelle que `clock_now` et
  `rdtsc` donnent déjà. `CR4.TSD` reste nul (`basalte_cpufeat::cr4` le
  construit de rien et l'interdit) : `rdtsc` était déjà permis en
  anneau 3, la page n'ouvre aucun compteur plus précis. Le poser
  rendrait la page inutile sans rien fermer que `clock_now` n'ouvre.
- **Entre cœurs.** Depuis 0.16.0, tous les cœurs démarrés servent les
  fils. L'accord entre cœurs repose sur la synchronisation des TSC que le
  noyau mesure en démarrant les autres (`smp: … tsc skew < …`, panique
  au-delà de 100 µs), comme `clock_now` : une seule origine publiée, pas
  de décalage par cœur. Éprouvé par la sonde `smp:` (10 000 passages de
  main entre deux fils, chacun sur son cœur quand il y en a deux : jamais
  une lecture en deçà de la précédente).
- **Exigence.** Un noyau 0.15.0 ou plus : avant, l'adresse n'est pas
  projetée et la lire est une faute.

Scénario `clock-page`.

**Image partagée en lecture seule (A1 de Pyrite, 0.17.0).** Lancer
`rustc` sous Silex relisait puis copiait son exécutable (82,7 Mo : 17 s
sous KVM, 43 % de la compilation, mesure de Pyrite 0.11.2). Un fichier
déjà en mémoire doit se projeter chez qui le lit, en lecture seule (et
exécutable pour du code), partagé entre processus, sans copie. Le noyau
avait déjà tout le mécanisme ; la décision est l'interface la plus petite,
**aucun appel neuf** :

- **Ce qui est partagé.** Une `ReadOnlyRam` : l'image de démarrage, que
  le chargeur pose et que le noyau vérifie sans alias inscriptible dans la
  projection physique (`boot image: writable alias`), scellée de
  naissance. `memory_derive` en tire une fenêtre du même genre (une plage
  de pages, un fichier de l'image) ; `memory_map` la projette chez
  l'appelant ou chez un enfant `Created`, pages présentes dès le retour,
  512 par appel. Chaque processus voit les mêmes trames ; ne lui sont
  débitées que ses tables (34 pages pour 64 Mio).
- **Droits.** L'image d'`init` porte `READ`, `MAP`, `EXECUTE`,
  `DUPLICATE` et `TRANSFER`, jamais `WRITE`. Un service la reçoit avec
  `READ`, `MAP` et `EXECUTE` ; `boot-image+give` au manifeste y ajoute
  `DUPLICATE` (dériver une fenêtre, la donner à un enfant) et `TRANSFER`
  (la donner par message, à un lanceur qui n'est pas son enfant).
  `EXECUTE` n'ouvre rien : qui lit l'image pouvait déjà en copier le code
  dans une mémoire à lui et la projeter exécutable.
- **Jamais inscriptible.** Trois verrous indépendants : aucun droit
  d'écriture ne se déduit (dérivation et duplication ne font que
  réduire) ; une `ReadOnlyRam` est refusée en écriture par son genre,
  quels que soient les droits (`memory_map`, `memory_protect`) ; son alias
  dans la projection physique est en lecture seule. Le noyau ne fait
  aucune copie sur écriture : une page partagée ne devient jamais privée
  ni inscriptible ; un programme qui veut écrire copie lui-même.
- **Le chargeur.** `basalte_sys::spawn::Loader::spawn_from(cmd, mounts,
  Shared { memory, first_page })` projette chez l'enfant chaque segment
  que `basalte_elf::pie::Pie::projectable` désigne — non inscriptible
  (aucune relocation ne l'atteint : `Pie::parse` les refuse ailleurs), au
  début d'une page du fichier, tout entier dans le fichier — en lecture
  (et exécution pour le texte), depuis la page `first_page` de `memory`
  où commence le fichier. Les segments inscriptibles sont copiés et
  relogés comme avant. Une erreur du chargeur qui demanderait l'écriture
  est refusée par le noyau (`shared segment map`).
- **TLB.** Projeter n'élargit aucun droit : rien à invalider. Le retrait
  d'une projection (mort d'un enfant fautif sur un cœur pendant qu'un
  autre lit la même trame) passe par l'abattage de 0.16.0 ; les trames
  d'une `ReadOnlyRam` ne sont jamais rendues à l'allocateur.
- **Entrées de données (A25).** `cargo xtask image … --data <nom>=<fichier>`
  (`basalte_image::boot_image_with_data`) range un fichier tel quel après
  les programmes, au début d'une page, sans le vérifier comme exécutable ;
  `init` ne le lance jamais (une `source` qui le nomme est refusée). Un
  service le projette par une fenêtre de l'image.
- **Mesures** (scénario `shared-image`, 64 Mio, un et quatre cœurs) :
  copier dans une mémoire à soi 24 ms sous KVM et 190 à 260 ms sous
  émulation ; projeter et toucher chaque page 2,4 ms sous KVM et 4 à 5 ms
  sous émulation. Un enfant dont le texte est projeté coûte ses pages de
  texte en moins.
- **Hors du noyau.** Un fichier d'un volume Ardoise porté par l'image ne
  se projette que si ses octets commencent au début d'une page de
  l'image et s'y suivent ; sinon il se copie. Un fichier lu d'un disque
  se partage par une `Memory` anonyme remplie puis scellée par sa
  première projection exécutable (mécanisme du jalon 1.5) ; un sceau
  explicite pour des données non exécutables n'est pas ajouté tant
  qu'aucun service ne le demande.

Scénarios `shared-image` et `shared-image-smp4`.

**Échéances** : nanosecondes absolues de `clock_now(Monotonic)` ;
0 = ne pas attendre (`WouldBlock`), `u64::MAX` = pas d'échéance ; servies
au premier battement qui les atteint (jamais en avance ; au plus 10 ms de
retard tant que 64 fils au plus échoient au même battement, les suivants
au battement suivant, `WAKE_STEP`). Fait en 0.5.0 : tous les appels de
la table marqués 1.4 et 1.5 sont servis par `syscall` ; ceux des jalons
1.6 et 1.8 rendent `NotSupported` (`interrupt_trigger` : `UnknownSyscall`
sans `debug-syscalls`). Table servie, erreurs et bornes de travail par
appel : manuel, référence, « Appels système ».

**Erreurs** (`basalte_abi::Error`, `#[repr(u64)]`) :

| Code | Nom | Sens |
|---|---|---|
| 0 | `Ok` | succès |
| 1 | `InvalidHandle` | indice nul ou hors table, génération périmée, case vide (fermée, détruite, révoquée) |
| 2 | `WrongType` | la poignée ne désigne pas le type attendu |
| 3 | `AccessDenied` | droit manquant, droit demandé au-delà de ceux de la source, bande ou masque trop larges, plage exclue de la racine des périphériques |
| 4 | `InvalidArgument` | valeur hors bornes, bit réservé non nul, adresse non alignée ou non canonique |
| 5 | `BadAddress` | pointeur utilisateur hors de l'espace utilisateur ou non projeté |
| 6 | `QuotaExceeded` | le compte n'a plus de pages |
| 7 | `OutOfMemory` | le noyau manque de trames malgré le quota (ne devrait pas arriver : invariant global du jalon 1.4) |
| 8 | `TimedOut` | échéance atteinte |
| 9 | `PeerClosed` | l'appel ne recevra jamais de réponse ; depuis 0.10.2, aussi : la `Memory` vient d'un processus mourant ou mort (prêteur fini) |
| 10 | `WouldBlock` | échéance 0 et rien à rendre ; `futex_wait` dont le mot a changé |
| 11 | `BadState` | processus déjà démarré, `reply` sans appel, `wait` sur une notification liée, fil sans tampon de messages |
| 12 | `TableFull` | 32 767 poignées atteintes |
| 13 | `NotSupported` | possibilité absente de ce jalon ou de cette machine |
| 14 | `Busy` | déjà lié, chevauchement de projections, scellement refusé par une projection inscriptible |
| 15 | `Exhausted` | plus de vecteur d'interruption libre |
| 16 | `UnknownSyscall` | numéro inconnu |

**`ThreadSpec`** (jalon 1.5, 64 octets, `#[repr(C)]`, huit mots de 64
bits petit-boutistes, tels que livrés en 0.5.0) : `version` (1), `entry`,
`stack` (aligné sur 16), `fs_base`, `arg` (→ `rdi`), `handles` (bits
0–31 : poignée de la `Memory` du tampon de messages, bits 32–63 :
poignée de la notification de fin ; 0 = aucune), `message_page`,
`end_bits`. Écart à la disposition d'abord prévue (champs de 32 bits,
`flags` et `reserved`) : le code a retenu des mots entiers, sans champ
réservé ; la version 1 désigne cette disposition.

**Codes de sortie réservés** : 0 succès, 1 échec, `PANIC` 0xFFFF_FF01,
`OUT_OF_MEMORY` 0xFFFF_FF02, `KILLED` 0xFFFF_FF03, `FAULT` 0xFFFF_FF04.

**Silences et contradictions tranchés par les plans (4.4).**

| # | Silence ou contradiction | Décision | Coût si c'est faux |
|---|---|---|---|
| 21 | `debug_write` « uniquement en build de développement » ; 6.1 attend des lignes de `ping` et `pong` | les scénarios sont construits avec `debug-syscalls` ; l'archive `dist` ne l'a pas. Depuis 0.7.0 le même `init` y lance `status`, qui vérifie l'horloge et les notifications, dessine une ligne puis attend : le noyau finit sur `kernel: idle, every thread waiting without deadline` (scénario `dist-boot`) | jusqu'au service `log` (étapes 2-3), une version livrée de l'étape 1 est muette |

### 4.5 Espace utilisateur

- **`init`** reçoit du noyau toutes les capacités de départ (mémoire des
  périphériques, arène DMA, tables ACPI, interruptions, image disque de
  démarrage). Il lit un
  **manifeste** qui déclare, pour chaque service, son binaire et la liste
  exacte de capacités qu'il reçoit. Le manifeste est compilé avec les
  programmes puis revalidé avant usage. `init` prépare tous les services
  et ferme chaque capacité de départ inutile à une relance avant de les
  démarrer dans l'ordre de `after`. Il surveille une notification de fin
  commune, un bit par service. La relance est bornée par une fenêtre
  glissante. Une sortie à 0 ou 3 est définitive. À chaque abandon,
  y compris si un service ne démarre pas, `init` ferme son point de
  réception et recalcule ce qu'il garde. Dès la dernière relance
  impossible, il retire aussi la projection de l'image de démarrage.
- **Binaires** : ELF 64 bits, statiques, à position indépendante. Pas
  d'édition de liens dynamique, à une exception près : le chargeur
  `rt::dl`, réservé aux macros procédurales du compilateur (étape 5).
  Variables locales aux fils (0.11.0, exigence A3 de Pyrite) : un
  `PT_TLS` au plus (alignement puissance de deux d'au plus 4 Kio,
  `p_memsz ≥ p_filesz`, au plus 1 Mio, `.tdata` dans les octets d'un
  segment chargé, aucune relocation à cheval sur elle ; sinon
  `ElfError::ThreadLocal`). `init` prépare le bloc du fil initial d'un
  service, variante II d'x86-64 : `.tdata` relogée puis `.tbss` à zéro
  sous le pointeur de fil, aligné sur l'alignement du segment (16 au
  moins), avec `tp − décalage ≡ p_vaddr` modulo cet alignement (règle de
  musl) ; au pointeur, un bloc de contrôle de 32 octets : `fs:0` le
  pointeur lui-même, `fs:8` l'adresse de `.eh_frame_hdr`
  (`PT_GNU_EH_FRAME`, 0 sans lui), `fs:16` sa taille, `fs:24` zéro
  (réservé). Le bloc est une `Memory` au compte du service, projetée en
  lecture et écriture une page de garde après l'image ; `FS` vaut le
  pointeur au premier fil (`ThreadSpec.fs_base`). Sans `PT_TLS`, rien ne
  change. Le noyau, qui charge `init`, refuse toujours un `init` à
  `PT_TLS`. Les fils suivants reçoivent leur bloc de leur bibliothèque
  d'exécution (`thread_set_tls`), qui relit le modèle dans ses en-têtes de
  programme.
- **Interfaces entre services** : décrites en Rust (un trait par interface) ;
  une macro génère le client et le squelette serveur. Format des messages à
  disposition fixe, sans allocation.
- **Bibliothèque d'exécution** (`rt`) : point d'entrée, enveloppes des appels
  système, allocateur, fils (`rt::thread`, piles à page de garde),
  primitives de synchronisation sur l'attente par adresse, réserve de fils
  par cœur avec vol de travail, boucles d'événements, espace de noms du
  processus. **Pas d'`async` dans `rt` ni dans les services** : le
  parallélisme vient des fils, les enchaînements longs s'écrivent en
  machines à états. Une application peut employer son propre exécuteur
  `async` au-dessus de `std`.
  Crates de l'exécution sous `std` (0.11.0, exigence A8 de Pyrite) :
  `basalte-abi`, `basalte-arch`, `basalte-heap`, `basalte-manifest` et
  `basalte-sys` ont la fonctionnalité `rustc-dep-of-std` (dépendance
  facultative `core` = `rustc-std-workspace-core`, que la construction de
  `std` remplace par le `core` de ses sources ; aucune dépendance tierce
  compilée). Sous elle, `basalte-sys` ne définit ni `_start` ni
  `#[panic_handler]` : `std` a les siens. `cargo xtask std-dep` (étape
  `std-dep` de la porte) le vérifie en construisant ces crates comme le
  fait `std`.
  Lancer un programme depuis un processus (0.12.0, pour
  `std::process::Command`) : le noyau offrait déjà tout à n'importe quel
  processus (`process_create` sur son propre quota, `memory_create` vers
  le compte de l'enfant, `memory_map` chez lui, `thread_create`,
  `process_grant` de ses seules poignées, `process_start`) ; ce qui
  manquait était un chargeur réutilisable. `basalte_sys::spawn`
  (fonctionnalité `spawn`) est celui d'`init`, rendu commun : image
  placée au hasard, segments, bloc des variables locales, relro, pile,
  tampon de messages, bloc de départ, **bloc de lancement** (arguments,
  environnement, dossier courant, poignées nommées ;
  `basalte-manifest::launch`, bornes et validation de tout ce qui est
  lu), fil initial, démarrage. L'enfant ne reçoit que les poignées que le
  lanceur nomme, aux droits qu'il choisit ; son quota est pris sur celui
  du lanceur et lui revient à sa fin. Son **identifiant**, lui, vient du
  noyau (`process_status`, page `PROCESS_STATUS_ID` : croissant, jamais
  nul ni réutilisé), qu'il lit par sa poignée sur lui-même : un lanceur
  ne peut pas le forger. Une variable d'environnement ne porte aucune
  autorité.
  **Tuyaux** : aucun objet de plus. Un tuyau est un anneau d'octets dans
  une `Memory` partagée (payée par l'écrivain) et une `Notification` par
  sens d'attente (« données » signalée par l'écrivain, « place » par le
  lecteur), données à l'enfant comme poignées nommées (`stdin`,
  `stdout`, `stderr`). Fin de fichier : l'écrivain qui ferme pose un
  drapeau dans l'en-tête de l'anneau et signale ; s'il meurt sans fermer,
  le parent qui lit la sortie d'un enfant prend pour notification de fin
  de l'enfant (`process_create`) la notification « données » du tuyau,
  avec un autre bit : il apprend la fin dans la même attente. Un enfant
  qui lit l'entrée d'un parent mort voit `PeerClosed` à son prochain
  usage neuf de la mémoire de l'anneau (règle du prêteur, 0.10.2), ou
  meurt avec lui si le parent est superviseur.
  **Faute vue par le processus (A19)** : `thread_set_fault_handler(entrée,
  pile)` (appel 32) fait reprendre une fois le fil fautif à `entrée` sur
  sa pile de secours, la faute en arguments (adresse, instruction,
  vecteur, code d'erreur), au lieu de tuer le processus ; une faute dans
  le relais le tue comme avant. `std` y reconnaît la page de garde d'une
  pile et écrit « has overflowed its stack ». Le parent, lui, lit la
  faute par `process_status` (cause `FAULT`, vecteur ; page
  `PROCESS_STATUS_FAULT` : adresse et instruction). Le nombre de cœurs qui
  servent des fils se lit sans capacité (`system_info`, page `SYSTEM_INFO_CPUS`,
  A18).
  **Capacités transmissibles (A22, 0.13.0).** `process_grant` exige
  `DUPLICATE` sur la poignée donnée. `init` ne le donne **jamais par
  défaut** : un service qui tient son journal ou un accès à un autre
  service sans ce droit ne peut pas les passer à ses enfants. Le
  manifeste le dit capacité par capacité, `log+give` ou
  `endpoint:<service>+give` (octet de drapeaux de la capacité dans la
  forme binaire, bit 0) ; `init` ajoute alors `DUPLICATE`, et rien
  d'autre (pas `TRANSFER` : la poignée ne part pas dans un message). Seuls
  ces deux genres l'acceptent, et depuis 0.17.0 l'image de démarrage
  (`boot-image+give`, avec `DUPLICATE` et `TRANSFER` : image partagée,
  4.4) : une capacité matérielle (ports, ligne,
  racines, arène, tampon d'écran), une copie de tables ou l'arrêt de la
  machine reste au service qui la reçoit, et `+give` sur eux est une
  erreur du manifeste. Ce qu'un enfant reçoit porte ce que le service
  porte : un journal transmis écrit sous le nom du service et partage son
  débit ; un `endpoint:` transmis garde l'étiquette du service, l'enfant
  parle au serveur en son nom. C'est une délégation voulue par
  l'administrateur ; un serveur qui doit distinguer les enfants les
  enregistre lui-même.
  **Espace de noms (A4, 0.13.0).** Le noyau ne connaît aucun chemin. Ce
  qui revient à Basalte est la **forme** dans le bloc de lancement : un
  bloc de version 2 porte, après les poignées nommées, un drapeau
  « héritable » et des entrées (préfixe, poignée), préfixes absolus
  normalisés (ni composant vide, ni `.`, ni `..`), 32 au plus, validées à
  la lecture comme le reste (`basalte-manifest::launch::Namespace`,
  `Launch::namespace`, `Launch::inherits`, `basalte_sys::spawn::Loader::
  spawn_in` avec des `Mount`). Un bloc sans espace de noms reste en
  version 1, identique à l'octet : les lecteurs de 0.12.0 le lisent. Le
  reste n'est pas du ressort du noyau : ce qu'ouvre une poignée d'entrée
  (un `SEND` vers le service de fichiers, borné au sous-arbre, qui ne
  laisse pas remonter au-dessus de son préfixe) est le protocole
  d'**Ardoise** ; la résolution d'un chemin (préfixe le plus long) et la
  règle d'héritage de `Command` (« par défaut, tout l'espace de noms du
  parent si héritable, jamais plus ») sont de **Pyrite**. Le drapeau
  n'est qu'une convention entre lanceur et enfant : la règle de sécurité
  reste la capacité — sans `DUPLICATE` sur ses poignées d'entrée,
  l'enfant ne peut rien redonner, drapeau ou non.
  **Point de réception étiquetable (0.14.0, `receive+tag`, proposé par
  Ardoise).** Un service qui fait des poignées bornées (Ardoise : un
  sous-arbre par poignée) doit les étiqueter sur son point de réception :
  `handle_duplicate(…, DUPLICATE_SET_TAG)` exige `DUPLICATE`, et des
  droits produits inclus dans ceux de la source. `init` ne donnait que
  `RECEIVE` : Ardoise 0.16.0 servait donc sur un second point de
  réception à lui, derrière un relais (un aller-retour de plus par
  demande). Le manifeste peut désormais écrire `receive+tag` (drapeau
  bit 1 de la capacité, `receive` seulement, jamais par défaut) : `init`
  donne alors, sur le **propre** point de réception du service, `RECEIVE`
  et `SEND`, `DUPLICATE`, `TRANSFER` (étiqueter, copier, passer dans un
  message), **jamais `MANAGE`** — qui permettrait de détruire le point de
  réception (poignée d'`init` comprise, plus de relance) et de couper les
  clients qu'`init` a donnés. Pour révoquer ses dérivées sans `MANAGE`,
  `endpoint_revoke` admet un détenteur de `RECEIVE` quand le filtre est
  confiné à l'**espace des étiquettes du serveur** : le bit 63
  (`SERVER_TAG`) dans le masque et dans la valeur. `init` n'étiquette
  jamais dans cet espace (indice du client, inférieur à 63, ou masque de
  classes sur 32 bits) : ses clients échappent à toute révocation du
  serveur. Un service sans `+tag` qui tient `RECEIVE` peut appeler la même
  révocation, sans effet : personne d'autre que lui (ni `init`) ne pose
  d'étiquette dans cet espace sur son point de réception.
  **Débit d'un journal accordé par le manifeste (A23, 0.14.0).** Le
  débit d'un journal de service (2 Kio/s, rafale de 4 Kio) protège le
  noyau d'un service qui déraille : chaque ligne passe par la ligne série
  et l'écran, sous le verrou du noyau. Il est trop bas pour un exécuteur
  d'essais, dont toute la sortie est le résultat. Deux formes étaient
  possibles : un débit accordé, ou un canal de sortie réservé aux essais.
  Le débit accordé est retenu : aucun nouveau genre de capacité ni chemin
  de sortie, la même borne de travail par ligne, et le choix reste à
  l'administrateur, au manifeste (`log:rate=<n>K`). `log_create` prend le
  débit (0 : le défaut, que gardent tous les appelants existants), refusé
  au-dessus de `LOG_RATE_MAX` = 8 Kio/s : sous ce qu'écrit la ligne série
  à 115 200 bauds (environ 11 Kio/s), le noyau ne prend donc jamais de
  retard, quel que soit le manifeste. La rafale vaut deux secondes de
  débit (4 Kio au défaut, inchangée). Rien n'est réservé au rôle `check` :
  un débit plus haut ne donne aucune autorité, seulement plus de lignes.
  **Mort du client d'un client (constat d'Ardoise).** Aucun signal du
  noyau ne dit à un serveur que la dernière copie d'une poignée qu'il a
  dérivée est fermée (enfant mort, poignée lâchée). `PeerClosed` va dans
  l'autre sens : aux appelants, quand plus personne ne tient `RECEIVE`. Ce
  qu'un serveur a aujourd'hui : un appel en cours d'un enfant mort est
  annulé (sa réponse rend `BadState`) ; le lanceur, qui apprend la fin de
  l'enfant par sa notification de fin (`process_create`), renonce
  lui-même à la dérivée (protocole d'Ardoise, `release`) ; à défaut, le
  serveur borne ses dérivées (Ardoise : 16 par origine, 64 vivantes) et
  les révoque à la fin de la session de l'origine. Ce qu'il faudrait pour
  le savoir du noyau : une veille par étiquette sur une `Endpoint`
  (`RECEIVE` exigé, espace `SERVER_TAG`), avec une notification et des
  bits, signalée quand le nombre de poignées vivantes portant cette
  étiquette tombe à zéro ; le compte tenu à chaque création et fermeture
  de poignée (temps constant), la table des veilles bornée et débitée au
  serveur. Pas fait en 0.14.0 : le contournement par le lanceur suffit à
  Ardoise et à Pyrite, et un compte par étiquette touche le chemin de
  chaque fermeture de poignée ; à faire si un service en a besoin sans
  lanceur coopérant.
  **`basalte-bootimg` sous `std` (A21, 0.13.0)** : fonctionnalité
  `rustc-dep-of-std`, construite par `cargo xtask std-dep`, pour que `std`
  trouve dans l'image de démarrage le programme à lancer.
- **Bibliothèque standard** (`std`, étape 4) : cible `x86_64-unknown-silex`,
  posée sur `rt` ; réseau en `Unsupported` jusqu'à l'étape 7.
- **Espace de noms par processus** : une table préfixe → capacité,
  préparée par le parent ; l'environnement ne porte aucune autorité ; pas
  de racine globale.
- **Services du système** (noms définis par les documents d'étape) :
  `init` (manifeste, supervision), `devmgr` (bus PCI, registre, lancement
  des pilotes, MSI-X), un pilote par processus, `fs` (service de fichiers,
  silexfs), `permd` (identité des applications, courtier d'autorisations,
  quotas), `locale` (langue, formats régionaux, fuseau, disposition du
  clavier), `fwd` (pare-feu), le compositeur et `session` (étape 6),
  `netsvc` (pile réseau) et `dnsd` (étape 7).

### 4.6 Sécurité

- Capacités partout, droits décroissants, aucune autorité ambiante.
- Pages jamais à la fois inscriptibles et exécutables ; NX, SMEP, SMAP
  activés ; pages de garde autour des piles ; placement aléatoire des
  espaces d'adressage.
- Le noyau valide chaque pointeur et chaque longueur venant de l'espace
  utilisateur dans un seul module dédié.
- **Applications : autorisations, quotas, pare-feu, bac à sable.**
  - *Rien n'est accordé à l'installation.* Une application démarre sans
    autorité. Son manifeste déclare ce qu'elle **peut** demander (fichiers,
    micro, caméra, réseau, notifications…) et pourquoi ; ce qui n'est pas
    déclaré ne peut pas être demandé. Une autorisation est le **don d'une
    capacité** par un courtier de confiance, `permd`, après l'accord
    explicite de l'utilisateur : cette fois, tant que l'application est
    ouverte, ou toujours ; refuser est toujours possible, et un refus
    répété est mémorisé jusqu'à ce que l'utilisateur change d'avis dans
    les Réglages (étape 3, 13.5). Retirer une
    autorisation détruit la capacité (`endpoint_revoke`, `object_destroy`).
  - *Identité infalsifiable.* L'identité d'une application installée est
    vérifiée par `permd` sur le dossier `system/apps/<id>/`, que seul
    l'installateur écrit ; une application non installée est désignée par
    l'empreinte SHA-256 de son binaire. Elle est portée par l'étiquette
    d'une poignée : l'application ne peut ni la lire ni la changer.
  - *Invite infalsifiable.* L'invite est dessinée par le système, jamais
    par l'application : sur la ligne système de la console à l'étape 3,
    par le compositeur à l'étape 6, dans une zone qu'aucune application ne
    peut couvrir ni imiter, avec le nom vérifié de l'application ; le texte
    vient du catalogue du système, ce que l'application fournit est cité
    entre guillemets et attribué. Les entrées vers l'invite ne passent pas
    par l'application. Rien n'y est choisi par défaut : le focus initial
    est sur « Refuser », `Entrée` n'accorde jamais rien, et les choix ne
    sont armés qu'après un délai et un geste fait après l'apparition de
    l'invite (étape 6, 9.2).
  - *Quotas par application*, fixés par le manifeste et ajustables par
    l'utilisateur : **mémoire** (quota de pages du noyau), **nombre de
    processeurs** (masque d'affinité, N14), **part de processeur** (budget,
    N13), **espace disque** (domaines de quota du service de fichiers,
    pour `config`, `cache` et `data`), **débit réseau** (porté par la
    capacité réseau et appliqué par la pile). Une réserve de fils se
    dimensionne sur le masque et la part reçus, jamais sur la machine.
  - *Réseau et pare-feu.* Un droit réseau est une capacité qui porte sa
    politique : sens (sortant, entrant), protocole, **ports**, portée
    (machine, réseau local, internet) et débit, par application ou par
    service ; le pare-feu `fwd` y ajoute la politique du système et tient
    le journal. Une règle est une autorité donnée ou non : il n'y a pas de
    filtre à contourner à côté. Sans capacité réseau, une application n'a
    pas de réseau.
  - *Bac à sable.* Chaque application reçoit exactement trois dossiers à
    elle, `config`, `cache` et `data` ; tout autre fichier lui est donné,
    un par un, par le **sélecteur de fichiers du système**, qui est hors de
    l'application. Il n'y a pas de `/home` visible. L'application
    Fichiers elle-même ne détient que les dossiers de l'utilisateur : elle
    ne lit pas les dossiers `config`, `cache` et `data` des autres
    applications ; leur gestion (tailles, vider le cache, exporter,
    réinitialiser) se fait dans Réglages › Applications, surface du
    système.
  - *Mémoire partagée.* Aucun fil ne partage de mémoire au travers d'une
    frontière de confiance autrement que par une `Memory` explicite avec
    un protocole défini ; ce qui y est lu est copié avant d'être validé.
- **Calendrier de ces protections.** Ce que 0.1.0 (jalon 1.1) applique
  réellement : W^X dans toutes les tables construites par le chargeur
  (refus d'un segment ou d'une page inscriptible et exécutable), NX
  (`EFER.NXE`) et `CR0.WP` actifs avant le saut dans le noyau, page de
  garde sous la pile du noyau (depuis 0.17.2, le cœur 0 quitte tôt la
  pile du chargeur pour la sienne, 256 Kio sous sa propre garde, et le
  `Kernel` est construit en place dans son emplacement statique : rien
  ne dépend de la taille des cadres d'un optimiseur), projection de la mémoire physique non
  exécutable, limitée à la mémoire vive et sans alias inscriptible du
  texte ni des constantes du noyau (vérifiée par le noyau à chaque
  démarrage), moitié basse retirée par le noyau à son entrée, GDT propre
  et IDT vide. Au jalon 1.3 (0.2.19) : GDT complète, TSS et IDT de 256
  portes chargés dès l'entrée du noyau, toute exception décrite au lieu
  d'une triple faute, piles de secours avec page de garde pour la double
  faute, la NMI et l'erreur machine. Rien d'autre : il n'y a encore ni espace utilisateur, ni
  capacités. Arrivent ensuite : les capacités et les droits décroissants
  au jalon 1.4 ; SMEP, SMAP, le placement aléatoire des espaces
  d'adressage des processus, les pages de garde des piles utilisateur et
  la validation des pointeurs venant de l'espace utilisateur au jalon 1.5
  (mode utilisateur, appels système, chargement des processus) ; ce même
  jalon devra aussi imposer deux règles posées au jalon 1.2 (6.3,
  « Mémoire du noyau ») : une projection exécutable seulement sur une
  trame qu'aucun alias ne rend inscriptible (projection physique
  comprise), et aucune copie vers l'espace utilisateur depuis un bloc du
  tas du noyau qui n'a pas été entièrement initialisé (le tas ne remet pas
  à zéro la mémoire qu'il réutilise) ; le
  placement aléatoire du noyau lui-même n'est pas prévu dans l'étape 1.
  Le jalon 1.5 ajoute aussi l'**isolation des tables du noyau** (contre
  Meltdown) et les **protections contre l'exécution spéculative**
  détaillées ci-dessous ; le jalon 1.8 les étend aux autres cœurs (frères
  SMT compris). Fait au jalon 1.5 (0.5.0) : SMEP, SMAP et UMIP
  (s'il existe) actifs, XSAVE exigé ; tout pointeur venu de l'espace
  utilisateur validé puis copié par le seul module `usercopy` (`stac`
  suivi de `lfence`) ; espace d'`init` placé au hasard (`rdrand`, sinon le
  TSC et la ligne `aslr: no rdrand, weak entropy`), pages de garde sous
  les piles ; projection exécutable seulement d'une mémoire scellée, dont
  les alias de la projection physique passent en lecture seule ;
  isolation des tables et protections spéculatives ci-dessous, éprouvées
  dans les deux modes par les scénarios `kpti-*`, `spec-ibrs`,
  `spec-ibrs-hw`, `nmi-user-*`, `smep`, `smap`, `exec-alias` et
  `seal-alias`.
- **Isolation des tables du noyau et exécution spéculative (jalon 1.5).**
  Sauf processeur immunisé contre Meltdown (`RDCL_NO`, ou AMD et Hygon
  d'après la liste blanche de Linux), chaque processus a une racine en
  paire de pages alignée sur 8 Kio : vue du noyau et vue utilisateur ;
  l'arbre commun de la vue utilisateur se limite à `.entry.text`, l'IDT,
  les paramètres d'entrée, la GDT et le TSS, la page d'entrée par cœur et
  les piles de secours ; `CR3` bascule par ses bits 11 et 12 ; PCID avec
  un cache de 8 cases par cœur ; la vue utilisateur est contrôlée au
  démarrage et à chaque `process_create`. Indices venus de l'espace
  utilisateur masqués après contrôle (Spectre v1) ; IBRS amélioré ou
  automatique, sinon IBRS classique à chaque entrée, IBPB à chaque
  changement d'espace utilisateur et remplissage du RSB (Spectre v2,
  Retbleed, SRSO, BHI) ; `verw` avant chaque retour en mode utilisateur si
  le processeur est concerné par MDS, TAA, les données périmées des E/S,
  RFDS ou TSA (verdict de `basalte-cpufeat`, depuis 0.4.57) ; état x87/SSE/AVX sauvé à chaque
  changement de fil. Le processeur doit offrir SMEP, SMAP et XSAVE, comme
  NX : sinon le noyau refuse de démarrer.
- **Expositions acceptées et nommées** (affichées sur la ligne `spec:` du
  jalon 1.5) : contournement de stockage (SSB) — `SSBD` par processus
  seulement avec le premier compilateur à la volée ; familles corrigées
  par le seul microcode (GDS et suivantes) — non couvertes sans microcode
  à jour ; canaux entre frères SMT — `STIBP` levé dès que des frères
  tournent ; canal de temps de `rdtsc`, permis aux processus ; sur un
  processeur sans `rdrand`, placement aléatoire d'`init` faible (TSC et
  ligne d'avertissement) ; ITS (Intel, `its exposed`), faute de
  trampolines produits par le compilateur. Tables isolées seulement (où
  Meltdown lit par définition ce que la vue utilisateur projette) : le
  bloc sous `GS` (`B_KERNEL_CR3`, adresse physique de la racine du noyau ;
  adresse du cadre du fil dans la projection physique ; sommet de la
  pile du noyau), les piles de secours (registres du noyau d'une NMI,
  double faute ou erreur machine prise à l'anneau 0), les bases de la GDT
  et du TSS ; Linux expose le même ensemble et Silex n'a pas de placement
  aléatoire du noyau : la fuite d'adresses physiques est acceptée
  (relecture du jalon 1.5, mineur 14).
- **Règles pour plus tard** (relecture du jalon 1.5, mineurs 12 et 13) :
  `#DB` et `#BP` n'ont pas de pile de secours, ce qui ne vaut que tant
  que l'anneau 3 ne peut pas programmer `DR7` ; toute interface de
  débogage future déplace d'abord `#DB` sur une pile de secours (sinon
  `mov ss` suivi de `syscall`, CVE-2018-8897, pousserait un cadre à
  l'anneau 0 sur une pile choisie par l'utilisateur). Un `sysretq` après
  une entrée par interruption laisse sur AMD un cache de `SS` aux
  attributs inutilisables (`X86_BUG_SYSRET_SS_ATTRS` de Linux) : sans
  effet en mode 64 bits, seul mode de l'anneau 3 (la GDT n'a pas de
  segment de code 32 bits) ; un mode de compatibilité futur rechargerait
  `SS` à chaque changement de fil, comme Linux.

**Silences et contradictions tranchés par les plans (4.6).** La
numérotation est commune à tous les tableaux de ce type dans ce document.

| # | Silence ou contradiction | Décision | Coût si c'est faux |
|---|---|---|---|
| 8 | Étape 3, 5 : « générateur du noyau prévu au jalon 1.5 », absent de 4.4 ; anti-objectif : pas de cryptographie maison, et pas de code tiers dans le noyau | aucun générateur dans le noyau ; `rdrand` en mode utilisateur pour `silex-spawn` ; le noyau ne tire que l'emplacement d'`init` (`rdrand`, à défaut TSC et ligne d'avertissement) | une machine sans `rdrand` n'a qu'un placement aléatoire faible ; un générateur audité en espace utilisateur (`rand_chacha`) pourra s'y ajouter à l'étape 3 |
| 25 | processeur sans SMEP, SMAP ou XSAVE : non dit (NX : refus, 6.3) | refus de démarrer, comme sans NX | processeurs d'avant 2014 refusés |
| 26 | Meltdown et isolation des tables du noyau : non dits (une première version des plans ne l'atténuait pas ; décision annulée, la sécurité passe avant la performance) | isolation des tables du noyau dès 1.5 sauf processeur immunisé (`RDCL_NO`, ou AMD/Hygon d'après la liste blanche de Linux) : racine en paire de pages (vue du noyau, vue utilisateur), arbre commun limité à `.entry.text`, IDT, paramètres d'entrée, GDT/TSS et page d'entrée par cœur, piles de secours ; bascule de `CR3` par les bits 11 et 12 ; PCID avec cache de 8 cases par cœur ; contrôle de la vue utilisateur au démarrage et à chaque `process_create` | +4 Kio par processus ; avec PCID, quatre écritures de `CR3` de plus par aller-retour de message (ordre de 0,1 à 0,3 µs) ; sans PCID, vidage du TLB à chaque passage (plusieurs µs) ; tout se fait sur les processeurs Intel anciens et sous QEMU forcé |
| 27 | sauvegarde de l'état x87/SSE/AVX : non dite | immédiate à chaque changement de fil (pas de `#NM` paresseux : CVE-2018-3665) ; AVX-512 non activé | ~100–200 ns par changement de fil ; un programme AVX-512 meurt de `#UD` |
| 28 | 6.3 (1.2) : « une projection exécutable seulement sur une trame qu'aucun alias ne rend inscriptible, projection physique comprise » — sans dire comment | scellement d'une `Memory` à sa première projection exécutable : plus de projection inscriptible, alias de la projection physique en lecture seule (page de 2 Mio découpée, jamais refusionnée) | tables de 4 Kio de la projection physique en plus (réserve du noyau, ≤ 0,2 % de la mémoire) ; `rt::dl` doit retirer sa projection RW avant de projeter RX |
| 42 | `UMIP`, `CR4.TSD` : non dits | `UMIP` levé s'il existe ; `rdtsc` permis | canal de temps |
| 43 | Spectre v1 : non dit | masquage des indices venus de l'espace utilisateur après contrôle (`IndexClamp`, `cmp ; sbb` en `asm!`) ; `lfence` après `swapgs` conditionnel | quelques cycles par appel ; un indice oublié reste exploitable (contrôle : liste des points dans le plan 1.5) |
| 44 | Spectre v2, Retbleed, SRSO, BHI : non dits ; retpolines impossibles en Rust stable | IBRS amélioré ou automatique, sinon IBRS classique à chaque entrée ; IBPB à chaque changement d'espace utilisateur, chemin rapide compris, et remplissage du RSB ; AMD familles 0x17/0x19 sans `SRSO_NO` : IBPB à chaque entrée ; BHI : `BHI_DIS_S` ou boucle de purge | **conflit sécurité / performance tranché pour la sécurité** : la cible de 1 µs peut être manquée à cause d'IBPB (consigné, pas corrigé) ; sur ces processeurs AMD, appels système plusieurs fois plus lents |
| 45 | MDS, TAA, données périmées des E/S, L1TF : non dits | `verw` avant chaque retour en mode utilisateur si une famille effaçable est touchée (MDS sans `MDS_NO`, TAA avec TSX sans `TAA_NO`, données périmées des E/S, RFDS, TSA d'AMD ; 0.4.57) ; entrées de tables non présentes toujours nulles ; frères SMT arrêtés en 1.8 sur un processeur concerné | quelques centaines de cycles par retour ; jusqu'à la moitié des processeurs logiques perdus |
| 46 | contournement de stockage (SSB), familles du seul microcode (GDS…), canaux entre frères SMT : non dits | **expositions acceptées et nommées** sur la ligne `spec:` ; `SSBD` par processus avec le premier compilateur à la volée ; `STIBP` levé dès que des frères tournent | un code étranger dans le même processus qu'un secret pourrait le lire (aucun à l'étape 1) ; sans microcode à jour, fuites du microcode non couvertes |
| 47 | 1 µs « sur la machine de référence » : laquelle, avec quelles protections ? | cible jugée sur un processeur immunisé contre Meltdown, toutes les autres protections actives ; chiffre du mode isolé consigné sans cible ; non jugée sous IBPB à chaque entrée | la cible peut ne jamais être jugée si la machine de développement est un Intel concerné par Meltdown |
- **Limite connue** : sans IOMMU, un pilote qui programme un périphérique
  capable d'écrire en mémoire (DMA) peut contourner l'isolation. L'IOMMU est
  prévue avec le support du matériel réel. D'ici là, les pilotes virtio sont
  considérés comme de confiance pour ce point précis, et c'est documenté.
  L'arène DMA unique (N2) en borne la portée pour le cas ordinaire, sans
  rien garantir contre un pilote compromis.
- **Remappage DMA (0.18.0, demande W1 du pilote Wi-Fi)** : avec une unité
  Intel (VT-d) décrite par la DMAR, le noyau active la traduction au
  démarrage. Toute fonction PCI voit d'abord un domaine commun : les plages
  réservées (RMRR), à l'identique, rien d'autre de la mémoire vive, l'arène
  DMA non plus depuis 0.36.0. L'appel `memory_attach(mémoire DMA, page de configuration)`
  confine une fonction dans son propre domaine, où n'entrent que les
  mémoires qu'on lui attache (et ses plages réservées) ; la fin d'une
  mémoire la retire du domaine, TLB invalidé avant que ses pages ne
  resservent. Tout autre accès est refusé par l'unité, écrit au journal par
  le cœur 0, et le système continue. Sans unité, le comportement d'avant,
  dit au journal. Pas encore : segments PCI autres que 0, portées à
  travers des ponts, AMD-Vi.
- **Confinement dit à un service (0.43.0, demande 9 de Quartz)** : voir une
  unité dans la DMAR ne prouve pas que le noyau l'a mise en marche.
  `dma_confined(page de configuration)` rend 1 si les requêtes DMA de la
  fonction sont traduites, lu dans les registres à l'instant de l'appel. `READ` sur la page
  suffit : la réponse ne donne aucun droit. Une seule unité qui ne traduit pas
  fait répondre 0 pour toute carte : le noyau ne suit pas toutes les portées.
  Toujours 0 hors du bus 0 (0.44.1), même traduction en marche : derrière un
  commutateur sans isolement (ACS), une carte écrit dans les registres d'une
  autre sans qu'aucune unité ne le voie ; derrière un pont vers du PCI
  classique, les cartes portent l'identité du pont. Le noyau ne lit ni l'un ni
  l'autre. Non couverts, même pour une réponse 1 : les échanges directs entre
  fonctions du bus 0 ; l'adresse des unités, que porte le pont hôte : si le
  micrologiciel ne l'a pas verrouillée (non vérifié), qui tient la racine des
  périphériques pourrait déplacer une unité. Il est déjà de confiance.
- **Écran du micrologiciel (0.40.0, D-ESSAI-IOMMU)** : la carte graphique
  intégrée lit son image en mémoire vive, et un micrologiciel peut ne pas la
  déclarer en plage réservée. Le noyau lui donne donc, avant d'activer la
  traduction, un domaine à elle : la mémoire volée (table d'adresses comprise
  sur les puces où elle se lit dans les registres) et le tampon d'écran, en
  lecture seule, plus les plages réservées qui la nomment. Invariants : ces
  plages sont décrites d'un bout à l'autre par la carte mémoire comme réservées
  (ou entrées et sorties projetées, où des micrologiciels les rangent), jamais
  distribuées ; aucune autre fonction ne les voit ; l'IOMMU n'autorise jamais
  la carte à y écrire (réserve sur sa mémoire volée : point suivant).
  Une plage réservée qui les recouvre n'y change rien (0.42.1) : le noyau
  n'ouvre que ce qui en dépasse, dans tous les domaines, et le dit. Image
  inconnue ou refusée : la carte garde ses plages réservées, en écriture, et
  celles qui ne nomment qu'elle ne sont à personne d'autre (0.42.2) ; une plage
  qui nomme aussi d'autres cartes reste ouverte à toute carte jamais attachée.
  Aucune attache n'autorise donc à écrire dans la mémoire volée connue : les
  tampons et contextes d'un pilote viennent de l'arène ou de ses épingles.
  Une attache
  les reprend dans le domaine du pilote ; à sa fin, la carte retrouve le sien,
  au lieu de tout perdre. Une écriture de la carte y est refusée et dite au
  journal : si une vraie carte en fait (compression d'image activée par le
  micrologiciel : soupçonné, non observé), l'image peut se figer ; chercher
  `iommu: blocked write by 00:02.0`.
  Coût (0.42.1) : les tables de l'image se font une fois, au démarrage ; le
  domaine du pilote désigne celles des tranches entières de 2 Mio (bit 52 de
  l'entrée, ignoré par l'unité : jamais modifiées ni rendues par lui) et ne
  refait que les bords. Sans cela, un pilote qui attache et ferme en boucle
  imposait à chaque tour 34 816 entrées, interruptions masquées.
  Autorisation : **tenir 00:02.0, c'est pouvoir lire l'écran**, donc une phrase
  secrète montrée, sans capacité sur le tampon d'écran ; c'est inhérent à une
  carte qui affiche. La lecture survit au pilote. Le noyau ne remet pas la
  carte à zéro : l'écran s'éteindrait, ce que ce domaine existe pour éviter, et
  rendre l'image demanderait un pilote. Au superviseur de n'accorder la carte
  qu'à un pilote qui a droit à l'écran, et de la remettre à zéro avant un autre
  (dette : aucun appel ne l'offre).
- **Table d'adresses et mémoire volée prêtées (0.44.0, demandes 1 et 2 du
  pilote Intel)** : invariants. (1) Rien n'est prêté si la carte ne dit pas la
  mémoire volée ouverte au processeur, ou si la partie qu'elle se réserve n'en
  est pas exactement le sommet ; cette partie n'est jamais prêtée. (2) Qui
  écrit la table choisit les adresses que la carte lit et écrit : elle n'est
  prêtée que si le DMA de la carte est traduit (`iommu::translated`, la réponse
  de `dma_confined`). Sans IOMMU, le pilote s'abstient. (3) Un seul type de
  cache par page, à la charge de qui dérive : la racine des périphériques
  laisse choisir le type, et le noyau n'impose rien sur la plage de l'écran (un
  BAR entier, dérivé sans cache, peut la contenir). Pour sa part, le noyau projette l'écran en écriture combinée dès que la
  PAT est programmée, comme les détenteurs du tampon ; il vide ses tampons
  d'écriture après chaque dessin. (4) Les deux plages sont réservées d'un bout à
  l'autre dans la carte mémoire, sans page de la FACS ni d'une table ACPI.
  Le domaine de la carte ne change pas : elle lit toute l'image, partie
  réservée comprise, sans autorisation d'y écrire. Cela ne contredit pas la
  demande, où c'est le processeur qui écrit ; un rendu se fait vers l'arène ou
  des épingles. Prouvé, sous QEMU : une carte dont les requêtes passent par
  l'IOMMU se voit refuser d'écrire dans cette image. Soupçonné, jamais essayé :
  sur ces puces, une entrée de la table marquée « mémoire locale » désigne la
  mémoire volée par un décalage, et la carte y accéderait sans passer par
  l'IOMMU. Qui tient la table ferait alors écrire la carte dans l'image, la
  table et la partie réservée, sans une ligne au journal ; pas en mémoire vive
  ordinaire. À essayer sur la machine avant de compter sur ce refus.
  Contenu : la mémoire volée n'a pas que des pixels. Des restes du
  micrologiciel ou du pilote précédent peuvent s'y trouver, et le noyau n'efface
  rien d'un titulaire à l'autre ; la prêter, c'est donner à lire tout cela. Sur
  les puces dont la base se lit dans l'espace de configuration, toute la plage
  est prêtée, partie réservée comprise, depuis 0.23.0.
  La table garde de même son contenu à la mort du titulaire. Ses entrées ne
  mènent plus à la mémoire du mort, dont le domaine est fermé, mais une entrée
  ou un travail restés dans la carte retrouvent les adresses qu'attache le
  suivant. Dette, avec la remise à zéro de la carte : le noyau ne rétablit pas
  la table héritée ; il faudrait en garder 8 Mio de copie et arrêter la carte
  avant de la réécrire, ce que seul un pilote sait faire.
- **Zones réservées de l'affichage (0.23.0, demande K5)** : décision :
  au cas par cas, sur le modèle de l'ECAM et du tampon d'écran ; le noyau
  lit deux registres de la fonction 00:02.0 (classe 03h) et juge chaque
  plage contre la carte (fonctions pures de `basalte_boot_info::display`).
  OpRegion : 8 Kio, permise en ACPI NVS, refusée si une de ses pages
  porte la FACS ou une table ACPI ; mémoire volée : sa taille lue au
  registre de contrôle graphique, en mémoire réservée. Pas de
  capacité nouvelle : la racine des périphériques reste l'autorité.
- **Pages épinglées (0.22.0, demande K3)** : décision : un genre de
  `Memory` de plus, `Lent`, qui tient la source anonyme (comme une
  fenêtre) et en prend toutes les pages à l'appel ; l'autorité est
  l'arène avec `DMA` (seul un pilote la tient), le consentement est la
  poignée de lecture de la source qu'on lui a passée. Pas de projection
  ni de dérivée ; adresses page par page ; attache page par page,
  écriture permise à la carte seulement si la poignée source l'était.
  Plafond de 8 192 pages : le travail de l'appel est linéaire.
- **Interruptions remappées (0.21.0, reste de K1)** : décision : une
  table statique d'une page, l'indice d'une entrée est son vecteur, les
  vecteurs 33 à 239 posés vers le cœur 0 au démarrage (front ; une broche
  de niveau change la sienne quand elle est programmée, et la remet à sa
  fin) ; format compatible refusé (`CFIS` nul). `interrupt_msi_message`
  rend le message remappable, une broche d'IOAPIC désigne son entrée de
  même. Ainsi un périphérique n'atteint jamais 240 à 255 ni un vecteur
  non posé. Remappage exige la file d'invalidation (le cache des entrées
  ne s'invalide que par elle) : une fois en marche, toute invalidation
  passe par elle, chaque soumission close par une attente. Pas de
  vérification de la source (l'association vecteur-fonction n'est pas
  connue du noyau) : un périphérique peut lever le vecteur d'un autre.
- **Blocs DMA à la demande (0.19.0, demande W2)** : l'arène fixe ne
  suffit plus aux files d'une carte réseau. `memory_create_dma(arène,
  pages)` prend un bloc contigu du buddy (1 024 pages au plus, l'ordre
  maximal de l'allocateur), genre `Pinned` : l'arène avec `DMA` est
  l'autorité, le compte de l'appelant le quota (le bloc entier, arrondi à
  la puissance de deux, y est débité). Décision : pas de quota DMA à part
  ni de pages dispersées dans un même objet ; le quota du processus borne
  déjà toute sa mémoire, et un bloc contigu garde `memory_physical` et
  `memory_attach` tels quels. Un bloc ne se dérive pas (aucune vie
  partagée à suivre) ; avec l'IOMMU il n'est visible que de la fonction à
  laquelle il est attaché.
- **Heure murale (0.20.0, demande K4)** : la vérification des certificats
  TLS et le journal en ont besoin. Décision : le noyau garde un seul mot,
  l'origine UTC (heure murale à l'instant 0 de l'horloge monotone), prise
  au démarrage de l'heure du chargeur (RTC) et publiée dans la page de
  l'horloge ; la lire ne demande rien. La régler demande la capacité
  `Clock` (type 10, indice 13 d'`init`), que le manifeste donne au seul
  service de l'heure (`clock`), par `clock_set`. Le noyau ne lit ni
  n'écrit la RTC et ne connaît ni fuseau ni seconde intercalaire.

### 4.7 Qualité

- **Rust stable**, version figée dans `rust-toolchain.toml`. Règle amendée
  à l'étape 4 : « le code du projet compile sur la stable épinglée ; la
  chaîne d'outils de la cible Silex est cette même version stable,
  reconstruite depuis ses sources avec les correctifs versionnés du
  projet ; *nightly* pour Miri et pour la boucle rapide de `std`
  seulement ». Sur l'hôte, le noyau, le chargeur et les cibles
  `x86_64-unknown-none` et `x86_64-unknown-uefi` restent construits par
  la stable ordinaire ; sur Silex (étape 5), seule la chaîne reconstruite
  existe et construit tout.
  Cibles : `x86_64-unknown-uefi` (chargeur), `x86_64-unknown-none` (noyau,
  et espace utilisateur jusqu'à l'étape 3), `x86_64-unknown-silex`
  (espace utilisateur sur `std`, à partir de l'étape 4). Rien de
  *nightly* n'est livré.
- **Séparation logique / matériel** : toute la logique (allocateur de pages,
  table de capacités, ordonnanceur, files de messages, lecteur ELF) vit dans
  des crates `no_std` sans `unsafe`, testées sur la machine hôte avec
  `cargo test`. Le code qui touche le processeur est mince et isolé.
- **TDD** : test avant le code. Deux niveaux :
  1. tests unitaires sur l'hôte (rapides, la grande majorité) ;
  2. tests d'intégration qui démarrent le système dans QEMU, lisent la sortie
     série et le code de sortie.
- **`unsafe`** : `#![forbid(unsafe_code)]` dans toute crate qui n'en a pas
  besoin ; ailleurs, chaque bloc porte un commentaire `// SAFETY:` et
  `unsafe_op_in_unsafe_fn` est refusé.
- `cargo fmt --check`, `cargo clippy -D warnings`, Miri sur les crates de
  logique, l'explorateur d'entrelacements `basalte-interleave` sur celles qui
  contiennent de la concurrence (décision 9 ci-dessous) ; scénarios
  QEMU sous `-smp 1`, `-smp 4` et `-smp 8`, les scénarios graphiques
  donnant les mêmes sommes de contrôle quel que soit le nombre de cœurs.
- **Multi-fil partout où c'est possible.** Chaque brique modulaire est
  multi-fil partout où elle peut l'être, et chaque document d'étape donne,
  pour chacun de ses composants, un « modèle d'exécution » : ses fils,
  l'état partagé et sa protection, ce qui reste séquentiel et pourquoi, sa
  mise à l'échelle, son comportement sur un cœur, ses tests de
  concurrence. Préférence dans l'ordre : pas de partage (état par fil ou
  par cœur, messages) ; puis structures sans verrou avec une preuve écrite
  vérifiée par `basalte-interleave` ; les verrous en dernier, avec leur ordre écrit.
  Séquentiel par choix quand l'ordre est l'argument de sécurité ou de
  correction (décisions d'autorisation et de pare-feu, attribution des
  capacités, validation d'un lot du système de fichiers, routage des
  entrées, démarrage, pile TCP) : la sécurité l'emporte.
- **Localisation.** Tout le système est localisable dès l'étape 3 : toute
  chaîne vue par l'utilisateur vient d'un catalogue (sous-ensemble de
  Fluent, clés stables, fonctions typées générées : un identifiant
  manquant est une erreur de compilation) ; le français est la langue de
  référence, l'anglais est livré complet ; repli langue-région → langue →
  anglais → français ; chaque erreur montrée est un couple (code stable,
  message localisé) ; les lignes série de diagnostic, les noms de
  commandes, les codes des protocoles et les sorties machine ne sont pas
  traduits ; formats régionaux par un sous-ensemble de CLDR ; mise en page
  bidirectionnelle et en miroir dès le départ, aucune mise en page qui
  suppose la longueur d'un texte, pas de phrase par concaténation.
  Ajouter une langue ne demande aucun code.
- **Dépendances** : le noyau n'a aucune dépendance tierce. Le chargeur
  utilise la crate `uefi`. En espace utilisateur, les crates tierces sont
  admises si elles sont en Rust pur, sous licence permissive (MIT,
  Apache-2.0, BSD, 0BSD, ISC, Zlib, Unicode-3.0 ; rien de GPL, LGPL ni
  MPL), et
  listées dans `docs/dependencies.md` avec la raison de leur présence, leur
  licence et l'état de leur audit ; `no_std` pour ce qui tourne avant
  l'étape 4. Les ressources tierces livrées (icônes IconPark sous
  Apache-2.0, polices sous SIL OFL 1.1, seule licence admise en plus pour
  les polices) suivent la même règle, licence jointe ; une licence encore
  « à vérifier » dans un document d'étape est vérifiée au jalon qui
  introduit la dépendance et consignée alors dans `docs/dependencies.md`.
  Pas de cryptographie maison : crates auditées (RustCrypto…).
- **Conventions** : code en anglais, commentaires, documents et commits en
  français avec les accents, un commit = une version SemVer + entrée
  CHANGELOG, `git add` ciblé ; aucune mention, dans les documents, le code
  ou l'historique, des outils qui ont servi à les rédiger. La **porte de
  qualité est locale** : `cargo xtask check` vert depuis la racine avant
  chaque commit (8, publication).
- **Explorateur d'entrelacements (décision 9).** `loom` était exigé, mais
  ce serait la première dépendance tierce hors du chargeur, et ni le noyau
  ni `xtask` n'en ont. Décision : `basalte-interleave` (jalon 1.6),
  explorateur maison exhaustif, en cohérence séquentielle et en x86-TSO.
  Coût si c'est faux : le modèle mémoire C11 (aarch64) n'est pas exploré
  (un portage refait les preuves) ; un modèle mal écrit prouverait à tort
  — parade : chaque modèle a une variante fausse que l'explorateur doit
  rejeter.
- **Outillage** : `cargo xtask` pour assembler la partition de démarrage,
  lancer QEMU et lancer les tests d'intégration. Aucune image disque n'est
  construite : la partition est un dossier, que QEMU présente au
  micrologiciel comme un disque FAT (pilote `vvfat`, `fat:rw:<dossier>`). Une seule commande à la racine lance
  tout : `cargo xtask check`.

### 4.8 Organisation du dépôt

```
boot/            chargeur UEFI
kernel/          binaire du noyau : code processeur + assemblage
lib/abi/         types et numéros partagés noyau ↔ utilisateur
lib/…            crates de logique pure (capacités, mémoire, ordonnanceur,
                 messages, elf, protocoles, silexfs, boîte à outils…),
                 testées sur l'hôte
user/rt/         bibliothèque d'exécution utilisateur
user/init/       premier processus
user/…           services, pilotes et applications
toolchain/       correctifs de la chaîne d'outils de la cible Silex
                 (étapes 4 et 5)
assets/          ressources livrées sous leur propre licence : icônes
                 IconPark (SVG), polices (TTF), catalogues de traduction
xtask/           construction, QEMU, tests
docs/            conception (une par étape), charte du bureau,
                 dépendances, manuel
```

Le découpage exact des crates de `lib/` est laissé au plan.

## 5. Feuille de route

Chaque étape est un projet à part entière. Seule l'étape 1 est détaillée
ici ; les étapes 2 à 7 ont chacune leur document d'architecture, réunis
et reliés par le [README des spécifications](README.md) (ordre des
étapes, décisions transversales, règle multi-fil, localisation, ajouts au
noyau). Un plan par jalon les précise au moment où on les aborde.

| Étape | Contenu | Ce qu'on voit à la fin | Versions |
|---|---|---|---|
| 1 | Noyau | deux processus isolés qui s'échangent des messages | 0.1.0 – 0.8.0 |
| 2 | Bus PCI + pilotes virtio (disque, écran, entrées) | une image à l'écran, clavier et tablette lus, disque lu et écrit | 0.9.0 – 0.14.0 |
| 3 | Système de fichiers, terminal ; autorisations et quotas (forme texte), localisation | un shell qui lit et écrit des fichiers, en français ou en anglais | 0.15.0 – 0.21.0 |
| 4 | Bibliothèque standard Rust sur Silex | un programme Rust ordinaire tourne sur Silex | 0.22.0 – 0.26.0 |
| 5 | Compilateur Rust sur Silex | **Silex construit Silex** | 0.27.0 – 0.33.0 |
| 6 | Compositeur, bureau, gestionnaire de fichiers, autorisations graphiques — développés sur Silex | on démarre sur le bureau | 0.34.0 – 0.41.0 |
| 7 | Pile réseau, pare-feu, DNS, SSH (client et serveur) | on se connecte en SSH depuis l'hôte | 0.42.0 – 0.49.0 |

Le jalon N.M donne une version mineure qui suit la précédente sans trou.
Chaque étape a son document, dans le dépôt Silex : `docs/design/2026-12-07-silex-etape-<N>-<sujet>.md` ;
la charte graphique du bureau y est dans `docs/design/desktop/charte.md`.

**Ordre.** La bibliothèque standard et le compilateur passent avant le
bureau : le système se prouve en se servant de lui-même, et le bureau
s'écrit sur `std`, sur Silex. Les étapes 2 à 4 se développent sur l'hôte
par compilation croisée ; à partir de l'étape 5, sur Silex, en restant
construites et prouvées sur l'hôte. Le **système minimal viable** est la
fin de l'étape 5 (0.33.0) : le noyau, le chargeur et tout l'espace
utilisateur, construits sur Silex, démarrent. Le pilote `virtio-net` vient
avec la pile réseau, à l'étape 7.

**Étape 5 — risque assumé.** La piste est une chaîne entièrement Rust :
`rustc` + backend Cranelift + éditeur de liens `wild`, ce qui évite de porter
LLVM et une libc C. Ce qui est sûr : il faudra porter `std` vers une nouvelle
cible (étape 4). Ce qui n'est pas vérifié : que `wild` et `rustc` lui-même se
portent sans dépendance C cachée. Une étude de faisabilité ouvre l'étape 5,
avec des replis décidés d'avance ; si `rustc` ne peut pas tourner sur Silex,
l'ordre « std, bureau, réseau, compilateur » est proposé au propriétaire,
sans changement de code (les mêmes sources se compilent depuis l'hôte).

## 6. Étape 1 — le noyau (détail)

### 6.1 Résultat attendu

`cargo xtask test services` démarre QEMU et vérifie la séquence
ci-dessous (sortie abrégée, sur un cœur). `cargo xtask run` et le scénario
`boot` démarrent les sondes du noyau avec un autre manifeste.

```
silex 0.x.y
screen: <l>x<h>, <c> columns by <r> rows, kernel lines until init starts (buffer at <adresse>)
dmesg: not preserved (no region from the loader)
start: dropping the firmware's lower half
start: checking the processor
start: reading the boot contract
memory: <n> MiB usable
paging: lower half unmapped
paging: physmap aliases checked (<n> pages)
paging: physmap excludes non-RAM (0xa0000 unmapped)
paging: usable regions mapped
frames: <n> free of <m>
dma: 16 MiB at 0x<adresse>
heap: ok
traps: ok
tsc: <n> MHz, measured
apic: x2apic, timer 100 Hz
timer: 10 ticks
caps: ok
init: started
ping: sending 1
pong: received 1, replying 2
ping: received 2
init: pong crashed at 0x<n>, restarting
pong: started (restart 1)
pong: received 3, replying 4
init: pong exited (7), restarting
pong: started (restart 2)
pong: received 5, replying 6
init: pong exited (3), not restarted
init: kept 0 start capabilities, closed 1
ping: peer closed
init: all checks passed
```

Puis QEMU s'arrête avec le code de succès. `cargo xtask test` fait la même
chose sans fenêtre et échoue si une ligne manque ou si le délai est dépassé.

Les six premières lignes sont celles que le noyau écrit dès le jalon 1.1
(0.1.0) ; le jalon 1.2 ajoute `frames: <n> free of <m>` (allocateur de
trames amorcé : `m` trames données à l'allocateur général — la mémoire
libre au-dessus de 1 Mio, moins ses métadonnées —, `n` libres) et
`heap: ok` (tas préparé, autotest réussi) ; le jalon 1.3 ajoute
`traps: ok` (tables des exceptions chargées, autotest du point d'arrêt),
`tsc: <n> MHz, measured` (fréquence du TSC retenue et son origine, depuis
0.3.2), `apic: x2apic, timer 100 Hz` (APIC local pris en main, `xapic` sans
x2APIC, minuterie étalonnée) et `timer: 10 ticks` (dix battements en 80 à
150 ms du TSC ; depuis 0.5.2, `timer: 10 ticks at 1000 Hz in <n> us`, dix
battements à 1 kHz en 8 à 15 ms, puis battement réarmé à 100 Hz) ; le jalon 1.4 ajoute `dma: 16 MiB at 0x<adresse>` (arène
DMA ; `dma: none, no 16 MiB contiguous region` à sa place s'il n'y a pas
16 Mio contigus) et `caps: ok` (autotest des objets et capacités). Le
noyau les fait suivre de `boot: ok` et arrête alors QEMU (quinze lignes
dans un démarrage ordinaire, dix-neuf au plus, depuis 0.4.0) ; six
autres lignes n'y paraissent que dans des cas particuliers : `memory: map
truncated` juste après la ligne de la mémoire si la carte transmise a été
tronquée, `memory: unmapped regions reserved` juste après (ou après la
ligne de la mémoire) si le chargeur a transmis `Reserved` de la mémoire
vive que sa projection ne couvrait pas, `frames: <k> usable frames (<n>
MiB) left unmanaged, no room for their metadata` juste après la ligne des
trames si les métadonnées de l'allocateur n'ont tenu qu'en laissant de
côté les plus hautes régions libres, `devices: none, memory map
incomplete` (ou `devices: none, too many excluded ranges`) juste avant
`caps: ok` si le noyau ne pose pas de racine des périphériques, et, à la place de la cinquième,
`paging: physmap non-RAM check skipped (map truncated)` si la carte
transmise a été tronquée ou `paging: physmap non-RAM check skipped
(0xa0000 listed as RAM)` si le firmware décrit `0xA0000` comme de la
mémoire vive. Les lignes `init:`, `ping:` et `pong:` appartiennent aux
jalons 1.5 à 1.7 (processus, messages, `init`) ; `boot: ok`, ligne de fin
du jalon 1.1, disparaît quand le noyau lance `init`. Les jalons 1.4 à 1.8
ajoutent des lignes du noyau à cette sortie (décision 19, 6.3) : `dma:`
et `caps: ok` (1.4, faits),
`cpu:` (protections du processeur, 1.5), `user: init entered at <n> ms`
(1.5) et `smp:` (1.8) ; `boot: ok` disparaît au jalon 1.5. Le compte des
lignes d'un démarrage ordinaire est refait par chaque jalon qui en ajoute.

**Fait au jalon 1.5 (0.5.0).** `boot: ok` a disparu : après `caps: ok`, le
noyau écrit `cpu: smep smap [umip], xsave <n> bytes`, `cpu: kpti <on|off>
(<raison>)`, `spec: v2 …, ibpb …, stale …, ret …, bhi …, ssb …, its …`,
`kpti: user view holds <n> kernel pages, all in the entry area` (mode
isolé seulement), `entry: ok`, l'autotest `pcid: reused slot kept, …`,
puis `user: init entered at <n> ms` ; les lignes de l'`init` de test
(`sched:`, `wait:`, `futex:`, `lazy:`, `big:`, `tree:`, `fault: probe
killed …`, `vm:`, `abi:` … ; liste exacte : plan du jalon 1.5, « Sortie
série attendue », amendé en 0.4.52) et du noyau (`pcid: page removed
while inactive unreadable after reload`) suivent, puis le noyau écrit
`pcid: <n> reloads after an inactive unmap, all flushed` et `physmap:
<n> large pages split by seals, <n> kernel frames` avant d'arrêter QEMU
(code 33).
Un noyau de test est annoncé par le chargeur (`boot: test kernel`,
0.4.73). Les lignes `ping:`/`pong:` restent celles des jalons 1.6 et 1.7.

**Fait au jalon 1.6 (0.6.0).** L'`init` de test ajoute à `boot` les lignes
des messages : `ping:`, `pong:` et `transfer:` (appel, réponse, poignées
déplacées), `multi:` (trois receveurs, trente appels), `death:` et
`destroy:` (serveur mort en tenant un appel, `Endpoint` détruite avec ses
files), `notify: interrupt woke server` (interruption livrée par la
notification liée), `timeout: ok`, `peer: closed ok` (`PeerClosed`) et
`revoke: 4 handles closed (1 queued), 1 queued call cancelled`
(révocation par étiquette : poignées, dont celle qu'un appel en file
transporte, et appels faits par une poignée visée, annulés),
`fast: <d> of 400 switches direct` (chemin rapide compté par le
noyau, 0.6.3 ; compte mesuré et seconde série pendant un démontage,
0.6.12) ; liste exacte : plan du jalon 1.6, « Sortie
série attendue ». Les scénarios `irq-storm` (10 001 interruptions, un
signal au plus par acquittement), `ipc-bench` et `ipc-bench-kpti` (médiane
de 100 000 allers-retours) s'y ajoutent.

**Fait au jalon 1.7 (0.7.0).** La suite de 6.1 tourne sous le manifeste
`services`. Le scénario `restart-limit` épuise les trois relances permises.
`start-failed` demande au serveur plus de mémoire que la machine n'en
a. Dans les deux cas, le client reçoit `PeerClosed`. L'archive démarre
avec le manifeste `dist` et le service `status` seul.

Ce scénario prouve : démarrage UEFI, mémoire virtuelle, mode utilisateur,
appels système, messages avec transfert de capacité, isolation (un processus
qui plante n'affecte pas les autres) et relance par `init`.

### 6.2 Jalons

Chacun est une version livrable, testée.

| Jalon | Contenu | Preuve |
|---|---|---|
| 1.1 | Espace de travail, `xtask`, chargeur UEFI, noyau qui écrit sur le port série, banc de test QEMU | test QEMU : la bannière apparaît |
| 1.2 | Allocateur de pages physiques, tables de pages, tas du noyau | tests hôte + test QEMU d'allocation |
| 1.3 | GDT, IDT, exceptions, APIC local, minuterie | test QEMU : une faute est attrapée et décrite ; la minuterie bat (fait : 0.3.0, local) |
| 1.4 | Objets du noyau (les six types, avec leurs règles), table de capacités, quotas, étiquettes de 64 bits et duplication étiquetée par le détenteur de `RECEIVE` ou de `MANAGE` (N12), destruction ; `handle_info` (N7) ; `Memory` et `memory_derive` pour tous les genres, modes de cache `UC`/`WC` de la mémoire des périphériques (N1) ; arène DMA de 16 Mio et droit `DMA` (N2) ; objet `Interrupt`, sa création et son message MSI (N3) ; `process_create`, espaces d'adressage et `memory_map` sans fil, projections qui gardent leurs pages (N9) ; comptes de pages (N11, première partie) | tests hôte : droits décroissants, poignée invalide refusée, quota dépassé refusé, étiquette fabriquée par un simple détenteur de `SEND` refusée, `DMA` jamais ajouté par `memory_derive` (fait : 0.4.0, local) |
| 1.5 | Mode utilisateur, entrée `syscall`, chargement ELF, exécution des processus, fils, ordonnanceur préemptif ; `Notification` (`notification_create`, `notify`, `wait` avec échéance) et notification de fin d'un processus ; isolation des tables du noyau et protections contre l'exécution spéculative (4.6) ; heure réelle UTC dans `BootInfo` et `clock_now(Monotonic \| Utc)` (N5) ; `process_grant`, `memory_map` dans un enfant pas encore démarré, `process_kill` des descendants (N8) ; comptes de processeur, `process_status`, `system_stats` (N11) ; budget de processeur par groupe (N13) ; priorité fixée par le créateur, par bandes (N16) ; stockage local aux fils (N17) ; attente par adresse privée au processus (N18) | test QEMU : deux processus alternent ; un processus à budget épuisé attend ; deux fils se réveillent par `futex_wake` (fait : 0.5.0, local ; écarts : plan du jalon 1.5, « Clôture ») |
| 1.6 | Messages sur `Endpoint`, `Notification` liée à une `Endpoint`, liaison, acquittement et livraison des `Interrupt`, transfert de poignées ; échéances absolues sur `receive` et `reply_receive` (N4 ; celles de `wait` dès 1.5) ; appel orphelin → `PeerClosed` (N6) ; révocation par étiquette `endpoint_revoke` (N15) ; plusieurs fils en réception, réponse par le fil receveur (N19) | test QEMU : ping/pong ; une interruption logicielle réveille un serveur ; `TimedOut` ; serveur tué en plein appel → `PeerClosed` ; révocation qui ferme aussi les poignées en file (fait : 0.6.0) |
| 1.7 | `init`, manifeste, surveillance et relance ; tables ACPI en lecture seule pour `init` (N10) | scénario complet de 6.1, abandon et lancement impossible, faits en 0.7.0 |
| 1.8 | Plusieurs cœurs (SMP) ; affinité `process_set_cpus` (N14) ; interruption dirigée vers un processeur choisi (N3, seconde partie) | scénario complet sur 4 cœurs, 100 exécutions sans échec ; un processus au masque d'un cœur n'en quitte pas |

Les ajouts N1 à N19 sont demandés par les étapes 2 à 4 (`specs/README.md`,
section 7 ; détail dans l'étape 2, section 13, et l'étape 3, section 15) ;
les étapes 5, 6 et 7 n'ajoutent rien au noyau. Limites assumées : battement
de 10 ms pour les échéances (une minuterie ponctuelle amenderait 1.3 si une
mesure l'exige). L'étape 5 demande 8 Gio de mémoire physique — tenus
depuis 0.2.13 (scénario `big-memory`, 6.3) — et des espaces d'adressage
de plusieurs Gio par processus, à vérifier au jalon 1.5.

Les plans des jalons 1.4 à 1.8 sont dans [`docs/plans/`](../plans/) ;
chacun suppose le précédent livré :

```
1.4 objets, poignées, comptes, espaces d'adressage (sans fil)
 └─ 1.5 entrée syscall, fils, ordonnanceur, notifications, init de test
     └─ 1.6 messages, transfert, notifications liées, interruptions livrées
         └─ 1.7 init réel, manifeste, relance (6.1 complet)
             └─ 1.8 plusieurs cœurs, TLB, affinité, interruptions dirigées
```

1.5 a besoin de 1.4 (les appels système sont les fonctions écrites en
1.4, branchées sur `syscall` ; les espaces d'adressage existent déjà) ;
1.6 de 1.5 (le chemin rapide bascule entre deux fils, les échéances
emploient la roue des échéances, les tampons de messages sont déclarés à
`thread_create`) ; 1.7 de 1.6 (`init` relance sans recâblage parce qu'il
garde `RECEIVE`, `ping` et `pong` sont des appels) ; 1.8 de tout (il
multiplie les structures par cœur posées en 1.5). Seule
`basalte-interleave` (1.6) pourrait être écrite plus tôt ; elle n'a pas de
client avant 1.6.

**Silences et contradictions tranchés par les plans (6.2).**

| # | Silence ou contradiction | Décision | Coût si c'est faux |
|---|---|---|---|
| 1 | 6.2 place `Interrupt` au jalon 1.6, mais N3 (message MSI d'un `Interrupt`) au jalon 1.4 | l'objet, sa création et son message MSI en 1.4 ; liaison, acquittement, livraison en 1.6 | aucun |
| 2 | 6.2 place « `Memory` dérivé » en 1.6, mais N1 (`memory_derive` avec mode de cache) et N2 en 1.4 | `memory_derive` entier en 1.4, pour tous les genres | aucun |
| 3 | N9 (projections qui gardent leurs pages) est en 1.4, les processus en 1.5 | `process_create`, l'espace d'adressage et `memory_map` en 1.4, sans fil ; 1.5 ajoute l'exécution | aucun |
| 4 | 6.2 place `Notification` en 1.6, mais la fin d'un processus (6.3) et `wait` servent dès 1.5 ; N4 (échéances) en 1.6 | `notification_create`, `notify`, `wait` avec échéance en 1.5 ; liaison à une `Endpoint` et échéances de `receive` en 1.6 | aucun |

### 6.3 Décisions de l'étape 1

- **Chargeur maison** plutôt que Limine ou GRUB : c'est une application UEFI
  (environ 1 400 lignes de Rust au jalon 1.1, commentaires et menu de
  démarrage compris, la logique pure étant dans les crates `lib/*`) ; elle charge le
  noyau, puis transmet une structure `BootInfo` (carte mémoire, tampon
  d'affichage, adresse des tables ACPI). Le chargement d'une image mémoire
  contenant les binaires utilisateur arrive avec le jalon 1.5, le premier
  qui en a besoin : le chargeur de 0.1.0 ne charge que le noyau.
- **Démarrage des autres systèmes** : le chargeur doit pouvoir lancer
  les autres systèmes présents sur la machine (Windows, Linux…).
  La manière retenue :
  - Source des entrées : les entrées de démarrage que le firmware connaît
    déjà (variables UEFI `BootOrder` et `Boot####`). Windows et les
    distributions Linux s'y inscrivent à l'installation. On ne garde que les
    entrées actives, visibles, de catégorie `BOOT` (bits 8 à 12 des
    attributs nuls : une application du micrologiciel, catégorie `APP`,
    n'est pas un système), qui désignent un fichier sur un disque, et qui
    ne sont pas Silex lui-même.
  - Lancement par les services UEFI `LoadImage` / `StartImage` : on passe la
    main au chargeur de l'autre système (gestionnaire de démarrage Windows,
    GRUB, systemd-boot…). Silex ne charge jamais lui-même un noyau étranger.
  - Menu texte : Silex en premier et par défaut, lancé au bout de 3 s.
    Touches : un chiffre de 1 à 9 démarre la ligne de ce numéro (un
    chiffre sans ligne est ignoré), les flèches haut et bas déplacent la
    sélection, Entrée démarre la ligne sélectionnée ; toute touche, même
    sans effet, arrête le compte à rebours. **S'il n'y a aucun autre
    système, pas de menu ni d'attente.**
  - Limites du menu : huit autres systèmes au plus (neuf lignes, un
    chiffre chacune) ; les suivants ne sont pas proposés, une ligne
    `boot: <n> more entries not shown` le dit. Une variable `Boot####` de
    plus de 4 Kio n'est pas lue et est signalée juste avant le menu
    (`boot: entry Boot#### skipped (too large)`, huit au plus, les
    suivantes comptées par `boot: <n> more entries skipped (too large)`) ;
    sans menu, rien n'est signalé. Les descriptions sont
    montrées sur 64 caractères ASCII imprimables au plus, tout autre
    caractère devenant `?` ; une entrée sans description prend le nom de
    sa variable. Une entrée sans nœud « fichier » (entrées que le
    micrologiciel crée pour un support USB, le réseau PXE, un disque
    entier) n'est pas proposée. Ces décisions sont prises dans
    `basalte-bootmenu` (`keep_entries`, `entry_label`, `is_bootable_entry`),
    testées sur l'hôte ; le scénario `many-entries` les éprouve sous
    QEMU.
  - Si le lancement échoue avant `StartImage` (chemin introuvable,
    `LoadImage` refusé, options de chargement impossibles à donner),
    `boot: error: cannot start <entrée>` ; une image chargée mais refusée
    par la politique de sécurité (`SECURITY_VIOLATION` de `LoadImage`) est
    déchargée. Une fois `StartImage` appelé, l'autre système a démarré :
    quel que soit le code qu'il rend en quittant, `boot: <entrée> returned`,
    et l'image n'est pas déchargée (le firmware l'a déjà fait). Dans les
    deux cas, retour au menu, compte à rebours arrêté, sélection laissée
    sur l'entrée essayée : `Entrée` la relance, `1` démarre Silex. Après
    une image qui a rendu la main, la console est réinitialisée (écran
    effacé, état par défaut, mode texte 0 de 80 × 25 sous EDK2) et remise
    explicitement en gris clair sur noir — la réinitialisation d'EDK2 ne
    remet que le fond à noir et garde la couleur du texte de l'image —
    avant cette ligne. Avant chaque premier
    affichage du menu (au démarrage, puis à chaque retour), les touches en
    attente sont jetées : une touche frappée avant que le menu soit
    visible ne lance rien.
  - **Disques chiffrés scellés au TPM (BitLocker, LUKS lié au TPM)** :
    lancé par le menu de Silex, un tel système demande sa clé de
    récupération. La chaîne de démarrage mesurée change (Silex s'y
    ajoute, PCR 4), si bien que la clé du disque scellée au TPM n'est pas
    libérée et que la clé de récupération est demandée. Conseil donné à
    l'utilisateur (README, guides de l'utilisateur et de l'administrateur) :
    avoir la clé de récupération sous la main, ou démarrer ce système
    depuis le menu de démarrage du micrologiciel lui-même.
  - Limites : validé sous QEMU seulement tant que le matériel réel est hors
    périmètre ; le chargeur n'est pas signé, donc il ne démarre pas sur une
    machine où Secure Boot est activé. Un firmware en pagination à 5 niveaux
    (`CR4.LA57`) est refusé (`unsupported paging mode`) ; les scénarios QEMU
    n'offrent jamais LA57 au processeur virtuel (`la57=off`, avec KVM comme
    avec TCG). L'OVMF installé reste en pagination à 4 niveaux même quand
    LA57 lui est offert : le refus est éprouvé par le scénario `la57`, dont
    le chargeur (fonctionnalité `selftest-la57`) ajoute `LA57` au `CR4` lu
    avant la décision ; seule la lecture matérielle de `CR4` reste non
    éprouvée. Un processeur sans NX (`CPUID` `0x8000_0001`, bit 20 d'`EDX`)
    est refusé avant toute allocation (`unsupported CPU: no NX`) : le
    chargeur active `EFER.NXE` avant le saut, ce qui fauterait sans lui ;
    le refus est éprouvé par le scénario `no-nx` (fonctionnalité
    `selftest-no-nx`, qui retire le bit NX de l'`EDX` lu). Une
    entrée en forme courte est lancée depuis la première partition dont un
    nœud « Hard Drive » correspond — chacun est comparé, ceux d'une
    partition imbriquée compris, et le fichier est placé jusqu'à la
    partition la plus intérieure du volume (règle du micrologiciel de référence,
    EDK2 : mêmes numéro de partition, format de partition et type de
    signature, puis même signature — 4 octets pour MBR, 16 pour un GUID ;
    un type de signature 0, « aucune », ne correspond jamais ; début et
    taille ne comptent pas, une partition déplacée ou agrandie qui garde sa
    signature reste la même) ; introuvable, elle est cherchée une seconde
    et dernière fois après la connexion des pilotes de tous les
    contrôleurs (un micrologiciel en démarrage « rapide » ne connecte que
    le disque de démarrage ; scénario `reconnect`) ; sur des disques
    clonés, ce peut être celle
    de l'autre disque. Une entrée est Silex lui-même si elle désigne son
    fichier sur sa partition ; deux cas restent imparfaits : une entrée
    sans nœud « Hard Drive » qui désigne ce fichier est cachée même si elle
    vise un autre support, et si le firmware ne donne pas la partition du
    chargeur, Silex peut figurer dans son propre menu. Sur des disques
    clonés, la règle « la première partition qui correspond gagne » est
    décidée par `expand_with_first` (`basalte-bootmenu`), sur la suite des
    volumes que donne le micrologiciel. Une entrée réduite au fichier
    (premier nœud « File Path », sans support ni partition) est lancée
    depuis le premier volume où `LoadImage` n'échoue pas
    (`expand_file_only`, `load_from_first`), les volumes étant pris dans
    l'ordre d'EDK2 (`BmExpandFileDevicePath`, décidé par
    `in_expansion_order`) : supports amovibles, puis fixes, puis volumes
    sans périphérique bloc, l'ordre du firmware dans chaque classe ; une
    image refusée par la politique de sécurité arrête aussi la recherche,
    pour être déchargée. Si aucun volume ne convient, tous les
    contrôleurs sont connectés une fois et la recherche refaite une fois
    (`load_connecting_once`, scénario `reconnect-file-only`). Une entrée
    au chemin complet est donnée telle quelle à `LoadImage` ; s'il échoue,
    même règle : tous les contrôleurs connectés une fois, un second essai
    (scénario `reconnect-full-path`). Une entrée sans données optionnelles est lancée sans
    options de chargement (décision de `launch`). Scénarios : `full-path`
    (chemin complet), `file-only`, `no-options`, `arrows` (flèche bas puis
    Entrée) ; `chainload` vérifie que la partition de l'entrée lancée est
    MBR (le disque vvfat de QEMU) ; seule une partition GPT reste éprouvée
    sur l'hôte seulement.
- **Noyau en moitié haute** de l'espace d'adressage ; la mémoire vive y est
  aussi projetée, à `PHYS_OFFSET` (détail et limites ci-dessous : mémoire
  vive seulement, trous non projetés, pages de 4 Kio là où se trouve le
  noyau et en bordure des trous).
- **Passage de relais (contrat chargeur → noyau)** :
  - *Le chargeur garantit*, au saut vers le point d'entrée : interruptions
    coupées, `EFER.NXE` et `CR0.WP` actifs ; `CR3` désigne une table racine
    neuve dont la moitié haute contient seulement les segments du noyau
    (pages de 4 Kio, droits du segment, `global`, jamais à la fois
    inscriptibles et exécutables ; tout segment sous `KERNEL_BASE` est
    refusé, tout segment qui touche la pile ou sa page de garde aussi :
    `segment overlaps the kernel stack`), la pile (16 pages RW NX `global`
    sous `KERNEL_STACK_TOP`, page de garde en dessous, dont le chargeur
    vérifie, une fois tout projeté, qu'aucune entrée ne la couvre, page de
    4 Kio, de 2 Mio ou de 1 Gio :
    `kernel stack guard page mapped` sinon) et, à `PHYS_OFFSET`, la mémoire vive et elle
    seule : les régions `Usable`, `Loader`, `Kernel`, `AcpiReclaimable` et
    `AcpiNvs` de la carte relevée après l'allocation du noyau, sous
    `PHYSMAP_LIMIT` = `KERNEL_BASE − PHYS_OFFSET` (128 Tio moins 2 Gio :
    `PHYS_OFFSET + p` reste sous `KERNEL_BASE`, loin de la pile et de sa
    page de garde ; la mémoire vive au-delà n'est pas projetée et le noyau
    la reçoit `Reserved`, voir ci-dessous), seuls les blocs de 2 Mio qui
    contiennent de la mémoire vive étant parcourus — un trou ne coûte rien,
    quelle que soit sa taille (jamais exécutable ; un bloc de
    2 Mio entièrement vif et sans trame du noyau est une page de 2 Mio
    inscriptible ; un bloc sans mémoire vive n'est pas projeté ; tout autre
    bloc est découpé en pages de 4 Kio, posées pour ses seules trames
    entièrement en mémoire vive — une trame qui n'en est qu'en partie n'est
    pas projetée —, et une trame du noyau n'y est inscriptible que si son
    segment l'est). Les trous de la mémoire vive ne sont donc pas projetés :
    zone VGA et ROM historiques (`0xA0000`-`0xFFFFF`), régions `Reserved`
    et de services d'exécution du firmware, MMIO, trou PCI, même sous la
    plus haute région de mémoire vive (le noyau vérifie que l'alias de
    `0xA0000` n'est pas projeté : `paging: physmap excludes non-RAM (0xa0000
    unmapped)`). Le `BootInfo`, les régions et toutes les tables de pages
    sont en mémoire `LOADER_DATA` prise sur la mémoire vive de cette carte
    (déjà allouée, ou libre quand elle l'a été). Toutes les pages du
    chargeur sont allouées sous `LOADER_ALLOCATION_MAX` = `PHYSMAP_LIMIT − 1`
    (allocation UEFI `MaxAddress`), si bien que tables, segments, pile et
    `BootInfo` sont projetés même sur une machine dont la mémoire vive
    dépasse la limite. Le chargeur le vérifie pour le `BootInfo` et les
    régions (`cannot map kernel: boot info outside the physical mapping`
    sinon), puis, juste avant la sortie des services de démarrage, pour la
    racine du noyau, chacune de ses tables de la moitié haute, chaque
    segment et la pile (`cannot map kernel: kernel memory outside the
    physical mapping` sinon, plutôt qu'une triple faute muette dans le
    noyau). La projection est décidée sur une carte antérieure à la carte
    finale : après la sortie des services de démarrage, sans allocation, le
    chargeur compare la carte finale aux plages projetées et transmet
    `Reserved` toute région de mémoire vive qu'elles ne couvrent pas
    entièrement (bit 1 de `flags`, `BOOT_INFO_UNMAPPED_RESERVED`, que le
    noyau rapporte par `memory: unmapped regions reserved`) : une région
    `Usable` reçue est toujours projetée. En particulier le tampon d'affichage du GOP (sous QEMU à
    `0x8000_0000`, au-dessus des 256 Mio de RAM — mesuré en 0.0.60 avec
    QEMU 11.1.3, machine `q35`, OVMF `edk2-ovmf` 202608, avec KVM comme
    avec TCG : `FramebufferInfo.addr` = `0x80000000`, mode 1280 × 800 ;
    l'adresse dépend de QEMU et d'OVMF, la règle non) n'est pas projeté ;
    `FramebufferInfo.addr` est une adresse physique que le noyau ne doit pas
    lire à travers `PHYS_OFFSET` tant qu'un jalon ultérieur ne l'a
    pas projetée (avec les droits d'un périphérique). La carte doit contenir
    de la mémoire vive sous `PHYSMAP_LIMIT`, sinon le chargement est refusé (`cannot map
    kernel: no usable memory`). `rsp = KERNEL_STACK_TOP − 8` : une adresse
    de retour nulle est empilée, donc `rsp % 16 == 8` comme après un
    `call` ; `rdi` =
    adresse du `BootInfo` dans la projection physique, dont le tableau des
    régions est lui aussi à une adresse de la projection physique (le
    bit 0 du mot `flags`, `BOOT_INFO_TRUNCATED`, signale une carte plus
    longue que la place réservée, ou une moitié de région `Usable` perdue
    faute de place quand le chargeur rogne les régions qui se chevauchent
    (`clip_usable`), ce que le noyau rapporte par `memory: map
    truncated` ; les régions sont triées et aucune région `Usable` n'en
    chevauche une autre). Le noyau reçoit ce pointeur brut, vérifie qu'il est aligné et
    que la structure entière est dans `[PHYS_OFFSET, KERNEL_BASE)`
    (`invalid boot info: bad address` sinon) et que chacune de ses pages
    est projetée, en parcourant ses tables sans lire la structure (la
    projection a des trous ; `invalid boot info: unmapped` sinon), puis
    n'en lit la signature
    et la version que par des lectures brutes ; aucune référence au
    `BootInfo` n'existe avant leur vérification. Le tableau des régions est
    vérifié de même (aligné, au plus `isize::MAX` octets, dans la même
    moitié ; `invalid boot info: bad regions` sinon ; chaque page projetée,
    `invalid boot info: unmapped` sinon). Le champ `phys_offset` doit
    valoir `PHYS_OFFSET` (`invalid boot info: bad phys_offset` sinon).
    Aucune région `Usable` transmise ne chevauche une autre région : le
    chargeur, après normalisation de la carte finale, rogne en place chaque
    région `Usable` contre toute région qu'elle chevauche (la région non
    utilisable gagne ; une coupe sans place libre marque la carte
    tronquée), et le noyau le vérifie (`memory: overlapping regions`
    sinon). Si le
    chargement échoue avant le saut, tout ce que le chargeur a alloué est
    rendu au firmware. La
    moitié basse de la racine est encore une copie de celle du firmware
    (projection identité, RWX sous OVMF) : elle ne sert qu'au chargeur
    jusqu'au saut, et rien de ce que reçoit le noyau n'y pointe.
  - *Le noyau fait d'abord*, avant tout le reste : il charge sa propre GDT
    (jusqu'au jalon 1.2 : nul, code 64 bits, données ; depuis le jalon 1.3,
    la GDT complète décrite plus bas), recharge `CS` et les registres de
    données, charge le TSS et l'IDT (jusqu'au jalon 1.2, une IDT vide :
    toute exception était une triple faute), puis met à zéro les entrées
    0 à 255 de la table racine et recharge `CR3`. Il vérifie ensuite, en
    relisant la racine, que la moitié basse est vide (`paging: lower half
    unmapped`) ; le scénario `lowhalf` prouve qu'une lecture à `0x1000`
    est alors une faute de page (décrite depuis le jalon 1.3, `cr2
    0x1000`). Il contrôle enfin, dans les tables actives, l'alias
    dans la projection physique de chaque page de son texte, de ses données
    constantes, de ses données (`.bss` comprise) et de sa pile, bornées par
    les symboles de `kernel/linker.ld` : feuille de 4 Kio sur la même
    trame, NX, inscriptible seulement pour les données et la pile
    (`paging: physmap aliases checked (<n> pages)`, panique sinon), puis que l'alias de
    `0xA0000`, qui n'est jamais de la mémoire vive, n'est pas projeté (sauf
    si la carte transmise est tronquée — elle ne permet pas de conclure :
    contrôle sauté, ligne `paging: physmap non-RAM check skipped (map
    truncated)` — ou si elle range cette adresse dans la mémoire vive :
    contrôle sauté, ligne `paging: physmap non-RAM check skipped (0xa0000
    listed as RAM)`),
    et que la première et la dernière page de chaque région `Usable` y sont
    projetées sur leur trame, en parcourant les tables sans lire ces pages
    (`paging: usable regions mapped`, panique sinon).
- **Interruptions** : APIC local + minuterie APIC calibrée par le compteur
  TSC, périodique, battement de 10 ms (résolution des échéances, N4). Dans
  le noyau, les tables ACPI ne sont lues que pour trouver les APIC (table
  MADT, crate `basalte-acpi`) ; l'étape 2 réutilise cette crate en espace
  utilisateur pour la table `MCFG`, et `init` reçoit les pages des tables
  en lecture seule (N10, jalon 1.7).
  Les points d'entrée d'interruption sont écrits en assembleur (`global_asm!`
  ou fonctions `naked`), puisque l'ABI `x86-interrupt` exige nightly.
  *Décisions du jalon 1.3, exceptions (0.2.19)* :
  - *GDT* (`basalte_trap::gdt`) : nul, code et données du noyau (`0x08`,
    `0x10`), données puis code utilisateur (`0x18`, `0x20`), TSS (`0x28`,
    16 octets) — l'ordre de `SYSCALL` (`SS = CS + 8`) et de `SYSRET`
    (base `0x10` : `SS = base + 8`, `CS = base + 16`). Dans `.data` et non
    plus `.rodata` : `ltr` écrit le bit « occupé » du descripteur du TSS
    (SDM vol. 3A, `LTR`) ; coût si c'était faux : une faute au chargement
    du TSS, vue au premier démarrage.
  - *TSS* : piles de secours seulement (pas de `RSP0` avant le jalon 1.5),
    base de la carte des ports au-delà de la limite (aucun port permis hors
    du niveau 0). IST1 double faute, IST2 NMI, IST3 erreur machine : trois
    piles de 16 Kio prises dans l'allocateur de trames et projetées à
    `0xFFFF_FFFF_E000_0000 + i × 20 Kio`, chacune au-dessus d'une page de
    garde jamais projetée (vérifié au démarrage). Avant leur création
    (après le tas), une exception est servie sur la pile courante ; un
    débordement de pile à ce moment-là finirait encore en triple faute.
  - *IDT* dans `.data`, 256 portes d'interruption (type `0xE` : le
    processeur masque les interruptions à l'entrée), niveau 0. Points
    d'entrée produits par `global_asm!` (macro et `.irp` : 256 points de
    16 octets alignés, table de leurs adresses en `.rodata`) ; la liste
    des exceptions à code d'erreur (`ERROR_CODE_VECTORS`, 8, 10 à 14, 17,
    21 d'après la table 7-1 du SDM ; *depuis 0.3.4*, 29 `#VC` et 30 `#SX`
    d'après le manuel AMD, vol. 2, rév. 3.38, 15.35.5 et 15.12.20 — `#HV`,
    28, n'en a pas, 15.36.16) est passée telle quelle à l'assembleur
    par des opérandes `const`, et un écart décale le cadre de 8 octets, ce
    que `trap` détecte (cadre non aligné sur 16 : panique). Chemin commun :
    15 registres empilés, `TrapFrame` de 176 octets (format testé dans
    `basalte-trap`), `cld`, appel de `trap(&mut TrapFrame)` pile alignée,
    restauration, `iretq`. Cible sans zone rouge ni SSE (vérifié dans sa
    spécification) : rien d'autre à sauver.
  - *Exception = panique décrite* (`basalte_trap::describe`) : `<nom> at rip
    <adresse>`, code d'erreur s'il y en a un, et pour une faute de page le
    sens du code (`not present`/`protection violation`, `read`/`write`/
    `instruction fetch`, `supervisor`/`user`, bits rares) et `cr2`. Une
    faute de page ou double faute dont `cr2` est dans la garde de la pile
    du noyau est annoncée `kernel stack overflow`. Panique, et non reprise :
    une exception dans le noyau est un bogue.
  - *Autotest* à chaque démarrage : `int3`, cadre relu (`rip` de reprise,
    `cs` du noyau, `rax` sentinelle) et registres restaurés après la
    reprise ; `traps: ok`.
  - *Règle des gestionnaires* (plus stricte que celle des verrous
    ci-dessous, qui suffirait contre l'interblocage) : un gestionnaire
    d'interruption n'alloue rien et ne prend aucun verrou ; il ne touche
    que des atomiques et des registres du matériel. Coût si c'était trop
    strict : un gestionnaire qui devrait allouer passera par un travail
    différé (notification), ce que le jalon 1.6 prévoit de toute façon.
  *Décisions du jalon 1.3, tables ACPI et fréquence du TSC (0.2.20)* :
  - *`basalte-acpi`* lit RSDP (révision 2 ou plus ; révision 0 refusée : pas
    de XSDT), XSDT et MADT sur un trait `PhysicalMemory` ; chaque table est
    vérifiée (signature, longueur bornée à 1 Mio *avant* toute lecture de
    son corps, longueur cohérente avec le contenu, pas de débordement de
    l'espace d'adressage, somme de contrôle), lue par morceaux de 64
    octets sans allocation ; une table malformée est une erreur typée,
    jamais une panique (le micrologiciel n'est pas digne de confiance).
    Coût si la borne de 1 Mio était trop basse : une MADT géante (plusieurs
    milliers de processeurs) serait refusée ; c'est loin des machines
    visées.
    *Révisé en 0.3.3* : le noyau ne lisait les tables que par sa projection
    physique (mémoire vive, ACPI récupérable et NVS) et la recherche de la
    MADT s'arrêtait à la première entrée illisible de la XSDT ; une RSDP
    dans la zone du BIOS (0xE0000 à 0xFFFFF, souvent absente de la carte
    ou réservée) ou une table de fabricant en mémoire réservée avant la
    MADT arrêtaient le démarrage. Désormais : une entrée dont la signature
    est illisible est passée (seules RSDP, XSDT et MADT illisibles sont
    des erreurs) ; les lectures sont découpées par page
    (`basalte_acpi::PageByPage`) et une page hors de la projection est
    projetée le temps de la copie dans une fenêtre d'une page
    (`ACPI_WINDOW`, juste après `XAPIC_BASE`) : lecture seule, non
    exécutable, non cachable (la page peut ne pas être de la mémoire
    vive ; une lecture non cachable ne laisse rien dans les caches),
    retirée aussitôt et jamais rendue à l'allocateur ; le parcours vérifie
    ensuite que la fenêtre n'est plus projetée. Coût : une projection et
    un `invlpg` par morceau de 64 octets hors de la projection, au
    démarrage seulement. Risque accepté : la page lue est celle que le
    micrologiciel désigne ; une table qui pointerait sur des registres de
    périphérique serait lue (en lecture seulement, quatre octets pour une
    table autre que la MADT). Éprouvé sous QEMU par le scénario
    `acpi-reserved` (chargeur qui transmet les régions ACPI `Reserved` :
    toutes les tables passent par la fenêtre ; panique `acpi: table at …
    not readable` avant la révision). Une RSDP dans la zone du BIOS n'est
    éprouvée que sur l'hôte : OVMF la place en mémoire ACPI, et le banc ne
    peut pas la déplacer. Les plages de la RSDP, de la XSDT et de la MADT
    sont gardées (`TABLE_RANGES`, comme le plan le prévoyait, pour le
    jalon 1.7) et vérifiées hors des régions `Usable` (panique `acpi:
    table at … lies in usable memory`) : l'allocateur ne peut pas les
    distribuer avant que `init` les lise ; ce refus n'est éprouvé que sur
    l'hôte.
  - *Fréquence du TSC* : une crate à part, `basalte-tsc`, employée par le
    chargeur et (tâche 4) par le noyau, pour que le chargeur ne dépende pas
    de la logique de l'APIC. `CPUID` d'abord (feuille 0x15 si rapport et
    cristal sont donnés, sinon fréquence de base de la feuille 0x16 ;
    jamais une feuille au-delà de la plus haute annoncée : sous QEMU sans
    KVM, la plus haute est 0x0d et la feuille 0x15 rend des valeurs sans
    sens). À défaut, le chargeur mesure le TSC autour de trois appels à
    `Stall` de 10 ms et garde le plus court (`Stall` attend *au moins* la
    durée demandée) ; il ne mesure que si `CPUID` ne donne rien (30 ms
    épargnées sinon) et transmet 0 dans ce cas : `BootInfo::tsc_hz`
    (version 5) ne porte que la mesure, le noyau relit `CPUID` lui-même.
    Relevé : sous QEMU, avec et sans KVM, `CPUID` ne donne pas la
    fréquence (feuilles 0x15 et 0x16 nulles avec KVM) ; c'est la mesure du
    chargeur qui sert (3,69 GHz sur la machine de développement, dans les
    deux cas). Le chemin `CPUID` n'est éprouvé que par les tests de
    l'hôte.
    *Révisé en 0.3.2* : le contrôle des battements mesure au même TSC qui
    a étalonné la minuterie ; une fréquence du TSC fausse d'un facteur k
    donnait une minuterie à 100/k Hz que `timer: 10 ticks` acceptait.
    D'où : (1) la feuille 0x16 n'est plus lue (SDM vol. 1, 253665-093,
    tableau 21-54 : fréquences « selon la spécification », « ne doivent
    servir à rien d'autre » qu'à l'affichage) ; la feuille 0x15 n'est
    retenue que complète (tableau 21-53 : TSC = `ECX` × `EBX` / `EAX`,
    chaque champ nul « non énuméré ») ; (2) le chargeur mesure toujours
    (30 ms de démarrage en plus quand `CPUID` répond) et transmet les deux
    (`BootInfo` version 6, `tsc_hz` et `cpuid_tsc_hz`) ; (3) la mesure est
    la base de temps (`basalte_tsc::choose_tsc_hz`) : invraisemblable (hors
    de 100 MHz à 20 GHz, ou absente), panique `timer: implausible TSC
    frequency <n> Hz` au lieu d'un étalonnage sans fin ; `CPUID` n'est
    retenu que s'il s'en écarte de 1 % au plus (plus précis qu'une mesure
    de 10 ms), sinon la mesure l'emporte et la ligne `tsc:` le dit. La
    sécurité passe avant la précision : un hyperviseur qui met à l'échelle
    le TSC de l'invité sans corriger `CPUID` ne trompe plus le noyau. Coût
    si c'était faux : `Stall` qui dépasserait sa durée de plus de 1 %
    ferait écarter un `CPUID` juste au profit d'une mesure trop haute
    d'autant (la minuterie battrait 1 % trop lentement, ce que le
    scénario `tick-wall` tolère) ; (4) contrôle indépendant du TSC : le
    scénario `tick-wall` chronomètre à l'horloge de l'hôte 200 battements
    entre deux lignes (instant de lecture de chaque ligne relevé par le
    fil qui lit la sortie de QEMU) et exige 1,6 à 3 s pour 2 s attendues.
    Bornes asymétriques comme les écarts : une ligne lue en retard ou un
    battement perdu n'ajoutent qu'une fraction, une base de temps fausse
    d'un facteur 1,5 (ou d'un quart en trop vite) en sort ; relevé 2000 à
    2006 ms avec et sans KVM, la suite entière en parallèle, donc pas de
    scénario exécuté seul. Fréquence du TSC doublée à la main : `boot`
    passe, `tick-wall` échoue (4001 ms). Le chemin `CPUID` reste éprouvé
    par les seuls tests de l'hôte : QEMU 11.1 laisse la feuille 0x15 nulle
    avec KVM (même avec `tsc-frequency`), et sans KVM jusqu'à `level=0x16`.
  *Décisions du jalon 1.3, APIC local (0.2.21)* :
  - *8259 masqués sans condition* (ports `0x21` et `0xA1`, convention
    PC/AT, non vérifiée dans une spécification à jour), avant toute
    permission des interruptions, que la MADT annonce `PCAT_COMPAT` ou non :
    écrire le masque d'un contrôleur absent est sans effet, en oublier un
    présent laisserait arriver des interruptions sur les vecteurs 8 à 15
    (des exceptions).
  - *Adresse de l'APIC* : celle de la MADT (remplacement de type 5
    compris) doit égaler celle d'`IA32_APIC_BASE`, sinon panique ; aucune
    des deux n'est crue seule. Coût si un micrologiciel déplace l'APIC sans
    mettre la MADT à jour : refus de démarrer, décrit.
  - *x2APIC d'abord* (registres par MSR : pas de projection, pas de page
    non cachable, accès sérialisés) ; xAPIC à défaut, page des registres
    projetée à `XAPIC_BASE` (`0xFFFF_FFFF_F000_0000`), hors de la
    projection physique, non exécutable, non cachable par `PCD`+`PWT`
    (entrée 3 de la PAT, UC à la réinitialisation, SDM vol. 3A tableaux
    14-11 et 14-12) ; le noyau vérifie dans `IA32_PAT` que cette entrée est
    restée UC plutôt que de réécrire la PAT (réécrire exige de vider caches
    et TLB). Le scénario `no-x2apic` éprouve ce chemin avec et sans KVM.
    Ce qui n'est pas prouvé : que la page soit réellement non cachable
    (QEMU ne modélise pas les caches ; seul l'encodage est testé sur
    l'hôte).
  - *Relecture du registre du vecteur parasite* après activation : preuve
    que l'accès aux registres marche dans le mode retenu, à chaque
    démarrage.
  - *Vecteur parasite 255* : compté, sans fin d'interruption (SDM vol. 3A,
    13.9).
  - *Révisé en 0.3.4, entrées de la LVT, vecteurs et registres* :
    seule `LINT0` était masquée ; OVMF laisse `LINT1` en NMI non masquée,
    et un micrologiciel peut laisser active toute autre entrée (CMCI,
    capteur thermique, compteurs de performance, erreur) vers un vecteur de
    son choix. `init` masque désormais toutes les entrées qui existent
    (`basalte_apic::lvt_entries`, d'après le champ « Max LVT Entry » du
    registre de version, SDM vol. 3A, 13.4.8 et figure 13-8 : quatre
    entrées architecturales, puis performance, thermique, CMCI ; écrire le
    MSR d'une entrée absente est une faute en x2APIC, tableau 13-6) et les
    relit (`apic: LVT entry … not masked`). Coût : NMI de `LINT1` (bouton
    ou chien de garde d'une carte ancienne) perdues jusqu'à ce qu'un jalon
    les arme ; une NMI levée autrement reste décrite. Une broche d'IOAPIC
    laissée active par le micrologiciel peut viser tout vecteur de 16 à
    254 (0 à 15 sont illégaux pour un APIC, 13.5.2) ; depuis 0.4.11, toutes
    les broches des IOAPIC de la MADT sont masquées au démarrage (6.3,
    « IOAPIC masqués »). Pour toute source oubliée, `trap`
    lit le bit du vecteur dans l'ISR de l'APIC (`apic::in_service`) avant
    toute chose : une exception n'en met pas, une interruption acceptée
    si (13.8.4), une interruption parasite non (13.9). Une interruption en
    service sur un vecteur étranger (16 à 32, 255 : seul un périphérique
    dont le pilote écrit la donnée MSI la lève) est, depuis 0.6.13, comptée
    et close, le point d'entrée de 17, 21, 29 et 30 remplaçant le code
    d'erreur qu'elle n'empile pas (jusqu'à 0.6.12 : panique `unexpected
    interrupt (vector n) on an exception vector`, un pilote pouvait donc
    arrêter la machine ; relecture de 0.6.2 à 0.6.9, s1) ; un vecteur
    relevé sans acquittement, sans objet lié ou étranger est étranglé par
    la priorité de tâche de l'APIC jusqu'à l'acquittement, à défaut
    jusqu'au battement suivant : deux interruptions par battement au plus
    pour une ligne coincée, les fils avancent et le pilote fautif peut
    être tué (m5 ; limite : la classe 15, 240 à 255, ne se retient pas,
    il y faudra le remappage des interruptions de l'étape 2) ; le
    vecteur de la minuterie n'est un battement qu'en service (avant la
    prise en main de l'APIC ou par un `int` logiciel, interruption
    inattendue, et non plus un battement compté) ; depuis 0.6.6 (relecture
    finale du jalon 1.6, S1), la minuterie est sur le vecteur 254, au-dessus
    de toute la réserve des périphériques : une tempête de périphérique ne
    retarde jamais le battement. Coût : une lecture de l'ISR par trappe (un `rdmsr`
    en x2APIC, quelques dizaines de cycles), sans verrou. Scénarios
    `interrupt-17` (interruptions envoyées à soi par l'ICR sur 17, 21, 16,
    32 et 255), `irq-storm` et
    `early-vector-32`. Les accès aux registres prennent un
    `basalte_apic::Register`, qui ne se construit que dans la bibliothèque
    (décalage aligné dans la page, MSR de 0x800 à 0x83F) : l'argument de
    sûreté d'un accès vaut par construction, plus par la discipline de
    l'appelant.
  - *Tables ACPI* lues par la projection physique : RSDP, XSDT et MADT sont
    en mémoire `AcpiReclaimable` ou `AcpiNvs`, que la projection couvre ;
    chaque plage est vérifiée projetée avant d'être lue, si bien qu'une
    adresse hors de la mémoire vive est refusée (`not readable`) au lieu
    de fauter.
  *Décisions du jalon 1.3, minuterie (0.2.22)* :
  - *Étalonnage* : minuterie « une fois », masquée, partie de
    `u32::MAX`, diviseur 16 ; quatre fenêtres de 5 ms au TSC, chaque
    lecture du compte encadrée par deux `lfence; rdtsc` ; la fenêtre la
    mieux encadrée gagne (une préemption de la machine virtuelle pendant
    une lecture élargit son encadrement et l'écarte). Le compte qui ne
    décroît pas (masque qui arrêterait le décompte : le SDM ne dit pas
    explicitement qu'il continue) est une panique décrite.
  - *Contrôle des battements contre l'horloge de l'invité* : de
    l'armement au dixième battement, au TSC ; une erreur sur la fréquence
    du TSC se retrouve à l'identique dans l'étalonnage et dans la mesure
    et s'annule. *Révisé en 0.3.1* : le TSC de l'armement est lu *avant*
    l'écriture du compte initial qui démarre la minuterie (lu après, une
    pause de la machine virtuelle entre les deux raccourcissait la mesure
    et donnait une fausse panique « trop rapide », jamais remesurée). Dès
    lors, une pause, des battements perdus ou un gestionnaire servi en
    retard ne font qu'allonger une fenêtre ; un seul écart la raccourcit,
    d'une période au plus : un battement de la fenêtre précédente servi
    après la remise à zéro. Règle (`basalte_apic::check_ticks`) : aucune
    fenêtre hors bornes n'est un verdict à elle seule, d'un côté ou de
    l'autre ; la première fenêtre dans les bornes conclut, cinq fenêtres
    au plus ; si aucune ne l'est, le verdict est celui de la plus courte
    (la moins touchée par l'hôte, puisque l'hôte n'allonge). Une minuterie
    fausse de façon constante échoue donc toujours ; les bornes 80 et
    150 ms ne bougent pas. Coût si c'était faux : une minuterie un peu
    trop rapide dont une fenêtre serait allongée par l'hôte pile dans les
    bornes passerait ce contrôle-là ; un hyperviseur qui rattraperait des
    battements en rafale ne les avance pas sur leur grille, il ne fait
    qu'en retarder. Prouvé sur l'hôte par une minuterie simulée qui
    injecte une pause après l'armement, des battements perdus, un
    battement en retard. Pas de scénario exécuté seul.
  - *Gestionnaire de la minuterie* : un atomique compte, un autre garde le
    TSC du battement guetté, fin d'interruption écrite (0 : toute autre
    valeur fait fauter en x2APIC) ; ni allocation ni verrou ni attente
    (règle des gestionnaires).
  - *Attente* : `sti; hlt; cli` (la fenêtre d'une instruction après `sti`
    garantit qu'aucune interruption n'est servie avant `hlt`, SDM vol. 3A,
    7.8.1) pour le repos ; le contrôle de démarrage, lui, attend ses
    battements en boucle active bornée par le TSC (une seconde, depuis
    0.6.30) : une minuterie muette finit en panique décrite (`timer: no
    tick after …`, scénario `no-tick`), plus en gel dans `hlt`.
  - *Écart au plan* : le contrôle du verrou interruptions permises tourne
    après `timer: 10 ticks`, non avant `traps: ok` : il lui faut les 8259
    masqués, l'APIC et la minuterie. Le contrôle du chemin masqué reste à
    l'entrée du noyau.
  *Ce que les jalons 1.5 et 1.8 devront reprendre du jalon 1.3* (rien ne
  faute aujourd'hui ; écrit en 0.3.6 pour que ces jalons ne le
  redécouvrent pas) :
  - *1.5, `RSP0` du TSS* : `Tss::new` le laisse nul et `init_ist_stacks`
    réécrit le TSS entier par `write_volatile` ; changer `RSP0` à chaque
    fil exige une écriture du seul champ, sans toucher aux piles de
    secours.
  - *1.5, `swapgs`* : les points d'entrée n'en font aucun. Une trappe venue
    du niveau 3 se reconnaît à `frame.cs & 3` et doit faire `swapgs` à
    l'entrée et au retour ; les chemins IST (NMI, `#MC`, `#DF`) prennent
    la forme « paranoïaque » (lire `IA32_GS_BASE` plutôt que de se fier à
    `cs`), car ils peuvent tomber entre `swapgs` et le changement de pile.
  - *1.5, fautes en mode utilisateur* : `trap` panique sur toute exception ;
    une faute venue du niveau 3 est routée vers le processus (sa mort et
    sa notification de fin), jamais une panique du noyau.
  - *1.5, portes de niveau 0* : un `int3` ou un `int n` venu du niveau 3
    donne `#GP` ; c'est voulu (les appels système passent par `SYSCALL`),
    à garder ainsi.
  - *1.5, retour de trappe pour la préemption* : `basalte_trap_common`
    restaure depuis le `rsp` qu'il a passé à `trap`. Changer de fil sur un
    battement exige que `trap` rende la pile à reprendre (`mov rsp, rax`
    après l'appel) ; le chemin commun change, et le format du `TrapFrame`
    devient le contexte sauvé du fil.
  - *1.5, `TICKS`* : compteur global ; les structures par cœur arrivent en
    1.5 (ordonnanceur), le compte des battements y passe.
  - *1.8, tables par cœur* : GDT, TSS et piles IST sont uniques. Un cœur
    d'application qui ferait `ltr` sur le même descripteur prendrait `#GP`
    (bit « occupé ») ; deux NMI simultanées partageraient IST2. Chaque
    cœur aura son descripteur de TSS dans la GDT, son TSS et ses trois
    piles de secours (la région `IST_REGION_BASE` n'en réserve que trois
    en tout). L'IDT et l'atomique `MODE` de l'APIC restent partagés ; la
    page xAPIC, même adresse physique sur chaque cœur, n'a qu'une
    projection. `in_service` lit l'ISR du cœur courant : rien à changer.
  - *1.7* : les plages des tables ACPI sont gardées (`TABLE_RANGES`,
    0.3.3) pour être données en lecture seule à `init`.
- **Ordonnanceur** : préemptif, priorités fixes, tourniquet à priorité égale,
  une file par cœur. Structures par cœur dès le jalon 1.5, même si un seul
  cœur démarre avant 1.8.
- **Mémoire du noyau (jalon 1.2)** :
  - *Allocateur de trames : buddy binaire*, ordres 0 à 10 (4 Kio à
    4 Mio), dans la crate de logique `basalte-frame-alloc`, sans `unsafe`,
    testée sur l'hôte et sous Miri (dont des suites aléatoires tirées d'un
    générateur déterministe maison, sur des allocateurs de 512 à 5 111
    trames et pour tous les ordres, avec à chaque pas un contrôle
    d'intégrité des listes libres : liens symétriques, états, alignement,
    somme égale au compteur). La trame d'indice `i` est l'adresse
    physique `i × 4 Kio` ; un bloc d'ordre `k` est aligné sur sa taille, son
    compagnon est le bloc `i ^ 2^k`. Les métadonnées — 12 octets par trame :
    un octet d'état (réservée, intérieure, première trame d'un bloc libre
    ou alloué avec son ordre) et deux liens qui chaînent les listes libres
    par indice de trame (32 bits : 16 Tio au plus, `MAX_FRAMES`) — vivent
    dans un tampon fourni par l'appelant : la crate n'alloue rien et ne lit
    jamais une trame, si bien qu'aucune métadonnée n'est écrite dans une
    trame libre. Une région déjà donnée, non alignée ou hors des
    métadonnées, un ordre au-delà de 10, une libération qui ne désigne pas
    un bloc alloué à cet ordre (double libération comprise) sont refusés
    par une erreur typée, sans rien changer. Raison : fusion et découpage
    en temps logarithmique, blocs de 2 Mio disponibles pour des pages de
    2 Mio plus tard.
  - *Amorçage* : décidé par `plan_bootstrap` (`basalte-frame-alloc`, testé
    sur l'hôte). Chaque région `Usable` est arrondie vers l'intérieur aux
    pages entières (début vers le haut, fin vers le bas ; une région qui
    ne contient aucune page entière est ignorée, jamais une panique). La
    mémoire libre sous 1 Mio (`LOW_MEMORY_END`) n'est jamais donnée à
    l'allocateur général ni utilisée pour ses métadonnées : elle reste en
    réserve pour le code d'entrée en mode réel des autres cœurs
    (jalon 1.8). Métadonnées pour chaque trame jusqu'à la plus haute
    trame gérable, au début de la première région assez grande au-dessus
    de 1 Mio (accès par la projection physique, pages vérifiées
    inscriptibles avant la première écriture), puis chaque région donnée,
    moins les métadonnées. Si les métadonnées ne tiennent dans aucune
    région (mémoire très haute et clairsemée : 12 octets par trame jusqu'à
    la plus haute, d'un seul tenant), les plus hautes régions sont
    laissées de côté une à une jusqu'à ce qu'elles tiennent, et une ligne
    le dit (`frames: <k> usable frames (<n> MiB) left unmanaged, no room
    for their metadata`) plutôt qu'une panique ; la panique ne reste que
    s'il ne reste rien. Un second appel de `frames::init` panique avant
    toute écriture. Ligne `frames: <n> free of <m>` : ce que gère
    l'allocateur général.
  - *Trames mises à zéro à l'allocation* (`frames::alloc_zeroed`), jamais
    à la libération.
  - *Projections du noyau* : `kernel/src/vmm.rs` projette et retire des
    pages de 4 Kio dans les tables actives (`Mapper` sur la racine en
    service, tables manquantes prises dans l'allocateur ; `unmap` de
    `basalte-paging`, qui laisse les tables intermédiaires en place et
    refuse une adresse dans une grande page). W^X imposé par `Mapper::map`
    ; tout retrait est suivi d'`invlpg`. Un contrôle de démarrage silencieux
    (`check_remap`) projette, écrit, retire, reprojette sur une autre trame
    et relit : sans `invlpg`, il échoue sous QEMU (KVM et TCG). Deux règles
    de l'étape 1, décidées par `kernel_map_refusal` (`basalte-paging`, testé
    sur l'hôte) avant `Mapper::map`, refusent avec une erreur nommée
    (`VmmError::Refused`) :
    - *aucune nouvelle entrée de niveau 4 dans la moitié haute*
      (`new upper-half level-4 entry`). Les entrées de la racine qui
      existent à la fin du démarrage — image du noyau, pile et tas dans
      l'entrée 511, projection physique — sont définitives : chaque espace
      d'adressage à venir (jalons 1.4 et 1.5) recopiera ces entrées telles
      quelles, et partagera ainsi toutes les tables du noyau qu'elles
      désignent ; une entrée créée plus tard manquerait aux espaces déjà
      créés. Le noyau vérifie au démarrage, avant tout usage de la région
      du tas, que l'entrée de niveau 4 de sa première et de sa dernière
      page existe (`heap::check_top_level`, panique `heap: no level-4
      entry for <adresse>`). `vmm` agit sur la racine active ; il recevra
      la racine en paramètre (ou un type d'espace d'adressage) quand les
      racines des processus apparaîtront ;
    - *aucune projection exécutable* (`executable kernel mapping`) : W^X
      par entrée ne suffit pas, chaque trame donnée par l'allocateur étant
      aussi inscriptible par son alias de la projection physique. Les
      projections exécutables viendront au jalon 1.5, avec leur propre
      règle : la trame n'est inscriptible par aucun alias (celui de la
      projection physique rendu en lecture seule d'abord).
  - *Tas du noyau* : région virtuelle fixe `KERNEL_HEAP_BASE`
    (`0xFFFF_FFFF_D000_0000`, dans la dernière entrée de la racine,
    256 Mio au-dessus du sommet de la pile, hors de la projection physique
    qui s'arrête à `KERNEL_BASE`), de `KERNEL_HEAP_MAX` = 16 Mio. Logique
    dans la crate `basalte-heap` (sans `unsafe`, testée sur l'hôte et sous
    Miri) sur un trait `HeapMemory` (projeter, retirer une page, lire et
    écrire un lien) : classes puissances de deux de 16 octets à 2 Kio
    (taille et alignement compris), blocs libres chaînés par un lien écrit
    dans le bloc ; une classe vide prend une page neuve, jamais rendue.
    Au-delà de 2 Kio, ou pour un alignement de 4 Kio, des pages entières
    contiguës, au premier trou assez grand d'une table d'un bit par page
    (4 096 bits), projetées une à une à la demande et retirées à la
    libération. Un alignement au-delà de 4 Kio est refusé. Une demande
    impossible — alignement, région pleine, plus de trame — renvoie nul,
    sans rien laisser de projeté ni de réservé. Le noyau fournit
    l'enveloppe `GlobalAlloc` (`#[global_allocator]`) et utilise la crate
    `alloc` ; le gestionnaire d'échec d'allocation est celui par défaut,
    qui panique avec un message. Les tables de niveau 1 de toute la région
    sont créées au démarrage : ensuite, les trames que tient le tas sont
    exactement ses pages projetées. **La mémoire du tas n'est pas remise à
    zéro quand elle est réutilisée** (sémantique ordinaire de
    `GlobalAlloc::alloc`) : un bloc d'une classe rendu puis repris garde
    son ancien contenu, seul son lien est réécrit (les pages neuves, elles,
    viennent de trames mises à zéro). Règle : rien n'est jamais copié vers
    l'espace utilisateur depuis un bloc du tas qui n'a pas été entièrement
    initialisé (remplissage d'une structure, capacité libre d'un `Vec`) ;
    une copie passe par un tampon construit explicitement ou obtenu par
    `alloc_zeroed`. Autotest à chaque démarrage (blocs de
    chaque classe et d'un bloc de 5 pages, remplis et relus, `Vec` qui
    grandit — son tampon passe par `black_box` à chaque ajout, et les pages
    de son tampon final doivent être retirées à sa destruction —, tout rendu, trames libres revenues à leur valeur de départ
    moins les pages gardées), puis `heap: ok`. Les pointeurs rendus par
    `alloc` dans les autotests passent par `core::hint::black_box` : sans
    cela, le compilateur supprime une allocation dont le résultat ne sert
    qu'à une comparaison avec nul et la tient pour réussie (constaté : les
    scénarios d'épuisement échouaient ainsi).
  - *Épuisement éprouvé* : deux scénarios derrière des fonctionnalités du
    noyau. `oom` (`selftest-oom`) alloue toutes les trames libres jusqu'au
    refus, vérifie que le tas renvoie alors nul, rend tout et vérifie le
    compte et la fusion complète : le nombre de blocs libres de chaque
    ordre (`free_blocks`) doit être celui d'avant l'épuisement. `heap-guard` (`selftest-heap-guard`) alloue des blocs de
    1 Mio jusqu'au refus du tas, trames libres à l'appui, et vérifie que
    rien n'est projeté au-delà de la région.
  - *Grande mémoire éprouvée* : le scénario `big-memory` démarre le noyau
    ordinaire avec 8 Gio (32 fois les 256 Mio des autres scénarios) et
    exige des comptes de mémoire utilisable et de trames cohérents avec
    cette taille (`frames: <n> free of <m>`, `m` au plus les trames de
    8 Gio), `heap: ok` et `boot: ok` : les métadonnées de l'allocateur
    (12 octets par trame, 25 Mio ici) et la projection physique tiennent
    à cette échelle, avec et sans KVM (relevé en 0.2.13 :
    `frames: 2087673 free of 2087673`).
  - *Verrous* : un verrou tournant simple (`kernel/src/sync.rs`, type
    `SpinLock`), un par structure : console, allocateur de trames, tables
    du noyau, tas — un seul cœur jusqu'au jalon 1.8, interruptions
    masquées jusqu'au jalon 1.3. Ordre de prise : tas, tables, trames ; la
    console jamais sous l'un d'eux. **Règle des interruptions** : prendre un
    verrou enregistre `RFLAGS.IF` puis masque les interruptions (`cli`) ;
    le rendre libère le verrou puis remet le drapeau tel qu'il était
    (`sti` seulement s'il était levé). Un chemin entré interruptions
    masquées les garde donc masquées, et les gardes se rendent dans
    l'ordre inverse de leur prise. Conséquence pour le jalon 1.3 : un
    gestionnaire d'interruption n'interrompt jamais, sur son cœur, un code
    qui tient un verrou ; il pourrait donc allouer sans interblocage, mais
    le jalon 1.3 l'interdit (règle des gestionnaires, section
    « Interruptions ») et il ne doit jamais bloquer (ni attendre un
    événement, ni dormir). Contrôles de démarrage silencieux : à l'entrée
    (`sync::check_interrupt_masking`), interruptions masquées avant,
    pendant et après la tenue d'un verrou ; depuis le jalon 1.3, une fois
    la minuterie battante (`sync::check_interrupts_with_timer`), le chemin
    entré interruptions permises, deux verrous imbriqués, et un battement
    arrivé pendant la tenue servi seulement au rendu.
- **Pas de tas dans les chemins critiques** : messages et changements de
  contexte n'allouent pas.
- **Erreurs** : chaque appel système renvoie un code d'erreur d'une
  énumération unique définie dans `lib/abi`. Le noyau ne panique jamais sur
  une entrée utilisateur ; une panique du noyau est un bogue.
- **Mort d'un processus** : le créateur lie, à la création, une seule
  `Notification` de fin au `Process`. Quand le processus se termine ou
  commet une faute, le noyau le détruit, signale cette notification, et la
  cause se lit avec `process_status`. La notification est signalée à la
  fin du démontage, quand le quota est revenu au parent (décision 33). Un
  processus pas encore démarré dont la dernière poignée est fermée meurt
  tué, ses fils garés avec lui : plus personne ne pourrait le démarrer. Les appelants bloqués sur un `Endpoint`
  qui n'a plus aucun détenteur `RECEIVE` reçoivent l'erreur `PeerClosed`.
- **Relance sans recâblage** : c'est `init` qui crée les `Endpoint` des
  services et qui en garde une poignée. À la relance, il redonne le droit
  `RECEIVE` au nouveau processus ; les poignées des clients restent valides.
- **Fait au jalon 1.8, tâches 1 et 2 (0.7.2).** `KERNEL` est un verrou
  à tickets, servi dans l'ordre d'arrivée (verrou sans file depuis 0.17.3 :
  sous un hyperviseur qui suspend le cœur suivant dans la file, tous les
  autres l'attendaient ; rendu, il va désormais au premier cœur qui le
  voit libre), et le temps passé à
  l'attendre est compté dès qu'un second cœur est en service. Après
  `timer: 10 ticks…`, le noyau démarre les autres processeurs et écrit
  `smp: <n> cpus online, tsc skew < <k> us` (`smp: 1 cpu online` sur un
  seul) ; la ligne `spec:` finit par `, stibp <on|off|eibrs>`. Les
  autres cœurs restent au repos : ordonnancement, arrêt sur panique et
  invalidation des TLB entre cœurs sont les tâches 3 à 5.
- **Verrouillage** : au jalon 1.8, un verrou unique protège l'état des
  objets et des capacités (`KERNEL`, posé dès le jalon 1.4) ; tout le reste
  est par cœur, et l'attente du verrou est mesurée (décision 38). Un
  verrouillage plus fin n'est introduit que si les mesures le justifient. La
  cible de 1 µs vaut pour un aller-retour sur un même cœur.
- **Les fils sur tous les cœurs (0.16.0).** Le code des processus tourne
  en parallèle ; le noyau reste sérialisé par `KERNEL`.
  - *Files et placement.* Une file par cœur (`basalte_cap::CPUS` = 16),
    dans `basalte-cap`. Le fil courant d'un cœur qui cède (appel ou
    battement) sans autre fil en file ici y reste (le déplacer coûtait
    une interruption et un réveil par cession : 1,7 µs au lieu de 0,4 par
    changement de fil). Sinon, un fil rendu prêt va à son dernier cœur
    s'il se repose, sinon à un cœur au repos, sinon à son dernier cœur, sinon à un
    cœur en service à la file vide, sinon au cœur appelant
    (`Kernel::place`). Un cœur dont la file est vide vole la tête de la
    meilleure bande d'un autre (`steal`, compté par cœur). Le cœur du fil
    (`T_CPU`, plus un) est noté à la mise en file, à l'élection et au
    passage direct. Aucune affinité offerte (rien ne la demande).
  - *Les fils de la racine restent au cœur 0* : la fin d'`init` repasse
    par le contexte de `run_user` du cœur 0. Jamais volés, jamais choisis
    pour un passage direct ailleurs.
  - *Réveil.* Un fil mis dans la file d'un autre cœur le réveille par une
    interruption de replanification (vecteur 251) ; un cœur au repos
    s'annonce sous le verrou (`IDLE`) avant de dormir, et n'est plus
    compté au repos dès qu'on le réveille (deux fils prêts de suite ne
    vont pas au même cœur).
  - *Ce qui est global.* Roues des échéances et des groupes de budget,
    battements comptés, listes de travail du démontage, de la révocation
    et de la fermeture : une par noyau. Chaque battement de chaque cœur
    sert les échéances dues ; un cœur au repos donne son temps à la liste
    de travail.
  - *Démontage pendant qu'un fil tourne ailleurs.* La phase des fils
    attend un fil `TS_RUNNING` sur un autre cœur : ce cœur est réveillé,
    le démontage rend la main sans rien défaire et le processus passe en
    queue de liste. Le fil finit à sa prochaine entrée dans le noyau
    (`ensure_alive`, et sous le verrou même qui sert un appel : aucune
    fenêtre où un appel d'un mourant serait servi). L'espace n'est retiré
    qu'à la fin de cette phase (avant 0.16.0, dès la mise à mort : sous un
    fil qui tournait encore ailleurs, la vue utilisateur disparaissait).
  - *Invalidation entre cœurs (vecteur 252).* Toute traduction retirée
    ou réduite, et toute levée de sceau (un alias rendu inscriptible : une
    entrée en lecture seule gardée ailleurs ferait fauter l'écriture,
    SDM vol. 3A, 4.10.4.3), marque l'invalidation due ; avant de rendre une trame, et avant de
    rendre le verrou, le cœur demande à chacun des autres de vider sa TLB
    (`CR4.PGE` basculé deux fois : tous les PCID, entrées globales
    comprises) et attend leurs accusés. Un espace retiré l'est aussi
    partout : le cœur qui l'a encore dans `CR3` revient à la racine du
    noyau. Un cœur qui attend un verrou sert les demandes qui lui
    arrivent (pas d'interblocage entre deux demandeurs). Les caches de
    PCID, les PCID périmés et le dernier espace chargé sont par cœur ;
    évincer un espace le fait dans tous.
  - *État étendu.* L'état chargé est par cœur ; il est rangé avant que
    le verrou ne soit rendu par le cœur qui quitte le fil, pour qu'un
    autre cœur qui l'élit ne le lise jamais périmé.
  - *Faute devancée.* Deux fils d'un processus peuvent fauter ensemble
    sur la même page paresseuse : le second trouve l'entrée posée et
    reprend si elle permet l'accès (`aspace::taken_before`), sinon c'est
    une violation de droits.
  - *Périphériques.* Seul le cœur 0 les sert (portes, étranglement,
    IOAPIC sous un verrou `IOAPIC`). Un pilote qui acquitte depuis un
    autre cœur fait recharger la priorité de tâche du cœur 0 par une
    interruption de replanification. Le périphérique simulé des appels de
    débogage (`interrupt_trigger`), déclenché d'un autre cœur, est servi
    sur place par le même code et livré à la sortie de l'appel ; un
    vecteur que l'étranglement retiendrait à l'APIC du cœur 0 attend,
    comme à l'APIC, que la priorité baisse.
  - *`cpu_count()`* et `system_stats` disent les cœurs qui servent des
    fils ; `system_stats` se lit par cœur.
- **Miri** : seul outil autorisé à utiliser nightly pendant l'étape 1,
  version figée, lancé par `cargo xtask check`. Le système livré se compile
  en stable ; la règle amendée de 4.7 (étape 4) n'ajoute que la boucle
  rapide de `std`.
- **Affichage** : à l'étape 1, uniquement le port série. Le tampon
  d'affichage UEFI est transmis à `init` comme capacité `Memory`, mais rien
  ne dessine dedans avant l'étape 2.
- **Objets et capacités (jalon 1.4) : décisions prises en le réalisant**,
  là où le plan laissait un choix ou se révélait faux ; chacune avec son
  coût si elle est fausse.
  - *`Error` sans `Ok`* : le plan range « 0 `Ok` » dans `basalte_abi::Error`.
    Le succès est la constante `SUCCESS` (0) et `Error` ne compte que les
    codes 1 à 16 : un appel rend `Result<_, Error>`, et aucune « erreur
    succès » n'est représentable (qualité). Coût : aucun sur le registre
    `rax`, qui porte les mêmes nombres.
  - *Genre `Firmware` élargi* : le plan y range les services d'exécution
    (code et données), la mémoire défectueuse et le code PAL (types UEFI
    5, 6, 8 et 13, vérifiés sur l'énumération `EFI_MEMORY_TYPE` d'EDK2,
    `MdePkg/Include/Uefi/UefiMultiPhase.h` ; le site de la spécification
    UEFI a refusé la lecture). La mémoire persistante (14) et la mémoire
    non acceptée (15) y vont aussi (sécurité : la première porte des
    données durables, la seconde ne doit pas être touchée avant
    acceptation). Coût : un futur pilote de mémoire persistante demandera
    un amendement. `EfiReservedMemoryType` (0) et la MMIO (11, 12) restent
    `Reserved`, donc dérivables : OVMF y range l'ECAM. (Révisé en 0.4.1 :
    le type 0 passe dans `Firmware` ; puis en 0.4.12 : genre
    `FirmwareReserved`, dérivable seulement là où la MCFG désigne l'ECAM.)
  - *Bornes de l'espace utilisateur* (`basalte-abi`) : projections permises
    de `USER_START` = 64 Kio à `USER_END` = `0x7FFF_FFFF_F000` (exclu) ;
    les 64 premiers Kio (pointeur nul ou presque) et la dernière page sous
    le trou canonique (retour `sysret` vers une adresse non canonique)
    ne sont jamais projetés. Coût : 64 Kio et une page d'adresses perdus.
  - *Pages partielles du slab en liste* : le plan promettait « au plus une
    page partielle par classe et par compte ». C'est faux dès que les
    libérations sont quelconques (deux objets survivants dans deux pages
    font deux pages partielles) ; l'empêcher demanderait de déplacer des
    objets, donc de changer leurs adresses. Chaque classe tient la liste
    doublement chaînée de ses pages qui ont une case libre ; une page
    pleine en sort, une page vide est rendue et remboursée aussitôt. La
    fragmentation reste à la charge du compte qui la cause, bornée par son
    quota (sécurité inchangée). Coût : jusqu'à une page par objet vivant
    dans le pire cas, payé par le compte fautif seul.
  - *En-tête de page de 64 octets* : liens, tête des cases libres, nombre
    de cases prises, classe ; les cases suivent, alignées sur 64 octets
    (63 objets de 64 octets par page, 15 de 256, 1 de 2 048). Retrouver la
    page d'un objet est un masque d'adresse. Coût : 64 octets par page.
  - *Mémoire vue par mots* : `basalte-slab` (et les crates qui en dépendent)
    ne lit et n'écrit la mémoire physique que par mots de 64 bits
    (`PhysMem`) et ne prend ses trames que par `FrameSource` : la logique
    reste sans `unsafe`, et les tests de l'hôte comme Miri l'exécutent sur
    une machine simulée qui panique à tout accès hors d'une trame prise.
    Coût : des objets décrits par décalages de mots plutôt que par des
    structures Rust ; le noyau n'implémente que les deux traits.
  - *Processeurs annoncés* : la réserve du noyau compte 18 pages par
    processeur de la MADT ; `basalte-acpi` compte les structures « Processor
    Local APIC » (type 0, 8 octets) et « Processor Local x2APIC » (type 9,
    16 octets) dont le drapeau `Enabled` ou `Online Capable` est levé
    (disposition vérifiée sur `Acpi65.h` d'EDK2 ; le site de l'ACPI a
    refusé la lecture). Une structure de processeur d'une autre longueur
    rend la MADT invalide. Coût si un micrologiciel décrit un processeur
    par les deux structures : 18 pages de réserve en trop.
  - *`Kernel` et appels système dans `basalte-cap`* : le plan place le type
    `Kernel` dans le noyau. Il est générique sur la machine
    (`PhysMem` + `FrameSource`) et vit dans `basalte-cap`, avec toutes les
    fonctions `sys_*` ; le noyau ne garde que `KERNEL:
    SpinLock<Option<Kernel<KernelMachine>>>` et l'implémentation des deux
    traits. Raison : chaque règle d'autorité est exécutée par les tests de
    l'hôte et Miri, pas seulement par l'autotest (qualité, sécurité) ; le
    noyau grandit moins. Coût : `basalte-cap` dépend de `basalte-slab` et de
    `basalte-quota`, et sera la plus grosse crate de logique.
  - *Objet `Process` payé par son créateur ; quota minimal 3* : le plan
    compte l'objet dans le quota de l'enfant (minimum 4). L'objet porte
    le compte de l'enfant et doit lui survivre tant que ce compte n'est pas
    vide : payé par l'enfant, il serait sa propre dette. Il est donc pris
    dans les pages de slab de l'appelant, et le minimum devient 3 pages
    (répertoire, première page de cases, racine de l'espace d'adressage ;
    4 au jalon 1.5 avec la paire de racines de l'isolation des tables).
    Coût : 160 octets de slab de plus à la charge du créateur.
  - *Poignée de soi hors de la liste* : la poignée d'indice 1 (et toute
    poignée d'un processus dans sa propre table) n'entre ni dans la liste
    des poignées de l'objet ni dans leur nombre ; sinon un processus sans
    autre poignée ne mourrait jamais. Sa table la vide à sa mort. Coût :
    une comparaison à l'insertion et au vidage.
  - *Morts en boucle* : un objet qui doit mourir entre dans une liste
    d'attente (un mot de l'en-tête commun, qui fait 40 octets) vidée en
    boucle à la fin de chaque appel ; détruire le haut d'une chaîne de
    processus ne fait jamais d'appel récursif (sécurité : la pile du noyau
    est bornée, la profondeur de l'arbre ne l'est que par les quotas).
    Coût : 8 octets par objet.
  - *Étiquette cachée sans preuve* : `handle_info` lève le bit « étiquette
    cachée » pour toute poignée d'`Endpoint` dont l'étiquette n'est pas
    prouvée, qu'elle soit nulle ou non : son existence même ne fuit pas.
    Une preuve qui n'est pas une poignée valide rend `InvalidHandle` ; une
    preuve valide d'un autre objet ou sans `RECEIVE`/`MANAGE` cache
    l'étiquette. Coût : aucun.
  - *Erreurs de `handle_duplicate`* : `SET_TAG` sur un autre type qu'une
    `Endpoint` rend `WrongType` ; une étiquette non nulle sans `SET_TAG`,
    `InvalidArgument` (jamais ignorée en silence) ; des droits hors de ceux
    du type, `InvalidArgument` ; au-delà de ceux de la source ou sans
    `DUPLICATE`, `AccessDenied`. Coût : aucun.
  - *`process_create` dès la tâche 3, autotest dès la tâche 3* : la liste
    des poignées n'a de sens qu'entre deux tables ; `process_create` (sans
    espace d'adressage, ajouté à la tâche 5) arrive donc avec la table des
    poignées, et l'autotest `caps: ok` dès cette tâche, chaque tâche
    suivante y ajoutant ses vérifications. Une copie de poignée entre deux
    tables faite par le noyau (`copy_handle`, base du `process_grant` du
    jalon 1.5) sert à l'autotest. Coût : aucun.
  - *Place de l'arène DMA* : `Bootstrap::with_arena` (au lieu d'un
    argument de `plan_bootstrap`, que ses tests et le noyau appellent
    déjà) la prend à la plus basse adresse alignée sur 2 Mio de la
    première part donnée à l'allocateur qui la contient, au-dessus de
    1 Mio et après les métadonnées ; `Bootstrap::pieces` donne la région
    privée de l'arène. Raison : une adresse basse laisse leur chance aux
    périphériques qui ne savent adresser que 32 bits.
  - *Sans place pour l'arène, démarrage sans elle* (écart au plan, qui
    prévoyait la panique `dma: no 16 MiB contiguous region`) : les
    scénarios `truncate` et `unmapped` démarrent volontairement sur une
    carte réduite à quelques Mio, et leur raison d'être est que le système
    démarre quand même. Le noyau écrit `dma: none, no 16 MiB contiguous
    region`, n'installe pas d'arène (l'indice 3 de la racine reste vide)
    et l'autotest saute ses vérifications de l'arène. Coût : une machine
    réelle sans arène démarre mais ses pilotes DMA seront refusés au
    jalon 1.7, au lieu d'un refus de démarrer ; le scénario `boot` exige
    l'arène, donc une régression sur la machine de test reste vue.
  - *Arène tenue par le noyau, sans `EXECUTE`* : l'objet `Arena` porte une
    référence du noyau (il ne meurt jamais, `object_destroy` n'en vide
    que les poignées) ; sa poignée de départ porte tous les droits d'une
    `Memory` sauf `EXECUTE` (un tampon de périphérique n'est jamais du
    code). Coût : aucun.
  - *Fenêtres rapportées à la source* : une fenêtre d'une fenêtre désigne
    directement la mémoire anonyme d'origine, décalages cumulés ; elle ne
    tient que celle-ci. Une chaîne de fenêtres ne coûte donc jamais plus
    qu'un pas pour trouver une trame. Coût : aucun.
  - *Exclusions contrôlées à chaque dérivation d'un `Device`*, pas
    seulement depuis la racine : une plage déjà sûre le reste, et le
    contrôle (recherche dichotomique dans 128 plages au plus) ne coûte
    presque rien. Coût : aucun.
  - *Objet `Memory` anonyme payé par le compte désigné* : comme ses pages,
    au compte nommé par `memory_create` (sinon le créateur paierait une
    case de slab pour une mémoire dont il ne porte pas la charge) ; une
    dérivée est payée par l'appelant. Coût : aucun.
  - *Pages prises par `Kernel::back_page`* (par poignée depuis 0.4.2) : le
    chemin que la faute de page du jalon 1.5 empruntera ; les nœuds de l'arbre et la trame sont pris
    sans nouveau débit (déjà promis). Coût : aucun.
  - *Indices figés des capacités de départ* : `insert_at` pose une
    poignée à un indice figé de la racine. Depuis 0.4.4, les indices 1 à 7
    sont réservés à la création de la racine (voir les corrections de
    0.4.1 et suivantes).
  - *Parcours des tables des processus dans `basalte-cap`*, pas par le
    `Mapper` de `basalte-paging` : celui-ci emprunte séparément l'allocateur
    et l'accès aux tables, alors qu'ici les deux passent par la même
    machine et que chaque table est débitée à un compte ; il ignore aussi
    `WC`. L'encodage des entrées (`pte`, indice PAT = 4·PAT + 2·PCD + PWT,
    SDM vol. 3A, 14.12.3, table 14-11) est dans `basalte-memobj`, testé sur
    l'hôte. Coût : une quarantaine de lignes de parcours en double.
  - *Pages présentes dès `memory_map`* jusqu'au jalon 1.5, qui n'a pas
    encore de faute de page utilisateur : les trames, déjà débitées à la
    création, sont seulement prises plus tôt. Coût : `memory_map` en
    O(pages), borné depuis 0.4.5 (`MAX_MAP_PAGES`).
  - *Tables et projections payées par le processus dont c'est l'espace*,
    pas par l'appelant : ce sont ses structures, rendues à sa mort.
    Depuis 0.4.5, l'appelant doit avoir `MAP` et `MANAGE` sur ce
    processus s'il n'est pas lui-même (voir les corrections de 0.4.1 et
    suivantes).
  - *Tables intermédiaires gardées jusqu'à la mort* (jusqu'à 0.4.4) :
    `memory_unmap` ne rendait que les entrées. Depuis 0.4.5, les tables
    devenues vides sont rendues.
  - *`memory_unmap` par projections entières* : une plage qui coupe une
    projection est refusée (`InvalidArgument`), les trous sont ignorés.
    Pas de découpe d'enregistrement : plus simple et sans allocation au
    retrait. Coût : un programme retire ce qu'il a projeté, pas un
    morceau.
  - *Accès sans lecture refusé* (`InvalidArgument`) : une page x86
    présente se lit toujours ; promettre « écriture seule » serait faux.
  - *Invalidation de la TLB par `Machine::invalidate`*, après chaque
    entrée retirée ou réduite ; le noyau n'invalide que si l'espace est
    actif sur le cœur courant (un seul cœur). Le jalon 1.8 y ajoutera
    l'invalidation sur les autres cœurs. Depuis 0.4.3, la branche de
    l'espace inactif est écrite et justifiée (voir les corrections
    de 0.4.1 et suivantes).
  - *État `PROCESS_CREATED` = 0* dans `basalte-abi`, seul état avant le
    jalon 1.5 ; le processus racine a aussi son espace (celui d'`init`).
  - *PAT* : l'entrée 4 passe à `WC` par `wrmsr`, `wbinvd`, vidage de la
    TLB par bascule de `CR4.PGE` (entrées globales et caches des
    structures de pagination, SDM 5.10.4.1), relecture ; aucune page
    n'emploie encore l'entrée 4. Pas d'alias `WC` d'une page cachable :
    la racine des périphériques exclut la mémoire vive et la projection
    physique exclut ce qui n'en est pas (règle de 14.12.4). Coût : un
    `wbinvd` au démarrage.
  - *Pas de racine des périphériques sur une carte incomplète* : carte
    tronquée ou mémoire vive rendue `Reserved` par le chargeur, une région
    de mémoire vive pourrait passer pour un périphérique ; de même au-delà
    de 128 plages exclues après fusion. Le noyau l'écrit (`devices: none,
    memory map incomplete` ou `… too many excluded ranges`) et démarre.
    Coût : aucun pilote sur une telle machine (les scénarios `truncate` et
    `unmapped` le montrent).
  - *Exclusions* : toute région dont le genre n'est pas `Reserved`
    (liste positive depuis 0.4.1 ; avant : `is_ram_like` et `Firmware`),
    page d'`IA32_APIC_BASE` (même en x2APIC, où elle ne sert pas), arène
    (déjà dans `Usable`, ajoutée pour ne pas dépendre de la carte).
  - *`MAXPHYADDR` sans la réduction de TME* : une page au-delà de la
    largeur réduite ferait fauter son processus au jalon 1.5, pas le
    noyau. Coût : une racine un peu plus large que l'utile.
  - *Racine des interruptions sans `RECEIVE`* (une racine ne se lie
    pas) ; vecteur pris seulement après le débit de l'objet (un refus de
    quota ne consomme pas de vecteur) ; identifiant APIC du cœur 0 lu dans
    son registre au démarrage. `basalte-cap` dépend de `basalte-apic` pour
    l'encodage MSI (une seule définition, testée).
  - *Capacités de départ à leurs indices figés* (2, 3, 5) : `insert_at`
    refuse une case occupée (`Busy`), et un objet tenu par le noyau qui
    n'a pas trouvé sa place meurt aussitôt. Ordre libre depuis 0.4.4.
  - *Scénario `quota-exhaust`* : le processus reçoit tout ce que la
    racine peut donner et prend ses pages par `Kernel::back_page`
    (512 pages par `Memory`, puis de moitié en moitié jusqu'à une). Ce
    qu'il prouve : chaque page promise a sa trame, le quota refuse avant
    l'allocateur. Les coûts (création, recherche, destruction par poignée)
    sont mesurés dans la même variante, pour ne pas en compiler une de
    plus. Depuis 0.4.7, la réserve du noyau et les valeurs des coûts sont
    aussi vérifiées (voir les corrections de 0.4.1 et
    suivantes).
  - *Coût de la révocation, mesuré* (0.3.14, 256 Mio, une table, cases
    chaudes dans le cache) : destruction d'un objet tenu par 1 001
    poignées, 2 à 3 ns par poignée sous KVM, 29 ns sans KVM (estimation
    du plan : 20 ns) ; création d'une `Endpoint` 20 ns, recherche d'une
    poignée 1 à 2 ns. Poignées réparties sur des tables froides : non
    mesuré, le coût par poignée y serait celui d'un défaut de cache.
  - *Tailles des objets vérifiées à la compilation du noyau* (`const`
    asserts : `Process` ≤ 512, `Memory` ≤ 128, `Endpoint` ≤ 128,
    `Interrupt` ≤ 64, projection ≤ 64) ; `Thread` et `Notification`
    arrivent au jalon 1.5.
  - *Partie noyau de la tâche 2 reportée à la tâche 3* : le compte racine
    et les objets sur pages de slab n'ont aucun appelant avant la table
    des poignées ; les écrire seuls aurait livré du code mort. La tâche 2
    livre les deux crates et le compte des processeurs ; la tâche 3 les
    branche dans le noyau.
- **Corrections du jalon 1.4 (0.4.1 et suivantes)** —
  chacune avec sa décision et son coût.
  - *La racine des périphériques se projetait telle quelle* (0.4.0,
    critique) : sa poignée portait `READ`, `WRITE` et `MAP`, et
    `memory_map` ne consultait pas les exclusions ; `memory_map(racine,
    soi, racine des périphériques, va, trame du noyau, 1, RW)` réussissait
    — toute la mémoire vive, le noyau, ses tables, l'APIC local étaient à
    portée. Corrigé deux fois : (1) genre `DeviceRoot`, poignée réduite à
    `DUPLICATE | TRANSFER | MANAGE`, aucune trame (`AccessDenied`) ; une
    dérivation de la racine crée un nouvel objet `Device` qui reçoit les
    droits demandés parmi `DEVICE_RIGHTS` (`READ`, `WRITE`, `MAP`,
    `DUPLICATE`, `TRANSFER`, `MANAGE` ; jamais `EXECUTE` ni `DMA`) : la
    racine est une fabrique, l'autorité qu'elle donne est celle qu'elle
    représentait déjà (toute la MMIO), mais elle ne touche plus aucune
    table de pages ; (2) le contrôle des exclusions est en un seul lieu,
    `Kernel::device_range`, par où passent toute dérivation d'un `Device`
    ou de la racine et toute trame de périphérique donnée à une table de
    pages (`Kernel::frame_at`, seul chemin d'une `Memory` vers une
    entrée). Fonctions qui font d'un objet une adresse physique ou une
    projection, et leur contrôle : `frame_at` (`Anonymous`/`Window` :
    trames de l'allocateur ; `Device` : `device_range` ; `DeviceRoot` :
    refus ; `Arena` : l'arène, exclue de la racine ; `ReadOnlyRam` :
    aucun créateur avant le jalon 1.5), `sys_memory_derive` (`Device`,
    `DeviceRoot` : `device_range` ; `Arena` : sous-plage de l'arène ;
    `Anonymous`/`Window` : fenêtre, pas d'adresse), `sys_memory_physical`
    (`Arena` seule), `back_page` (`Anonymous`/`Window` seules). Preuves :
    l'attaque exacte refusée (test de l'hôte et autotest `caps: ok`, sur
    une page de l'allocateur et sur la racine des tables du noyau), une
    `Memory` de périphérique posée à la main sur une plage exclue jamais
    projetée, et une propriété : suites aléatoires de dérivations,
    projections, protections et retraits sur la racine et ses dérivées,
    aucune trame atteinte par une table dans une plage exclue. Coût : un
    genre de plus ; une recherche dichotomique par page projetée de
    périphérique.
  - *`EfiReservedMemoryType` dérivable* (0.4.0) : de la mémoire vive que
    le micrologiciel garde (reprise de veille, mémoire volée d'un
    processeur graphique intégré) restait à portée d'un pilote.
    `BootInfo` version 8 : le type 0 et tout type inconnu (OEM 0x70000000
    et plus, système 0x80000000 et plus, à venir) sont `Firmware`, exclus
    ; seuls `EfiMemoryMappedIO` (11) et `EfiMemoryMappedIOPortSpace` (12)
    sont `Reserved`, dérivables, avec les adresses absentes de la carte
    (où se trouvent d'ordinaire les BAR PCI). Le noyau exclut par liste
    positive (tout genre autre que `Reserved`). Observé sous OVMF (q35,
    carte relevée en 0.4.1) : l'ECAM à `0xE0000000` (256 Mio) est de type
    0, donc désormais exclue ; la mémoire flash à `0xFFC00000` (4 Mio)
    est de type 11. Coût : le jalon 1.7 devra rendre l'ECAM dérivable par
    une autorisation explicite tirée de la table ACPI `MCFG` (plage retirée
    des exclusions), au lieu de la trouver dans la carte. (Fait dès
    0.4.12 : « ECAM tirée de la MCFG », plus bas.)
  - *Un processus mort restait appelant et destination* (0.4.0) : `kill`
    rendait la table et le répertoire mais laissait la liste des cases
    libres et le prochain indice ; un processus détruit par une poignée de
    lui-même (ce que fera `process_grant` au jalon 1.5) écrivait ensuite
    dans des trames rendues, ou lisait la page physique 0 comme
    répertoire ; la construction d'un processus qui échouait à sa
    première trame faisait de même. Décision : un processus mort est
    inutilisable par construction. `ProcessRef` (type opaque, fabriqué
    par `basalte-cap` seule : `Kernel::root`, `Kernel::process_of` ; depuis
    0.4.9, elle tient son processus, voir plus bas) désigne
    l'appelant de toute entrée publique, qui le résout par `Kernel::live`
    (`BadState` s'il est mort) ; un processus cible l'est par
    `Kernel::target`, sauf pour `process_status`, qui lit un mort. Défense
    en profondeur : `insert`, `new_record` et `charge` (donc `take_frame`)
    refusent un mort ; `kill` remet la liste et l'indice à zéro et saute
    un répertoire nul ; le parcours des tables s'arrête sur un espace nul.
    Un processus peut se détruire lui-même (c'est sa sortie) : ses appels
    suivants sont refusés, le fil qui le tient (jalon 1.5) le fait sortir.
    Preuves : l'attaque exacte suivie de chaque appel système (`BadState`
    partout, aucun accès hors trame sur la machine simulée), l'échec de la
    construction à chacune de ses trois trames, et la propriété des
    poignées étendue aux processus morts comme appelants et destinations
    (le noyau tient chaque processus créé, comme ses fils le feront).
    Coût : un test de drapeau par entrée et par destination.
  - *Frontière de confiance en type* : l'interface publique de
    `basalte-cap` ne prend plus d'adresse brute d'objet : `machine`,
    `Cap::object`, `Cap::slot`, `drain`, `lookup_as` deviennent internes ;
    `lookup`, `account`, `translate`, `copy_handle` prennent des
    `ProcessRef` ; `back_page` prend une poignée `Memory` (`READ` exigé).
    Le noyau lit et écrit ses pages d'essai par sa propre machine. Coût :
    aucun à l'exécution.
  - *`SAFETY` de `KernelMachine`* : le commentaire disait que `basalte-cap`
    ne lisait que ses trames ; il lit aussi la racine des tables du noyau
    (trame `Loader`, moitié haute copiée). Commentaire exact : trames
    prises (`Usable`), racine du noyau (`Loader`, lue seulement), jamais un
    mot nul ou périmé suivi (corrigé en 0.4.2), les deux genres projetés
    inscriptibles pour toute la vie du noyau.
  - *Un espace mourait sans être retiré* (0.4.0) : à la mort d'un
    processus, ses tables et les pages qu'il projetait revenaient à
    l'allocateur sans qu'aucune traduction ne soit invalidée ;
    `invalidate` ignorait les espaces inactifs. Décision : nouvelle
    obligation de la machine, `Machine::retire_space(racine)`, appelée au
    début de `kill`, avant toute trame rendue (table des poignées, tables
    de pages, pages projetées) : après l'appel, aucun cœur ne garde de
    traduction ni de structure en cache passant par cet espace. Le noyau :
    si l'espace est actif, le cœur charge la racine du noyau (`CR4.PCIDE`
    nul : l'écriture de `CR3` invalide toutes les entrées non globales et
    les caches de structures du PCID 000H, SDM vol. 3A, 4.10.4.1) ;
    inactif, rien n'est en cache pour la même raison, les pages
    utilisateur n'étant jamais globales. `objects::init` vérifie que
    `CR4.PCIDE` est nul. Preuves : test de l'hôte (journal : retrait avant
    la première trame rendue), autotest `caps: ok` (le cœur charge
    l'espace d'un processus qui est détruit, il doit être revenu à la
    racine du noyau). Coût : une lecture de `CR3` par mort de processus.
    **Ce que les PCID exigeront (jalon 1.5)** : un espace inactif garde
    alors ses traductions marquées de son PCID ; `invalidate` sur un
    espace inactif devra employer `INVPCID` adresse individuelle (type 0)
    sur son PCID, ou marquer ce PCID à vider au prochain chargement
    (chargement de `CR3` avec le bit 63 nul) ; `retire_space` devra vider
    le PCID (`INVPCID` contexte unique, type 1) avant de le rendre au
    cache de 8 PCID du cœur ; un PCID repris pour un autre espace sera
    toujours vidé au chargement. **Plusieurs cœurs (jalon 1.8)** : les
    deux opérations devront joindre chaque cœur où l'espace a pu être
    actif depuis son dernier vidage, et attendre leur accusé avant de
    rendre la moindre trame.
  - *Zone XSAVE rendue sous l'état chargé* (0.4.61, relecture du jalon
    1.5, C1) : un fil sorti sans finir (battement, `thread_yield`,
    attente) garde son état étendu dans les registres ; `run_next` sert le
    démontage et l'élection avant de le ranger. Si un ancêtre de ce fil
    venait d'être tué, `reap` (ou `thread_pick`, fil d'un mourant) finissait
    le fil et rendait sa zone XSAVE ; le `XSAVEOPT` suivant (`switch_to` ou
    `park`) écrivait dans la case rendue (lien du slab, ou trame rendue).
    Décision : nouvelle obligation de la machine,
    `Machine::forget_thread_state(zone)`, appelée par `end_thread` avant de
    rendre la zone, quel que soit le chemin qui finit le fil ; le noyau
    oublie l'état chargé s'il est le sien (`context::forget_area`). Garde :
    `free_frame` panique si la trame rendue porte l'état chargé. Autres
    pointeurs du noyau vers un objet que `reap` peut rendre, examinés :
    racine de l'espace actif et `LAST_SPACE` (`retire_space`), case PCID
    (`pcid::evict`), fil courant (`CURRENT` vide pendant `run_next`),
    `B_FRAME_END` (cadre du fil sorti, jamais lu avant la sortie suivante,
    qui le récrit), base de `FS` (valeur dans un MSR, pas un pointeur),
    pile du cœur (au cœur, pas au fil), tampon de messages (aucune adresse
    gardée par `kernel/`). Preuves : tests de l'hôte (oubli avant le
    retour de la trame, par le démontage et par l'élection), scénario
    `boot` (`orphan:` : un petit-enfant qui calcule tue son parent).
  - *Démontage arrêté par un fil qui calcule* (0.4.62, relecture, I1) :
    `reap` n'était servi qu'aux décisions de l'ordonnanceur ; un fil seul
    prêt qui ne faisait aucun appel reprenait à chaque battement sans
    décision, et un processus tué restait `Dying` (réserve jamais rendue,
    fin jamais signalée). Décision : `Kernel::serve_tick` (échéances,
    recharges, puis un pas de `REAP_STEP`) à chaque battement, que le fil
    reprenne ou non ; le fil courant d'un processus mourant cède au
    battement (`thread_preempt_at_tick`), l'élection le finit. Coût : au
    plus 64 unités de plus par battement. Preuves : tests de l'hôte
    (processus tué mort par les seuls battements ; fil courant d'un
    mourant qui cède), scénario `boot` (`reap:`).
  - *Réveil donné à un fil mourant* (0.4.63, relecture, I2) : un fil
    d'un processus tué reste dans la liste d'attente de sa notification
    jusqu'à ce que le démontage l'atteigne ; `signal` lui donnait tous les
    bits, il était fini sans avoir tourné, et le fil vivant suivant
    n'était jamais réveillé. Décision : `signal` sort sans bits les fils
    de tête d'un mourant (`SIGNAL_SKIP` = 64 au plus par signal) ; borne
    atteinte, les bits restent dans la notification, et toute sortie
    d'attente qui suit (démontage, échéance, fin : `unwait`, seul chemin)
    les repasse au premier fil restant (0.4.72, re-relecture, N1 : la
    sortie par échéance d'un fil mourant en tête les perdait) : aucun bit
    ni réveil perdu, travail borné (un signal par sortie, sans récursion).
    Futex : pas concerné (les fils d'une clé et le réveilleur sont du même
    processus, `P_FUTEX` ; un réveilleur vivant n'a pas de fil mourant
    dans ses clés). Preuves : quatre tests de l'hôte (saut ; borne dépassée
    puis bits repassés par le démontage, puis par l'échéance d'un ou de
    deux fils mourants en tête).
  - *Échéances non bornées par battement* (0.4.64, relecture, I3) :
    `Wheel::advance` servait tous les fils échus d'un battement d'un coup
    (N fils d'un processus sur la même échéance : N réveils sous le verrou
    du noyau). Décision : `advance` prend une borne (`WAKE_STEP` = 64
    fils, `REFILL_STEP` = 64 groupes) ; atteinte, la roue s'arrête juste
    avant le battement en cours et l'appel suivant reprend sa case : aucun
    échu perdu, retard d'au plus `n / 64` battements pour `n` échus
    simultanés. Écart consigné : une case est lue en entier (un mot par
    fil non échu, échéances au-delà d'un tour) ; borné par les fils en
    attente du cœur, sans écriture ; roue à deux niveaux si une mesure le
    demande. Preuves : tests de l'hôte (roue : 201 échus servis par
    tranches de 64 ; noyau : 100 fils sur la même échéance, 64 puis 36).
  - *Sceau non borné par appel* (0.4.65, relecture mémoire, I1) :
    `memory_protect` vers X scellait chaque mémoire de la plage avec sa
    propre borne de 512 pages, soit jusqu'à 4 096 × 512 scellements en un
    appel, verrou du noyau tenu. Décision : un budget de sceau commun à
    l'appel (`seal(mem, &mut budget)`, `SEAL_STEP` en tout) ; épuisé,
    `WouldBlock` avant toute écriture d'entrée, et une mémoire pas encore
    commencée n'est pas marquée en cours de scellement. Preuve : test de
    l'hôte (deux mémoires de 300 pages, au plus 512 scellements par
    appel).
  - *Interruption de périphérique fatale* (0.4.66, relecture noyau, M6) :
    un vecteur de 33 à 254 en service (MSI programmé par le détenteur d'un
    périphérique, broche d'IOAPIC démasquée par le détenteur de la racine
    des périphériques) faisait paniquer le noyau. Décision :
    `VectorKind::Device`, compté et acquitté (EOI) d'où qu'il vienne, en
    attendant `interrupt_bind` (1.6) ; contrôle du démarrage par une
    interruption envoyée à soi sur le vecteur 33. Écart consigné : un
    vecteur de 16 à 31 programmé par ce même détenteur arrive sans code
    d'erreur sur une porte qui en attend un (cadre décalé) ; le noyau ne
    peut pas le distinguer d'une exception à l'entrée. Le risque est celui
    d'un pilote de confiance qui programme son matériel contre le noyau
    (droit de la racine des périphériques, que seul `init` reçoit) ; la
    réponse est le remappage des interruptions de l'IOMMU, au jalon des
    pilotes (étape 2), qui filtre les vecteurs.
  - *Temps du premier fil faux* (0.4.66, relecture noyau, M5) : `RUN_TSC`
    n'était posé que par `run_next` ; le fil lancé par `run_user` était
    compté depuis la mise sous tension (sonde) ou depuis la fin du fil
    précédent. Décision : `dispatch::start_clock` juste avant `run_user`.
    Preuve : `init` vérifie que son temps de processeur ne dépasse pas le
    temps écoulé depuis l'entrée du noyau.
  - *Découpe et droit dans la même écriture* (0.4.67, relecture noyau,
    M3) : `set_page_writable` remplaçait une page de 2 Mio de la
    projection physique par une table de 4 Kio dont une entrée avait déjà
    perdu l'écriture, puis invalidait : deux tailles aux droits différents
    pouvaient cohabiter dans la TLB (SDM vol. 3A, 4.10.2.3). Décision :
    `split_large_page` (mêmes droits) puis `invlpg`, puis
    `set_page_writable` (refuse une grande page : `Large`) puis `invlpg`.
  - *Tables de découpe non payées* (0.4.67, relecture mémoire, M4) : une
    trame par grande page découpée, prise au noyau et jamais rendue (pas
    de refusion). Elle est payée par la réserve du noyau
    (`kernel_reserve` : une trame par 2 Mio de mémoire vive, hors du compte
    racine), donc jamais prise aux comptes des processus ni au-delà de la
    borne ; le total est affiché à la fin d'`init`
    (`physmap: <n> large pages split by seals, <n> kernel frames`). La
    refusion est écartée : elle coûterait un parcours de 512 entrées par
    `unseal` pour 0,2 % de mémoire au plus.
  - *Une éviction des PCID par trame scellée* (0.4.67, relecture mémoire,
    M5) : `seal_frame` évinçait toutes les cases PCID à chaque trame, 512
    fois par appel. Décision : `Machine::seal_frames_done`, appelé une
    fois par mémoire et par pas, avant le retour de l'appel ; `invlpg`
    reste par trame (cœur courant). L'éviction par trame reste au
    descellement (`unseal_frame`, borné par le pas du démontage) : un
    alias en lecture seule resté sous un autre PCID ferait fauter le noyau
    à la remise à zéro.
  - *Durcissements de l'entrée et des copies* (0.4.68, relecture noyau) :
    M1 (registres utilisateur laissés dans le noyau) était déjà corrigé
    par 0.4.55 (`basalte_scrub` sur les trois chemins d'entrée, contrôlé par
    `basalte_scrub_check`). M2 : `lfence` après `stac` dans
    `basalte_copy_user` (barrière spéculative après `user_range`), vérifiée
    sur le binaire construit (chaque `stac` suivi de `lfence`). M4 :
    `DS`, `ES`, `FS`, `GS` remis au sélecteur nul par `switch_to` quand un
    fil en a chargé un (canal caché entre processus), base de `GS` relue
    et réécrite ; preuve dans `init` (un fil charge 0x1b, le suivant lit
    des sélecteurs nuls). M7 : toute fonctionnalité du noyau implique
    `test-build`, qui pose la marque `BASALTE-TEST-BUILD` refusée par `dist`
    (`bench` et `selftest-*` n'en avaient pas) ; décision sur l'`init`
    livré : en 0.5.0, `dist` embarquait l'`init` de test, qui sans
    `debug-syscalls` s'arrêtait à sa première ligne (`kernel: init exited
    (code 0xffffff01)`, code 35) ; un artefact livré ne doit jamais
    démarrer en échec : de 0.5.1 à 0.6.33, `dist` embarquait `basalte-dist-init`
    (`user/dist-init`), qui vérifie l'horloge et les notifications sans
    rien écrire puis attend sans échéance ; le noyau écrit alors `kernel:
    idle, every thread waiting without deadline`, une fois, au premier
    repos sans fil prêt ni échéance inscrite. L'`init` de test porte la
    marque `BASALTE-TEST-BUILD`, que `dist` refuse aussi dans l'image de
    démarrage ; le scénario `dist-boot` démarre l'ESP de `dist` (manuel
    de l'utilisateur, « Depuis l'archive »). M8 : chemin IST (`clac`, `SPEC_CTRL`) et relocations hors
    `mem_size` ou en lecture seule (`RelocationOutOfBounds`) déjà traités
    par 0.4.56 et 0.4.60. Entrée par interruption ou exception sans purge
    de l'historique des branches : conforme à Linux (seul `syscall` la
    purge ; une interruption ne laisse pas l'anneau 3 choisir le
    branchement indirect qui suit). Page d'entrée lisible dans la vue
    utilisateur (`B_KERNEL_CR3`, sommet de pile, cadre) : à revoir avant
    toute randomisation de l'emplacement du noyau.
  - *Processus et fils* (0.4.69, relecture processus) : M3, un
    `thread_create` refusé faute de place chez l'appelant passait par
    `thread_finished` et tuait la cible démarrée sans fil ; défait par
    `thread_unmade` (sans règle de fin). M4, `process_set_budget` par le
    groupe racine sur un membre d'un groupe limité l'en faisait sortir ;
    refusé (`AccessDenied`). M6, deux `Created` qui se tiennent l'un
    l'autre (par `process_grant`) ne sont jamais orphelins : la réserve du
    créateur était perdue ; `process_grant` refuse une poignée vers un
    autre `Created` (`BadState`) ; un `Created` ne reçoit de poignées que
    par `grant` et ne le redevient jamais, donc aucun cycle ne se forme
    (la poignée de soi, hors du compte, reste permise). M7,
    `thread_finished` vérifie qu'un fil ne finit qu'une fois : en mise au
    point d'abord, puis (0.4.73, re-relecture) dans tous les profils, un
    second appel refusé sans rien décompter ni rendre et compté
    (`finish_refusals`, nul dans tout test).
  - *Ordonnancement et démontage* (0.4.70, relecture processus) : M1,
    `PICK_STEP` borne un appel de `thread_pick`, pas une décision ;
    commentaire corrigé, et `run_next` rend le verrou et ouvre une fenêtre
    d'interruption entre deux tours. M2, listes de travail en ordre
    d'arrivée (ajout en queue) et service alterné, une unité à la fois,
    entre mémoires mortes et processus mourants (une mémoire morte ne
    retient plus les processus) ; une construction ratée est démontée
    hors de la liste (`mark_dying`, puis `reap_now`). M5, les groupes
    rechargés au même battement sans rien recevoir sont réinscrits avant
    ceux qui ont reçu : ils passent en tête au battement suivant. M8,
    `RunQueues::append`, sans appelant, retiré.
  - *Projections d'un autre processus* (0.4.71, relecture mémoire) : M1,
    `memory_unmap` et `memory_protect` avec `MAP` seul coupaient des
    projections d'un autre processus, enregistrements payés par lui ;
    `MANAGE` est exigé dès qu'une coupe est nécessaire (comme
    `memory_map`), `MAP` suffit sans coupe. M2, `memory_unmap` coupait à
    `end` même quand son parcours borné s'arrêtait avant (coupe inutile,
    `Exhausted` sur table pleine) ; il ne coupe plus qu'à `va`, la
    dernière projection touchée gardant ses pages d'après l'arrêt par
    `trim_front`, sans enregistrement neuf. M3, coût réel d'un appel
    documenté (`walk`, plan). M6, la règle « aucune invalidation après une
    faute » cite le SDM (4.10.2.3, 4.10.3.1). M7, tests ajoutés (coupe
    sans `MANAGE`, table pleine, mémoire scellée en partie qui meurt).
  - *Re-relecture des corrections* (0.4.73) : `lib/` N2, la roue des
    échéances (ou celle des groupes) arrêtée à sa borne n'était pas vue
    du répartiteur, qui se reposait avec des échus en attente :
    `thread_tick` et `refill_groups` rendent leur arrêt, `serve_tick` le
    joint à l'état du démontage ; les budgets lisent le dernier battement
    servi (`Kernel::ticks`) et non l'horloge de la roue, en retard quand
    elle s'arrête. Noyau N1, après l'écriture de `SPEC_CTRL`, `eax`,
    `ecx` et `edx` n'étaient remis à zéro que par le bloc IBPB ou la
    boucle de purge : un noyau de développement paniquait en IBRS
    classique sans l'un ni l'autre (AMD sans `IBPB_BRTYPE`, Intel avec
    `BHI_CTRL` sans `ARCH_CAPABILITIES`) ; remise à zéro après le label
    commun, scénario `spec-ibrs-hw`. Noyau N2, la boucle de purge de
    l'historique des branches manquait au chemin des piles de secours
    venu de l'anneau 3 (latent tant qu'une NMI y est fatale) : une seule
    macro, appelée sur les deux chemins. Durcissements : l'alias de la page
    des paramètres d'entrée dans la projection physique passe en lecture
    seule une fois écrite (fin d'`entry::init`, contrôlé) ; le chargeur
    porte la marque `BASALTE-TEST-BUILD` quand il est compilé avec une
    fonctionnalité de test, `dist` la refuse dans les deux binaires, et
    il annonce un noyau de test (`boot: test kernel`). Scénarios `nmi-*`
    sans KVM : la NMI de l'hôte tombait toujours dans l'anneau 0 (la
    ligne atteint l'hôte pendant l'appel qui l'écrit) ; le noyau de test
    ignore une NMI de l'anneau 0 et l'hôte en envoie jusqu'à six.
  - *Clôture du jalon 1.5* (0.5.0) : écarts consignés, chacun avec le
    jalon qui le reprend. Vecteurs 16 à 31 sans code d'erreur (ci-dessus)
    → étape 2, remappage des interruptions de l'IOMMU. `copy_to_user`
    avec faute : exercé par l'autotest du noyau seulement, aucun appel
    n'écrivant en mémoire utilisateur ; au jalon 1.6, `receive` écrit par
    la projection physique du tampon de messages : la fonction, sans
    autre appelant, est retirée (0.5.7). Contrôle
    de `process_grant` (aucune poignée vers un autre processus `Created`,
    0.4.69) → 1.6, à refaire pour le transfert de poignées par message :
    fait (`BadState`, testé et tué par mutation, relu avec les tâches 1 à 4 du jalon). Copie du
    noyau vers un programme avec faute en cours de route : sans objet
    depuis 0.5.7, `receive` écrivant par la projection physique du tampon
    déclaré (aucune faute possible).
    `object_destroy` vidait toutes les poignées de l'objet en un appel
    (travail proportionnel à leur nombre, borné par les quotas des
    détenteurs, pas par une constante) ; corrigé en 0.5.3 : au plus
    `DESTROY_STEP` (64) par appel, toutes refusées dès le retour
    (`FLAG_REVOKING`), le reste par la liste de travail du démontage. La
    révocation par étiquette (1.6) reprend la même règle (0.6.0) : filtre
    posé sur l'`Endpoint` dès le premier appel, 64 cases par appel, repris
    par l'appelant (`rsi` = 1) plutôt que par la liste de travail, pour
    rendre le nombre de poignées vidées.
    Démarrage jusqu'au premier processus : 144 ms sous KVM, au-dessus de
    la cible de 100 ms (100 ms d'autotest de la minuterie) ; corrigé en
    0.5.2 : contrôle de dix battements à 1 kHz (10 ms, mêmes tolérances
    relatives, 20 fenêtres au plus), étalonnage inchangé ; 55 à 56 ms sous
    KVM, borne de 100 ms vérifiée par les bancs. Aucun test aléatoire
    d'entrelacement des notifications : ajouté en 0.5.4 (attentes avec et
    sans échéance, signaux, battements, morts, fermetures ; invariants des
    listes, de la roue et des bits après chaque pas), aucun défaut trouvé ;
    mode « foule » en 0.5.5 (plus de `SIGNAL_SKIP` fils de mourants
    devant un fil vivant), qui tue les deux mutations qui lui survivaient.
    Ligne de repos écrite malgré une échéance inscrite : invisible à
    `dist-boot`, vue en 0.5.5 par `dist-checks`.
    Archive `dist` : son `init` de test
    s'arrêtait dès sa première ligne (code 35) ; corrigé en 0.5.1 (`init`
    de distribution, scénario `dist-boot`). Hypothèses mono-cœur :
    regroupées dans le plan du jalon 1.8.
  - *Pages de l'arène jamais remises à zéro* (0.4.0) : une plage dérivée
    pour un pilote, rendue puis dérivée pour un autre, montrait les
    tampons du premier. Décision : toute dérivation depuis la racine de
    l'arène met sa plage à zéro (`Machine::zero_frame`, d'un bloc dans le
    noyau) ; une dérivation d'une plage déjà tirée ne le fait pas (son
    détenteur la partage, il ne la donne pas). Pas de mise à zéro à la
    mort d'une dérivée : elle effacerait une plage encore tenue par une
    autre dérivée qui la recouvre. Les trames de l'allocateur sont déjà
    mises à zéro à chaque prise. Preuves : test de l'hôte et autotest
    `caps: ok`. Coût : au plus 16 Mio écrits par dérivation depuis la
    racine (toute l'arène), sous le verrou ; le gestionnaire de l'arène
    (jalon 1.7) découpe en plages de la taille des tampons.
  - *Indices figés non réservés* (0.4.0) : `insert_at` mettait les
    indices sautés dans la liste des cases libres ; l'indice 4 (tampon
    d'image, posé après le 5) était pris par le premier objet créé par la
    racine, et une arène ou une racine des périphériques absente laissait
    son indice à un objet quelconque du même type, que `init` aurait pris
    pour elle. Décision : les indices 1 (`INIT_SELF`) à 7
    (`INIT_ACPI_TABLES` ; 8, `INIT_KERNEL_LOG`, depuis 0.6.21) de la racine sont servis vides dès sa création,
    hors de la liste des cases libres, et n'y entrent jamais, même
    fermés ; `insert_at` ne pose qu'à un de ces indices, d'une case vide,
    dans n'importe quel ordre. Une capacité absente se lit
    `InvalidHandle` pour toujours. Preuves : test de l'hôte (absences de
    l'arène et de la racine des périphériques, ordre libre, poignée de
    départ fermée), autotest `caps: ok` (l'objet créé par la racine est
    au-delà de 7 ; l'indice 3 occupé si et seulement si l'arène existe ;
    le comportement de 0.4.0 y échoue sous `boot` et `unmapped`). Coût :
    six cases (une page de cases de toute façon prise) ; la table racine
    a 32 761 poignées dynamiques au lieu de 32 766.
  - *`E_RECEIVERS` jamais tenu* (0.4.0) : le plan prévoyait le compte des
    détenteurs de `RECEIVE` d'une `Endpoint`, dont le jalon 1.6 tire la
    fin d'un canal (`PeerClosed` quand il tombe à 0). Décision : le tenir
    dès maintenant, dans `fill` et `remove_slot`, seuls lieux où une
    poignée apparaît ou disparaît (copie, duplication, fermeture,
    destruction, mort du processus). Preuve : test de l'hôte. Coût : un
    test de type et de droit par poignée posée ou vidée.
  - *Projeter chez un autre débitait son compte avec `MAP` seul*
    (0.4.0) ; tables gardées jusqu'à la mort. Une poignée `MAP` sur P
    suffisait à remplir son quota de tables (projeter, retirer,
    recommencer ailleurs). Décision (règle : un compte n'est débité que
    par lui-même ou par qui a `MANAGE` sur lui, conception 4.4,
    ligne 11) : `memory_map` exige `MANAGE` sur le processus visé s'il
    n'est pas l'appelant ; sa poignée de soi (`READ | MAP`) suffit pour
    lui-même. `memory_unmap` rend les tables devenues vides (niveaux 1,
    2 et 3, jamais la racine), chacune après invalidation de son entrée
    (`INVLPG` vide aussi les caches de structures du PCID courant, SDM
    vol. 3A, 4.10.4.1) ; de même un `memory_map` qui échoue. Les tables
    gardées sont ainsi bornées par les pages projetées : au plus trois
    par projection. Preuves : tests de l'hôte (refus sans `MANAGE` ;
    projeter et retirer à quatre adresses qui demandent chacune de
    nouvelles tables, compte et trames revenus ; table partagée gardée
    tant qu'une entrée, même la dernière, sert ; chaque table rendue juste
    après une invalidation). Coût : au plus six tables parcourues
    (512 lectures chacune) par projection retirée.
  - *Retenue du nombre de poignées dans le type* (0.4.0) : le compte, sur
    les bits 0 à 31 de `META`, débordait dans l'octet du type à 2^32
    poignées. Décision : `TableFull` à `u32::MAX` poignées vers un même
    objet (`has_room`, avant de prendre une case). Coût : une comparaison
    par poignée posée.
  - *Travail non borné sous le verrou* (0.4.0) : un `memory_map` de la
    taille d'un quota parcourait des dizaines de millions de pages avant
    d'échouer. Décision : `MAX_MAP_PAGES` = 512 pages (2 Mio) au plus par
    `memory_map`, `memory_unmap` et `memory_protect` (`InvalidArgument`
    au-delà, dans `basalte_memobj::user_range`). Borne du travail d'un
    appel : 512 entrées écrites et invalidées, au plus trois tables prises
    ou six parcourues, et un passage sur la liste des projections du
    processus (longueur bornée par son quota). Une projection plus grande
    se fait en plusieurs appels contigus (un tampon d'image de 8 Mio :
    quatre). Coût : un enregistrement de projection par tranche de 2 Mio.
    La mort d'un processus, elle, parcourt tout son espace sous le
    verrou : obligation du jalon 1.8 (ci-dessous).
  - *Sceau : contrôlé dès 1.4, posé sur la source* : `MAP_ALLOWED` gardait `WRITE` de la poignée
    et `memory_protect` ne regardait que lui ; un sceau tenu par objet
    aurait été contourné par une fenêtre (RW par l'une, RX par l'autre,
    mêmes trames). Décision : drapeau `FLAG_SEALED` sur la mémoire source
    (`source_of` : la source anonyme d'une fenêtre, sinon elle-même) ;
    `memory_map` et `memory_protect` refusent `WRITE` sur une mémoire
    scellée (`AccessDenied`), à chaque appel. `seal` existe, appelé
    seulement par les tests : le jalon 1.5 l'appellera à la première
    projection exécutable (refusée, `Busy`, s'il existe une projection
    inscriptible de la source). Coût : une lecture de drapeau par
    projection ou protection en écriture.
  - *`ReadOnlyRam` en lecture seule par son genre* : `memory_map` et
    `memory_protect` refusent `WRITE` sur elle quels que soient les droits
    de la poignée (scénario `acpi-ro` du jalon 1.7). Coût : aucun.
  - *Vecteur MSI rendu repris aussitôt* : un périphérique encore
    programmé sur l'ancien vecteur aurait interrompu son nouveau
    détenteur. Décision, règle : les vecteurs sont pris en tournant à
    partir de celui qui suit le dernier pris ; un vecteur rendu ne revient
    qu'après tous les autres vecteurs libres de la réserve (217). Ce
    n'est qu'un délai : **obligation du jalon 1.6** : à la fin d'un
    `Interrupt`, le pilote ou le noyau masque la source (MSI-X : bit de
    masque de l'entrée ; MSI : bit de masque par vecteur s'il existe,
    sinon désactivation de MSI dans la configuration PCI) avant que le
    vecteur ne revienne à la réserve ; une interruption arrivée sur un
    vecteur libre est comptée comme parasite. Coût : au plus 256 essais
    par création. Tenue en 0.6.0 côté noyau : la fin d'un `Interrupt` rend
    sa porte libre (`Machine::free_vector`), ses interruptions sont
    comptées parasites et jamais signalées, contrôlé au démarrage ;
    masquer la source revient au pilote, seul à tenir la configuration
    PCI (étape 2).
  - *Obligations écrites pour les jalons suivants* :
    **jalon 1.5, KPTI** : `init_process` ne copie que la moitié haute
    du noyau ; la vue utilisateur (moitié haute réduite aux trampolines
    d'entrée) et l'invalidation des deux vues (deux PCID par espace)
    restent à écrire, avec `retire_space` et `invalidate` sur les deux.
    **Jalon 1.8, démontage hors du verrou unique** : `close_all` (jusqu'à
    2^32 poignées d'un objet), `kill` (jusqu'à 32 767 cases et 256 × 512
    entrées de tables) tiennent `KERNEL`, interruptions masquées ; avec
    plusieurs cœurs, ce démontage devra se faire par morceaux, l'objet
    marqué mort d'abord (plus aucun appel ne le trouve), le reste rendu
    hors du verrou ou par tranches bornées. **Jalon 1.8, PAT sur chaque
    cœur** : l'entrée 4 de la PAT doit être programmée à `WC` sur chaque
    cœur, par la même procédure (SDM 14.12.4), avant qu'une projection
    `WC` n'y soit visible (avant que le cœur n'entre dans l'ordonnanceur).
  - *Réserve du noyau sans rapport avec le tas* (0.4.0) : le tas grandissait
    à la demande, sans débit, jusqu'à 16 Mio, alors que la réserve
    (une page par 2 Mio, 16, 18 par processeur : 162 pages sous 256 Mio)
    ne le couvrait pas ; une réserve mise à 0 passait `quota-exhaust`.
    Décision : le tas est figé au début d'`objects::init` (`heap::freeze`,
    vérifié aussitôt par un bloc d'une page refusé) : il garde ses pages,
    n'en prend plus ; le noyau n'alloue rien sur le tas après le démarrage
    (aucun `Box` ni `Vec` hors des autotests du tas). La réserve ne couvre
    que ce que son calcul annonce (découpe de la projection physique et
    vues de KPTI au jalon 1.5, piles et tables par processeur au jalon
    1.8). `quota-exhaust` calcule la réserve effective (trames libres
    moins ce que la racine peut encore promettre), exige qu'elle soit
    entière à l'épuisement (panique sinon) et l'écrit ; `xtask` exige au
    moins `QUOTA_MIN_RESERVE` = 98, calculé sans le noyau. Une réserve
    mise à 0 échoue désormais sous QEMU. Coût : un tas qui ne grandit
    plus après le démarrage ; un besoin futur d'allocation dynamique dans
    le noyau devra être débité à un compte, ou pris dans la réserve et
    ajouté à son calcul.
  - *Coûts mesurés sans contrôle* : la ligne `cost:` était
    exigée, ses valeurs non. Décision : le noyau garde le minimum de cinq
    tours ; sous KVM, `xtask` exige au plus 60, 20 et 30 ns (dix fois les
    minimums relevés en 0.4.7 : 6, 1 à 2, 3) ; sans KVM (relevé : 71 à 83,
    12, 20 à 21), les valeurs sont seulement rapportées. Une création
    vingt fois plus lente échoue (vérifié). Coût : cinq tours de mesure
    au lieu d'un (quelques millisecondes). *Révisé en 0.4.14* : sous la
    charge de la suite parallèle, les cinq tours consécutifs ont une fois
    tous été mesurés dix fois trop lents (`cost: object 64 ns, lookup
    16 ns, destroy 16 ns`, au-delà de la borne de 60) : la charge de
    l'hôte dure plus que cinq tours. La borne n'est pas relâchée ; le
    noyau prend le minimum de 25 paires de tours séparées chacune par un
    battement de la minuterie (10 ms), étalées sur 250 ms, le verrou du
    noyau rendu entre deux ; deux tours par paire, car le premier après
    `hlt` trouve le processeur refroidi (création mesurée 13 à 14 ns au
    lieu de 6 à 7 avec un seul tour). Coût : 250 ms de plus pour
    `quota-exhaust`. Ce qui n'est
    pas prouvé : qu'une charge de plus de 250 ms ne fasse jamais échouer
    la mesure (dix suites avec KVM vertes après la révision).
  - *Structure de processeur de longueur non standard fatale* (0.4.0,
    MADT) : un micrologiciel qui démarrait en 0.3.6 paniquait pour un
    compte qui ne sert qu'à la réserve. Décision : une structure Local
    APIC ou x2APIC d'une longueur autre que 8 ou 16 (ACPI 6.5, tables
    5.22 et 5.34, lues dans la spécification) est sautée par son champ de
    longueur ; ses drapeaux (octets 4 et 8) sont lus s'ils tiennent dans
    la structure, sinon le processeur est compté : compter trop agrandit
    la réserve, ce qui est sûr. La spécification ne prévoit pas de
    longueur plus grande pour ces types ; elle fait sauter les types
    réservés par leur longueur (table 5.21). Une longueur nulle, plus
    petite que 2 ou qui dépasse la table reste fatale, comme une
    structure de remplacement de l'adresse de l'APIC mal formée (elle
    change l'adresse de l'APIC : pas de devinette). Coût : un processeur
    fantôme possible dans le compte, 18 pages de réserve en plus.
  - *Propriété aléatoire limitée aux `Endpoint`* : la suite aléatoire
    de 0.4.0 ne créait que des `Endpoint` et des processus. Décision :
    elle tire désormais douze opérations (création d'`Endpoint`, de
    processus, de `Memory`, dérivation, projection et retrait chez soi ou
    chez un autre, protection, `Interrupt`, copie, fermeture,
    destruction), des droits tirés parmi ceux de la source, des appelants
    et destinations morts ; huit graines de 1 500 pas, chaque sorte
    d'opération devant réussir au moins une fois (sous Miri, une graine
    de 60 pas, sans cette exigence : Miri y cherche les comportements
    indéfinis). À
    chaque pas, en plus des listes de poignées : compte cohérent, nombre
    de détenteurs de `RECEIVE` égal à `E_RECEIVERS`, chaque page présente
    de la moitié basse sur une trame prise (ou de l'arène), autant de
    pages présentes que de pages projetées, morts sans table ni espace. À
    la fin, tout rendu. Remettre l'état de 0.4.0 (aucun contrôle de vie),
    retirer le décrément d'`E_RECEIVERS` ou le retrait des entrées au
    `memory_unmap` la fait échouer ; `copy_handle` sans son propre
    contrôle de vie n'y échoue pas (`insert` et `find` refusent ensuite
    un mort : défense en profondeur), un test dédié l'attrape. Coût : 1,8
    s de tests sur l'hôte.
  - *Nombres de scénarios faux dans les documents* : le guide de
    l'administrateur annonçait 38 scénarios avec le lent, il y en a 39
    (27 écrits tels quels, 5 par `fault_scenario`, 4 par
    `testos_started`, 3 par `reconnect`), 38 sans lui. Décision : un test
    de `xtask` (`documented_counts_come_from_the_suite`) compare les
    nombres du README et du guide (scénarios, variantes compilées, lent à
    côté) à `scenarios()` et `variants()` ; un scénario ajouté sans
    document à jour fait échouer `check`. Coût : aucun.
  - *`ProcessRef` non épinglée* (0.4.8) : une référence n'était qu'une
    adresse ; gardée au-delà de la destruction de son processus, elle
    désignait celui qui reprenait la même case de slab (vivant : chaque
    appel agissait en son nom), ou une page rendue à l'allocateur puis
    donnée à un processus (des mots qu'il écrit pris pour un en-tête de
    processus). Deux remèdes possibles : une génération portée par la
    référence et relue à l'usage, ou une référence qui tient l'objet.
    Décision : la référence **tient** son processus. `Kernel::root` et
    `Kernel::process_of` prennent une référence interne (`REFS`) ;
    `ProcessRef` n'est ni copiable ni clonable ; seul `Kernel::put` la
    rend. Tant qu'elle existe, l'enregistrement ne peut pas être rendu,
    donc jamais réutilisé : un accès périmé est impossible par
    construction, sans rien relire. Une génération, elle, se relit dans
    la mémoire même qui a pu être rendue et réutilisée, et une valeur
    devinable y aurait été écrite par un processus : elle ne protège pas
    du second cas. Un `put` oublié garde l'enregistrement (fuite, jamais
    un accès périmé) ; `Kernel::outstanding` compte les références non
    rendues, l'autotest du noyau exige zéro à la fin (panique
    `caps: process reference not returned`). Toutes les entrées publiques
    prennent `&ProcessRef`. Au jalon 1.5, le répartiteur prend la
    référence du processus du fil courant à l'entrée et la rend à la
    sortie. Preuve : un processus détruit sous une référence gardée, un
    autre créé : il prend une autre case, l'appel par la référence
    périmée est refusé (`BadState`) ; rendue, la case est reprise.
    Retirer la prise de la référence ou son retrait fait échouer le test ;
    oublier un `put` dans l'autotest fait paniquer `boot`. Coût : un
    incrément et un décrément par référence ; un processus dont toutes les
    poignées sont fermées vit jusqu'au `put` de la dernière référence.
  - *Ce que le jalon 1.5 doit à ces corrections* (0.4.10) : le plan 1.5
    disait `memory_map` dans un enfant permis « à qui tient `MAP` (que
    `MANAGE` comprend) » : corrigé (`MAP` et `MANAGE`, la règle de
    0.4.5). La borne `MAX_MAP_PAGES` limite la longueur d'une projection,
    pas le travail, dès que les pages sont prises à la demande : le plan
    1.5 borne le travail par appel (512 entrées écrites ou effacées, 512
    pages de tables parcourues ; `memory_unmap` et `memory_protect` d'une
    plage plus longue rendent les pages traitées et se reprennent), range
    les projections dans une table triée (`basalte-uspace`, recherche
    logarithmique) et borne leur nombre par processus (`MAX_MAPPINGS` =
    4 096, chacune débitée), avec leurs preuves. Le sceau de 1.5 exige
    qu'aucune projection inscriptible de la source n'existe : le plan
    ajoute un compte par source (`M_WRITERS`, projections ayant au moins
    une page inscriptible, tenu par `memory_map`, `memory_protect` page
    par page, `memory_unmap` et `drop_address_space`), lu par le sceau
    (`Busy` s'il n'est pas nul) et vérifié par l'oracle de la propriété.
    Décision : ce compte n'est pas ajouté en 1.4. La protection y est page
    par page, donc le compte demande un compte de pages inscriptibles par
    projection, tenu à chaque `memory_protect` ; rien ne le lirait avant
    le sceau de 1.5 (aujourd'hui appelé par les tests seuls), et la liste
    des projections qu'il suit est refaite en 1.5. Coût si c'est faux :
    rien de visible en 1.4 (aucune projection exécutable n'est permise,
    `EXECUTE` y est refusé) ; en 1.5, une tâche de plus, écrite avec ses
    tests. Le plan 1.5 dit aussi que le répartiteur prend la référence
    du processus courant à l'entrée et la rend à la sortie (0.4.9), et
    les plans 1.5 et 1.8 prennent les blocs par cœur (`CpuLocal`) dans
    le tas avant son gel (0.4.7), un par processeur annoncé.
  - *IOAPIC masqués* (0.4.11) : le jalon 1.3 promettait que 1.4
    masquerait les broches des IOAPIC ; rien ne le faisait, et leurs pages
    restaient dérivables de la racine des périphériques (un détenteur
    pouvait démasquer une broche vers un vecteur du noyau, ou en mode de
    livraison NMI, INIT ou SMI). `basalte-acpi` lit désormais les
    structures IOAPIC de la MADT (type 1, ACPI 6.5 table 5.24 :
    identifiant, adresse, première interruption globale ; plus courte que
    12 octets ou registres franchissant une page : `BadMadtEntry` ; seize
    au plus, les suivants signalés). Juste après la prise en main de
    l'APIC local, chaque page de registres est projetée à `IOAPIC_WINDOW`
    (inscriptible, non exécutable, non cachable, non globale ; refusée
    dans la mémoire vive), `basalte_apic::ioapic::mask_all` lit le nombre
    de broches (`IOAPICVER`, bits 23:16 + 1), pose le masque (bit 16 du
    mot bas) de chaque entrée en gardant le reste, puis relit toutes les
    entrées (fiche technique de l'Intel 82093AA, 3.0, 3.2.2, 3.2.4,
    vérifiée), et la page est retirée. Les pages des IOAPIC sont exclues
    de la racine ; au-delà de seize IOAPIC, pas de racine des
    périphériques (`devices: none, too many IOAPICs`), car un IOAPIC
    inconnu ne serait ni masqué ni exclu. Ligne `ioapic: 24 pins masked
    (1 IOAPIC, 0 found unmasked)` sous q35 ; le scénario `ioapic-unmasked`
    démasque la broche 23 avant le masquage et exige `1 found unmasked`.
    Masquer la broche 23 d'un 82093AA réel route SMI# vers SMIOUT# (fiche
    technique) : sans effet sur un chipset moderne dont l'IOAPIC est
    intégré, et Silex ne compte sur aucune SMI. Coût : une projection et
    six accès MMIO par broche au démarrage ; aucune interruption
    d'un périphérique hérité ne peut plus jamais arriver, ce que la
    conception voulait (4.2). Ce qui n'est pas prouvé : un IOAPIC réel
    (seul celui de QEMU est éprouvé), un système à plusieurs IOAPIC.
  - *ECAM tirée de la MCFG* (0.4.12) : depuis 0.4.1, `EfiReservedMemoryType`
    était `Firmware`, exclu en entier ; l'ECAM, dont l'étape 2 a besoin,
    n'était donc pas dérivable. Faits relevés sous OVMF (q35, carte UEFI
    brute écrite par un chargeur d'essai, 256 Mio et 8 Gio, et arbre
    mémoire de QEMU) : type 0 (`EfiReservedMemoryType`) à
    `0xE0000000`–`0xF0000000`, attribut UC, exactement l'ECAM de QEMU
    (`pcie-mmcfg-mmio`, 256 bus) ; type 0 aussi pour 512 Kio de mémoire
    vive à `0x0FDDA000`–`0x0FE5A000` sous 256 Mio (`0x7FDDA000` sous
    8 Gio) et pour `0xFEFFC000`–`0xFF000000` (attribut 0) ; type 11
    (`EfiMemoryMappedIO`) pour la mémoire flash, `0xFFC00000`–4 Gio. Les
    registres de l'IOAPIC (`0xFEC00000`), du HPET (`0xFED00000`), le
    RCRB du LPC (`0xFED1C000`), la zone de l'APIC local et des messages
    MSI (`0xFEE00000`), et les BAR PCI (VGA à `0x80000000`, AHCI à
    `0x81010000`) sont des trous de la carte. La MCFG de QEMU désigne
    une seule ECAM : base `0xE0000000`, bus 0 à 255 (le segment n'est pas
    écrit par le noyau). Règle :
    est exclu ce que le noyau ou le micrologiciel possède (mémoire vive
    de tout genre, services d'exécution, mémoire ACPI, page de l'APIC
    local, pages des IOAPIC, arène) ; est dérivable l'espace qui n'est
    pas de la mémoire vive (`Reserved`, trous) ; une région
    `EfiReservedMemoryType` n'est dérivable que là où elle est
    positivement identifiée comme un espace de périphérique que le noyau
    connaît par ACPI — l'ECAM de la MCFG —, jamais par défaut. Mise en
    œuvre : `BootInfo` version 9, genre `FirmwareReserved` (7) pour le
    type 0 ; `basalte-acpi` lit la MCFG (facultative ; huit structures au
    plus, les suivantes ignorées, donc non dérivables ; malformée :
    `BadMcfgEntry` ou `BadLength`, le démarrage s'arrête) ;
    `Ecam::window` ne rend une plage que si le premier bus est 0 : la
    base désigne alors le bus 0 quelle que soit la lecture de la
    spécification PCI Firmware, que nous n'avons pas pu lire (disposition
    prise de l'en-tête EDK2) ; `basalte_memobj::without` retire ces plages
    de chaque région `FirmwareReserved` avant l'exclusion, rien d'autre.
    Une ECAM annoncée par-dessus de la mémoire vive ou un autre genre
    reste exclue, l'exclusion étant une union. Preuve : l'autotest dérive
    la première et la dernière page de l'ECAM et se voit refuser celles
    de chaque morceau réservé hors de l'ECAM ; la ligne `devices: ECAM
    0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware
    ranges refused` est exigée par `boot` et `big-memory`. Mutations
    vues échouer : `FirmwareReserved` dérivable (`caps: reserved firmware
    memory page 0xfdda000 derived from the device root`), ECAM non
    retirée (`caps: ECAM page not derivable`), morceaux réservés non
    essayés (ligne à 0). Coût : une table de plus lue au démarrage ;
    une ECAM au premier bus non nul n'est pas dérivable (un pilote du
    bus ne l'atteindrait pas) tant que le sens de sa base n'est pas
    vérifié. Ce qui n'est pas prouvé : que l'ECAM dérivée se lit (aucun
    pilote ne la projette avant l'étape 2), et le comportement d'un
    micrologiciel autre qu'OVMF.
  - *Chaque exclusion éprouvée* (0.4.13) : l'autotest ne refusait qu'une
    page de mémoire vive et la racine des tables du noyau ; une exclusion
    manquante pouvait passer. Il essaie désormais, et doit se voir
    refuser, la première et la dernière page de chaque région d'un genre
    exclu (`Usable`, `Loader`, `Kernel`, `AcpiReclaimable`, `AcpiNvs`,
    `Firmware`), de chaque morceau de `FirmwareReserved` hors de l'ECAM,
    des IOAPIC, de l'APIC local, des tables ACPI lues et de l'arène, et
    une page de chaque chose que le noyau tient (code, données, pile, tas,
    racine des tables de pages, page de la dalle du processus racine,
    métadonnées de l'allocateur). Toutes sont essayées avant la panique ;
    chaque page donnée est écrite. Retirer une exclusion fait échouer
    `caps:` : chacun des sept genres (`Usable` découvre métadonnées de
    l'allocateur, arène, tas et dalle en plus de ses régions ; `Kernel`,
    le code, les données et la pile ; `Loader`, la racine des tables),
    l'APIC local, les IOAPIC (`boot`), et les tables ACPI
    (`acpi-reserved`, où le chargeur les transmet `Reserved`). Ce dernier
    cas était un trou : sous un micrologiciel qui range ses tables ACPI
    dans de la MMIO déclarée, les tables lues étaient dérivables ; elles
    sont désormais exclues par leurs plages (les autres tables d'une
    telle région, que le noyau ne lit pas, ne le sont pas). L'exclusion
    propre de l'arène, redondante avec sa région `Usable`, est retirée :
    aucune mutation ne pouvait la montrer utile. Coût : quelques dizaines
    de dérivations refusées au démarrage (recherche dichotomique dans 128
    plages au plus) ; `ProcessRef::address` et `vmm::physical` existent
    pour l'autotest. Ce qui n'est pas prouvé : les tables de pages prises
    à l'allocateur après la racine, couvertes par les régions `Usable`
    sans être nommées.
- **Silences et contradictions tranchés par les plans des jalons 1.4 à
  1.8 (6.3).** Numérotation commune avec les tableaux de 4.2, 4.3, 4.4,
  4.6 et 6.2 (et la décision 9 en 4.7).

| # | Silence ou contradiction | Décision | Coût si c'est faux |
|---|---|---|---|
| 18 | Jalon 1.3 : vecteurs 33 à 254 libres pour MSI ; 1.8 a besoin d'interruptions entre processeurs | MSI : 33 à 249 ; 251 replanification, 252 TLB, 250/253/254 réservés ; arrêt sur panique par NMI | 5 vecteurs de moins pour les périphériques |
| 19 | 6.1 donne la sortie exacte de fin d'étape ; les jalons ajoutent des lignes du noyau | 6.1 gagne `dma:`, `caps: ok`, `cpu:`, `user: init entered at <n> ms`, `smp:` ; `boot: ok` disparaît en 1.5 | aucun ; le compte des lignes de 6.1 est à refaire |
| 24 | pile du noyau par fil ou par cœur : non dit | une pile par cœur, noyau à événements, contexte dans l'objet `Thread` | aucun appel ne peut attendre au milieu de son travail (déjà la règle de 6.3) |
| 31 | fin d'`init` : non dite | fin du système ; code 0 → QEMU s'arrête en succès (mode vérification de 1.7), sinon `kernel: init exited (<cause>)` et échec | aucun |
| 33 | moment de la notification de fin d'un processus : non dit | à la fin du démontage, quand le quota est revenu au parent ; depuis 0.10.2 : à la fin du démontage et des fins qu'il entraîne (ses mémoires rendues, ses enfants tués morts), même si un autre tient encore une ressource qu'il a payée — ce reste lui demeure débité et réservé chez son créateur, le reste de sa limite revenu avant la notification | une relance attend la fin du démontage (borné par pas de 64 unités) ; tant qu'un emprunteur tient une mémoire prêtée, sa part de quota ne revient pas au superviseur |
| 35 | « cible de 1 µs sur un même cœur » sans méthode | `ipc-bench` en 1.6 (KVM, `-smp 1`, médiane de 100 000 appels, `rdtsc` en mode utilisateur), dans les deux modes d'isolation, avec le prix de chaque primitive (`spec: cost`) ; refait en 1.8 sur 4 cœurs ; jugement : décision 47 | `rdtsc` permis aux processus (canal de temps accepté) |
| 38 | 6.3 : « un verrou unique » en 1.8 ; 4.7 : « multi-fil partout » | verrou unique pour l'état des objets (séquentiel par choix : attribution des capacités) ; tout le reste par cœur ; attente du verrou mesurée | si l'attente domine sous charge, verrouillage plus fin (amendement sur mesure) |
| 39 | format de l'image des binaires (6.4, « laissé au plan ») | `\silex\boot.img` : en-tête, 64 entrées de 64 octets, données alignées sur 4 Kio ; l'entrée 0 est `init` | aucun |
| 40 | horloge monotone sur plusieurs cœurs : non dit | TSC supposé synchrone, écart contrôlé à l'arrivée de chaque cœur (> 100 µs : panique) | une machine au TSC non synchrone ne démarre pas en multi-cœur |

- **Faits du matériel sur lesquels reposent les plans 1.4 à 1.8.**
  Vérifiés sur des extraits du SDM d'Intel (volume 2, reproduits sur
  felixcloutier.com) et sur les en-têtes de Linux, qui reflètent le SDM ;
  le PDF du volume 3 n'a pas été consulté directement :
  - `SYSCALL` : `rcx` ← `rip` suivant, `r11` ← `rflags`, `rflags` &=
    ¬`IA32_FMASK` (0xC000_0084), `rip` ← `IA32_LSTAR` (0xC000_0082), `CS`
    et `SS` tirés de `IA32_STAR[47:32]`, `rsp` non changé.
  - `SYSRET` 64 bits : `#GP(0)` si `rcx` n'est pas canonique (levée à
    l'anneau 0) ; `CS` = `STAR[63:48]` + 16, `SS` = `STAR[63:48]` + 8, RPL
    forcé à 3 ; `rflags` = (`r11` & 0x3C_7FD7) | 2 ; NMI entre le
    rechargement de `rsp` et `SYSRET` : à servir sur une pile de secours
    (IST).
  - `SWAPGS` échange `GS.base` et `IA32_KERNEL_GS_BASE` (0xC000_0102) ;
    `IA32_FS_BASE` 0xC000_0100, `IA32_GS_BASE` 0xC000_0101,
    `IA32_TSC_AUX` 0xC000_0103, `IA32_EFER` 0xC000_0080.
  - `CR4` : PGE 7, OSFXSR 9, OSXMMEXCPT 10, UMIP 11, LA57 12, FSGSBASE
    16, PCIDE 17, OSXSAVE 18, SMEP 20, SMAP 21. `CPUID.(7,0):EBX` :
    FSGSBASE bit 0, SMEP bit 7, SMAP bit 20 ; `STAC`/`CLAC` : `#UD` à
    CPL > 0 ou sans SMAP.
  - `WRFSBASE` : `#UD` si `CR4.FSGSBASE` = 0 ; `#GP` sur une adresse non
    canonique (même règle pour `wrmsr` de `FS_BASE`, d'où le contrôle de
    `thread_set_tls`).
  - `XSAVE`/`XRSTOR` : zone alignée sur 64 octets (`#GP` sinon), `#UD` si
    `CR4.OSXSAVE` = 0 ; `XRSTOR` lève `#GP` si `XSTATE_BV` porte un bit
    absent de `XCR0` ou si les octets 23:8 de l'en-tête ne sont pas nuls ;
    `XSAVEOPT` peut omettre un état non modifié depuis le dernier `XRSTOR`
    de la même zone.
  - `INVLPG` invalide aussi les entrées globales de la page, quel que soit
    le PCID ; sans effet sur une adresse non canonique.
  - `ICR` de l'APIC : livraison INIT 0x500, SIPI 0x600, NMI 0x400, niveau
    0x8000, affirmé 0x4000 ; en x2APIC, MSR = 0x800 + (registre >> 4)
    (`ICR` = 0x830).
  - Démarrage des cœurs (pratique de Linux) : INIT affirmé, 10 ms, INIT
    retiré, deux SIPI (vecteur = adresse >> 12) espacés de 200 µs.
  - Spéculation, d'après Linux (`msr-index.h`, `cpufeatures.h`,
    `cpu/common.c`) : `SPEC_CTRL` 0x48 (IBRS 0, STIBP 1, SSBD 2,
    BHI_DIS_S 10) ; `PRED_CMD` 0x49 (IBPB 0) ; `ARCH_CAPABILITIES` 0x10A
    (RDCL_NO 0, IBRS_ALL 1, SSB_NO 4, MDS_NO 5, BHI_NO 20) ; `EFER` bit 21
    (IBRS automatique d'AMD) ; `CPUID 0x8000_0008:EBX` (IBPB 12, IBRS 14,
    STIBP 15, SSBD 24, SSB_NO 26) ; `CPUID.(7,0):EDX` bit 10 `MD_CLEAR` ;
    liste blanche : AMD et Hygon de toute famille `NO_MELTDOWN`, et Linux
    ne teste `RDCL_NO` qu'après cette liste. Le SDM et l'APM d'AMD n'ont
    pas été consultés pour ces points.

  **Vérifiés au jalon 1.4** dans le SDM vol. 3A (325384-093US) : la
  procédure de changement de la PAT (14.12.4 : invalider toutes les
  entrées concernées de la TLB, globales comprises, et les caches des
  structures de pagination, vider les caches « dans certains cas » ; le
  protocole complet de 14.11.8 n'est qu'une des façons de le faire) ;
  encodage `WC` = 01H (tableau 14-10) et indice PAT = 4·PAT + 2·PCD + PWT
  (tableau 14-11, bit PAT 7 d'une entrée de 4 Kio) ; format du message
  MSI (13.11.1 et 13.11.2 : `0FEEH` en bits 31 à 20, destination en 19 à
  12, `RH` bit 3, `DM` bit 2 ; vecteur en bits 7 à 0, livraison en 10 à 8,
  front en 15 ; un identifiant x2APIC de 32 bits ne s'exprime pas) ;
  identifiant APIC (13.4.6, figure 13-6) ; `MAXPHYADDR` =
  `CPUID.80000008H:EAX[7:0]`, au plus 52, réduit par TME actif (2.2.1).
  Genres UEFI rangés sous `Firmware` : vérifiés au jalon 1.4 sur les en-têtes
  d'EDK2, le site de l'UEFI n'ayant pas été joignable.

  **À vérifier** par le jalon qui s'en sert : SMEP, SMAP, UMIP, XSAVE, XSAVEOPT, AVX, `rdrand`
  offerts par QEMU `-cpu max` sans KVM (1.5) ; `XSAVEOPT` après copie d'un
  gabarit dans la zone d'un nouveau fil (1.5) ; sortie par défaut de
  `x86_64-unknown-none` : exécutable statique indépendant de la position
  (1.5) ; résolution et fuseau de `GetTime` sous OVMF (1.5) ; registre
  `SELF IPI` (0x83F) et raccourci « soi-même » de l'`ICR` (1.6) ; coût
  d'IBPB, `verw`, `wrmsr SPEC_CTRL` et `mov cr3` sous KVM (mesuré par
  `spec: cost`, 1.5), qui décide si la cible de 1 µs tient avec IBPB
  (1.6) ; emplacement mémoire de la DSDT sous OVMF (1.7) ; section du SDM
  et délais de la séquence INIT-SIPI-SIPI, retrait d'INIT sur les
  processeurs récents (1.8) ; écriture de l'`ICR` en xAPIC (haut puis
  bas) et forme 64 bits en x2APIC (1.8) ; pages basses libres sous OVMF,
  TSC synchrone entre vCPU, `rdtscp` offert, minuterie de l'APIC à la
  même fréquence sur tous les cœurs (1.8) ; énumération
  d'`IA32_ARCH_CAPABILITIES` par `CPUID.(7,0):EDX` bit 29, et bits 26, 27,
  31 du même registre (IBRS/IBPB, STIBP, SSBD), repris de mémoire (1.5) ;
  `CPUID.(7,2):EDX` bit 4 (`BHI_CTRL`), feuille `0x8000_0021:EAX` des bits
  8 (IBRS automatique), 29 et 30 (`SRSO_NO`, `SRSO_USER_KERNEL_NO`), vus
  comme mots de Linux, feuille à confirmer (1.5) ; séquence de purge de
  l'historique des branches (BHI) et familles Intel concernées (1.5) ; bits
  11:5 de `CR3` ignorés sans `PCIDE`, `NOFLUSH` réservé sans `PCIDE`, GDT
  jamais écrite si les bits « accédé » sont levés (1.5) ; ce que QEMU
  `max` sans KVM annonce : fabricant, `pcid`, `invpcid`,
  `arch-capabilities`, `md-clear` (1.5 ; les fonctionnalités
  `test-kpti-on` et `test-kpti-off` rendent les scénarios indépendants de
  la réponse) ; retpolines en Rust stable, absentes (`-Zretpoline`
  instable), à revérifier à chaque nouvelle chaîne épinglée (1.5) ; frères
  SMT par `CPUID 0xB`/`0x1F`, `STIBP` compris dans l'IBRS amélioré
  d'Intel, `CR4.PGE` basculé vide tous les PCID (1.8).
- **Taille du noyau, projection révisée** (compte : Rust du binaire du
  noyau, hors commentaires, lignes vides et tests) :

| Jalon | Lignes ajoutées (au plus) | Total visé |
|---|---|---|
| 1.3 (fait) | — | ≈ 1 550 |
| 1.4 | 1 100 | ≈ 2 650 |
| 1.5 | 2 700 (dont ≈ 500 d'isolation et de spéculation) | ≈ 5 350 |
| 1.6 | 1 000 | ≈ 6 350 |
| 1.7 | 250 | ≈ 6 600 |
| 1.8 | 1 250 (dont ≈ 150 d'isolation et SMT) | ≈ 7 850 |

  La cible de moins de 10 000 lignes (2) reste tenue après l'ajout de
  l'isolation des tables du noyau (+650 lignes en tout, marge restante
  ≈ 2 150). La logique va dans treize crates nouvelles de `lib/` —
  `abi`, `quota`, `slab`, `cap`, `memobj` (1.4), `cpufeat`, `uspace`,
  `sched`, `bootimg` (1.5), `msg`, `interleave` (1.6), `manifest` (1.7),
  `smp` (1.8) — et dans quatre crates existantes étendues : `elf`, `acpi`,
  `boot-info`, `frame-alloc`. Relevé à 0.3.6 : 1 650 lignes ; à 0.4.0
  (fin du jalon 1.4) : 2 060 lignes dans `kernel/src` (+410 pour 1 100
  visées), la logique du jalon étant dans `cap` (1 190 lignes hors
  tests) et `memobj` (256), qui ne sont pas comptées ici.

### 6.4 Laissé au plan et au constructeur

- Découpage exact des crates et des modules.
- Algorithme de l'allocateur de pages (bitmap, buddy…) et du tas —
  tranché au jalon 1.2 (6.3, « Mémoire du noyau »).
- Disposition binaire exacte de `BootInfo`, des messages et du manifeste.
- Numéros et signatures exacts des appels système — tranchés par les
  plans des jalons 1.4 à 1.8 (4.4).
- Format de l'image mémoire des binaires utilisateur — tranché (6.3,
  décision 39).

## 7. Patrons de conception

Employer les patrons de conception les plus efficaces et les plus
modernes. Voici ceux retenus, chacun là où il apporte une
garantie ou supprime un coût — jamais pour la forme (KISS, YAGNI) :

| Patron | Où | Ce qu'il garantit |
|---|---|---|
| Capacité-objet | tout le système | pas d'autorité sans poignée |
| Liste intrusive des poignées d'un objet | table de capacités (jalon 1.4) | une seule structure pour le compte de références, la destruction et la révocation ; aucune poignée ne survit à son objet |
| Allocation par compte (slab par quota) | objets du noyau (jalon 1.4) | aucun processus n'épuise une ressource commune du noyau ; chaque octet est payé par un quota |
| Exploration exhaustive des entrelacements, avec variante fausse | logique concurrente (`basalte-interleave`, jalon 1.6) | une preuve de concurrence qui ne peut pas réussir à vide |
| Types-états (*typestate*) | cycle de vie d'un processus, pages (libre / allouée / projetée), initialisation du matériel | un état invalide ne compile pas |
| Types enveloppes (*newtype*) | adresses physiques et virtuelles, poignées, numéros de page, droits | impossible de confondre deux entiers |
| RAII / gardes | verrous, pages, poignées, interruptions masquées | libération automatique, sans oubli |
| Inversion de dépendance par traits | couche processeur, horloge, sortie série, allocateur | logique testable sur l'hôte avec des doubles |
| Cœur fonctionnel, bord impératif | ordonnanceur, capacités, messages | logique pure sans `unsafe`, effets confinés |
| Machines à états en `enum` | fils d'exécution, protocoles | transitions exhaustives vérifiées par le compilateur |
| Protocoles *sans-IO* | réseau, SSH, formats de fichiers, protocoles des services (étapes 2, 3 et 7) | même code testé sans matériel |
| Acteurs / services à messages, fils et boucles d'événements (pas d'`async` dans `rt` ni dans les services) | tout l'espace utilisateur | isolation, relance, pas d'état partagé ; parallélisme par les fils |
| Supervision | `init` et le gestionnaire de services | la panne d'un service reste locale |
| Interfaces générées par macro | contrats entre services | client et serveur toujours en accord |
| Constructeur (*builder*) | création de processus, configuration des tests QEMU | paramètres nommés, valeurs par défaut sûres |
| Erreurs typées | partout (`Result`, une énumération par domaine) | aucune erreur ignorée, pas de panique sur entrée externe |
| Zéro copie | messages volumineux, pilotes | la donnée est partagée, pas recopiée |
| Courtier d'autorisations | `permd`, invites du système, sélecteur de fichiers | une autorité n'est donnée que par un tiers de confiance, après accord explicite |
| Capacité porteuse de sa politique | réseau (ports, portée, débit), fichiers (droits, domaine de quota) | une règle est une autorité donnée ou non ; rien à contourner à côté |
| Étiquettes sans état | service de fichiers, `permd` | relance transparente d'un service ; révocation par le noyau |
| Un écrivain, plusieurs lecteurs | registres de `devmgr`, `permd`, `fwd` | décision séquentielle, lectures parallèles |
| Réserve de fils par cœur avec vol de travail | `rt`, services multi-fils | mise à l'échelle bornée par les quotas, jamais par la machine |
| Copier puis valider | toute lecture dans une mémoire partagée | pas de course entre vérification et usage |
| Interface en mode immédiat | boîte à outils du bureau (étape 6) | aucun état de widget en double ; tout se teste sur l'hôte |
| Catalogues de messages typés | localisation | une chaîne manquante est une erreur de compilation |

## 8. Décisions du projet

- **Nom** : Silex.
- **Licence** : MIT + Apache-2.0.
- **Priorités des décisions**, dans l'ordre : sécurité, performance,
  légèreté, qualité, stabilité, beauté ; quand deux s'opposent, la
  première l'emporte et la décision le dit.
- **Dépôt** : public sur GitHub, mais **rien n'y est poussé avant que le
  bureau fonctionne** (fin du jalon 6.8) : seule la version 0.1.0 y est
  publiée, toutes les suivantes sont locales. Jusque-là, chaque commit et
  chaque jalon donnent une **version locale** (SemVer dans tous les
  manifestes, CHANGELOG, manuel à jour), et la porte de qualité est
  locale : `cargo xtask check` vert depuis la racine, la suite de
  scénarios aussi sans KVM (`BASALTE_NO_KVM=1`), et `cargo xtask dist`
  qui produit l'archive. Ni poussée, ni
  étiquette publiée, ni version GitHub, ni mise à jour des sites vitrines
  ne sont des obligations d'un jalon avant ce point. Une fois le bureau
  fonctionnel, les règles de publication (CI verte avant l'étiquette,
  version GitHub avec les notes du CHANGELOG et les archives de
  construction) s'appliquent à chaque version.
- **Licences tierces** : permissives seulement, listées et auditées
  (4.7) ; noyau sans dépendance tierce.
- **Localisation** : français, langue de référence ; anglais livré
  complet.
