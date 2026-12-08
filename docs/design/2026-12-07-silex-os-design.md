# Silex OS — conception d'ensemble et étape 1 (noyau)

Date : 2026-12-07 · Statut : approuvé le 2026-12-07, amendé le 2026-12-08
(ordre des étapes, autorisations, quotas, pare-feu, localisation,
multi-fil, publication)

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

Droits : `READ`, `WRITE`, `EXECUTE`, `MAP`, `SEND`, `RECEIVE`, `DUPLICATE`,
`TRANSFER`, `MANAGE`, `DMA` (porté seulement par l'arène DMA et ce qui en
est dérivé : la `Memory` en donne les adresses physiques, N2).

`MANAGE` autorise à détruire l'objet (ou tuer le processus) et à le
configurer (lier une notification, fixer un quota).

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
`Endpoint` (N7).

**Attendre plusieurs sources.** Une `Notification` peut être liée à un
`Endpoint`. Un `receive` sur cet `Endpoint` se réveille alors soit pour un
message, soit pour la notification (étiquette réservée). Un pilote attend
ainsi ses requêtes et ses interruptions avec un seul fil.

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
objet disparaît quand sa dernière poignée est fermée. Il n'y a pas d'arbre de
dérivation. La révocation se fait de trois façons : tuer un processus
(`process_kill`, droit `MANAGE`), détruire un objet (`object_destroy`,
droit `MANAGE`), ce qui invalide toutes les poignées qui le désignent, ou
fermer d'un coup toutes les poignées `SEND` d'un `Endpoint` dont
l'étiquette répond à un masque (`endpoint_revoke`, droit `MANAGE`, N15) :
c'est ainsi qu'une autorisation retirée disparaît partout, y compris dans
les messages en file. Détruire une `Memory` invalide ses poignées mais pas
les projections existantes ; les pages sont rendues au dernier retrait
(N9).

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

**Mémoire des périphériques.** `init` reçoit une capacité `Memory` couvrant
les plages physiques hors RAM (hors pages de l'APIC local). `memory_derive`
en extrait une sous-plage, avec des droits réduits et un mode de cache —
`UC` par défaut, `WC` permis pour un tampon d'affichage (N1) — pour la
donner à un pilote. Le noyau réserve au démarrage une **arène DMA** de
16 Mio à adresses physiques connues, donnée à `init` avec le droit `DMA`
(N2), et lui donne en lecture seule les pages des tables ACPI (N10).

**Interruptions.** MSI / MSI-X uniquement — pas d'IOAPIC. `interrupt_create`
(sur une capacité racine détenue par `init`) réserve un vecteur, dirigé
vers un processeur choisi à la création (cœur 0 jusqu'au jalon 1.8), et
renvoie un objet `Interrupt` ; `interrupt_msi_message` en rend l'adresse
et la donnée MSI au détenteur de `MANAGE` (N3). C'est le gestionnaire de
périphériques qui programme la table MSI-X : un pilote ne choisit pas ses
interruptions. À l'étape 1, l'objet est construit et testé avec une
interruption déclenchée par logiciel ; le premier périphérique réel arrive à
l'étape 2.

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

### 4.4 Appels système

Une trentaine, par l'instruction `syscall`. Liste indicative, à figer par le
plan ; les numéros N renvoient au [README des spécifications](README.md), section 7 :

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
  en build de développement)

Il n'y a pas d'appel « ouvrir un fichier » ni « ouvrir une socket » : ce sont
des messages envoyés à des services.

### 4.5 Espace utilisateur

- **`init`** reçoit du noyau toutes les capacités de départ (mémoire des
  périphériques, arène DMA, tables ACPI, interruptions, image disque de
  démarrage). Il lit un
  **manifeste** qui déclare, pour chaque service, son binaire et la liste
  exacte de capacités qu'il reçoit. Il surveille les services et les relance.
- **Binaires** : ELF 64 bits, statiques, à position indépendante. Pas
  d'édition de liens dynamique, à une exception près : le chargeur
  `rt::dl`, réservé aux macros procédurales du compilateur (étape 5).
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
  garde sous la pile du noyau, projection de la mémoire physique non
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
- **Limite connue** : sans IOMMU, un pilote qui programme un périphérique
  capable d'écrire en mémoire (DMA) peut contourner l'isolation. L'IOMMU est
  prévue avec le support du matériel réel. D'ici là, les pilotes virtio sont
  considérés comme de confiance pour ce point précis, et c'est documenté.
  L'arène DMA unique (N2) en borne la portée pour le cas ordinaire, sans
  rien garantir contre un pilote compromis.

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
  logique, `loom` sur celles qui contiennent de la concurrence ; scénarios
  QEMU sous `-smp 1`, `-smp 4` et `-smp 8`, les scénarios graphiques
  donnant les mêmes sommes de contrôle quel que soit le nombre de cœurs.
- **Multi-fil partout où c'est possible.** Chaque brique modulaire est
  multi-fil partout où elle peut l'être, et chaque document d'étape donne,
  pour chacun de ses composants, un « modèle d'exécution » : ses fils,
  l'état partagé et sa protection, ce qui reste séquentiel et pourquoi, sa
  mise à l'échelle, son comportement sur un cœur, ses tests de
  concurrence. Préférence dans l'ordre : pas de partage (état par fil ou
  par cœur, messages) ; puis structures sans verrou avec une preuve écrite
  vérifiée sous `loom` ; les verrous en dernier, avec leur ordre écrit.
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
Chaque étape a son document : `docs/design/2026-12-07-silex-etape-<N>-<sujet>.md` ;
la charte graphique du bureau est dans [`desktop/charte.md`](desktop/charte.md).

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

`cargo xtask run` démarre QEMU. Sur la sortie série on lit, dans l'ordre,
à la fin de l'étape 1 :

```
silex 0.x.y
memory: <n> MiB usable
paging: lower half unmapped
paging: physmap aliases checked (<n> pages)
paging: physmap excludes non-RAM (0xa0000 unmapped)
paging: usable regions mapped
frames: <n> free of <m>
heap: ok
traps: ok
tsc: <n> MHz, measured
apic: x2apic, timer 100 Hz
timer: 10 ticks
init: started
ping: sending 1
pong: received 1, replying 2
ping: received 2
init: pong crashed, restarting
pong: started (restart 1)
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
150 ms du TSC). Le noyau les fait suivre de
`boot: ok` et arrête alors QEMU (treize lignes dans un démarrage ordinaire,
seize au plus) ; cinq
autres lignes n'y paraissent que dans des cas particuliers : `memory: map
truncated` juste après la ligne de la mémoire si la carte transmise a été
tronquée, `memory: unmapped regions reserved` juste après (ou après la
ligne de la mémoire) si le chargeur a transmis `Reserved` de la mémoire
vive que sa projection ne couvrait pas, `frames: <k> usable frames (<n>
MiB) left unmanaged, no room for their metadata` juste après la ligne des
trames si les métadonnées de l'allocateur n'ont tenu qu'en laissant de
côté les plus hautes régions libres, et, à la place de la cinquième,
`paging: physmap non-RAM check skipped (map truncated)` si la carte
transmise a été tronquée ou `paging: physmap non-RAM check skipped
(0xa0000 listed as RAM)` si le firmware décrit `0xA0000` comme de la
mémoire vive. Les lignes `init:`, `ping:` et `pong:` appartiennent aux
jalons 1.5 à 1.7 (processus, messages, `init`) ; `boot: ok`, ligne de fin
du jalon 1.1, disparaît quand le noyau lance `init`.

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
| 1.4 | Objets du noyau, table de capacités, quotas, étiquettes de 64 bits et duplication étiquetée par le détenteur de `RECEIVE` ou de `MANAGE` (N12), destruction ; `handle_info` (N7) ; modes de cache `UC`/`WC` de la mémoire des périphériques (N1) ; arène DMA de 16 Mio et droit `DMA` (N2) ; message MSI d'un `Interrupt` (N3) ; projections qui gardent leurs pages (N9) ; comptes de pages (N11, première partie) | tests hôte : droits décroissants, poignée invalide refusée, quota dépassé refusé, étiquette fabriquée par un simple détenteur de `SEND` refusée, `DMA` jamais ajouté par `memory_derive` |
| 1.5 | Mode utilisateur, entrée `syscall`, chargement ELF, processus, fils, ordonnanceur préemptif ; heure réelle UTC dans `BootInfo` et `clock_now(Monotonic \| Utc)` (N5) ; `process_grant`, `memory_map` dans un enfant pas encore démarré, `process_kill` des descendants (N8) ; comptes de processeur, `process_status`, `system_stats` (N11) ; budget de processeur par groupe (N13) ; priorité fixée par le créateur, par bandes (N16) ; stockage local aux fils (N17) ; attente par adresse privée au processus (N18) | test QEMU : deux processus alternent ; un processus à budget épuisé attend ; deux fils se réveillent par `futex_wake` |
| 1.6 | `Endpoint`, `Memory` partagé et dérivé, `Notification` liée, `Interrupt`, transfert de poignées ; échéances absolues sur `receive`, `reply_receive` et `wait` (N4) ; appel orphelin → `PeerClosed` (N6) ; révocation par étiquette `endpoint_revoke` (N15) ; plusieurs fils en réception, réponse par le fil receveur (N19) | test QEMU : ping/pong ; une interruption logicielle réveille un serveur ; `TimedOut` ; serveur tué en plein appel → `PeerClosed` ; révocation qui ferme aussi les poignées en file |
| 1.7 | `init`, manifeste, surveillance et relance ; tables ACPI en lecture seule pour `init` (N10) | scénario complet de 6.1 |
| 1.8 | Plusieurs cœurs (SMP) ; affinité `process_set_cpus` (N14) ; interruption dirigée vers un processeur choisi (N3, seconde partie) | scénario complet sur 4 cœurs, 100 exécutions sans échec ; un processus au masque d'un cœur n'en quitte pas |

Les ajouts N1 à N19 sont demandés par les étapes 2 à 4 (`specs/README.md`,
section 7 ; détail dans l'étape 2, section 13, et l'étape 3, section 15) ;
les étapes 5, 6 et 7 n'ajoutent rien au noyau. Limites assumées : battement
de 10 ms pour les échéances (une minuterie ponctuelle amenderait 1.3 si une
mesure l'exige). L'étape 5 demande 8 Gio de mémoire physique — tenus
depuis 0.2.13 (scénario `big-memory`, 6.3) — et des espaces d'adressage
de plusieurs Gio par processus, à vérifier au jalon 1.5.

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
    `silex-bootmenu` (`keep_entries`, `entry_label`, `is_bootable_entry`),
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
    décidée par `expand_with_first` (`silex-bootmenu`), sur la suite des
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
  MADT, crate `silex-acpi`) ; l'étape 2 réutilise cette crate en espace
  utilisateur pour la table `MCFG`, et `init` reçoit les pages des tables
  en lecture seule (N10, jalon 1.7).
  Les points d'entrée d'interruption sont écrits en assembleur (`global_asm!`
  ou fonctions `naked`), puisque l'ABI `x86-interrupt` exige nightly.
  *Décisions du jalon 1.3, exceptions (0.2.19)* :
  - *GDT* (`silex_trap::gdt`) : nul, code et données du noyau (`0x08`,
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
    `silex-trap`), `cld`, appel de `trap(&mut TrapFrame)` pile alignée,
    restauration, `iretq`. Cible sans zone rouge ni SSE (vérifié dans sa
    spécification) : rien d'autre à sauver.
  - *Exception = panique décrite* (`silex_trap::describe`) : `<nom> at rip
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
  - *`silex-acpi`* lit RSDP (révision 2 ou plus ; révision 0 refusée : pas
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
    (`silex_acpi::PageByPage`) et une page hors de la projection est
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
  - *Fréquence du TSC* : une crate à part, `silex-tsc`, employée par le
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
    la base de temps (`silex_tsc::choose_tsc_hz`) : invraisemblable (hors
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
    (`silex_apic::lvt_entries`, d'après le champ « Max LVT Entry » du
    registre de version, SDM vol. 3A, 13.4.8 et figure 13-8 : quatre
    entrées architecturales, puis performance, thermique, CMCI ; écrire le
    MSR d'une entrée absente est une faute en x2APIC, tableau 13-6) et les
    relit (`apic: LVT entry … not masked`). Coût : NMI de `LINT1` (bouton
    ou chien de garde d'une carte ancienne) perdues jusqu'à ce qu'un jalon
    les arme ; une NMI levée autrement reste décrite. L'IOAPIC n'est pas
    touché (Silex n'en use jamais, 4.2) : une broche laissée active par le
    micrologiciel peut viser tout vecteur de 16 à 254 (0 à 15 sont
    illégaux pour un APIC, 13.5.2) ; le jalon 1.4 masque toutes les broches
    des IOAPIC de la MADT. D'ici là, et pour toute source oubliée, `trap`
    lit le bit du vecteur dans l'ISR de l'APIC (`apic::in_service`) avant
    toute chose : une exception n'en met pas, une interruption acceptée
    si (13.8.4), une interruption parasite non (13.9). Une interruption en
    service sur un vecteur d'exception est annoncée sans lire le cadre
    (`unexpected interrupt (vector n) on an exception vector` : sans code
    d'erreur, le cadre de 17, 21, 29 ou 30 est décalé, et elle était
    jusque-là prise pour un cadre mal aligné ou pour l'exception) ; le
    vecteur 32 n'est un battement qu'en service (avant la prise en main de
    l'APIC ou par `int 32`, interruption inattendue, et non plus un
    battement compté). Coût : une lecture de l'ISR par trappe (un `rdmsr`
    en x2APIC, quelques dizaines de cycles), sans verrou. Scénarios
    `interrupt-17` (interruption envoyée à soi par l'ICR sur 17) et
    `early-vector-32`. Les accès aux registres prennent un
    `silex_apic::Register`, qui ne se construit que dans la bibliothèque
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
    après la remise à zéro. Règle (`silex_apic::check_ticks`) : aucune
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
    7.8.1) ; une minuterie muette laisse le noyau dans `hlt`, et le
    scénario échoue sur son délai plutôt que par une panique décrite.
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
  - *1.5, retour de trappe pour la préemption* : `silex_trap_common`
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
    4 Mio), dans la crate de logique `silex-frame-alloc`, sans `unsafe`,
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
  - *Amorçage* : décidé par `plan_bootstrap` (`silex-frame-alloc`, testé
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
    `silex-paging`, qui laisse les tables intermédiaires en place et
    refuse une adresse dans une grande page). W^X imposé par `Mapper::map`
    ; tout retrait est suivi d'`invlpg`. Un contrôle de démarrage silencieux
    (`check_remap`) projette, écrit, retire, reprojette sur une autre trame
    et relit : sans `invlpg`, il échoue sous QEMU (KVM et TCG). Deux règles
    de l'étape 1, décidées par `kernel_map_refusal` (`silex-paging`, testé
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
    dans la crate `silex-heap` (sans `unsafe`, testée sur l'hôte et sous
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
  cause se lit avec `process_status`. Les appelants bloqués sur un `Endpoint`
  qui n'a plus aucun détenteur `RECEIVE` reçoivent l'erreur `PeerClosed`.
- **Relance sans recâblage** : c'est `init` qui crée les `Endpoint` des
  services et qui en garde une poignée. À la relance, il redonne le droit
  `RECEIVE` au nouveau processus ; les poignées des clients restent valides.
- **Verrouillage** : au jalon 1.8, un verrou unique protège le noyau. Un
  verrouillage plus fin n'est introduit que si les mesures le justifient. La
  cible de 1 µs vaut pour un aller-retour sur un même cœur.
- **Miri** : seul outil autorisé à utiliser nightly pendant l'étape 1,
  version figée, lancé par `cargo xtask check`. Le système livré se compile
  en stable ; la règle amendée de 4.7 (étape 4) n'ajoute que la boucle
  rapide de `std`.
- **Affichage** : à l'étape 1, uniquement le port série. Le tampon
  d'affichage UEFI est transmis à `init` comme capacité `Memory`, mais rien
  ne dessine dedans avant l'étape 2.

### 6.4 Laissé au plan et au constructeur

- Découpage exact des crates et des modules.
- Algorithme de l'allocateur de pages (bitmap, buddy…) et du tas —
  tranché au jalon 1.2 (6.3, « Mémoire du noyau »).
- Disposition binaire exacte de `BootInfo`, des messages et du manifeste.
- Numéros et signatures exacts des appels système.
- Format de l'image mémoire des binaires utilisateur.

## 7. Patrons de conception

Employer les patrons de conception les plus efficaces et les plus
modernes. Voici ceux retenus, chacun là où il apporte une
garantie ou supprime un coût — jamais pour la forme (KISS, YAGNI) :

| Patron | Où | Ce qu'il garantit |
|---|---|---|
| Capacité-objet | tout le système | pas d'autorité sans poignée |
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
  scénarios aussi sans KVM (`SILEX_NO_KVM=1`), et `cargo xtask dist`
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
