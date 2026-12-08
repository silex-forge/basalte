# Silex — étape 3 : fichiers, console, terminal et shell

Date : 2026-12-07 · Statut : approuvé le 2026-12-08 · Conception d'ensemble :
[`2026-12-07-silex-os-design.md`](2026-12-07-silex-os-design.md) ·
Index et décisions transversales : [README des spécifications](README.md)
· Étape précédente : `2026-12-07-silex-etape-2-pilotes.md`

Ce document précise l'étape 3 de la feuille de route. Il s'appuie sur les
six objets du noyau, sur les conventions de protocole de l'étape 2
(section 7 : une crate par protocole, `hello` et versionnage, attente
seulement vers le bas, mémoire partagée défensive) et sur les ajouts au
noyau qu'elle demande (N1 à N10 et N12, README des spécifications,
section 7). Ceux qu'ajoute cette étape sont en
section 15. Un détail d'une spécification externe dont nous ne sommes pas
sûrs est marqué « à vérifier dans la spécification ».

## 1. Intention

Donner au système une mémoire durable et une première façon de s'en
servir : un disque partitionné, un système de fichiers sûr après une
coupure, un service de fichiers où l'on ne voit que ce qu'on vous a
confié, une console texte, un terminal et un shell qui liste, lit,
écrit des fichiers et lance des programmes **en leur donnant
explicitement leurs capacités**. C'est aussi l'étape où naissent
l'identité des applications, leurs autorisations et leurs quotas, sous
une forme texte que l'étape 6 habillera.

## 2. Objectifs, non-objectifs, anti-objectifs

### Objectifs

- Service de bloc (`blocksvc`) : table de partitions GPT, une capacité par
  partition, bornes vérifiées.
- Système de fichiers **silexfs**, conçu pour Silex : copie sur écriture,
  cohérent après une coupure à tout instant, sommes de contrôle des
  métadonnées, domaines de quota.
- Service de fichiers (`fs`) : une capacité par dossier ou fichier ouvert,
  aucun espace de noms global, étiquettes sans état qui survivent à la
  relance du service.
- **Bac à sable de chaque application et de chaque service** : au
  lancement, exactement trois dossiers — `config`, `cache`, `data` — pris
  dans une zone propre à son identité vérifiée, et rien d'autre de
  l'arbre (hors `resources`, ressources du système en lecture seule,
  9.3) ; tout le reste passe par le sélecteur du système ou un don
  explicite (9.6).
- Échange de fichiers avec l'hôte pendant le développement par
  `cargo xtask disk …`, avec le même code que le service.
- Bibliothèque d'exécution `rt` complète, chargeur de programmes en espace
  utilisateur, manifeste d'`init` qui démarre les services en deux temps
  (image de démarrage, puis disque).
- Console texte (tampon d'affichage + clavier), modèle de terminal
  réutilisable (grille, sous-ensemble VT, historique), shell.
- Identité vérifiée des programmes, courtier des autorisations `permd`
  (forme texte), quotas par application (mémoire, processeurs, part de
  processeur, disque ; le débit réseau est fixé dans la politique dès
  cette étape et appliqué à l'étape 7, 13.8).
- Localisation de tout ce que voit l'utilisateur, dès le départ :
  catalogues, service `locale`, dispositions de clavier en données,
  mise en forme régionale (section 14).

### Non-objectifs (pour cette étape)

- Plusieurs utilisateurs, connexion, chiffrement du disque.
- Tubes, redirections, scripts, variables d'environnement, contrôle des
  tâches au-delà d'un programme au premier plan.
- Liens symboliques, liens physiques, attributs étendus, permissions
  Unix : l'autorité, ce sont les capacités.
- Lecture de la partition FAT de démarrage par Silex.
- Sommes de contrôle des données (seulement des métadonnées, voir 8.9).

### Anti-objectifs (ce serait un échec même si ça marche)

- Un chemin absolu `/` qui donnerait à tout processus une vue de tout le
  disque ; `..` qui sortirait d'un dossier confié.
- `fork`, `exec` à la POSIX, signaux, UID/GID, bits `rwx`, `ioctl`, tty
  dans le noyau.
- Un programme qui reçoit au lancement une capacité qu'on ne lui a pas
  donnée explicitement (pas d'héritage implicite de tout le shell).
- Un système de fichiers qu'une coupure peut laisser incohérent et qui
  demande un `fsck` pour redémarrer.
- Une autorisation accordée parce qu'un programme l'a déclarée : déclarer
  permet seulement de **demander**.

## 3. Architecture

### 3.1 Processus et capacités

```
                      ┌──────────────────── init ───────────────────────┐
                      │ manifeste compilé · image de démarrage · relance │
                      └──┬──────────┬──────────┬───────────┬─────────────┘
          (étape 2)      │ registre │ registre │ fs admin  │ fs : ses 3 dossiers,
   devmgr ◀──────────────┘ {block}  │ {display,│           │ appdata (CREATE,
     │                     ▼        │  input}  ▼           │ ADMIN), apps (RO)
     │ SEND          ┌──────────┐   │   ┌───────────┐      ▼
     ▼               │ blocksvc │   │   │    fs     │  ┌────────┐ MANAGE sur
  virtio-blk ◀───────│  GPT     │◀──┼───│ silexfs   │◀─│ permd  │ l'Endpoint
                     └──────────┘   │   └───────────┘  │courtier│ de fs
                       partition    │     ▲   ▲        └───┬────┘ (révocation)
                       (étiquette)  │     │   │ user,apps  │ invite
                                    ▼     │   │            ▼
  virtio-gpu, virtio-input ◀── ┌─────────┐│ ┌──────────────────┐
                               │ console │◀─│      shell       │
                               │ grille, │  │ term, user (RW), │
                               │ ligne   │  │ apps (RO), permd │
                               │ système │  │ (lanceur), ses 3 │
                               │         │  │ dossiers         │
                               └─────────┘  └───────┬──────────┘
                                    ▲  term         │ crée, avec capacités
                                    └──────────┐    ▼ explicites + quotas
                                             ┌──────────────────┐
                                             │ programme        │
                                             │ term, permd (son │
                                             │ identité),       │
                                             │ config, cache,   │
                                             │ data, ce qui est │
                                             │ donné            │
                                             └──────────────────┘
```

### 3.2 Couches et sens des appels

Règle d'attente de l'étape 2 (7.4) : on ne bloque que vers le bas. Ordre
des couches, du bas vers le haut : pilotes < `blocksvc` < `fs` <
console < `permd` < shell < programmes. `permd` appelle `fs` (sa
mémoire) et la console (ses invites, réponse immédiate ; le choix de
l'utilisateur revient par notification) ; `fs` et la console n'appellent
jamais `permd`. Aucun cycle.

## 4. Bibliothèque d'exécution `rt`

### 4.1 Décision : pas d'`async`

La conception d'ensemble (4.5) prévoyait, avant son amendement du
2026-12-08, « un exécuteur `async` minimal ».
**Décision : pas d'`async` dans `rt` ni dans les services.** Chaque processus est une
boucle d'événements à un fil (`rt::event::Loop`) : elle attend son
`Endpoint` (notifications liées comprises, avec échéance N4) et répartit
vers des machines à états explicites ; les cœurs de protocoles sont
« sans IO » et synchrones. Raisons : KISS ; aucune allocation cachée de
futurs ; tests déterministes ; la règle d'attente vers le bas rend les
appels bloquants courts et sûrs ; pas de coloration `async` de toutes les
crates de protocole. Coût si c'est faux : les enchaînements longs côté
client (un programme qui attend une invite puis lit un fichier) s'écrivent
en états ; l'exécuteur pourra être ajouté au-dessus de la même boucle sans
changer un octet des protocoles ; une application écrite avec `std`
(étape 4 et suivantes) peut employer un exécuteur `async` à elle, en
Rust pur, sans que le système en dépende. **Ceci amende 4.5 de la
conception d'ensemble.** Décidé : la sûreté du parallélisme vient des
fils (section 4.6), pas d'un exécuteur ; `async` n'apporterait ni
sécurité ni performance aux services, et coûterait en légèreté et en
qualité (coloration, allocations cachées).

### 4.2 Contenu

- `silex-syscall` : enveloppes des appels système, seule crate `unsafe`
  de l'espace utilisateur avec le module de mémoire partagée de `rt`
  (chaque bloc `// SAFETY:`) ; poignées typées
  (`Handle<Endpoint>`, `Handle<Memory>`… : types enveloppes, droits
  vérifiés à la conversion par `handle_info`).
- `silex-rt` : point d'entrée `_start`, lecture du bloc de démarrage
  (4.3), tas (logique `silex-heap` du noyau réutilisée derrière son trait
  `HeapMemory`, pages prises par `memory_create` / `memory_map` dans une
  région réservée de 1 Gio d'adresses virtuelles), gestionnaire de
  panique (message sur la capacité `log` si elle est donnée, sinon
  `debug_write` en développement, puis `process_exit` avec le code
  `PANIC`), échec d'allocation = sortie avec le code `OUT_OF_MEMORY`
  (4.4), boucle d'événements, accès défensif à la mémoire partagée,
  `rt::caps::get::<T>("user")`.
- Macro `silex_rt::entry!(main)` (déclarative) ; `main(ctx) -> Result<(),
  AppError>` ; le code de sortie est lu par le parent avec
  `process_status`.
- `no_std` + `alloc` partout ; aucune crate tierce.

### 4.3 Bloc de démarrage

Une `Memory` en lecture seule projetée dans le processus avant son
démarrage ; son adresse est passée dans `rdi`. Contenu (disposition
exacte laissée au plan) : signature, version ; arguments (UTF-8,
256 au plus, 64 Kio au total) ; table des capacités nommées
(`nom` ≤ 31 octets ASCII, indice de poignée, type d'objet, identifiant de
protocole attendu) ; identité affichable du programme ; quotas reçus (à
titre d'information) ; **espace de noms du processus** : table
`préfixe de chemin → capacité nommée` (`/config`, `/cache`, `/data` pour
toute application ; d'autres préfixes donnés explicitement par le lanceur,
par exemple `/src` ou `/toolchain` pour le compilateur, étape 5) ;
**dossier courant** (un chemin dans cet espace, `/data` par défaut) ;
**variables d'environnement** (paires UTF-8, 64 Kio au plus). Rien n'est
hérité implicitement : le lanceur écrit le bloc de l'enfant, et une
variable d'environnement ne porte aucune autorité (un chemin n'ouvre rien
qui ne soit dans l'espace de noms). Ce qu'un programme sait de son monde
est dans ce bloc. (Espace de noms, dossier courant et environnement sont
introduits avec `rt` pour que `std`, étape 4, s'y pose sans changer le
format.)

### 4.4 Codes de sortie réservés

`0` succès ; `1` échec ordinaire ; `PANIC`, `OUT_OF_MEMORY`
(quota de mémoire atteint), `KILLED` (tué par son parent), `FAULT`
(faute du processeur, rapportée par le noyau). Le shell et, à l'étape 6,
la session traduisent ces codes en messages (« a atteint sa limite de
mémoire (128 Mio) »).

### 4.5 `rt`, la couche sur laquelle `std` s'assiéra

Le portage de la bibliothèque standard (étape 4, qui suit directement
celle-ci : ordre décidé par le propriétaire, README des spécifications) ne
définit pas une seconde interface avec le système : `std` pour Silex
sera écrit **au-dessus de `rt`** et de ses crates, comme `std` pour Linux
l'est au-dessus des appels système. D'où des règles pour `rt` dès
maintenant :

| Ce que `std` demandera | Ce que `rt` fournit déjà (même interface) |
|---|---|
| allocateur | tas de `rt` (`GlobalAlloc`) |
| fichiers | `rt::fs` sur les capacités ; `rt::fs::resolve(chemin)` applique l'espace de noms du processus (4.3) : le plus long préfixe choisit la capacité, le reste est parcouru composant par composant (pas de `..` au-delà du préfixe) ; `std::fs::File::open("/data/notes.txt")` passera par là ; jamais de racine globale |
| processus | `silex-spawn` (constructeur) pour `std::process::Command` ; capacités nommées et espace de noms explicites ; attente de la fin par la notification de sortie et `process_status` ; tuyaux (`Stdio::piped`) en anneaux `silex-ring` sur `Memory` partagée |
| fils | `thread_create` ; stockage local aux fils : base `FS` par fil (ajout N17, section 15) ; mise en attente d'un fil (`park`) sur une `Notification` propre à chaque fil |
| temps | `clock_now` monotone et UTC (N5) |
| arguments, environnement, dossier courant | bloc de démarrage (4.3) ; `silex-spawn` copie l'environnement du parent seulement si le constructeur le demande (`Command` de `std` le demandera, comme ailleurs) |
| sortie standard, erreur | session `term` si elle est donnée, sinon `log` |
| réseau | capacités réseau de l'étape 7 ; avant elle, erreurs `Unsupported` |
| erreurs | codes stables de `rt` traduits en `std::io::ErrorKind` |

Toute fonction de `rt` est donc conçue comme le ferait l'implémentation
d'une plate-forme de `std` : sans état global caché, erreurs typées,
aucune hypothèse POSIX. Les sources de `rt`, des services et des
applications se construisent à cette étape sur l'hôte par compilation
croisée et, dès l'étape 5, sur Silex lui-même (README : système minimal
viable) : aucune étape de construction propre à l'hôte n'est ajoutée en
dehors de celles que fait `xtask`.

### 4.6 Fils et réserve de fils de `rt`

Règle transversale (README) : **chaque brique est multi-fil partout où
elle peut l'être**, sauf là où l'ordre est l'argument de correction ou de
sécurité. `rt` donne pour cela :

- **`rt::thread`** : `spawn(pile, f)`, `join`, nom, affinité facultative
  à l'intérieur du masque du processus ; pile allouée par `rt` avec page
  de garde non projetée ; stockage local aux fils (N17).
- **Primitives** : `Mutex`, `RwLock`, `Condvar`, `Once`, `Parker`, canaux
  MPSC bornés, tous sur `futex_wait` / `futex_wake` (N18), sans appel
  système hors contention ; compteurs atomiques. Pas d'autre primitive.
- **Réserve de fils** `rt::pool` : un fil par processeur utilisable,
  file locale par fil, vol de la moitié de la file d'un voisin quand la
  sienne est vide. Chaque file est protégée par un `Mutex` court ; la
  file de Chase-Lev sans verrou est **écartée** : le gain est faible à la
  granularité de nos tâches (une requête, une bande de pixels) et la
  preuve qu'elle demande coûterait en qualité et en stabilité ;
  mesure consignée en 3.6, révisable par mesure seulement.
- **Taille de la réserve : depuis le masque d'affinité reçu, jamais
  depuis la machine** : `n = max(1, min(|masque|, ⌈part × |masque|⌉))`
  où `part` est la part de processeur du quota (13.8 ; 100 % si aucune).
  Une application à `cpus = 2`, `cpu = 25 %` sur une machine à 16 cœurs a
  donc un seul fil de réserve ; plus de fils n'ajouteraient que de la
  contention dans le même budget.
- **Services : plusieurs fils en réception sur le même `Endpoint`**
  (N19) : un service lance `n` fils de service (même formule) qui
  appellent tous `receive` ; le noyau donne chaque message à un fil en
  attente ; **la réponse part du fil qui a reçu** (emplacement de réponse
  propre à chaque fil) — pas de jeton de réponse transférable, ce qui
  garde la règle « pas de réponse différée » (étape 2, 7.4) et ne crée
  aucun chemin de réponse égaré. Les boucles d'événements à un fil (4.1)
  restent la forme des composants volontairement séquentiels.
- **Pourquoi toujours pas d'`async`** : le parallélisme vient des fils ;
  les appels sont courts (attente vers le bas seulement) ; un fil bloqué
  coûte une pile, pas un cœur.
- **Mémoire partagée et frontières de confiance** (règle de sécurité,
  README) : aucun fil ne partage de mémoire au travers d'une frontière de
  confiance autrement que par une `Memory` explicite avec un protocole
  défini ; tout tampon partagé avec un autre processus est **copié avant
  d'être validé** (le pair peut le modifier entre le contrôle et
  l'usage) ; les fils d'un même processus sont un même domaine de
  confiance.
- **Tests** : primitives, réserve et anneaux sous `loom` (exploration des
  entrelacements) et Miri sur l'hôte ; scénarios de charge sous QEMU avec
  `-smp 1`, `-smp 4`, `-smp 8`.

### 4.7 Modèle d'exécution des composants de l'étape

| Composant | Fils | État partagé et protection | Volontairement séquentiel | Mise à l'échelle ; sur un cœur | Tests de concurrence |
|---|---|---|---|---|---|
| `init` | 1 | aucun | tout : l'ordre de démarrage et de relance est l'argument de correction (sécurité, stabilité) | ne grandit pas ; identique | scénarios de pannes sous `-smp 4` |
| `blocksvc` | `n` fils de service (4.6) | table des partitions en lecture seule après démarrage ; aucune autre | rien | autant de requêtes en vol que de fils, jusqu'à la profondeur de file du pilote ; un fil sur un cœur | charge de lecture parallèle (`-smp 8`), Miri sur la logique GPT |
| `fs` : lectures | `n` fils de service | cache de blocs **partitionné en 16 éclats** (hachage du numéro de bloc), un `Mutex` par éclat ; table d'objets lue sous un `RwLock` ; ordre des verrous : table d'objets → éclat de cache → jamais l'inverse | — | lecteurs concurrents sans limite ; un cœur : correct, sans gain | `loom` sur le cache à éclats, propriétés aléatoires multi-fils sur l'hôte, scénario `fs-parallel` (8 lecteurs, 2 écrivains) |
| `fs` : écritures et validation | les écritures préparent leurs blocs neufs en parallèle ; **un seul fil de validation** | file de validation MPSC ; les écrivains attendent la validation qui les couvre | **la validation** (écriture, vidage, superbloc, vidage : 8.5) est faite par un seul fil : son ordre est l'argument de cohérence après coupure (sécurité des données > performance) | les lots d'1 s amortissent ; un cœur : identique | scénario de coupure (`crash`) sous `-smp 4` ; `loom` sur la file de validation |
| `permd` | 1 fil de décision + `n` fils de lecture | registre des autorisations : **un seul écrivain** (le fil de décision) ; les lecteurs (`list`, `recent`, Réglages) lisent un instantané publié par échange atomique de pointeur (instantané immuable, compteur de références) | **le chemin de décision** (demande → invite → accord → fabrication → journal) : l'ordre est l'argument de sécurité | lectures parallèles ; un cœur : identique | `loom` sur la publication d'instantané ; scénario `perm-race` (deux demandes simultanées pour la même ressource → une seule invite) |
| `locale` | 1 | aucun | tout (rare, petit) | — | — |
| console | 1 fil d'entrée (clavier) + 1 fil de rendu | grille de texte sous `Mutex` ; ligne système : seul le fil de rendu écrit | rendu des invites | rendu par bandes inutile à cette taille (légèreté) | scénario de frappe pendant défilement intense |
| terminal (`silex-term`) | 1 par session | aucun | l'analyse VT est séquentielle par nature | — | tests de propriétés sur l'hôte |
| shell | 1 | aucun | tout | — | — |
| `silex-fs` (crate) | sans fil | structures immuables entre validations | — | — | Miri, `loom` via `fs` |

## 5. Chargeur de programmes : `silex-spawn`

Pas de `fork` ni d'`exec` : un processus en **construit** un autre.
`silex-spawn` (patron constructeur) :

```
Spawn::from_image(bytes)          // ELF statique, position indépendante
    .arg("…")
    .cap("term", term)            // capacité nommée, droits déjà réduits
    .cap("user", user.reduce(READ))
    .identity(handle_permd)       // poignée du courtier à son identité
    .quota_pages(…).cpu_budget(…).cpus(mask).priority(APP)
    .start()? -> Child            // Process (MANAGE) + notification de fin
```

Étapes : validation de l'ELF (`silex-elf`, jalon 1.5), `process_create`
avec quota et priorité (N16), une `Memory` par segment (copie,
droits W^X), projection dans l'enfant (N8), pile avec page de garde,
placement aléatoire (adresses tirées par le parent avec le générateur du
noyau prévu au jalon 1.5 — à défaut, `rdrand` ; à préciser par le plan),
`process_grant` de chaque poignée (N8), bloc de démarrage, budget et
affinité (N13, N14), notification de fin, `process_start`. Le parent
ne donne que ce qu'il nomme. Le chargeur lit l'image par le service de
fichiers dans une `Memory` à lui, ou depuis l'image de démarrage.

## 6. Manifeste d'`init` et démarrage en deux temps

### 6.1 Format

Un seul format texte pour tous les manifestes de Silex (services,
pilotes, applications) : lignes `clé = valeur`, sections `[nom]`, listes
entre crochets, commentaires `#`, UTF-8. Lecteur dans `silex-manifest`
(sans `unsafe`, testé sur l'hôte, y compris par des entrées aléatoires
mutées par un générateur déterministe). Pour `init` et `devmgr`, `xtask`
compile le manifeste en table binaire validée à la construction : `init`
ne contient aucun lecteur de texte (base de confiance plus petite), et une
erreur (capacité inconnue, dépendance circulaire, binaire absent) est
une erreur de construction. Coût si c'est faux : changer un service de
démarrage demande de reconstruire — sans gêne, il n'y a pas de
configuration modifiable avant que les fichiers existent.

### 6.2 Entrée d'un service

```
[fs]
source   = boot:fs                 # ou fs:system/bin/<binaire>
after    = [blocksvc]
caps     = [registry:block?, endpoint:blocksvc, partition:silexfs]
quota    = 24M
priority = service
restart  = 5/30s
```

Genres de capacités : `registry:<classes>` (étiquette du registre de
l'étape 2), `endpoint:<service>` (`SEND` vers un service), `receive`
(implicite : l'`Endpoint` du service, créé et gardé par `init`),
`fs:<chemin>:<droits>` (dossier obtenu par `init` auprès de `fs` puis
réduit), `fs-admin`, `manage:<service>` (`MANAGE` sur l'`Endpoint` d'un
service, pour `permd`), `framebuffer`, `log`.

### 6.3 Deux temps

1. **Image de démarrage** (dans la partition EFI, chargée par le
   chargeur, cible < 1 Mio) : `init`, `devmgr`, les trois pilotes,
   `blocksvc`, `fs`, `console`, `shell` (secours).
2. Quand `fs` répond, `init` lui demande la racine (étiquette
   d'administration), en dérive les dossiers du manifeste et lance les
   services dont la source est `fs:` (à cette étape `permd` ; à l'étape 6
   le compositeur, la session, le bureau).

Raison : la partition EFI ne porte que le strict nécessaire pour
atteindre le disque ; le reste se met à jour sur silexfs. Si `fs` ne
démarre pas (disque absent, aucun superbloc valide), `init` lance la
console et le shell de l'image de démarrage **sans** capacité de
fichiers : `shell: files unavailable (<raison>)`. C'est le mode de
secours.

## 7. Stockage : GPT et `blocksvc`

- **Disque de données** : un second disque `virtio-blk`
  (`target/run/disk.img`, brut, creux, 1 Gio par défaut). La partition
  de démarrage reste un dossier vvfat comme à l'étape 1 : la règle « aucune
  image de démarrage n'est construite » tient ; seule l'image du disque de
  données est nouvelle. `cargo xtask run` la garde d'une exécution à
  l'autre (les fichiers de l'utilisateur survivent) ; les scénarios
  travaillent sur une copie neuve.
- **GPT seulement** (`silex-gpt`, sans `unsafe`, testé sur l'hôte) : en-tête
  primaire au LBA 1, tableau des entrées, en-tête de secours au dernier LBA ;
  CRC32 de l'en-tête et du tableau vérifiés ; en-tête primaire invalide →
  secours ; les deux invalides → disque refusé. Un MBR protecteur est
  attendu au LBA 0 et ignoré ; un MBR seul est refusé (anti-objectif :
  pas d'héritage). Le type de partition de silexfs est un GUID fixé une
  fois (tiré au hasard par le plan, écrit dans `silex-gpt`). `blocksvc`
  n'écrit jamais la table : la partitionner est le travail de `xtask`
  (puis d'un installateur, hors de cette étape).
- **`blocksvc`** est l'unique client du pilote ; il obtient sa fenêtre DMA
  (2 Mio) et en dérive une sous-fenêtre par partition ouverte
  (`memory_derive`, sans `DMA`). Protocole `silex-proto-partition`
  (`hello`, `list`, `open(index)` → session + fenêtre, `read`, `write`,
  `flush`, `info`) : mêmes formes que `silex-proto-block`, LBA relatifs à la
  partition, bornes vérifiées, blocs de 4 Kio. L'étiquette d'une poignée
  de partition désigne une partition et un mode (lecture seule ou
  lecture-écriture) : `fs` ne peut lire ni la partition EFI, ni une autre.
  Pas de cache dans `blocksvc` (le cache est dans `fs`, qui sait ce qui est
  métadonnée).

## 8. silexfs

### 8.1 Choix du format

| Critère | FAT32 / exFAT | ext2 | ext4 (sous-ensemble) | **silexfs (nouveau)** |
|---|---|---|---|---|
| Héritage | 8.3, noms longs bricolés | inodes, UID/GID, bits `rwx`, liens | idem + journal JBD2 | aucun |
| Cohérence après coupure | non | non (`fsck`) | oui, mais par un journal complexe | oui, par construction (copie sur écriture) |
| Sommes de contrôle | non | non | métadonnées (option) | métadonnées |
| Taille du code (estimée) | petite | moyenne | grande | moyenne (< 4 000 lignes) |
| Échange avec l'hôte | montage direct | montage, `debugfs`, `mke2fs -d` | montage | `cargo xtask disk`, même crate |
| Correspond aux capacités | non | non | non | oui (pas de chemins absolus, pas de `..`, domaines de quota) |

**Décision : silexfs**, format conçu pour Silex. Raisons : léger,
moderne, cohérent après coupure sans journal ni `fsck`, aucun héritage,
modèle de données taillé pour les capacités et les quotas ; et l'échange
avec l'hôte est assuré par le **même** code que le service, puisque la
logique du format est une crate sans IO (`silex-fs`) que `xtask` utilise
sur l'hôte. Coût si c'est faux : pas de montage direct sous Linux (seul
`xtask` lit et écrit l'image ; un pont FUSE pourra venir plus tard, hors du
système livré) ; un format neuf peut perdre des données s'il est bogué —
d'où les tests d'injection de coupure de 8.8, exigés avant toute écriture
réelle. Cette décision est l'une de celles que le propriétaire doit
vérifier d'abord (README des spécifications).

### 8.2 Principes

- Blocs de 4 Kio. Rien n'est jamais réécrit en place, sauf les deux
  superblocs.
- Une **table des objets** (arbre radix) associe à chaque identifiant
  d'objet l'adresse de son nœud. Modifier un objet = écrire ses nouveaux
  blocs ailleurs, puis le nouveau nœud, puis le chemin de la table jusqu'à
  sa racine, puis un superbloc qui désigne la nouvelle racine.
- Identifiants d'objets sur 40 bits, **jamais réutilisés** (compteur dans
  le superbloc ; 10¹² créations) : une poignée vers un objet supprimé ne
  peut jamais désigner un autre objet. Pas de numéro de génération.
- Sommes de contrôle : CRC32C, sur chaque bloc de métadonnées, rangée dans
  le **pointeur** qui le désigne (un bloc écrit au mauvais endroit, ou
  une écriture déchirée, est détecté). Chaque bloc de métadonnées porte
  aussi son genre, l'identifiant de l'objet et la génération de son
  écriture. CRC32C écrit dans le dépôt (table, valeurs de test connues),
  pas de crate.

### 8.3 Disposition

| Bloc / structure | Contenu |
|---|---|
| 0 et 1 | superblocs A et B, écrits en alternance (génération paire → A, impaire → B) : signature `SILEXFS\0`, version du format (1), taille de bloc, nombre de blocs, génération (u64), UUID du volume, pointeur de la racine de la table des objets, pointeur de la racine de la carte d'espace, prochain identifiant d'objet, heure UTC de la validation, CRC32C du superbloc |
| pointeur | 16 octets : numéro de bloc (u64), CRC32C (u32), genre (u8), réservé |
| table des objets | radix à 5 niveaux de 256 pointeurs par bloc (8 bits d'identifiant par niveau) ; sous-arbre vide = pointeur nul |
| nœud d'objet (un bloc) | genre (fichier, dossier), domaine de quota (u32), taille (u64), création et modification (ns UTC), drapeaux ; puis soit des données en ligne (≤ 3 840 octets), soit jusqu'à 240 étendues `{bloc logique u32, longueur u32, bloc physique u64}`, soit 240 pointeurs vers des blocs d'étendues (un seul niveau d'indirection) |
| dossier | son contenu est une suite triée de blocs d'entrées `{objet u64, genre u8, longueur u8, nom}` ; aucune entrée ne chevauche deux blocs ; recherche dichotomique sur la première entrée de chaque bloc puis dans le bloc |
| carte d'espace | blocs de bits (1 bit par bloc, 32 768 blocs = 128 Mio par bloc de carte), désignés par un radix comme la table des objets |
| objet 1 | table des domaines de quota : `{limite en blocs, blocs utilisés}` par domaine ; domaine 0 = système, sans limite |
| objet 2 | racine de l'arbre |

### 8.4 Arbre livré

```
racine (objet 2 ; détenue par init seulement)
├── system/      programmes, applications installées, polices, icônes,
│   ├── bin/     thèmes ; lecture seule pour tous sauf l'installateur
│   └── apps/<id-application>/   app.manifest, binaire, ressources
├── appdata/     une zone par identité (applications ET services, 9.6)
│   ├── org.silex.permd/{config,cache,data}/
│   ├── org.exemple.editeur/{config,cache,data}/
│   ├── dev.<nom>/{config,cache,data}/      identité de développement
│   └── local.<empreinte>/{config,cache,data}/  programme non installé
└── user/        fichiers personnels de l'utilisateur (Documents,
                 Images…) ; aucune application ne les voit sans
                 sélecteur ou don explicite
```

`user/` n'est pas un espace de noms ambiant : seuls le gestionnaire de
fichiers, le sélecteur du système et le shell (9.6) en reçoivent une
poignée, et c'est visible dans les réglages.

### 8.5 Validation d'un lot (commit)

1. Écrire tous les blocs modifiés à leurs nouveaux emplacements.
2. `flush`.
3. Écrire le superbloc de la génération suivante (emplacement alterné).
4. `flush`.

Un bloc libéré pendant le lot N ne redevient allouable qu'une fois le
superbloc N écrit et vidé (il peut encore être désigné par la génération
N−1). Déclencheurs : 1 s après la première modification, `sync` d'un
client, plus de 8 Mio modifiés, arrêt du service. Après une coupure, on
retrouve exactement la dernière génération validée : rien n'est à
réparer. **Ce qui est perdu** : au plus les modifications de la dernière
seconde que personne n'a validées par `sync` ; `sync` valide tout (il n'y
a pas de `fsync` d'un seul fichier : coût, un `sync` peut attendre
l'écriture de données d'autres clients).

### 8.6 Montage

Lire les deux superblocs, garder la génération la plus haute dont la
somme est bonne ; aucune → `fs: no valid superblock`, mode de secours (6.3).
Chaque bloc de métadonnées est vérifié à sa lecture ; une somme fausse
rend `Corrupted` pour l'objet concerné (le reste du volume reste
utilisable) et écrit `fs: corrupted block <n> (object <id>)`. La
vérification complète est hors ligne : `cargo xtask disk check`.

### 8.7 Limites

| Grandeur | Limite |
|---|---|
| Volume | 2³² blocs (16 Tio) |
| Fichier | 2³² blocs (16 Tio), 240 × 240 étendues |
| Nom | 1 à 255 octets UTF-8 valides, sans `/` ni NUL, ni `.` ni `..` |
| Entrées par dossier | 65 536 |
| Objets créés sur la vie du volume | 2⁴⁰ |
| Domaines de quota | 2³² |

### 8.8 Tests exigés

- Hôte et Miri : chaque structure, chaque opération, propriétés aléatoires
  (générateur déterministe) comparées à un modèle en mémoire (une table
  `chemin → contenu`).
- **Injection de coupure** sur l'hôte : un disque simulé qui enregistre
  les écritures ; pour une suite d'opérations, on « coupe » après chaque
  écriture possible (et avec les écritures non vidées réordonnées ou
  perdues), on remonte : le volume doit valoir l'état d'une génération
  validée, jamais autre chose.
- Scénario QEMU `fs-crash` (jalon 3.4).

### 8.9 Ce qui n'est pas fait

Sommes de contrôle des données (une corruption silencieuse d'un bloc de
données n'est pas détectée ; c'est la cible d'une version 2 du format),
compression, instantanés (la copie sur écriture les rendrait faciles :
YAGNI), chiffrement, défragmentation, redimensionnement.

## 9. Service de fichiers `fs`

### 9.1 Étiquettes sans état

Chaque dossier ou fichier ouvert est une poignée `SEND` vers l'`Endpoint`
de `fs`, dont l'étiquette (64 bits, N12) dit tout :

```
 63            24 23     16 15              0
┌────────────────┬─────────┬─────────────────┐
│ objet (40 bits)│ droits  │ autorisation    │
└────────────────┴─────────┴─────────────────┘
```

- **droits** : `READ` (lire un fichier, lister un dossier), `WRITE`
  (écrire un fichier), `CREATE` (créer dans un dossier), `DELETE`
  (supprimer, renommer dans un dossier), `ADMIN` (domaines de quota,
  marques d'autorisation) ; trois bits réservés.
- **autorisation** : 0 pour une capacité directe (dossier privé d'une
  application, `user` du shell) ; sinon le numéro d'une autorisation du
  courtier (section 13), recopié dans toute poignée obtenue à partir de
  celle-ci et impossible à changer pour le client. C'est ce qui rend une
  autorisation révocable d'un seul coup (N15).

`fs` ne garde aucune table de fichiers ouverts. Raisons : une relance de
`fs` est invisible pour ses clients (leurs poignées gardent leur sens,
l'`Endpoint` étant gardé par `init`) ; pas de fuite quand un client meurt
(rien à libérer) ; pas besoin d'être prévenu de la fermeture d'une
poignée. Coût : la position de lecture est chez le client (lectures et
écritures à décalage explicite) ; un objet supprimé laisse des poignées
qui répondent `NotFound` (identifiants jamais réutilisés : sûr).

### 9.2 Protocole `silex-proto-fs` (version 1.0)

Sur une poignée de dossier :

| Méthode | Effet |
|---|---|
| `stat` | genre, taille, dates, droits de la poignée, domaine et usage du domaine |
| `open(nom, droits)` | poignée de l'enfant, droits ⊆ ceux de la poignée, même autorisation |
| `create_file(nom)`, `create_dir(nom)` | exige `CREATE` ; l'objet hérite du domaine du dossier |
| `list(curseur, Memory)` | entrées écrites dans une mémoire du client (N9), curseur rendu (sans état : nom de la dernière entrée) |
| `remove(nom)` | exige `DELETE` ; dossier vide seulement |
| `rename(nom, dossier_cible, nouveau_nom)` | exige `DELETE` ici et `CREATE` sur la cible (poignée transférée, reconnue par `handle_info` étendu, N7) ; refusé entre volumes ; recompte les blocs si le domaine change, `QuotaExceeded` si la cible n'a pas la place |
| `reduce(droits)` | nouvelle poignée, droits réduits, même autorisation |

Sur une poignée de fichier : `stat`, `read(décalage, longueur, Memory,
décalage_mémoire)` (ou en ligne jusqu'à 192 octets), `write(…)` (exige
`WRITE`), `truncate(taille)`, `sync`, `reduce`.

Réservé à l'étiquette d'administration (`init`, `permd`) : `root`,
`create_domain_dir(nom, limite)`, `domain_usage(domaine)`,
`set_domain_limit`, `mark(poignée, autorisation)` (fabrique une copie
marquée d'un numéro d'autorisation).

Les noms ne sont **qu'un composant** : pas de `/` dans un nom, pas de
`..`. La marche dans un chemin (`a/b/c`) est faite par le client (`rt::fs`)
par ouvertures successives. Une poignée de dossier confine donc son
détenteur à ce sous-arbre, par construction.

### 9.3 Vue de l'arbre d'un processus

Un processus reçoit ses dossiers comme capacités nommées dans son bloc de
démarrage : toujours ses trois dossiers `config`, `cache`, `data` (9.6) et
`resources` (polices, icônes, thèmes ; lecture seule) ; en plus, et
seulement s'ils lui sont donnés explicitement, `user` ou des fichiers et
dossiers choisis. Il n'existe pas de racine commune : deux processus qui
reçoivent `data` ont deux dossiers différents.

### 9.4 Quotas de disque

Chaque objet appartient à un domaine (celui du dossier où il est créé).
Une entrée de la table des domaines porte, en plus de sa limite et de son
usage, son **genre** (`config`, `cache`, `data`, `user`, `system`) et
l'identité à laquelle il appartient. `fs` compte les blocs désignés par la
génération courante (données et nœuds) et refuse au-delà de la limite
(`QuotaExceeded`, la requête n'a aucun effet). Chacun des trois dossiers
d'une application est un domaine (limites en 9.6). Les fichiers que
l'utilisateur confie à une application dans `user` comptent pour le
domaine de `user`, pas pour l'application : le quota de disque limite ce
qu'une application peut **accumuler pour elle-même**.

### 9.5 Cache

Cache de blocs dans `fs` (8 Mio par défaut, LRU), métadonnées et données ;
lectures par la fenêtre de `blocksvc`, une copie vers la mémoire du client.

### 9.6 Bac à sable : `config`, `cache`, `data`

Exigence du propriétaire : chaque application est enfermée dans ses
propres dossiers. Décisions :

- **Ce qu'on reçoit** : au lancement, exactement trois capacités de
  dossier, `config`, `cache`, `data`, en lecture-écriture, racines de
  `appdata/<identité>/config`, `…/cache`, `…/data`. Rien d'autre de
  l'arbre, sauf `resources` (polices, icônes, thèmes et catalogues du
  système, en lecture seule, sans aucune donnée de l'utilisateur ni
  d'une autre application, 9.3). Tout autre accès vient du sélecteur du système (13.4 ; étape 6,
  9.3) ou d'un don explicite (`run --grant`, « Ouvrir avec »).
- **Clé** : l'identité vérifiée calculée par `permd` (13.2) — jamais un
  nom choisi par le programme. Le dossier est créé par `permd` (seul à
  détenir `appdata` avec `CREATE` et `ADMIN`) à la première exécution,
  avec ses trois domaines de quota.
- **Sens de chaque dossier** :

| Dossier | Contenu | Le système peut… | Sauvegarde | Quota par défaut (manifeste ; réglable) |
|---|---|---|---|---|
| `config` | réglages de l'application, petits | l'exporter et l'importer (Réglages : « Exporter la configuration » vers un fichier choisi) | incluse | 1 Mio (16 Mio au plus) |
| `cache` | ce qui peut être recalculé ou retéléchargé | **le vider à tout moment**, application arrêtée ou non (les fichiers disparaissent ; une poignée ouverte rend `NotFound`) : quand l'espace libre du volume passe sous 10 %, `permd` vide les caches les moins récemment utilisés ; sur « Vider le cache » | **exclue** | 64 Mio |
| `data` | le contenu que l'utilisateur crée dans l'application, et son état durable | rien sans l'utilisateur | incluse | 64 Mio |

  Le quota total d'une application est la somme des trois ; `df` et
  Réglages montrent les trois usages. Le marquage « exclu de la
  sauvegarde » est le genre `cache` du domaine (9.4) : un futur outil de
  sauvegarde le lira, rien d'autre n'est à prévoir maintenant.
- **Réinitialiser l'application** : `config` et `cache` vidés ; `data`
  gardé, sauf si l'utilisateur coche « Effacer aussi les données ».
  Les décisions d'autorisation sont oubliées en même temps.
- **Désinstaller** : `config` et `cache` supprimés, décisions et quotas
  oubliés ; pour `data`, l'utilisateur choisit (case « Garder mes
  données », cochée par défaut, parce que c'est son contenu) ; gardé,
  `data` reste dans `appdata/<identité>/data` et est retrouvé si
  l'application est réinstallée ; Réglages liste ces données orphelines
  et permet de les supprimer ou de les exporter.
- **Plusieurs instances** d'une application partagent les trois dossiers
  (même identité). `fs` n'a pas de verrous : une application qui ne sait
  pas partager déclare `single_instance = true`, et la session (étape 6)
  ou le shell met alors au premier plan l'instance existante au lieu d'en
  créer une autre. Les écritures concurrentes d'instances d'une même
  application sont son affaire, comme deux fils d'un même programme.
- **Versions** : une mise à jour d'une application installée garde son
  identité, donc ses dossiers ; migrer ses formats est son travail (le
  manifeste porte `version`, `config` porte ce que l'application y écrit).
  Un programme non installé a une identité par contenu
  (`local.<empreinte>`) : chaque binaire recompilé aurait des dossiers
  neufs ; d'où l'**identité de développement** : `run --dev <nom>`
  rattache le programme à `appdata/dev.<nom>/` (marquée « développement »
  partout où l'identité s'affiche, sans autorisation « Toujours »
  possible). Les dossiers `local.*` non utilisés depuis 30 jours sont
  supprimés par `permd`.
- **Services** : même règle. Un service système a une identité
  `org.silex.<service>` et reçoit d'`init` (manifeste : `sandbox = true`,
  la valeur par défaut) ses trois dossiers dans `appdata/org.silex.<…>/` ;
  `permd` y garde ses décisions (`data`), la session son jeu de couleurs
  (`config`). `init` les obtient par l'étiquette d'administration de `fs`
  au second temps du démarrage (6.3) : `permd` n'est pas encore là pour
  lui-même. Les services du premier temps (`devmgr`, pilotes, `blocksvc`,
  `fs`, console) n'ont pas de dossiers : ils démarrent avant les fichiers.
- **Fichiers temporaires** : il n'y a **pas** de dossier `tmp`. `rt::tmp`
  donne des fichiers en mémoire (une `Memory` par fichier, débitée du
  quota de mémoire de l'application), disparus à la fin du processus ;
  pour en passer un à un enfant, on lui transfère la `Memory`. Ce qui est
  trop gros pour la mémoire va dans `cache`. Raison : rien à nettoyer
  après une panne, rien de partagé entre applications, et un quatrième
  dossier n'aurait aucune garantie de plus que `cache`.
- **Shell et outils de développement** : le shell est par nature un outil
  à large autorité ; c'est explicite et visible. Il reçoit ses trois
  dossiers (historique dans `data`), `user` en lecture-écriture, `apps` en
  lecture seule, et rien de `system` en écriture ni d'`appdata`. Les
  programmes qu'il lance reçoivent **leurs** trois dossiers et seulement ce
  que `--grant` leur donne. Pour qu'un outil de développement voie plus
  (par exemple le `data` d'une application à déboguer), l'utilisateur le
  demande : `grant appdata <identité> [config|cache|data]` dans le shell
  ouvre une invite du courtier (ressource `appdata:<identité>`), qui
  rend une poignée marquée, révocable, au shell, qui peut la transmettre.

## 10. Console texte

- Processus `console` : propriétaire de l'écran (`display`, « la dernière
  session gagne ») et du clavier (`input`), serveur du protocole `term`
  (11.3) pour le shell.
- Police bitmap **Spleen** (licence BSD-2-Clause à vérifier, 22 ; listée
  dans `docs/dependencies.md`), format PSF2, 12 × 24
  (lecteur `silex-psf`, sans `unsafe`) : à 1280 × 800, 106 colonnes ×
  33 lignes. Couverture des lettres françaises (dont `œ`, absent de
  Latin-1) à vérifier dans la police ; un glyphe absent s'affiche `?`
  encadré.
- Disposition du clavier : crate `silex-keymap` (tables statiques, pas de
  XKB), dispositions `fr` (AZERTY, avec touches mortes `^` et `¨`) et
  `us` ; `fr` par défaut, choisie dans le manifeste. Les codes physiques
  viennent de `virtio-input` (codes de Linux) : les scénarios injectent
  des touches physiques et ne dépendent pas de la disposition.
- **Ligne système** : la dernière ligne de l'écran appartient à la console
  et à elle seule ; aucun programme ne peut y écrire (la grille du terminal
  a une ligne de moins). Elle montre l'état (programme au premier plan) et
  les **invites du courtier** (13.4). Quand une invite est ouverte, le
  clavier va à l'invite et aucune touche n'atteint le programme.
- Rendu : seules les cellules modifiées sont redessinées, puis `present`
  sur leurs rectangles. Pas de curseur clignotant (aucun réveil au repos).
- En build de test, chaque ligne de la grille rendue à l'écran est aussi
  écrite sur la série (`console: <ligne>|<texte>`) : les scénarios lisent
  le texte sans reconnaissance de caractères ; une capture et une somme de
  contrôle vérifient en plus le rendu.

## 11. Terminal

### 11.1 Modèle `silex-term`

Crate sans IO, sans `unsafe`, réutilisée par la console (étape 3), le
terminal graphique (étape 6) et plus tard SSH (étape 7) :

- **Analyseur** : machine à états du terminal DEC (diagramme de
  vt100.net), écrite dans le dépôt (pas la crate `vte` : 400 lignes de
  plus à nous, zéro dépendance) ; UTF-8, un caractère invalide devient
  `U+FFFD`.
- **Sous-ensemble VT** : C0 (`BEL`, `BS`, `HT`, `LF`, `CR`), `ESC 7/8`,
  CSI : `CUU`/`CUD`/`CUF`/`CUB`/`CUP`/`HVP`/`CHA`/`VPA`, `ED`, `EL`, `ECH`,
  `ICH`, `DCH`, `IL`, `DL`, `SU`, `SD`, `DECSTBM`, `SGR` (gras, souligné,
  inverse, 16 couleurs, 256 couleurs, couleurs directes 24 bits),
  `DECSET`/`DECRST` 25 (curseur) et 1049 (écran alternatif), 2004
  (collage encadré, pour l'étape 6) ; OSC 0/2 (titre). Le reste est ignoré
  sans erreur.
- **Grille** : cellules `{caractère, avant-plan, arrière-plan, attributs}` ;
  largeur des caractères : 1 ou 2 colonnes (table de largeur Unicode
  générée à la construction).
- **Historique** : anneau de lignes compactées (seules les cellules
  utilisées), 1 000 lignes dans la console, 5 000 dans le terminal
  graphique.
- **Encodage des touches** vers le programme : octets VT (flèches
  `ESC [ A`…, touches de fonction), comme un terminal ordinaire, pour que
  SSH (étape 7) soit un simple relais.

### 11.2 Ce qui n'est pas dans le noyau

Pas de tty, pas de discipline de ligne : l'édition de ligne est dans le
shell, l'écho est fait par le programme qui lit.

### 11.3 Protocole `silex-proto-term` (version 1.0)

| Méthode | Effet |
|---|---|
| `hello` | version |
| `open_session(Notification)` | une session : `Memory` avec deux anneaux d'octets (`silex-ring`) — sortie 64 Kio, entrée 4 Kio — et taille de la grille |
| `set_foreground(session)` | réservé au détenteur de la session principale (le shell) : à qui vont les touches |
| `size` | colonnes, lignes |

La notification porte trois bits : « entrée disponible », « place en
sortie », « événement » (redimensionnement ; **interruption** = `Ctrl+C`
reçu, livré à la session principale et pas comme un octet au programme).
Plusieurs sessions écrivent dans la même grille dans l'ordre où la
console vide leurs anneaux.

## 12. Shell

### 12.1 Chemins et capacités

- `a/b` : relatif au dossier courant ; `~` : `user` ; `@nom/…` : racine
  d'une capacité nommée du shell (`@apps/hello`). Pas de `/` initial.
- Le dossier courant est une poignée ; `cd` empile les poignées traversées,
  `..` dépile : le shell ne remonte jamais au-dessus de ce qu'il détient.
- Le shell reçoit : `term` (session principale), ses trois dossiers
  (9.6), `user` (lecture-écriture), `apps` (lecture seule), `permd`
  (étiquettes de lanceur et d'administration), `log`. C'est un outil à
  large autorité, et c'est affiché comme tel (9.6, dernier point).

### 12.2 Commandes intégrées

`help`, `ls`, `cd`, `pwd`, `cat`, `mkdir`, `rm`, `mv`, `cp`, `stat`,
`echo`, `write <fichier>` (écrit les lignes tapées jusqu'à `Ctrl+D`),
`df` (usage des domaines), `sync`, `locale` (langue, région, clavier ; 14.3), `caps` (capacités nommées détenues et
leurs droits), `jobs` (programmes lancés, mémoire et temps de processeur
consommés — N11), `kill`, `perms` (13.6), `clear`, `exit`.
Édition de ligne : flèches, effacement, historique de 100 lignes,
complétion des noms par `Tab`.

### 12.3 Lancer un programme

```
run [--grant nom=chemin[:ro]]… [--mem 64M] [--cpu 25%] [--cpus 1]
    [--dev <nom>] <programme> [arguments…]
<programme> [arguments…]          # forme courte : cherché dans @apps
```

- `<programme>` : un identifiant d'application installée (`@apps/<id>`), ou
  le chemin d'un fichier ELF (programme **non installé**).
- Le programme reçoit **seulement** : une nouvelle session `term` mise au
  premier plan, les capacités `--grant` (taper le chemin est l'acte
  d'autorisation de l'utilisateur, comme choisir dans le sélecteur de
  fichiers à l'étape 6), sa poignée `permd` à son identité (13.2), ses
  trois dossiers `config`, `cache`, `data` (9.6 ; `--dev` les rattache à
  une identité de développement), `resources`, ses quotas.
- `Ctrl+C` : la console livre « interruption » au shell, qui tue le
  programme au premier plan (`process_kill`, il en a `MANAGE`). Pas de
  signaux.
- À la fin du programme, le shell reprend le premier plan et traduit le
  code de sortie (4.4).

## 13. Autorisations et quotas : forme texte

Exigence du propriétaire : toute application obtient l'accord explicite
de l'utilisateur pour accéder au micro, à la caméra, au réseau, aux
fichiers et ressources semblables, et peut recevoir des quotas. Dans le
modèle à capacités c'est naturel : **une application démarre sans
autorité ; une autorisation est le don d'une capacité.** L'étape 3 en
pose le cœur (identité, courtier, mémoire des décisions, quotas, invites
sur la ligne système) ; l'étape 6 (section 9) l'habille (invites du
compositeur, sélecteur de fichiers, application Réglages, indicateurs).

### 13.1 Manifeste d'application

`system/apps/<id>/app.manifest` (format de 6.1) :

```
id       = org.silex.hello          # nom inversé, [a-z0-9.-], ≤ 64
name     = Bonjour
binary   = hello
version  = 1.2.0
single_instance = false
requests = [files, notifications, network]  # ce qu'elle PEUT demander
[quota]
memory = 64M
cpu    = 25%                        # part : 25 ms par période de 100 ms
cpus   = 1
config = 1M                         # quotas des trois dossiers (9.6)
cache  = 64M
data   = 16M
[network]                           # ce qu'elle pourra demander (13.7)
connect = ["tcp 443 internet", "udp 53 dns"]
listen  = []
rate    = 1M                        # débit par défaut (octets/s)
[why]
files   = Ouvrir les textes que vous choisissez
network = Vérifier les mises à jour sur exemple.org
```

Déclarer ne donne rien : ce qui n'est pas déclaré ne peut pas être
demandé (`NotDeclared`, sans invite), ce qui est déclaré peut l'être.

### 13.2 Identité d'une application

- **Installée** : l'identifiant `id` du manifeste, **à condition** que le
  manifeste soit dans `system/apps/<id>/` — dossier que seul
  l'installateur peut écrire. `permd` le vérifie lui-même : le lanceur lui
  passe la poignée du dossier de l'application, `permd` compare
  l'identifiant d'objet à ceux qu'il lit dans `system/apps` (dont il
  détient la poignée en lecture). Un programme ne déclare jamais sa propre
  identité.
- **Non installée** (lancée depuis un fichier) : `local:<SHA-256 du
  binaire>`, affichée « hello (non installé, a3f2…) » ; ses dossiers sont
  `appdata/local.<même empreinte>/` (8.4). Calcul par `permd`
  sur le contenu, avec la crate `sha2` de RustCrypto (cryptographie
  auditée, pas maison — état d'audit et licence MIT ou Apache-2.0 à
  vérifier, listée dans `docs/dependencies.md`). Une modification du binaire est une nouvelle
  identité : ses décisions repartent de zéro.
- L'identité est portée par l'**étiquette** de la poignée `permd` que le
  lanceur fabrique pour l'application (`permd.register(dossier ou
  fichier) → poignée étiquetée`, réservé à l'étiquette de lanceur) ;
  l'application ne peut ni la lire autrement, ni la changer. Un processus
  qu'elle lance n'a d'identité que si elle lui passe sa propre poignée :
  il agit alors en son nom, dans ses quotas (N13, N14 : héritage).

### 13.3 Demander une ressource

`silex-proto-perm` (version 1.0), sur la poignée d'identité :

| Méthode | Effet |
|---|---|
| `request(ressource, portée)` | `Granted(poignée)` si une décision « toujours » existe ; `Denied` si une décision « refuser » existe ; sinon `Pending(ticket)` et l'invite s'ouvre |
| `collect(ticket)` | après la notification : `Granted(poignée)` ou `Denied` |
| `restore(jeton)` | redonne une autorisation « toujours » obtenue par le sélecteur (fichier choisi) lors d'une exécution précédente, sans invite |
| `release(poignée)` | l'application rend une autorisation |

`request` ne bloque jamais (règle d'attente vers le bas : la réponse de
l'utilisateur n'est pas « en dessous » de `permd`). `rt::perm` enveloppe
la demande en machine à états.

Ressources définies dès maintenant (les services de l'étape 6 et suivantes
s'y branchent) : `files` (sélecteur), `network` (portées en 13.7),
`microphone`, `camera`, `clipboard-read`, `notifications`,
`screen-capture`, `input-devices` (accès brut, réservé), `launch:<id>`
(lancer ou parler à une autre application), `appdata:<identité>` (les
dossiers d'une autre identité, pour les outils de développement, 9.6). À
l'étape 3, seuls `files` et `appdata` ont un service réel ; les autres
rendent `Unavailable` (sans invite).

### 13.4 Invite sur la ligne système

```
[Silex] « Bonjour » (org.silex.hello) demande : ouvrir un fichier.
        Ouvrir les textes que vous choisissez
        1 Refuser  2 Cette fois  3 Tant que l'application est ouverte  4 Toujours
```

- Tracée par la console sur la ligne système (deux lignes réservées le
  temps de l'invite), que nul programme ne peut écrire ; l'identité vient
  de `permd`, jamais de l'application.
- Les touches ne sont acceptées qu'après 500 ms, et seulement une touche
  enfoncée après l'apparition de l'invite (on ne fait pas valider une
  invite par une frappe déjà en cours). L'ordre des choix est celui des
  invites graphiques (étape 6, 9.2 ; charte, 7.2) : refuser en premier,
  le plus permissif en dernier, aucun choix par défaut : `Entrée` ne
  choisit rien, seul un chiffre répond. Le troisième choix porte le même
  libellé que dans les invites graphiques et les Réglages (charte, 7.2).
- Pour `files`, choisir 2 à 4 ouvre ensuite un **sélecteur texte** sur la
  même ligne : chemin relatif à `user` avec complétion `Tab` ; c'est le
  choix qui donne l'accès (patron *powerbox*) — l'application reçoit une
  poignée du seul fichier ou dossier choisi, marquée du numéro de
  l'autorisation (`fs.mark`).

### 13.5 Choix et durée

| Choix | Effet |
|---|---|
| Cette fois | pour `files` : le fichier choisi, jusqu'à la fin du programme ; pour une ressource à flux (micro, caméra, capture) : un flux, révoqué à sa fermeture |
| Tant que l'application est ouverte | jusqu'à la fin du processus (révocation automatique : les poignées meurent avec lui) |
| Toujours | décision mémorisée ; les demandes suivantes sont accordées sans invite |
| Refuser | refus pour cette exécution ; au deuxième refus sur deux exécutions, mémorisé (plus d'invite, `Denied` immédiat) jusqu'à un changement dans les réglages |

### 13.6 Mémoire des décisions et révocation

- **Où** : `appdata/org.silex.permd/data` (dossier que seul `permd` détient), un fichier
  par identité (décisions par ressource et portée, quotas choisis par
  l'utilisateur, 100 derniers accès), plus le journal des autorisations
  vivantes (numéro, identité, ressource, service, durée) pour survivre à
  une relance de `permd`. Écrits puis `sync` avant que la poignée soit
  rendue.
- **Numéros d'autorisation** : 16 bits, attribués par `permd`, recyclés
  une fois l'autorisation révoquée.
- **Révocation** : `permd` détient `MANAGE` sur l'`Endpoint` de chaque
  service qu'il distribue et appelle `endpoint_revoke(ep, masque, numéro)`
  (N15) : toutes les poignées portant ce numéro d'autorisation, chez tous
  les processus et dans les messages en vol, sont fermées. L'application
  voit `InvalidHandle` (`Revoked` dans `rt`) à son prochain usage — une
  erreur, pas une faute.
- **Commande `perms`** du shell (forme texte de l'application Réglages) :
  `perms` (liste par application), `perms <id>` (décisions, accès récents,
  quotas et usage), `perms <id> revoke <ressource>`, `perms <id> reset`,
  `perms <id> quota memory 128M`. Le shell détient pour cela l'étiquette
  d'administration de `permd` (il est l'interface de l'utilisateur).
  Cette étiquette permet de lister, révoquer, réinitialiser et régler les
  quotas, **jamais d'accorder** : un accord passe toujours par une invite
  du courtier, y compris pour le shell.

### 13.7 Réseau : interface fixée dès maintenant

Le réseau arrive à l'étape 7 ; son pare-feu est intégré au modèle des
capacités (`2026-12-07-silex-etape-7-reseau-parefeu.md`). Ce que l'étape 3
fige pour que le courtier le porte déjà :

- **Aucun processus n'atteint la pile réseau autrement que par une
  capacité** fabriquée pour lui ; chaque capacité porte sa **politique** :

```
NetPolicy {
  direction : connect | listen | both,
  protocols : {tcp, udp, icmp}            # ensemble
  ports     : jusqu'à 8 plages [début, fin]  # distantes pour connect,
                                             # locales pour listen
  scope     : loopback | local | hosts[≤ 8 noms] | ranges[≤ 8 CIDR]
              | internet
  rate      : octets/s (seau à jetons), nouvelles connexions/s
}
```

- **Manifeste** : section `[network]` (13.1) ; chaque entrée de
  `connect` / `listen` est « protocole ports portée » (`tcp 443 internet`,
  `tcp 8000-8010 local`, `udp 53 dns`, `tcp 22 hosts(git.exemple.org)`).
  Ce qui n'est pas déclaré ne peut pas être demandé.
- **Demande** : `request(network, NetPolicy)` ; la politique demandée doit
  être incluse dans une entrée déclarée. L'invite dit en mots simples la
  direction, le protocole, les ports et la portée. Une décision
  « Toujours » couvre la politique accordée ; un **nouveau port ou une
  nouvelle portée** redemande.
- **Fabrication** : `permd` enregistre la politique auprès du service de
  pare-feu (`fwd`, étape 6, 9.9 ; relié à la pile à l'étape 7) sous le numéro d'autorisation, puis fabrique
  la poignée `SEND` vers le service réseau (il détient `MANAGE` sur son
  `Endpoint`), étiquetée `{autorisation 16 bits, numéro d'application 32
  bits, réservé 16 bits}`. Le service réseau lit la politique chez `fwd`
  au premier usage (en cache) et l'applique à la création, au `bind`, au
  `connect` et à chaque envoi.
- **Révocation** : N15 ferme les poignées ; `fwd` prévient le service
  réseau, qui ferme toutes les prises créées sous ce numéro (TCP : `RST`)
  ; l'application voit `Revoked` sur ses prises, pas une faute.

### 13.8 Quotas

| Quota | Qui l'applique | Ce que voit l'application | Ce que voit l'utilisateur |
|---|---|---|---|
| Mémoire | noyau : quota de pages du processus (existant), ses enfants pris dessus | `memory_create` rend `QuotaExceeded` ; `rt` sort avec `OUT_OF_MEMORY` | message du shell (session à l'étape 6) ; usage par `jobs`/`perms` (N11) |
| Nombre de processeurs | noyau : masque d'affinité (N14) | moins de cœurs (`rt::system::cpus()`) | réglage et affichage dans `perms` |
| Part de processeur | noyau : budget de temps par période (N13) | rien d'autre qu'une exécution plus lente | temps consommé et nombre de mises en attente (N11) |
| Disque | `fs` : un domaine par dossier `config`, `cache`, `data` (9.4, 9.6) | `QuotaExceeded`, l'écriture n'a aucun effet | `df`, `perms` (trois usages et total) |
| Débit réseau | service réseau (étape 7) : seau à jetons de la politique (13.7) | envois qui attendent (`WouldBlock` sur l'anneau), nouvelles connexions refusées au-delà du taux | réglages (étape 7) |

Valeurs par défaut d'un programme non installé : mémoire 128 Mio, part
50 %, 1 processeur, stockage privé dans `appdata/local.<empreinte>/` aux
quotas par défaut de 9.6, aucun débit réseau (aucune entrée `[network]`
déclarée). Services système : sans budget,
priorité supérieure aux applications (N16).

## 14. Localisation

Exigence du propriétaire : tout le système est localisable, dès le
départ. L'étape 3 est la première à montrer des textes à l'utilisateur
(shell, console, invites) : le mécanisme naît ici et sert tel quel aux
étapes 6 et 7.

### 14.1 Portée

- **Localisé** : toute chaîne vue par l'utilisateur — messages du shell
  et de ses commandes intégrées, ligne système et invites de la console,
  textes de `permd`, erreurs montrées à l'utilisateur, manifestes
  d'applications (nom, description, raisons des demandes), et à l'étape
  6 : Réglages, pare-feu, gestionnaire de fichiers, habillage du
  terminal, bureau, notifications du système.
- **Non localisé, délibérément** : les lignes série de diagnostic du
  chargeur, du noyau et des services (`pci: …`, `fs: …` : les scénarios
  les lisent) ; le menu de démarrage du chargeur (console UEFI, ASCII) ;
  les identifiants de journal, les constantes et codes des protocoles ;
  les noms des commandes et de leurs options ; les sorties lisibles par
  une machine (option `--raw` des commandes intégrées : colonnes séparées
  par des tabulations, clés anglaises stables).
- **Code stable + message localisé** : toute erreur montrée à
  l'utilisateur est un couple `(code, message)` ; le code est stable,
  non traduit, hiérarchique (`fs.quota-exceeded`, `perm.denied`) et
  toujours affiché à côté du message :
  `rm : quota dépassé pour « data » [fs.quota-exceeded]`. Un script, un
  scénario ou une recherche dans la documentation s'appuient sur le code.

### 14.2 Catalogues et crate `silex-l10n`

- **Format** : un **sous-ensemble strict de la syntaxe Fluent** (FTL ;
  spécification sous Apache-2.0) : messages `identifiant = texte`,
  attributs (`.title`), variables nommées `{ $nom }`, sélection sur les
  catégories de pluriel (`{ $n -> [one] … *[other] … }`) et sur une
  variable de chaîne (accord grammatical), termes (`-silex`), fonctions
  `NUMBER` et `DATETIME` seulement. Un fichier valide pour nous est un
  fichier Fluent valide : les outils de traduction existants le lisent.
  Les crates `fluent-bundle` / `fluent-syntax` (Apache-2.0 / MIT) ont été
  considérées ; leur fonctionnement en `no_std` est à vérifier et elles
  portent tout Fluent, dont nous n'avons pas besoin : **décision, format
  et code à nous**, sur un sous-ensemble. Coût si c'est faux : un
  traducteur qui emploie une construction Fluent hors du sous-ensemble
  voit son fichier refusé à la construction, avec la ligne fautive.
- **Clés** : des identifiants stables (`shell-rm-quota`), jamais le texte
  de la langue source.
- **Crates** : `silex-l10n` (`no_std` + `alloc`, sans `unsafe`) : lecture
  des catalogues compilés, chaîne de repli, arguments positionnels et
  nommés, pluriels, sélection, mise en forme (14.5) ;
  `silex-l10n-compile` (`no_std` + `alloc`) : lecture du FTL et
  compilation en catalogue binaire (identifiant haché → motif compilé),
  utilisée à la construction. Les deux tournent sur l'hôte aujourd'hui et
  sur Silex plus tard (voir le README : système minimal viable).
- **Fichiers** : `l10n/<langue>/<composant>.ftl` dans le dépôt, compilés
  en `resources/l10n/<langue>/<composant>.slc` ; une application apporte
  les siens dans son paquet (`system/apps/<id>/l10n/<langue>.slc`).
  Chargés **à la demande**, par composant et par langue ; un catalogue
  d'application ne peut définir que des identifiants de son espace
  (`app.<id>.…`), jamais ceux du système.
- **Langue de référence : le français.** Le propriétaire écrit et relit
  les textes en français ; le catalogue français définit les
  identifiants et leurs arguments. **L'anglais est livré complet** dès le
  premier jalon localisé. Chaîne de repli : langue demandée avec sa région
  (`fr-CA`) → la langue seule (`fr`) → anglais → français. Coût si c'est
  faux : un utilisateur d'une troisième langue incomplète voit de
  l'anglais, ce qui est le repli le plus compris.
- **Contrôles à la construction** : pour chaque composant, `build.rs`
  génère depuis le catalogue de référence un module Rust de fonctions
  typées (`msg::shell_rm_quota(domaine: &str)`) : un identifiant absent ou
  un argument mal nommé est une **erreur de compilation**. `cargo xtask
  check` vérifie en plus que chaque langue a les mêmes arguments pour les
  mêmes identifiants (erreur), que l'anglais est complet (erreur) et liste
  les traductions manquantes des autres langues (avertissement ; repli à
  l'exécution, jamais d'échec).
- **Pseudo-langue** `qps-ploc` générée par `xtask` depuis la référence :
  accents ajoutés, textes allongés de 40 %, crochets aux extrémités ; elle
  sert aux tests de débordement (aucune mise en page ne doit supposer une
  longueur de texte : le français est souvent 15 à 30 % plus long que
  l'anglais).
- **Ajouter une langue** : traduire les catalogues (aucun code), ajouter
  sa part du sous-ensemble CLDR (14.5), une disposition de clavier si
  besoin, une police si l'écriture n'est pas couverte (étape 6).

### 14.3 La langue, état du système : service `locale`

- Service `org.silex.locale`, lancé au second temps du démarrage ; il
  garde : langues préférées (dans l'ordre), formats régionaux (nombres,
  dates, heures, premier jour de la semaine, unités, monnaie, format de
  papier), fuseau horaire, et **la disposition du clavier, réglage
  séparé**. Ses réglages sont dans son dossier `config`.
- Protocole `silex-proto-locale` : `get` → état et `Memory` en lecture
  seule des données de mise en forme de la région (partagée) ;
  `subscribe(Notification)` ; `set` et `set_override(identité, langues)`
  réservés à l'étiquette d'administration (commande `locale` du shell,
  Réglages à l'étape 6).
- **Au lancement** : le lanceur (shell, puis session) donne à chaque
  processus une capacité `locale` dont l'étiquette porte son identité :
  `get` rend donc la **langue propre à l'application** si l'utilisateur
  en a choisi une. `rt` lit l'état au démarrage.
- **Changement** : notification → `rt` recharge les catalogues et les
  formats ; le shell réaffiche son invite, la console sa ligne système, une
  application de l'étape 6 redessine — **sans redémarrage**.
- Mode de secours (6.3) et premier temps du démarrage : langue et clavier
  par défaut du manifeste d'`init` (compilés), catalogues de la console et
  du shell dans l'image de démarrage.

### 14.4 Clavier

- Dispositions **en données** : `l10n/keyboards/<nom>.kbd` compilées par
  `xtask` en tables : code physique (codes de Linux de `virtio-input`) →
  position → niveau (`Maj`, `AltGr`) → caractère ou touche morte ; table de
  composition (touches mortes et séquences `Compose`). Crate
  `silex-keymap` (sans `unsafe`, testée sur l'hôte).
- **AZERTY (France) et QWERTY (États-Unis)** dès le premier jalon
  d'entrée au clavier de l'étape 3 (console, 3.5) ; `fr` par défaut.
- Console (étape 3) et compositeur (étape 6) utilisent la même crate.
- Menu du chargeur : le micrologiciel rend des caractères déjà traduits ;
  le menu n'utilise que les chiffres, les flèches et `Entrée` : rien à
  localiser. Le noyau ne lit aucun clavier.

### 14.5 Mise en forme régionale

- Dans `silex-l10n` : nombres (séparateurs décimal et de milliers — en
  français une espace fine insécable), tailles (`12,5 Mio` / `12.5 MiB`),
  durées, dates, heures (24 h / 12 h), premier jour de la semaine, unités
  (métrique / impérial), monnaie, format de papier, pluriels.
- **Données** : sous-ensemble réduit de CLDR (règles de pluriel,
  symboles des nombres, motifs de dates et d'heures, données de semaine,
  système de mesure, papier, symbole monétaire), extrait par `xtask` des
  fichiers JSON de CLDR versionnés dans `assets/cldr/` avec leur licence
  (Unicode License v3 — à vérifier) et compilé en données binaires.
  **Budget : < 4 Kio par langue-région, < 64 Kio pour tout ce qui est
  livré.** ICU4X (`no_std` avec données compilées — à vérifier) a été
  écarté : trop large pour notre besoin. Coût si c'est faux : nous
  entretenons l'extracteur.

### 14.6 Texte à l'étape 3

UTF-8 partout. La console texte (police bitmap) n'affiche que les
écritures que sa police couvre, de gauche à droite ; un glyphe absent est
un cadre portant le point de code en hexadécimal. Pas de texte
bidirectionnel dans la console ni dans le modèle de terminal (comme la
plupart des terminaux) : le texte bidirectionnel et la mise en page
miroir sont dans la boîte à outils de l'étape 6.

### 14.7 Sécurité

Les textes d'une invite qui appartiennent au système viennent **du
catalogue du système** (`permd`, console), jamais de celui de
l'application. Le nom et la raison de l'application viennent de son
catalogue et sont montrés **entre guillemets et attribués**
(« Raison donnée par l'application : « … » »), tronqués, sans caractères
de contrôle ni caractères de contrôle bidirectionnels (qui permettraient
de retourner le sens d'un texte).

## 15. Ce que cette étape demande au noyau

Rappel des ajouts de l'étape 2 utilisés ici : N4 (échéances), N5 (heure),
N7 (inspection des poignées), N8 (préparer un enfant), N9 (projections qui
gardent leurs pages), N12 (étiquettes 64 bits). Nouveaux :

| N° | Ajout | Forme la plus petite | Jalon de l'étape 1 |
|---|---|---|---|
| N7 (complément) | reconnaître une poignée de son propre `Endpoint` | `handle_info` rend aussi l'étiquette d'une poignée `SEND` quand l'appelant détient `RECEIVE` sur le même `Endpoint` | 1.4 |
| N12 (complément) | qui fabrique une poignée étiquetée | `handle_duplicate` avec une étiquette est permis au détenteur de `RECEIVE` **ou** de `MANAGE` sur l'`Endpoint` (pas au simple détenteur de `SEND`) : `init` et `permd` fabriquent des poignées pour des services qu'ils ne servent pas | 1.4 |
| N11 | Comptes de ressources | `process_status` rend les pages débitées, le temps de processeur consommé (ns) et le nombre de mises en attente pour budget épuisé ; `system_stats` (sur une capacité donnée à `init`) rend les trames libres et totales et le temps de repos de chaque cœur | 1.4 / 1.5 |
| N13 | Budget de processeur | chaque processus appartient à un **groupe de budget** ; un enfant rejoint le groupe de son créateur ; `process_set_budget(proc, temps, période)` (`MANAGE`, avant démarrage) crée un groupe pour ce processus — refusé si l'appelant est lui-même dans un groupe limité (pas d'imbrication : on ne s'échappe pas de son budget en créant un enfant). Le temps est compté au changement de contexte (TSC) et sommé sur tous les cœurs ; un groupe qui a épuisé son temps n'est plus élu jusqu'à la période suivante, vérifiée au battement (10 ms : budget précis à 10 ms près, période ≥ 100 ms) | 1.5 |
| N14 | Affinité | `process_set_cpus(proc, masque 64 bits)` (`MANAGE`) ; le masque doit être inclus dans celui de l'appelant ; hérité par les enfants ; un fil n'est placé que dans la file d'un cœur du masque | 1.8 |
| N15 | Révocation par étiquette | `endpoint_revoke(ep, masque, valeur)` (`MANAGE` sur l'`Endpoint`) ferme toute poignée `SEND` vers `ep` dont `étiquette & masque == valeur`, dans toutes les tables et dans les messages en file ; rend le nombre fermé. Parcours de toutes les poignées : opération rare (action de l'utilisateur), aucun état gardé | 1.6 |
| N17 | Stockage local aux fils | `thread_create` prend la base `FS` initiale ; `thread_set_tls(base)` ; le noyau sauve et restaure `FS_BASE` à chaque changement de contexte | 1.5 |
| N18 | Attente par adresse (*futex*) privée au processus | `futex_wait(adresse, valeur, échéance)`, `futex_wake(adresse, n)` ; clé = (espace d'adressage, adresse) ; utilisé par les primitives de `rt` (4.6) puis par `std` (étape 4) | 1.5 |
| N19 | Plusieurs fils en réception sur un `Endpoint` | les fils en attente dans `receive` sur le même `Endpoint` sont servis dans l'ordre d'arrivée ; chaque fil a son propre emplacement de réponse ; `reply` ne vaut que pour le dernier appel reçu par ce fil | 1.6 |
| N16 | Priorité fixée par le créateur | `process_create` prend une priorité ≤ celle du créateur (bandes : noyau / services / session / applications) | 1.5 |

## 16. Décisions

| Décision | Raison | Coût si c'est faux |
|---|---|---|
| silexfs plutôt qu'un format existant | cohérence après coupure, aucun héritage, modèle des capacités et des quotas, échange avec l'hôte par la même crate | pas de montage sous Linux ; risque d'un format neuf, couvert par l'injection de coupure |
| Copie sur écriture + table d'objets + 2 superblocs | atomicité sans journal, code court | écritures amplifiées (chemin de la table réécrit) ; lots d'1 s pour l'amortir |
| Sommes sur les métadonnées seulement | code et débit ; les métadonnées, qui portent l'autorité (table des objets, domaines de quota), restent protégées ; **la légèreté et la performance l'emportent ici sur la détection d'une corruption des données, écart assumé à la priorité 1** | corruption de données non détectée (version 2 du format) |
| Identifiants d'objets jamais réutilisés | poignées sûres sans génération | 2⁴⁰ créations au plus par volume |
| Étiquettes sans état (objet, droits, autorisation) | relance de `fs` invisible ; aucune fuite ; pas d'avis de fermeture | position de lecture côté client |
| Noms à un seul composant, pas de `..` | confinement par construction | marche des chemins côté client |
| `sync` global, pas de `fsync` par fichier | une seule notion de validation | un `sync` peut attendre les écritures des autres |
| Pas d'`async` dans `rt` (amende 4.5) | KISS, tests déterministes | machines à états à écrire à la main |
| Manifestes texte, compilés pour `init` et `devmgr` | une syntaxe partout ; pas de lecteur dans `init` | reconstruire pour changer un service de démarrage |
| Démarrage en deux temps, secours sans fichiers | partition EFI minimale ; panne du disque survivable | `fs` sur le chemin critique du bureau |
| Police bitmap Spleen pour la console | console de secours sans moteur de polices | couverture des caractères à vérifier |
| Analyseur VT écrit dans le dépôt | zéro dépendance, testé | 400 lignes de plus |
| Ligne système réservée de la console | chemin sûr pour les invites dès l'étape 3 | une ligne de moins pour les programmes |
| Taper un chemin dans `run --grant` = autorisation | le geste de l'utilisateur est l'autorisation (powerbox) | aucun |
| Identité calculée par `permd`, jamais déclarée | pas d'usurpation | hachage d'un binaire non installé à chaque lancement (< 5 ms pour 1 Mio) |
| Catalogues Fluent (sous-ensemble) à clés stables, compilés, fonctions typées générées | traduction sans code ; erreur de compilation si un identifiant manque | un traducteur limité au sous-ensemble |
| Français langue de référence, anglais complet obligatoire, repli langue → anglais → français | le propriétaire écrit en français ; l'anglais est le repli le plus compris | deux catalogues complets à tenir |
| Code d'erreur stable affiché avec chaque message localisé | scripts, scénarios et recherches indépendants de la langue | messages un peu plus longs |
| Révocation par le noyau (N15) plutôt que par les services | résiste à la relance des services, ne dépend pas de leur bonne volonté | parcours de toutes les poignées à chaque révocation |
| Budget de processeur à plat (pas d'imbrication) | mécanisme minimal et sûr | une application ne peut pas subdiviser son budget entre ses enfants |

## 17. Sécurité

### 17.1 Ce que peut un composant compromis

| Composant | Peut | Ne peut pas |
|---|---|---|
| `blocksvc` | lire et écrire tout le disque de données | lire la mémoire des autres ; il ne touche pas la partition EFI hors bornes (il ne l'ouvre pas) |
| `fs` | lire et écrire tous les fichiers ; mentir à ses clients | atteindre le matériel ; lire la mémoire d'un client hors de ce qu'il lui confie |
| console | lire toutes les frappes, afficher n'importe quoi, falsifier une invite | accorder une autorisation (c'est `permd` qui fabrique les poignées) — mais elle peut transmettre à `permd` un faux choix : la console est de confiance pour les invites, comme le compositeur à l'étape 6 |
| `permd` | accorder ou révoquer toute autorisation qu'il distribue | toucher ce qu'il ne détient pas : le matériel, la mémoire des applications |
| shell | tout ce que l'utilisateur peut faire avec `user` | lire `system` en écriture, les dossiers `appdata` des applications et des services |
| application | ce qu'on lui a donné, dans ses quotas | ouvrir un fichier non confié ; remonter par `..` ; usurper une identité ; écrire sur la ligne système ; garder un accès révoqué ; échapper à son budget par un enfant |

### 17.2 Ce qu'une application malveillante peut encore faire

- **Déni de service dans ses quotas** : occuper sa part de processeur,
  remplir son stockage privé, tenir sa mémoire. Les quotas bornent ; ils
  n'annulent pas.
- **Saturer un service** de requêtes valides : un service a un nombre
  borné de fils de service (4.6) ; une application peut les occuper et
  ralentir `fs` pour les autres.
  Parade différée : priorités par étiquette dans les services (YAGNI à
  cette étape, mesuré).
- **Canaux cachés** entre deux applications complices (cache du
  processeur, temps de réponse de `fs`, occupation du disque) : non
  traités ; hors du modèle de menace de cette étape.
- **Tromper l'utilisateur** : imiter une invite dans sa propre sortie. Une
  fausse invite n'accorde rien ; la vraie est sur la ligne système, et les
  touches tapées dans une fausse invite vont au programme — seul risque :
  faire taper à l'utilisateur un chemin qu'il croit confier. Parade : le
  texte d'aide de la console le dit, et la **position** de la ligne
  système est unique (hors de la grille : aucun programme ne l'atteint) ;
  son style (inverse, préfixe `[Silex]`) aide à la reconnaître mais peut
  être imité dans la grille par `SGR`, il ne suffit donc pas seul.
- **Fatigue des invites** : demander en boucle. Parades : on ne demande
  qu'au moment de l'usage ; un refus mémorisé au second coup ; au plus une
  invite ouverte par application, et 3 demandes refusées en 1 minute
  rendent `Denied` sans invite jusqu'au prochain lancement ; jamais
  d'invite pour ce que le sélecteur rend implicite (choisir un fichier
  **est** l'accord) ; ressources groupées (une seule demande `files` pour
  « ouvrir des fichiers que vous choisirez »).

### 17.3 Relance des services et autorisations

- `fs` relancé : les poignées restent valides (étiquettes sans état) ; les
  révocations, faites par le noyau, restent faites.
- `permd` relancé : décisions et autorisations vivantes relues dans
  `appdata/org.silex.permd/data` ; les tickets en attente sont perdus (`Restarted`), les
  applications redemandent ; les poignées déjà données restent valides
  (ce sont des objets du noyau).
- console relancée : une invite ouverte est reposée par `permd`.

## 18. Cibles mesurables

| Mesure | Cible |
|---|---|
| Entrée du noyau → invite du shell | < 400 ms |
| Mémoire utilisée à l'invite du shell (tout compris, arène DMA incluse) | < 32 Mio |
| `open` + `read` de 4 Kio, en cache / hors cache | < 30 µs / < 150 µs |
| `sync` avec 1 Mio modifié | < 20 ms |
| `ls` d'un dossier de 1 000 entrées | < 20 ms |
| Frappe → caractère à l'écran (console) | < 10 ms |
| `cat` de 1 Mio de texte dans la console | < 300 ms |
| Lancement d'un programme de 200 Kio (`run` → première instruction) | < 10 ms |
| Taille : `silex-fs` < 4 000 lignes, `silex-term` < 2 000, shell < 2 500, `permd` < 2 000 | — |
| Latence d'un appel `fs` pendant qu'une application à 20 % de budget boucle | p99 < 2 ms |

## 19. Jalons

Le jalon 3.N donne la version 0.(14+N).0 (l'étape 2 finit à 0.14.0).

| Jalon | Version | Contenu | Preuve (scénario QEMU automatique) |
|---|---|---|---|
| 3.1 | 0.15.0 | `rt` complet, `silex-syscall`, `silex-spawn`, bloc de démarrage, `silex-manifest` et compilation des manifestes ; emploi de N8, N16, N17, N18 (ajoutés au jalon 1.5) et de N19 (jalon 1.6) | scénario `spawn` : `init` lance `caps-test`, qui écrit ses arguments et ses capacités nommées (`caps-test: user Dir READ`…) ; un programme qui lit une capacité non reçue sort avec `1` et un message ; test de l'hôte : manifeste avec dépendance circulaire refusé à la construction |
| 3.2 | 0.16.0 | `silex-gpt`, `blocksvc`, `cargo xtask disk build` (GPT + volume vide), second disque dans `xtask` | scénario `gpt` : `blocksvc: partition 1 silexfs <taille>` ; une lecture hors bornes de la partition rend `OutOfRange` ; scénario `gpt-backup` : en-tête primaire abîmé par `xtask`, le secours est pris (`gpt: primary header invalid, using backup`) |
| 3.3 | 0.17.0 | `silex-fs` en lecture, service `fs`, `silex-proto-fs`, `xtask disk build/ls/get` depuis `rootfs/`, étiquettes sans état, démarrage en deux temps | scénario `fs-read` : un client parcourt l'arbre et écrit chaque chemin avec la somme FNV de son contenu ; `xtask` compare aux valeurs calculées sur l'hôte ; un `open("..")` rend `InvalidName` |
| 3.4 | 0.18.0 | écriture, lots, domaines de quota, `xtask disk put/check` ; emploi du complément de N7 (ajouté au jalon 1.4) | scénario `fs-write` ; scénario `fs-crash` : fonctionnalité de test de `blocksvc` qui ignore toute écriture après la n-ième, deux démarrages sur la même image, `xtask disk check` vert et contenu égal à une génération validée, pour n tiré sur 20 valeurs ; scénario `fs-restart` : `fs` tué au milieu d'une suite de lectures, le client finit avec les mêmes poignées ; scénario `fs-quota` : écriture refusée au-delà du domaine, rien n'a changé |
| 3.5 | 0.19.0 | console, `silex-psf`, `silex-keymap`, `silex-term`, `silex-proto-term`, ligne système | scénario `console` : texte de démonstration (accents, couleurs SGR, écran alternatif) ; somme de la capture et lignes `console:` ; touches injectées (`qcode`) affichées selon la disposition `fr`, puis `us` après changement (touches mortes `^` + `e` → `ê` en `fr`) ; `silex-l10n`, `silex-l10n-compile`, `silex-keymap` testées sur l'hôte et sous Miri |
| 3.6 | 0.20.0 | service `locale`, catalogues `fr` et `en` de la console et du shell, pseudo-langue ; shell, commandes intégrées, `run` avec `--grant` et quotas, `Ctrl+C`, mode de secours | scénario `shell` : injection de `ls`, `cd Documents`, `cat note.txt`, `run --grant doc=note.txt:ro @apps/print-cap` ; lignes `console:` attendues ; `Ctrl+C` sur un programme qui boucle → `interrompu` ; scénario `rescue` : disque absent → `shell: files unavailable (no disk)` ; scénario `locale` : démarrage en `en`, `help` affiche `Built-in commands` (ligne `console:`) ; `locale set fr` → sans redémarrage, `help` affiche `Commandes intégrées` et `rm` d'un fichier absent affiche `… introuvable [fs.not-found]` ; scénario `pseudo-locale` : en `qps-ploc`, aucune ligne de l'aide ni de la ligne système n'est tronquée sans le signe de troncature (vérifié sur les lignes `console:`) |
| 3.7 | 0.21.0 | `permd` (identité, invites texte, sélecteur texte, mémoire des décisions, révocation), quotas ; emploi de N11, N13 (jalons 1.4 et 1.5), N15 (jalon 1.6) et N14 (jalon 1.8) | scénario `perm-files` : `perm-test` demande `files` → invite (`console:`), « 1 » → `perm-test: denied` ; relance, « 2 » puis `note.txt` → `perm-test: read 42 bytes` ; scénario `perm-revoke` : « 3 », puis `perms org.silex.permtest revoke files` dans un second terminal de test → `perm-test: revoked`, le programme continue ; scénario `perm-spoof` : un binaire non installé appelé `org.silex.files` est identifié `local:<hash>` ; scénario `quota-mem` : `hog` sort `OUT_OF_MEMORY` à 64 Mio, `ping-test` continue ; scénario `quota-cpu` : `spin` à 20 % sur 1 cœur, `ping-test` mesure p99 < 2 ms, `jobs` montre `spin` limité ; scénario `quota-disk` (écriture dans `data` refusée au-delà de 16 Mio, `cache` et `config` comptés à part) ; scénario `sandbox` : `sandbox-test` écrit `caps` = exactement `config cache data resources term permd locale`, crée un fichier dans chacun, ne peut ouvrir ni `..` ni rien de `user` ; deux identités différentes ne voient pas les fichiers l'une de l'autre ; `perms org.silex.sandboxtest reset` vide `config` et `cache` et garde `data` ; `perms … cache-clear` en cours d'exécution → `NotFound` sur un fichier de `cache`, pas de faute ; `run --dev outil` deux fois avec deux binaires différents → mêmes dossiers |

À la fin de l'étape : un shell qui liste et lit des fichiers, lance des
programmes avec des capacités explicites, demande l'accord de
l'utilisateur et tient les quotas. Le scénario de fin d'étape `stage3`
(jalon 3.7, rejoué par l'étape 5, 7.2) enchaîne `shell`, `perm-files` et
`quota-mem` sur un même démarrage.

## 20. Laissé aux plans

- Dispositions binaires exactes (superbloc, nœuds, pointeurs, entrées,
  messages, bloc de démarrage, image de démarrage, tables compilées).
- GUID du type de partition silexfs (tiré au hasard une fois).
- Politique exacte du cache de `fs` ; allocation des blocs (premier
  ajustement à partir d'un curseur, à défaut d'une mesure meilleure).
- Découpage des crates (indicatif : `lib/{gpt,fs,psf,keymap,term,manifest,
  ring}`, `lib/proto/{partition,fs,term,perm}`, `user/{rt,syscall,spawn,
  blocksvc,fs,console,shell,permd}`).
- Textes exacts des messages du shell et des invites (avec la charte de
  l'étape 6 pour le ton).
- Ordre des jalons 3.6 et 3.7 pour les dossiers des programmes : `run`
  applique des quotas dès 3.6, alors que `permd`, qui crée les dossiers
  `config`, `cache` et `data`, arrive en 3.7 ; le plan dit ce que reçoit
  un programme lancé entre les deux (dossiers créés par `run` lui-même,
  ou aucun).
- Hauteur exacte de la ligne système pendant une invite : l'invite tient
  sur deux lignes, la grille n'en réserve qu'une en temps ordinaire ; le
  plan dit si la grille cède une seconde ligne le temps de l'invite ou si
  l'invite tient sur une ligne.

## 21. Risques

| N° | Risque | Parade |
|---|---|---|
| R1 | Un bogue de silexfs perd des données | injection de coupure exigée avant 3.4 ; `xtask disk check` dans chaque scénario qui écrit ; sauvegarde de `disk.img` par `xtask run` avant une migration de format |
| R2 | Amplification d'écriture de la copie sur écriture | lots d'1 s ; mesure du nombre de blocs écrits par opération consignée |
| R3 | Le parcours de toutes les poignées (N15) devient lent | mesuré ; si besoin, un index par `Endpoint` des poignées étiquetées |
| R4 | Budgets à 10 ms près trop grossiers pour l'interactivité | les applications interactives ont une part ≥ 25 % par défaut ; passage à une minuterie ponctuelle si la mesure l'exige (amende 1.3) |
| R5 | Spleen ne couvre pas `œ` | police complétée par quelques glyphes dessinés (licence BSD compatible) ou autre police PSF (Terminus, OFL) |
| R6 | Fatigue des invites malgré les parades | mesurée dans les scénarios de l'étape 6 ; regroupement des ressources revu |

## 22. Points à vérifier

- Licence des données CLDR (Unicode License v3) et obligations de mention ; taille réelle du sous-ensemble extrait.
- Fonctionnement `no_std` de `fluent-syntax` / `fluent-bundle` (écartées, pour mémoire).

- Disposition et CRC de l'en-tête GPT (CRC32 IEEE de l'en-tête champ CRC à zéro, du tableau d'entrées), taille minimale du tableau (128 entrées de 128 octets) : à vérifier dans la spécification UEFI.
- Couverture de Spleen (Latin-9, `œ`, guillemets français, espace insécable) et sa licence exacte.
- État d'audit de la crate `sha2` (RustCrypto) et fonctionnement `no_std`.
- Polynôme et valeurs de test de CRC32C (Castagnoli) retenus.
- Disponibilité d'un générateur d'aléa du noyau pour le placement des processus (jalon 1.5) ou de `rdrand` sous QEMU (modèle de processeur).
- Codes de touches rendus par `virtio-input` (codes d'événements de Linux) et injection par `qcode` dans QEMU (QMP `send-key` ou `input-send-event`) : à vérifier dans la spécification virtio et la documentation de QEMU.
- Licences de `fluent-syntax` / `fluent-bundle` (Apache-2.0 / MIT, pour mémoire) et de `sha2` (MIT ou Apache-2.0).
