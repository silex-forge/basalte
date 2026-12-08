# Silex — étape 4 : la bibliothèque standard de Rust sur Silex (architecture)

Date : 2026-12-07 · Statut : approuvé le 2026-12-08 · Conception d'ensemble :
[`2026-12-07-silex-os-design.md`](2026-12-07-silex-os-design.md) ·
Index et décisions transversales : [README des spécifications](README.md)
· Étapes précédentes : `2026-12-07-silex-etape-2-pilotes.md`,
`2026-12-07-silex-etape-3-fichiers-terminal.md` · Suite :
`2026-12-07-silex-etape-5-compilateur.md`

Ce document précise la première moitié de l'ancienne étape 6 de la
feuille de route (« autonomie »), placée par le propriétaire juste après
l'étape 3 : ordre 1, 2, 3, **4 (bibliothèque standard)**, 5 (compilateur
sur Silex), 6 (bureau), 7 (réseau). Un détail d'une spécification ou d'un
outil externe dont nous ne sommes pas sûrs est marqué « à vérifier ».

## 1. Intention

Qu'un programme Rust ordinaire — `fn main()`, `std::fs`, `std::thread`,
`std::process`, `println!` — se construise pour Silex et y tourne, sans
qu'on lui apprenne Silex. Non pas en imitant POSIX, mais en posant `std`
sur l'interface que `rt` donne déjà (étape 3, 4.5) : un chemin n'ouvre
que ce que l'espace de noms du processus contient, un enfant ne reçoit
que les capacités qu'on lui donne. C'est la condition du compilateur sur
Silex (étape 5) et ce qui permet d'écrire le bureau (étape 6) avec des
crates ordinaires.

## 2. Objectifs, non-objectifs, anti-objectifs

### Objectifs

- Une cible `x86_64-unknown-silex` (nom à vérifier contre les règles de
  nommage des cibles de Rust) : ELF 64 bits, exécutables statiques
  indépendants de la position, `panic = unwind`.
- `std` pour cette cible, implémentée au-dessus de `rt` : allocation,
  fichiers, processus, fils, synchronisation, stockage local aux fils,
  temps, arguments, environnement, entrées et sorties standard, aléa,
  déroulement de pile. Réseau : `Unsupported` jusqu'à l'étape 7.
- Un module `std::os::silex` pour ce que Silex a en propre (capacités
  nommées, espace de noms d'un enfant, quotas).
- Une route de construction de la chaîne d'outils, décidée, avec sa
  contradiction avec la règle « Rust stable seulement » dite en clair.
- Des crates ordinaires (de crates.io, vendues) qui se construisent et
  passent leurs tests sur Silex.

### Non-objectifs

- Bibliothèque dynamique `std` partagée (`prefer-dynamic`) ; chargement
  dynamique général (celui des macros procédurales vient à l'étape 5).
- `std::net` réel (étape 7), signaux, terminaux POSIX, `fork`, `exec`,
  liens symboliques, permissions Unix, utilisateurs et groupes.
- `libc` : aucune ; `std` pour Silex n'en dépend pas.

### Anti-objectifs

- Une couche POSIX offerte aux programmes.
- Une racine de fichiers globale ou un dossier courant qui donne une
  autorité : un chemin absolu se résout dans l'espace de noms du processus,
  jamais au-delà.
- Un enfant qui hérite des capacités de son parent sans que le parent les
  nomme.

## 3. Architecture

```
  programme Rust ordinaire (fn main, std::fs, std::thread, std::process)
        │
  ┌─────▼──────────────────────────────────────────────────────────────┐
  │ std (rust-lang/rust, version stable épinglée + correctifs Silex)   │
  │   library/std/src/sys/pal/silex  ──  std::os::silex                │
  └─────┬───────────────────────────────────────────────────────────────┘
        │ appels de fonctions (aucun appel système direct hors de rt)
  ┌─────▼───────────────────────────────────────────────────────────────┐
  │ rt (étape 3) : silex-syscall, silex-rt (tas, bloc de démarrage,      │
  │ espace de noms), silex-spawn, rt::fs, silex-ring, silex-l10n         │
  └─────┬──────────────┬───────────────┬────────────────┬───────────────┘
        │ appels        │ silex-proto-fs │ silex-proto-term│ notifications
     noyau          fs (étape 3)      terminal / log     fin d'enfant
```

`std` ne parle au système que par `rt` : une seule implémentation des
appels système, des protocoles et de l'espace de noms ; `rt` reste la
bibliothèque des services et des programmes `no_std`. Les crates de `rt`
utilisées par `std` sont compilées comme dépendances de `std` (comme
`libc` l'est pour les cibles Unix) : `no_std`, sans `alloc` global imposé,
avec `rustc-dep-of-std` (mécanisme à vérifier dans la version épinglée).

## 4. Ce que `std` demande au système

| Module de `std` | Mise en œuvre sur Silex | Manque à combler |
|---|---|---|
| allocation (`System`) | tas de `rt` ; région réservée portée de 1 Gio à 64 Gio d'adresses virtuelles (pages prises à la demande par `memory_create`, sous quota) | aucun ajout du noyau |
| `fs` | `rt::fs::resolve` sur l'espace de noms (étape 3, 4.3) ; `File` = poignée de fichier du service `fs` ; lecture, écriture, `seek`, `set_len`, `sync_all` (`sync` du domaine), `metadata` (taille, genre, création et modification), `read_dir`, `create_dir`, `remove_*`, `rename` (dans un même préfixe), `copy` | liens symboliques et matériels : `Unsupported` ; permissions : un seul drapeau « lecture seule » ; `File::lock` : `Unsupported` (5) ; `canonicalize` = normalisation dans l'espace de noms |
| `env` | arguments, variables, dossier courant du bloc de démarrage ; `set_var` et `set_current_dir` changent la copie du processus | `current_exe` = chemin du binaire dans l'espace de noms s'il y est, sinon `NotFound` |
| `io` (entrées et sorties standard) | capacités nommées `stdin`, `stdout`, `stderr` : poignées `term` (étape 3) ou extrémités de tuyaux ; à défaut `stdout`/`stderr` → `log`, `stdin` vide | aucun |
| `process` | `Command` → `silex-spawn` : binaire désigné par un chemin de l'espace de noms ; arguments ; environnement copié (comportement ordinaire de `Command`) ; `Stdio::piped` → tuyau ; `Stdio::inherit` → la même capacité que le parent ; **l'enfant reçoit l'espace de noms du parent seulement si `CommandExt::namespace` le dit** (par défaut : `/config`, `/cache`, `/data` du parent et rien d'autre) ; `wait` sur la notification de fin, cause par `process_status` ; `kill` par `process_kill` | aucun ajout du noyau |
| tuyaux | anneau d'octets `silex-ring` dans une `Memory` partagée + deux `Notification` (données, place) ; fin de fichier quand l'écrivain ferme ou meurt (notification de fin) | aucun |
| `thread` | `thread_create` ; pile allouée par `rt` avec page de garde non projetée (débordement = faute du processus, message `stack overflow` du gestionnaire si détectable — à vérifier) ; `join` par une `Notification` de fin de fil ; `available_parallelism` = processeurs du masque d'affinité (N14) | aucun |
| stockage local aux fils (`thread_local!`, `#[thread_local]`) | bloc TLS de l'ELF (`PT_TLS`) préparé par `silex-spawn` et par `rt` pour chaque fil ; registre `FS` | **N17** (6) |
| synchronisation (`Mutex`, `Condvar`, `RwLock`, `Once`, `park`) | variante *futex* de `std` (la plus rapide, la plus éprouvée) sur `futex_wait` / `futex_wake` du noyau ; `park` / `unpark` sur un mot propre à chaque fil | **N18** (6) |
| temps | `Instant` = `clock_now(Monotonic)` ; `SystemTime` = `clock_now(Utc)` (N5) ; `sleep` = `wait` avec échéance (N4) | précision du battement de 10 ms (6) |
| aléa (graine de `HashMap`) | instruction `RDRAND` (présence vérifiée par CPUID au démarrage de `rt`) ; à défaut, graine de 32 octets écrite par le parent dans le bloc de démarrage (`init` la tire de `RDRAND` ou de la gigue du TSC) | disponibilité de `RDRAND` sous TCG à vérifier |
| déroulement (`panic = unwind`, `catch_unwind`) | crate `unwinding` (Rust pur, MIT / Apache-2.0 — à vérifier ; déjà utilisée par d'autres systèmes pour `std`, à vérifier) lisant `.eh_frame_hdr` | aucun |
| `backtrace` | désactivée en 4.1 (`Unsupported`) ; symbolisation par `gimli` plus tard si utile | — |
| `net` | `Unsupported` ; étape 7 : capacités réseau (`TcpStream::connect` passe par la capacité `net` du processus, politique appliquée par `netsvc`) | — |
| `alloc::alloc::handle_alloc_error` | sortie `OUT_OF_MEMORY` (étape 3, 4.4) | — |

`std::os::silex` : `fs::DirExt::capability()`, `process::CommandExt::{grant(nom, poignée), namespace(préfixe, capacité), quota(…)}`, `io::AsHandle`, accès en lecture au bloc de démarrage.

Localisation (README, 6 ; étape 3, 14) : les textes propres à `std`
(affichage d'une `io::Error`, message de panique, `stack overflow`) sont
des diagnostics et restent en anglais ; un programme qui montre une
erreur à l'utilisateur la traduit par `silex-l10n` à partir de son code
stable (`io::ErrorKind`), jamais à partir du texte.

## 5. Décisions

| Décision | Raison | Coût si c'est faux |
|---|---|---|
| `std` posée sur `rt`, jamais sur les appels système directement | une seule interface avec le système ; `rt` a été écrite pour cela (étape 3, 4.5) | les crates de `rt` doivent se compiler comme dépendances de `std` (contraintes de `rustc-dep-of-std`) |
| Espace de noms par processus (préfixe → capacité), dossier courant, environnement dans le bloc de démarrage | les chemins de `std` fonctionnent sans racine globale ni autorité ambiante | un programme qui suppose `/home` ou `/tmp` échoue (`NotFound`) ; c'est voulu |
| Un enfant ne reçoit que `/config`, `/cache`, `/data` sauf mention explicite | aucune fuite de capacités par `Command` | les outils de construction (étape 5) doivent nommer ce qu'ils passent |
| Attente par adresse (*futex*) dans le noyau (N18) plutôt que par `Notification` par fil | performance (priorité 2) : aucun appel système quand le verrou est libre, réveil ciblé ; variante de `std` la plus éprouvée (qualité) ; privée au processus, donc sans effet sur la sécurité | un ajout du noyau de plus (petit) |
| `File::lock` : `Unsupported` | l'état des verrous exigerait que `fs` sache la mort d'un client | `cargo` doit tolérer l'absence de verrou (à vérifier, étape 5) |
| `panic = unwind` par défaut, par la crate `unwinding` | `rustc` attrape les paniques des macros procédurales (étape 5) | une dépendance tierce de plus dans `std` (relue, licence permissive vérifiée, listée dans `docs/dependencies.md`) |
| Exécutables statiques indépendants de la position | adresses aléatoires sans chargeur dynamique | relocation par `silex-spawn` à chaque lancement (rapide) |
| Route de construction : chaîne d'outils reconstruite depuis la version **stable** épinglée (9) | seule route qui ne livre rien de *nightly* ; c'est aussi celle qu'exige l'étape 5 | construction longue, correctifs à porter à chaque mise à jour |

## 6. Ce que cette étape demande au noyau

N17 et N18 sont déjà demandés par `rt` (étape 3, section 15) ; `std` en dépend directement :

| N° | Ajout | Forme la plus petite | Jalon de l'étape 1 |
|---|---|---|---|
| N17 | Stockage local aux fils | `thread_create` prend une valeur initiale de la base `FS` ; `thread_set_tls(base)` pour le fil courant ; le noyau sauve et restaure `FS_BASE` à chaque changement de contexte. (On n'active pas `FSGSBASE` pour l'espace utilisateur : une seule voie, qui marche sur tout processeur.) | 1.5 (fils) |
| N18 | Attente par adresse, privée au processus | `futex_wait(adresse, valeur attendue, échéance)` : endort le fil si le mot de 32 bits à `adresse` vaut encore `valeur` ; `futex_wake(adresse, n)` réveille au plus `n` fils. Clé = (espace d'adressage, adresse virtuelle) : jamais partagé entre processus (aucun canal entre domaines de confiance) ; table de hachage du noyau par processus, bornée par le quota de pages | 1.5 (fils) |

Le reste vient de l'étape 1 tel que conçu (projection, `memory_protect`,
notifications de fin, `process_status`) et des ajouts N4, N5, N11, N13,
N14. Deux limites connues, sans ajout pour l'instant : la précision de
`sleep` et des échéances (battement de 10 ms ; une minuterie ponctuelle
amenderait 1.3 si une mesure l'exige).

## 7. Modèle d'exécution

- **Fils** : ceux que crée le programme ; `std` n'en crée aucun en
  arrière-plan. Pile de 2 Mio par défaut (8 Mio pour le fil principal),
  page de garde non projetée sous chaque pile.
- **État partagé** : celui du programme, protégé par les primitives de
  `std` (N18). État de `std` pour Silex : table de l'espace de noms et
  environnement derrière un `RwLock` (lus souvent, écrits rarement) ;
  tas de `rt` à **caches par fil** (classes de tailles locales, retour au
  tas commun par lots sous un verrou court) ; aucune autre donnée
  globale modifiable.
- **Mise à l'échelle** : `available_parallelism()` rend le nombre de
  processeurs du **masque d'affinité** du processus (N14), borné par sa
  part de processeur (étape 3, 13.8) : `max(1, min(|masque|, ⌈part ×
  |masque|⌉))` (formule du README, 5) ; jamais le nombre de cœurs de la machine. Sur un seul cœur,
  tout fonctionne à l'identique (préemption par le noyau).
- **Tests de concurrence** : tests de `std` sur les fils sous QEMU avec
  `-smp 1`, `-smp 4` et `-smp 8` (4.3, 4.5) ; tas par fil vérifié par
  `loom` sur l'hôte (crate de logique pure) et sous Miri.

## 8. Sécurité

`std` ne donne aucune autorité nouvelle : tout passe par les capacités du
processus. Points à surveiller :

- **Chemins** : `..` ne remonte jamais au-dessus d'un préfixe ; un
  préfixe absent rend `NotFound` (et non `PermissionDenied`, pour ne pas
  révéler ce qui existe ailleurs).
- **Environnement** : copié par `Command` comme ailleurs ; il ne porte
  aucune autorité, mais peut porter des secrets : documenté.
- **Graine d'aléa** : si `RDRAND` manque, la graine du parent ne sert
  qu'à `HashMap` ; aucune cryptographie ne doit s'y fier (`getrandom`
  rendra `Unsupported` dans ce cas).
- **Correctifs de `std`** : relus comme du code du noyau (revue du
  propriétaire), tests de `std` exécutés sur Silex (4.5).

## 9. Route de construction et règle « stable seulement »

Construire `std` pour un système nouveau ne se fait pas avec un
compilateur stable tel que distribué. Trois routes :

| Route | Ce qu'elle demande | Avis |
|---|---|---|
| A. `cargo -Zbuild-std` sur une *nightly* épinglée, sources de `library/` corrigées, cible décrite en JSON | une *nightly* pour construire chaque programme de Silex | rapide à itérer ; **contraire à la règle** pour tout ce qui est livré |
| B. **Chaîne d'outils reconstruite** depuis les sources de la version stable épinglée (aujourd'hui 1.96.0) + une série de correctifs (`toolchain/patches/` : cible dans `rustc_target`, `library/std/src/sys/pal/silex` — emplacement dans l'arbre de `std` à vérifier pour la version épinglée —, `unwind`), construite par `x.py` sur l'hôte, liée par `rustup toolchain link silex` | une construction de `rustc` (longue : à mesurer, de l'ordre de l'heure) à chaque changement de `std` hors boucle rapide | **retenue** : mêmes sources que la stable ; et l'étape 5 l'exige de toute façon pour construire `rustc` pour Silex |
| C. Faire accepter la cible en amont (niveau 3) | une revue en amont ; les utilisateurs d'une cible de niveau 3 construisent quand même `std` par A | à faire plus tard pour réduire la série de correctifs ; ne règle pas la question |

**Décision : B pour tout ce qui est livré, vérifié par `cargo xtask
check` ou mesuré ; A permis seulement dans la boucle de développement de
`std` elle-même**, comme Miri l'est déjà (`docs/dependencies.md`).

**La contradiction, en clair** : la règle d'avant cet amendement disait
« Rust stable seulement, *nightly* pour Miri ». Avec B, le code du projet continue de
compiler sur une stable, mais les programmes pour Silex sont construits
par **un compilateur que nous reconstruisons et corrigeons**, pas par
celui de `rustup`. Et la construction de `rustc` par `x.py` utilise, par
nature, des fonctionnalités instables sur ses propres sources (mécanisme
d'amorçage de `x.py` : à vérifier dans la version épinglée). **La règle
est amendée ainsi** (décidé : la sécurité et la qualité ne dépendent pas de *nightly* pour ce qui est livré) : « le code du
projet compile sur la stable épinglée ; la chaîne d'outils de la cible
Silex est cette même version stable, reconstruite depuis ses sources avec
les correctifs versionnés du projet ; *nightly* pour Miri et pour la
boucle rapide de `std` seulement ». Sur l'hôte, le noyau, le chargeur et
les cibles `x86_64-unknown-none` et `x86_64-unknown-uefi` restent
construits par la stable ordinaire ; sur Silex (étape 5), seule la chaîne
reconstruite existe et construit tout.

Coût si c'est faux : si la série de correctifs devient lourde à porter
(plus de quelques milliers de lignes hors de `sys/pal/silex`), la route C
devient prioritaire ; si la reconstruction est trop lente pour
la vérification locale (`cargo xtask check`), la chaîne d'outils construite est mise en cache
par empreinte de la série de correctifs.

## 10. Cibles mesurables

| Mesure | Cible |
|---|---|
| Binaire « bonjour » (`println!`), optimisé, sans symboles | < 400 Kio (à comparer à Linux) |
| Lancement d'un programme `std` → `main` | < 2 ms |
| `std::fs::write` puis `read` de 1 Mio | < 10 ms hors `sync` |
| `Command::new(...).output()` d'un programme trivial | < 5 ms |
| `Mutex` non contesté | < 50 ns ; contesté entre 8 fils : mesuré et consigné |
| Mémoire d'un programme « bonjour » | < 1 Mio |

## 11. Jalons

L'étape 3 finit à 0.21.0 ; le jalon 4.N donne 0.(21+N).0. Construits sur
l'hôte par la chaîne d'outils B, prouvés sous QEMU.

| Jalon | Version | Contenu | Preuve (scénario QEMU automatique) |
|---|---|---|---|
| 4.1 | 0.22.0 | Série de correctifs, cible, construction B dans `cargo xtask check` ; `std` minimale (allocation, `stdout`, `args`, `exit`, `panic = abort` provisoire) ; N17, N18 | scénario `std-hello` : `std: hello from std` sur la ligne `console:`, code de sortie 0 ; `std-tls` : 4 fils, chacun lit sa propre valeur `thread_local!` |
| 4.2 | 0.23.0 | `fs`, `env`, temps ; espace de noms, dossier courant, environnement dans le bloc de démarrage | scénario `std-fs` : écrire, lire, renommer, lister, supprimer sous `/data` ; `metadata().modified()` à moins de 1 s de `SystemTime::now()` ; `File::open("/system/…")` sans préfixe → `NotFound` ; `..` au-delà de `/data` → `NotFound` ; résultat vérifié hors ligne par `xtask disk ls` |
| 4.3 | 0.24.0 | Fils, synchronisation, `park`, déroulement (`panic = unwind`), aléa | scénario `std-sync` : 8 fils, canal, `Mutex`, `Condvar`, `RwLock` : somme attendue ; `catch_unwind` d'une panique → `std: caught`; deux lancements → graines de `HashMap` différentes |
| 4.4 | 0.25.0 | `process`, tuyaux, `std::os::silex` | scénario `std-process` : un parent lance un enfant avec arguments, environnement et sortie en tuyau, lit `bonjour 42`, code de sortie 3 ; l'enfant liste son espace de noms → exactement `/config /cache /data` ; avec `namespace("/src", …)` → `/src` en plus |
| 4.5 | 0.26.0 | Exécuteur de tests sous QEMU (`runner` de `cargo` → `xtask`), crates ordinaires vendues | scénario `std-tests` : une sélection des tests de `std` (fichiers, fils, processus, collections, formatage) et les tests de `regex`, `serde_json`, `memchr` (vendues pour les tests, licences permissives à vérifier, listées dans `docs/dependencies.md`) passent sur Silex — liste des tests et nombre de réussites comparés à l'hôte ; mesures de 10 consignées dans le CHANGELOG |

À la fin de l'étape : un programme Rust ordinaire, construit sur l'hôte,
tourne sur Silex.

## 12. Laissé aux plans

- Disposition exacte du bloc de démarrage (espace de noms, environnement,
  graine) et numéro de sa version.
- Découpage des correctifs, liste des tests de `std` retenus.
- Choix de `unwinding` contre une autre implémentation, après lecture.

## 13. Risques

| N° | Risque | Parade |
|---|---|---|
| R1 | La série de correctifs grossit au-delà du module `sys/pal/silex` | mesure à chaque jalon ; route C (amont) ; garder `std::os::silex` petit |
| R2 | La reconstruction de `rustc` ralentit `cargo xtask check` | cache par empreinte des correctifs ; route A pour la boucle rapide |
| R3 | Des crates supposent `cfg(unix)` ou `cfg(windows)` | inventaire à 4.5 ; correctifs locaux vendus, proposés en amont |
| R4 | Le déroulement de pile ne marche pas sur notre format d'exécutable | `panic = abort` gardé en repli pour les programmes ; mais l'étape 5 l'exige pour `rustc` (voir son étude de faisabilité) |
| R5 | Contention sur les verrous de `std` dans des programmes très parallèles (`rustc`) | mesure à 4.3 avec 8 fils ; N18 évite les appels système sans contention |

## 14. Points à vérifier

- Nom de cible `x86_64-unknown-silex` et règles d'ajout d'une cible de niveau 3.
- Mécanisme `rustc-dep-of-std` pour compiler les crates de `rt` comme dépendances de `std`.
- Interface exacte attendue par la variante *futex* de `std` (`futex_wait` avec échéance, `futex_wake` un ou tous).
- Crate `unwinding` : licence, fonctionnement avec `std`, prise en charge par `library/unwind`.
- Disponibilité de `RDRAND` sous QEMU TCG et avec `-cpu` par défaut.
- Mécanisme d'amorçage de `x.py` (fonctionnalités instables sur ses propres sources) et durée d'une construction complète.
- Détection d'un débordement de pile (page de garde) pour afficher `stack overflow`.
