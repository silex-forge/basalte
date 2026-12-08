# Silex OS — conception d'ensemble et étape 1 (noyau)

Date : 2026-12-07 · Statut : approuvé le 2026-12-07

## 1. Intention

Avoir un système d'exploitation complet, ultra léger et ultra
performant, moderne, débarrassé des couches de rétrocompatibilité des vieux
systèmes. Il doit respecter nos exigences de qualité (TDD, SOLID, DRY, KISS,
YAGNI, versionnage SemVer + CHANGELOG), être très modulaire et très sécurisé.

Au démarrage on arrive sur un bureau graphique, avec : gestionnaire
de fichiers, terminal, réseau, compilateur Rust, SSH.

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
- Chaque étape livre un système qui démarre et qui est testé automatiquement
  dans QEMU.

### Cibles mesurables

Mesurées sous QEMU + KVM sur la machine de développement, à l'étape indiquée :

| Mesure | Cible | Étape |
|---|---|---|
| Taille du noyau | < 10 000 lignes de Rust, hors tests | 1 |
| Aller-retour d'un message entre deux processus | < 1 µs | 1 |
| Démarrage jusqu'au premier processus utilisateur | < 100 ms | 1 |
| Démarrage jusqu'au bureau | < 1 s | 4 |
| Mémoire utilisée, bureau au repos | < 64 Mo | 4 |

Ce sont des cibles, pas des critères de livraison bloquants : chaque étape les
mesure et les publie ; un écart est expliqué dans le CHANGELOG.

### Non-objectifs (pour l'instant)

- Matériel réel : on vise QEMU (machine `q35`, firmware OVMF, périphériques
  virtio). Le matériel réel viendra après l'étape 6.
- Autres architectures que x86_64. Le code dépendant du processeur est isolé
  pour qu'un portage aarch64 reste possible, mais il n'est pas écrit.
- Faire tourner des programmes Linux ou POSIX existants.
- GPU accéléré, son, USB, Wi-Fi, Bluetooth.
- IOMMU (VT-d) à l'étape 1 — voir « Limite connue » en 4.6.

### Anti-objectifs (ce serait un échec même si ça marche)

- Démarrage BIOS, mode 16/32 bits, PIC 8259, PIT, VGA texte, ports PS/2.
- POSIX au cœur du système : pas de `fork`, pas de signaux, pas d'UID/GID,
  pas de `ioctl`, pas de chemin global `/`.
- Un pilote ou un service exécuté dans le noyau « pour aller plus vite ».
- De la cryptographie écrite maison (on utilise des crates Rust auditées).
- Du code `unsafe` dispersé et non justifié.
- Du C ou du C++ dans le système livré.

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
│ Services : compositeur · fichiers · réseau · gestionnaire    │
│            de services · pilotes virtio (disque, réseau,     │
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
`TRANSFER`, `MANAGE`.

`MANAGE` autorise à détruire l'objet (ou tuer le processus) et à le
configurer (lier une notification, fixer un quota).

**Identifier les clients.** Une poignée `SEND` sur un `Endpoint` peut porter
une **étiquette** (un entier choisi par le serveur au moment où il fabrique la
poignée). Le noyau remet cette étiquette au serveur à chaque message reçu :
c'est ainsi qu'un serveur sait quel client ou quel objet est concerné.
L'étiquette ne peut pas être modifiée par le client.

**Attendre plusieurs sources.** Une `Notification` peut être liée à un
`Endpoint`. Un `receive` sur cet `Endpoint` se réveille alors soit pour un
message, soit pour la notification (étiquette réservée). Un pilote attend
ainsi ses requêtes et ses interruptions avec un seul fil.

**Durée de vie et révocation.** Les objets sont comptés par référence : un
objet disparaît quand sa dernière poignée est fermée. Il n'y a pas d'arbre de
dérivation. La révocation se fait de deux façons : tuer un processus
(`process_kill`, droit `MANAGE`), ou détruire un objet (`object_destroy`,
droit `MANAGE`), ce qui invalide toutes les poignées qui le désignent.

**Quota de mémoire.** Aucune création n'est gratuite. Chaque `Process` a un
quota en pages, fixé par son créateur et prélevé sur le quota de ce dernier.
Tout objet du noyau créé par un processus (mémoire, fils, endpoints, tables de
pages) est débité de son quota ; le dépassement renvoie une erreur. `init`
reçoit toute la mémoire libre comme quota initial.

**Mémoire des périphériques.** `init` reçoit une capacité `Memory` couvrant
les plages physiques hors RAM. `memory_derive` en extrait une sous-plage, avec
des droits réduits, pour la donner à un pilote.

**Interruptions.** MSI / MSI-X uniquement — pas d'IOAPIC. `interrupt_create`
(sur une capacité racine détenue par `init`) réserve un vecteur et renvoie un
objet `Interrupt` ; le pilote programme lui-même ce vecteur dans son
périphérique. À l'étape 1, l'objet est construit et testé avec une
interruption déclenchée par logiciel ; le premier périphérique réel arrive à
l'étape 2.

### 4.3 Messages

- **Appel synchrone** : `call(endpoint, message)` bloque l'appelant jusqu'à la
  réponse ; le serveur fait `receive` puis `reply`. Le noyau bascule
  directement de l'appelant au serveur sans repasser par l'ordonnanceur
  (chemin rapide).
- Un message = quelques mots dans les registres + un tampon court (≤ 256
  octets) + jusqu'à 4 poignées transférées.
- Les données volumineuses passent par un objet `Memory` partagé, jamais par
  copie.
- **Notifications** pour tout ce qui est asynchrone (interruptions, « des
  données sont prêtes »).

### 4.4 Appels système

Une vingtaine, par l'instruction `syscall`. Liste indicative, à figer par le
plan :

- poignées : `handle_close`, `handle_duplicate` (avec réduction de droits et
  étiquette), `object_destroy`
- mémoire : `memory_create`, `memory_derive`, `memory_map`, `memory_unmap`,
  `memory_protect`
- processus et fils : `process_create` (avec quota), `process_start`,
  `process_exit`, `process_kill`, `process_status`, `thread_create`,
  `thread_exit`, `thread_yield`
- messages : `endpoint_create`, `call`, `receive`, `reply`, `reply_receive`
- notifications : `notification_create`, `notification_bind`, `notify`, `wait`
- matériel : `interrupt_create`, `interrupt_bind`, `interrupt_ack`
- divers : `clock_now`, `debug_write` (sortie série, uniquement en build de
  développement)

Il n'y a pas d'appel « ouvrir un fichier » ni « ouvrir une socket » : ce sont
des messages envoyés à des services.

### 4.5 Espace utilisateur

- **`init`** reçoit du noyau toutes les capacités de départ (mémoire des
  périphériques, interruptions, image disque de démarrage). Il lit un
  **manifeste** qui déclare, pour chaque service, son binaire et la liste
  exacte de capacités qu'il reçoit. Il surveille les services et les relance.
- **Binaires** : ELF 64 bits, statiques, à position indépendante. Pas
  d'édition de liens dynamique.
- **Interfaces entre services** : décrites en Rust (un trait par interface) ;
  une macro génère le client et le squelette serveur. Format des messages à
  disposition fixe, sans allocation.
- **Bibliothèque d'exécution** (`rt`) : point d'entrée, enveloppes des appels
  système, allocateur, exécuteur `async` minimal au-dessus des messages.

### 4.6 Sécurité

- Capacités partout, droits décroissants, aucune autorité ambiante.
- Pages jamais à la fois inscriptibles et exécutables ; NX, SMEP, SMAP
  activés ; pages de garde autour des piles ; placement aléatoire des
  espaces d'adressage.
- Le noyau valide chaque pointeur et chaque longueur venant de l'espace
  utilisateur dans un seul module dédié.
- **Calendrier de ces protections.** Ce que 0.1.0 (jalon 1.1) applique
  réellement : W^X dans toutes les tables construites par le chargeur
  (refus d'un segment ou d'une page inscriptible et exécutable), NX
  (`EFER.NXE`) et `CR0.WP` actifs avant le saut dans le noyau, page de
  garde sous la pile du noyau, projection de la mémoire physique non
  exécutable, limitée à la mémoire vive et sans alias inscriptible du
  texte ni des constantes du noyau (vérifiée par le noyau à chaque
  démarrage), moitié basse retirée par le noyau à son entrée, GDT propre
  et IDT vide. Rien d'autre : il n'y a encore ni espace utilisateur, ni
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

### 4.7 Qualité

- **Rust stable uniquement**, version figée dans `rust-toolchain.toml`.
  Cibles `x86_64-unknown-uefi` (chargeur) et `x86_64-unknown-none` (noyau et
  espace utilisateur). Pas de fonctionnalité nightly.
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
  logique.
- **Dépendances** : le noyau n'a aucune dépendance tierce à l'exécution. Le
  chargeur utilise la crate `uefi`. En espace utilisateur, les crates tierces
  sont admises si elles sont en Rust pur, `no_std`, et listées dans
  `docs/dependencies.md` avec la raison de leur présence.
- **Conventions** : code en anglais, commentaires et commits en
  français, un commit = une version SemVer + entrée CHANGELOG, `git add`
  ciblé.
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
                 messages, elf), testées sur l'hôte
user/rt/         bibliothèque d'exécution utilisateur
user/init/       premier processus
user/…           services et applications
xtask/           construction, QEMU, tests
docs/            conception, dépendances
```

Le découpage exact des crates de `lib/` est laissé au plan.

## 5. Feuille de route

Chaque étape est un projet à part entière, avec sa propre conception détaillée
au moment où on l'aborde. Seule l'étape 1 est détaillée ici.

| Étape | Contenu | Ce qu'on voit à la fin |
|---|---|---|
| 1 | Noyau | deux processus isolés qui s'échangent des messages |
| 2 | Bus PCI + pilotes virtio (disque, réseau, écran, entrées) | une image à l'écran, le clavier et la souris lus |
| 3 | Système de fichiers, puis terminal | un shell qui liste et lit des fichiers |
| 4 | Compositeur, bureau, gestionnaire de fichiers | on démarre sur le bureau |
| 5 | Pile réseau, puis SSH (client et serveur) | on se connecte en SSH depuis l'hôte |
| 6 | Portage de la bibliothèque standard Rust, puis `rustc` | on compile et on lance un programme dans Silex |

**Étape 6 — risque assumé.** La piste est une chaîne entièrement Rust :
`rustc` + backend Cranelift + éditeur de liens `wild`, ce qui évite de porter
LLVM et une libc C. Ce qui est sûr : il faudra porter `std` vers une nouvelle
cible. Ce qui n'est pas vérifié : que `wild` et `rustc` lui-même se portent
sans dépendance C cachée. Une étude de faisabilité ouvrira l'étape 6 ; si elle
échoue, la solution de repli sera rediscutée.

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
`heap: ok` (tas préparé, autotest réussi). Le noyau les fait suivre de
`boot: ok` et arrête alors QEMU (neuf lignes dans un démarrage ordinaire,
douze au plus) ; cinq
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
| 1.3 | GDT, IDT, exceptions, APIC local, minuterie | test QEMU : une faute est attrapée et décrite ; la minuterie bat |
| 1.4 | Objets du noyau, table de capacités, quotas, étiquettes, destruction | tests hôte : droits décroissants, poignée invalide refusée, quota dépassé refusé |
| 1.5 | Mode utilisateur, entrée `syscall`, chargement ELF, processus, fils, ordonnanceur préemptif | test QEMU : deux processus alternent |
| 1.6 | `Endpoint`, `Memory` partagé et dérivé, `Notification` liée, `Interrupt`, transfert de poignées | test QEMU : ping/pong ; une interruption logicielle réveille un serveur |
| 1.7 | `init`, manifeste, surveillance et relance | scénario complet de 6.1 |
| 1.8 | Plusieurs cœurs (SMP) | scénario complet sur 4 cœurs, 100 exécutions sans échec |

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
    (nul, code 64 bits, données), recharge `CS` et les registres de
    données, charge une IDT vide (limite 0 : jusqu'au jalon 1.3, toute
    exception est une triple faute), puis met à zéro les entrées 0 à 255 de
    la table racine et recharge `CR3`. Il vérifie ensuite, en relisant la
    racine, que la moitié basse est vide (`paging: lower half unmapped`) ;
    le scénario `lowhalf` prouve qu'une lecture à `0x1000` fait alors
    s'arrêter la machine. Il contrôle enfin, dans les tables actives, l'alias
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
  TSC. Les tables ACPI ne sont lues que pour trouver les APIC (table MADT).
  Les points d'entrée d'interruption sont écrits en assembleur (`global_asm!`
  ou fonctions `naked`), puisque l'ABI `x86-interrupt` exige nightly.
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
    qui tient un verrou ; il peut allouer (trames, tas, projections) sans
    interblocage, mais ne doit jamais bloquer (ni attendre un événement,
    ni dormir). Contrôle de démarrage silencieux
    (`sync::check_interrupt_masking`) : interruptions masquées avant,
    pendant et après la tenue d'un verrou ; le rétablissement d'un drapeau
    levé ne sera éprouvé qu'au jalon 1.3, quand les interruptions seront
    permises.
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
- **Miri** : seul outil autorisé à utiliser nightly, version figée, lancé par
  `cargo xtask check`. Le système livré se compile en stable.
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
| Protocoles *sans-IO* | réseau, SSH, formats de fichiers (étapes 3 à 5) | même code testé sans matériel |
| Acteurs / services à messages | tout l'espace utilisateur | isolation, relance, pas d'état partagé |
| Supervision | `init` et le gestionnaire de services | la panne d'un service reste locale |
| Interfaces générées par macro | contrats entre services | client et serveur toujours en accord |
| Constructeur (*builder*) | création de processus, configuration des tests QEMU | paramètres nommés, valeurs par défaut sûres |
| Erreurs typées | partout (`Result`, une énumération par domaine) | aucune erreur ignorée, pas de panique sur entrée externe |
| Zéro copie | messages volumineux, pilotes | la donnée est partagée, pas recopiée |

## 8. Décisions du projet

- **Nom** : Silex.
- **Licence** : MIT + Apache-2.0.
- **Dépôt** : public sur GitHub. Les règles de publication (CI verte avant
  tag, release) s'appliquent à chaque version.
