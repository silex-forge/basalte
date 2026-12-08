# Silex — étape 2 : bus PCI et pilotes virtio

Date : 2026-12-07 · Statut : approuvé le 2026-12-08 · Conception d'ensemble :
[`2026-12-07-silex-os-design.md`](2026-12-07-silex-os-design.md) ·
Index et décisions transversales : [README des spécifications](README.md)

Ce document précise l'étape 2 de la feuille de route (section 5 de la
conception d'ensemble). Il s'appuie sur les six objets du noyau et sur ses
messages tels qu'ils sont conçus ; ce qui manque au noyau est listé en
section 13, avec l'ajout le plus petit possible. Tout ce qui est écrit ici
est décidé ; un détail d'une spécification externe dont nous ne sommes pas
sûrs est marqué « à vérifier dans la spécification ».

## 1. Intention

Sortir du port série : voir une image à l'écran, lire le clavier et la
souris, lire et écrire un disque — chaque périphérique piloté par un
processus isolé, relançable, qui ne détient que les capacités de son
périphérique. C'est l'étape où le micro-noyau rencontre le matériel ; les
règles prises ici (forme d'un pilote, forme d'un protocole, partage de
mémoire, attente) servent à tout le reste du système.

**Place dans la feuille de route.** L'ordre décidé par le propriétaire
est 1 (noyau), 2 (pilotes), 3 (fichiers, terminal), 4 (bibliothèque
standard), 5 (compilateur sur Silex), 6 (bureau), 7 (réseau). Le chemin
du compilateur demande à cette étape le disque, l'affichage d'une console
texte sur le tampon d'écran et le clavier. **Décision : l'étape garde
tout son contenu**, y compris le chemin 2D complet de `virtio-gpu`
(ressources, balayage, rafraîchissement par zones, curseur matériel) et
la tablette de `virtio-input`, dont seul le bureau se sert. Raisons : la
console texte de l'étape 3 passe déjà par `create_buffer` / `present`, qui
sont l'essentiel du chemin 2D ; le curseur est une file de plus du même
pilote ; clavier et tablette sont deux instances du même pilote
`virtio-input` ; scinder un pilote entre deux étapes séparées par le
compilateur obligerait à rouvrir un composant éprouvé. Coût si c'est
faux : le curseur matériel et la tablette (une partie des jalons 2.5 et
2.6) retardent de quelques semaines le chemin du compilateur ; ils
peuvent être sortis de ces jalons et placés au début de l'étape 6 sans
rien changer aux protocoles.

## 2. Objectifs, non-objectifs, anti-objectifs

### Objectifs

- Énumérer le bus PCI Express par l'ECAM décrit par la table ACPI MCFG.
- Un pilote = un processus isolé, démarré par le gestionnaire de
  périphériques d'après un manifeste, qui ne reçoit que : les fenêtres de
  registres (BAR) de sa fonction PCI, sa part de mémoire DMA, ses
  interruptions MSI-X, son `Endpoint` de service.
- Transport virtio 1.x moderne sur PCI (pas le transport hérité).
- Pilotes `virtio-blk`, `virtio-gpu` (2D : ressource, scanout, transfert,
  flush, curseur matériel), `virtio-input` (clavier, tablette à pointage
  absolu).
- Relance d'un pilote planté sans que ses clients aient à être recâblés.
- Un protocole = une crate partagée, définie une fois, versionnée.
- Un banc d'essai graphique automatique : capture d'écran par le moniteur
  de QEMU, injection de touches et de mouvements de pointeur.

### Non-objectifs (pour cette étape)

- `virtio-net` : reporté à l'étape 7, où arrive son seul client (la pile
  réseau). La feuille de route de la conception d'ensemble le plaçait ici ;
  le déplacer ne coûte rien et évite un pilote sans client (légèreté,
  YAGNI). Décidé ; amende la feuille de route (README des spécifications).
- Branchement à chaud PCI, gestion d'énergie, réaffectation des ressources
  PCI : on garde les numéros de bus et les BAR attribués par le
  micrologiciel.
- Plusieurs écrans, changement de mode à chaud, accélération 3D (virgl),
  ressources « blob ».
- Souris relative (`virtio-mouse`) : la tablette absolue suffit sous QEMU.
- Pilote AHCI : la partition de démarrage (vvfat sur SATA) n'est lue que
  par le micrologiciel ; Silex n'y touche jamais.
- IOMMU (voir 9.6 et section 15).

### Anti-objectifs (ce serait un échec même si ça marche)

- Un pilote dans le noyau, ou du code propre à un périphérique dans le
  noyau.
- Ports d'entrée-sortie (`in`/`out`), transport virtio hérité, IOAPIC,
  INTx, PS/2, VGA texte.
- Un pilote qui reçoit l'ECAM entier, la racine de la mémoire des
  périphériques ou la racine des interruptions.
- Un protocole défini deux fois (une fois côté client, une fois côté
  serveur).
- Un serveur qui garde un appel en suspens en attendant un événement
  extérieur (voir la règle d'attente, 7.4).

## 3. Architecture

### 3.1 Processus et capacités

```
 ┌─────────────────────────────── init ────────────────────────────────┐
 │ reçoit du noyau : racine mémoire des périphériques, racine des       │
 │ interruptions, arène DMA, tables ACPI (lecture), image de démarrage, │
 │ tampon d'affichage GOP                                               │
 └──┬──────────────────────────────────────────────────────┬───────────┘
    │ racines matérielles (MANAGE)                           │ registre,
    │ + image de démarrage (READ)                            │ étiquette
    ▼                                                        │ {block}
 ┌───────────────────────── devmgr ──────────────────────┐   ▼
 │ bus PCI (ECAM) · manifeste des pilotes · registre      │ ┌──────────┐
 │ crée chaque pilote, garde son Endpoint, le relance     │ │ client   │
 └──┬───────────────────┬───────────────────┬────────────┘ │ (test,   │
    │ BAR (UC)          │ BAR (UC)          │ BAR (UC)     │ puis     │
    │ DMA 4 Mio         │ DMA 10 Mio        │ DMA 64 Kio   │ blocksvc)│
    │ n Interrupt       │ 2 Interrupt       │ 1 Interrupt  │          │
    │ Endpoint RECEIVE  │ Endpoint RECEIVE  │ Endpoint REC.│          │
    ▼                   ▼                   ▼              └────┬─────┘
 ┌────────────┐   ┌────────────┐   ┌───────────────────┐        │ SEND
 │ virtio-blk │   │ virtio-gpu │   │ virtio-input (×2) │◀───────┘ (via
 └────────────┘   └────────────┘   └───────────────────┘   registre)
        ▲  DMA (sans IOMMU)  ▲                ▲
        └──────── périphériques virtio de QEMU ┘
```

Deux processus privilégiés seulement : `init` (déjà prévu à l'étape 1) et
`devmgr`. Chaque pilote est un processus ordinaire qui ne détient que ce
qui est dessiné sous lui.

### 3.2 Pourquoi un seul `devmgr` pour le bus et le registre

Le bus PCI (lire l'ECAM, dimensionner les BAR, programmer MSI-X) et le
gestionnaire de périphériques (associer, lancer, relancer, publier) ont
exactement la même autorité : tout le matériel. Les séparer en deux
processus ajouterait un protocole sans retirer une seule capacité à
l'un ou à l'autre. La séparation est faite dans le code (crates de
logique `silex-pci` et `silex-devmgr`), pas dans les processus.
Coût si c'est faux : couper `devmgr` en deux plus tard ; les protocoles
vus par les pilotes et les clients ne changent pas.

### 3.3 Capacités de chaque processus

| Processus | Capacités reçues | Ce qu'il ne reçoit pas |
|---|---|---|
| `devmgr` | racine mémoire des périphériques (`MANAGE`, `MAP`), racine des interruptions, arène DMA (`DMA`, `MANAGE`), tables ACPI (`READ`, `MAP`), image de démarrage (`READ`, `MAP`), `RECEIVE` sur son `Endpoint` de registre, un quota | le tampon GOP, toute capacité de service |
| pilote | `Memory` de chacun de ses BAR mémoire (sans les pages de la table MSI-X quand elles sont isolées), sa part de l'arène DMA (`READ`, `WRITE`, `MAP`, `DMA`), ses `Interrupt`, `RECEIVE` sur son `Endpoint` de service, `SEND` étiqueté vers `devmgr` (session de fonction PCI), un quota | l'ECAM, les autres fonctions PCI, toute racine, le droit `MANAGE` sur quoi que ce soit qu'il n'a pas créé |
| client d'un pilote | `SEND` étiqueté vers le registre (classes permises), puis `SEND` vers l'`Endpoint` du pilote obtenu par le registre | toute mémoire de périphérique, toute adresse physique |

## 4. Démarrage

1. Le noyau lance `init` (étape 1) avec ses capacités de départ.
2. `init` peint le tampon GOP de la couleur de fond de la charte (le
   premier pixel visible ; voir 10.7) et lance `devmgr` depuis l'image de
   démarrage, avec les racines matérielles.
3. `devmgr` lit la MCFG, énumère le bus, écrit sur la sortie série une
   ligne par fonction trouvée (`pci: 00:02.0 1af4:1050 display`).
4. `devmgr` lit son manifeste des pilotes (dans l'image de démarrage),
   associe chaque fonction à un pilote, prépare ses capacités et le lance.
5. Chaque pilote initialise son périphérique et le dit
   (`virtio-blk: 64 MiB, 4096-byte blocks`), puis attend ses clients.
6. Les clients (scénario de test à cette étape, `blocksvc` et la console
   à l'étape 3, le compositeur à l'étape 6) demandent leur pilote au
   registre.

## 5. Bus PCI

### 5.1 Trouver l'ECAM

`devmgr` reçoit en lecture les tables ACPI (ajout N10). La crate de
logique `silex-acpi` (jalon 1.3) gagne la lecture de la table `MCFG` :
une suite d'entrées (adresse de base sur 64 bits, groupe de segments PCI,
premier et dernier numéro de bus). Silex ne prend que le groupe de
segments 0 ; une MCFG absente arrête `devmgr` avec `pci: no MCFG` (pas de
repli sur les ports `0xCF8`/`0xCFC`, anti-objectif). Sous QEMU `q35`, la
MCFG existe et décrit un ECAM unique : base `0xE000_0000`, bus 0 à
255, relevé en 0.4.12 dans les tables réellement fournies (la
carte UEFI d'OVMF range cette plage en `EfiReservedMemoryType` ; le noyau
la rend dérivable d'après la MCFG, conception 6.3) ; le code ne dépend
pas de la valeur.

L'adresse de l'espace de configuration d'une fonction est
`base + ((bus − premier_bus) << 20 | périphérique << 15 | fonction << 12)`,
4 Kio par fonction. `devmgr` dérive de la racine mémoire des
périphériques un objet `Memory` couvrant l'ECAM des bus annoncés, en mode
non cache (`UC`, ajout N1), et le projette.

### 5.2 Énumération

- Parcours récursif depuis le bus 0 : 32 périphériques par bus, la
  fonction 0 d'abord (identifiant de fabricant `0xFFFF` = absent), les
  fonctions 1 à 7 seulement si le bit 7 du type d'en-tête de la fonction
  0 est mis. Un pont PCI-PCI (type d'en-tête 1) fait parcourir son bus
  secondaire. On ne balaie pas les 256 bus à l'aveugle : chaque lecture de
  l'ECAM est une sortie vers QEMU, et 65 536 lectures coûteraient de
  l'ordre de la centaine de millisecondes (estimation, à mesurer).
- Numéros de bus et BAR : ceux du micrologiciel, jamais réaffectés.
- Dimension d'un BAR : décodage mémoire coupé (bit 1 du registre de
  commande), écriture de tous les bits à 1, relecture, restauration. BAR
  64 bits (type `0b10`) : le BAR suivant porte la moitié haute. BAR
  d'entrée-sortie (bit 0 à 1) : ignoré, jamais transmis.
- Liste des capacités PCI (bit 4 du registre d'état, pointeur à `0x34`) :
  `devmgr` relève MSI-X (`0x11`) et les capacités propres au fabricant
  (`0x09`, utilisées par virtio). MSI (`0x05`) sans MSI-X : fonction non
  prise en charge à cette étape (aucun périphérique virtio moderne de QEMU
  n'est dans ce cas, à vérifier).
- Tout ce qui est lu de l'ECAM est validé (pointeurs de capacités dans
  `0x40..0x100`, sans boucle, BAR dans la fenêtre annoncée). La logique
  vit dans `silex-pci`, sans `unsafe`, testée sur l'hôte avec des espaces
  de configuration fabriqués, y compris malformés (boucle de capacités,
  BAR qui déborde, pont qui annonce son propre bus).

### 5.3 MSI-X

- La racine des interruptions reste chez `devmgr`. Pour chaque pilote,
  `devmgr` crée au plus `max_vectors` objets `Interrupt` (manifeste ;
  borné par la taille de la table MSI-X), demande au noyau le couple
  adresse / donnée de chacun (`interrupt_msi_message`, ajout N3), l'écrit
  dans l'entrée correspondante de la table MSI-X, la démasque, puis
  active MSI-X dans le registre de contrôle (bit 15) et coupe INTx
  (bit 10 du registre de commande).
- Le pilote ne programme pas la table : il reçoit des `Interrupt` déjà
  routées. Raison : sans remappage des interruptions, écrire la table
  MSI-X revient à pouvoir lever n'importe quel vecteur sur n'importe quel
  cœur ; on retire cette possibilité au pilote honnête qui se trompe
  (le pilote malveillant garde le DMA, voir 15). Ceci précise la phrase de
  la conception d'ensemble (4.2) « le pilote programme lui-même ce
  vecteur » : c'est `devmgr`, pas le pilote.
- Les pages de la table MSI-X et de la PBA ne sont pas transmises au
  pilote quand elles n'hébergent rien d'autre ; si elles partagent une
  page avec d'autres registres, la page est transmise et c'est documenté
  par une ligne `pci: <bdf> msi-x table shares a page with registers`.
  (Sous QEMU, virtio place la table MSI-X dans un BAR à part — à vérifier.)
- Chaque vecteur est dirigé vers le processeur du fil qui sert sa file
  (6.5 ; ajout N3, interruption dirigée, jalon 1.8) ; le vecteur des
  changements de configuration va au cœur 0. Avant que la direction soit
  disponible, tout va au cœur 0, sans effet mesurable à l'échelle de QEMU.

### 5.4 Session de fonction PCI

Chaque pilote reçoit une poignée `SEND` vers `devmgr`, étiquetée par sa
fonction (`silex-proto-pci`). Méthodes :

| Méthode | Effet |
|---|---|
| `hello` | version (voir 7.3) |
| `info` | identifiants, classe, révision, liste des BAR (taille, 64 bits, préchargeable), capacités propres au fabricant (copie brute, 256 octets au plus), nombre de vecteurs donnés |
| `config_read(offset, len)` | lecture de l'espace de configuration de **sa** fonction (4 Kio), 4 octets au plus par appel |
| `bus_master(on)` | met ou retire le bit 2 du registre de commande |

Aucune écriture libre de l'espace de configuration : un pilote ne peut
déplacer ni un BAR, ni la table MSI-X.

## 6. Modèle de pilote

### 6.1 Manifeste des pilotes

Un fichier source `user/devmgr/drivers.manifest`, compilé par `xtask` en
une table binaire placée dans l'image de démarrage (même principe que le
manifeste d'`init`, étape 3, section 6). Une entrée :

| Champ | Exemple | Sens |
|---|---|---|
| `match` | `pci 1af4:1042` ou `pci class 01:00:*` | identifiants exacts, ou classe / sous-classe / interface |
| `binary` | `virtio-blk` | nom dans l'image de démarrage |
| `class` | `block` | classe publiée au registre |
| `dma` | `4M` | part de l'arène DMA |
| `vectors` | `1` | vecteurs MSI-X au plus |
| `quota` | `2M` | quota de pages du processus |
| `restart` | `3/10s` | relances permises par fenêtre de temps |

`xtask` refuse à la construction : deux entrées qui couvrent la même
fonction, une somme des parts DMA plus grande que l'arène, un binaire
absent. Une fonction sans entrée est listée (`pci: ... no driver`) et
laissée éteinte.

Correspondances livrées (virtio moderne : identifiant de périphérique
`0x1040` + type virtio, fabricant `0x1AF4`) :

| Pilote | Identifiant PCI | Type virtio |
|---|---|---|
| `virtio-blk` | `1af4:1042` | 2 |
| `virtio-gpu` | `1af4:1050` | 16 |
| `virtio-input` | `1af4:1052` | 18 |

Les identifiants « transitionnels » (`0x1000`–`0x103F`) ne sont pas pris :
`xtask` déclare chaque périphérique virtio de QEMU moderne seulement
(`disable-legacy=on` là où la propriété existe — à vérifier pour chaque
type de périphérique dans la version de QEMU épinglée).

### 6.2 Lancement d'un pilote

Pour chaque fonction associée, `devmgr` :

1. crée l'`Endpoint` de service du pilote et **en garde une poignée** ;
2. dérive de la racine mémoire une `Memory` par BAR mémoire (droits
   `READ`, `WRITE`, `MAP`, mode `UC`) ;
3. dérive de l'arène DMA la part du pilote (`READ`, `WRITE`, `MAP`, `DMA`,
   sans `MANAGE`) ;
4. crée et route ses `Interrupt` (5.3) ;
5. fabrique la poignée de session PCI étiquetée ;
6. crée le processus avec son quota (prélevé sur celui de `devmgr`),
   charge le binaire depuis l'image de démarrage (chargeur ELF en espace
   utilisateur, `silex-spawn`, étape 3 section 5 ; à l'étape 2, la même
   crate, utilisée par `devmgr`), installe les poignées (ajout N8) et
   écrit le bloc de démarrage (noms des capacités) ;
7. lie la `Notification` de fin du processus et le démarre.

### 6.3 Relance sans recâblage

À la fin d'un pilote (sortie, faute, mise à mort) :

1. `devmgr` coupe le bus-mastering de la fonction (bit 2 du registre de
   commande) et remet le périphérique virtio à zéro (écriture de 0 dans
   `device_status`) **avant** toute relance : un anneau abandonné ne peut
   plus écrire en mémoire.
2. Il remet à zéro la part DMA (les données d'un client ne survivent pas
   d'un processus à l'autre).
3. Si la politique `restart` le permet, il relance le binaire avec les
   mêmes capacités, dont l'`Endpoint` gardé : les poignées `SEND` des
   clients restent valides. Sinon : `devmgr: <pilote> failed, giving up`
   et la classe est retirée du registre.

Côté client : un appel déjà reçu par le pilote mort revient avec
`PeerClosed` (ajout N6) ; un appel envoyé pendant la relance attend que le
nouveau pilote reçoive. L'état de session (mémoire partagée, ressources de
l'écran) est perdu : toute requête sur une session inconnue répond
`Restarted`, et la bibliothèque cliente du protocole rouvre la session et
rejoue la requête idempotente en cours (lecture, `present`), jamais une
écriture sur disque dont l'issue est inconnue (elle rend `Restarted` à
l'appelant, qui décide). Les pilotes de l'étape 2 n'ont qu'un client à la
fois ; la règle est **la dernière session ouverte gagne** : ouvrir une
session invalide la précédente. Pas besoin de savoir quand un client
meurt.

### 6.4 Registre des périphériques

`devmgr` sert le protocole `silex-proto-registry` sur son `Endpoint`.
`init` fabrique pour chaque client, d'après son manifeste, une poignée
`SEND` étiquetée par un masque de classes (`block`, `display`, `input`) :
`devmgr` n'a pas à savoir qui est le client, l'étiquette dit ce qu'il peut
ouvrir.

| Méthode | Effet |
|---|---|
| `hello` | version |
| `list` | jusqu'à 8 entrées par appel (classe, indice, nom court, état) à partir d'un curseur |
| `open(class, index)` | renvoie une poignée `SEND` vers l'`Endpoint` du pilote ; `Denied` si la classe n'est pas dans l'étiquette |

Pas d'abonnement aux arrivées : sans branchement à chaud, l'ensemble est
connu après l'énumération ; `list` répond `NotReady` tant que tous les
pilotes n'ont pas annoncé leur état (prêt ou en échec), avec une échéance
de 2 s au-delà de laquelle un pilote muet est déclaré en échec.

### 6.5 Modèle d'exécution

Règle transversale (README) : multi-fil partout où c'est possible, sauf
là où l'ordre est l'argument de correction ou de sécurité. Fils, réserve
et primitives : `rt` (étape 3, 4.6) ; ajouts N17 à N19 du noyau.

| Composant | Fils | État partagé et protection | Volontairement séquentiel | Mise à l'échelle ; sur un cœur | Tests de concurrence |
|---|---|---|---|---|---|
| `devmgr` (bus et registre) | 1 fil de contrôle + `n` fils de lecture du registre (`list`, `open`) | registre : un seul écrivain (le fil de contrôle) ; instantané immuable publié par échange atomique de pointeur pour les lecteurs | **énumération, attribution des capacités, MSI-X, relances** : un seul fil, car l'ordre et l'exclusivité des attributions sont l'argument de sécurité | lectures parallèles ; un cœur : identique | `loom` sur la publication d'instantané ; scénario `blk-restart` sous `-smp 4` |
| `virtio-blk` | **un fil par file virtio**, `n = min(files offertes par le périphérique, fils permis par le quota du pilote)` ; file de contrôle tenue par le fil 0 | aucun entre fils : chaque fil possède sa file, ses descripteurs, son vecteur MSI-X **dirigé vers le processeur du fil** ; seule la table des sessions est partagée (`RwLock`, écrite à l'ouverture et à la fermeture) | rien | `n` requêtes en vol ; sans multi-file, un seul fil de requête ; un cœur : un fil | scénario `blk-parallel` : 8 lecteurs sous `-smp 8`, sommes de contrôle ; `loom` sur la table des sessions |
| `virtio-gpu` | 1 fil de commande + 1 fil de curseur (file `cursorq`) | session unique ; le curseur ne touche que sa file | les commandes d'affichage : l'ordre `transfer` → `flush` est la correction | le rendu parallèle appartient au compositeur (étape 6), pas au pilote | scénario `gpu` sous `-smp 4` |
| `virtio-input` | 1 fil par périphérique (clavier, tablette) | aucun | l'ordre des événements d'un périphérique est la correction | — | scénario `input` sous `-smp 4` |
| `silex-virtio`, `silex-ring`, `silex-pci` (crates) | sans fil | anneaux à un producteur et un consommateur : obligation de preuve = ordre des index (publication en `Release`, lecture en `Acquire`) | — | — | `loom` sur `silex-ring` (tous les entrelacements producteur / consommateur), Miri |

Multi-file `virtio-blk` : fonctionnalité `VIRTIO_BLK_F_MQ` et champ
`num_queues` de la configuration (à vérifier dans la spécification) ;
`xtask` lance QEMU avec `num-queues=4` (propriété à vérifier).
**Sécurité** : un fil de pilote ne partage avec son client que la fenêtre
`Memory` de la session ; les segments sont **copiés dans la mémoire du
pilote avant d'être validés**, et seule la copie sert à construire les
descripteurs (un client ne peut pas modifier une requête validée).

## 7. Protocoles : définis une fois, versionnés

### 7.1 Une crate par protocole

Chaque protocole est une crate de `lib/proto/` (`silex-proto-pci`,
`-registry`, `-block`, `-display`, `-input` à cette étape), `no_std`,
sans `unsafe`, testée sur l'hôte. Elle contient :

- l'identifiant du protocole (4 octets ASCII, par exemple `b"blk1"`
  n'est pas permis : l'identifiant ne porte pas la version ; `b"BLCK"`) et
  sa version `major.minor` ;
- les méthodes, les requêtes et les réponses, déclarées une seule fois par
  la macro `silex_ipc::interface!` (crate `lib/ipc`), qui génère le client
  typé, le trait serveur et la répartition ;
- le format de la mémoire partagée du protocole (structures `#[repr(C)]`,
  petit-boutiste, rembourrage explicite, tailles et décalages vérifiés par
  des assertions à la compilation) ;
- l'énumération d'erreurs du protocole.

La macro est déclarative (`macro_rules!`), pas procédurale : aucune
dépendance à la compilation (`syn`), et c'est assez pour des formats
fixes. Coût si c'est faux : des déclarations plus verbeuses ; passer à une
macro procédurale plus tard ne change pas le format des messages.

### 7.2 Forme d'un message

Conforme à 4.3 de la conception d'ensemble :

- mot 0 de la requête : numéro de méthode (16 bits) ; mot 0 de la
  réponse : statut (0 = succès, sinon code d'erreur du protocole) ;
- corps dans le tampon court (256 octets au plus), encodé champ par champ
  en petit-boutiste par le code généré (aucune transmutation, donc aucun
  `unsafe`) ; un corps trop court, trop long ou un champ hors domaine est
  refusé par `BadMessage` sans atteindre le code du serveur ;
- jusqu'à 4 poignées, chacune déclarée avec le type d'objet et les droits
  attendus ; le code généré les vérifie par `handle_info` (ajout N7) et
  ferme celles qui ne conviennent pas.

### 7.3 Versionnage

- Méthode 0 de tout protocole : `hello { protocol_id, major, minor }`. Le
  serveur répond sa propre version, ou `Incompatible` si les versions
  majeures diffèrent. Tant que `hello` n'a pas réussi sur une session,
  toute autre méthode répond `Incompatible`.
- Changement incompatible du format → majeure + 1. Ajout d'une méthode ou
  d'un champ optionnel en fin de corps → mineure + 1 ; un client qui a lu
  une mineure plus petite que celle dont il a besoin désactive la
  fonction concernée.
- Un serveur ne parle qu'une majeure : pas de couche de compatibilité
  (anti-objectif de la conception d'ensemble). Dans le dépôt, client et
  serveur sont construits ensemble ; la version sert aux services relancés
  séparément et aux programmes construits hors du dépôt (étapes 6 et 7).

### 7.4 Règle d'attente : seulement vers le bas

Un serveur peut bloquer pendant qu'il traite un appel **seulement sur une
couche inférieure** (pilote → périphérique ; à l'étape 3, fichiers → bloc
→ pilote). Il ne garde jamais un appel en suspens en attendant un
événement qui dépend d'un client ou de l'utilisateur (une touche, l'action
d'un autre client). Ce qui arrive de bas en haut (entrées, « des données
sont prêtes ») passe par un anneau en mémoire partagée et une
`Notification`.

Raisons : pas de cycle d'attente, donc pas d'interblocage entre services ;
un client lent ne bloque jamais un serveur ; aucun besoin dans le noyau de
« réponses différées » (un serveur qui garderait plusieurs appels en
suspens), qui serait un septième objet. Coût si c'est faux : les
protocoles orientés événements ont un anneau et une notification au lieu
d'un simple appel bloquant ; la crate `silex-ring` (7.5) et les
bibliothèques clientes l'absorbent.

### 7.5 Mémoire partagée

- **Qui alloue paie** : la mémoire est prise sur le quota de celui qui la
  crée. Un serveur qui projette la mémoire d'un client s'appuie sur
  l'ajout N9 (une projection garde ses pages vivantes même si le créateur
  détruit l'objet) : un client ne peut pas faire fauter un serveur en
  retirant la mémoire sous lui.
- **Mémoire DMA** : seule la part DMA d'un pilote a des adresses physiques
  connues (droit `DMA`, ajout N2). Quand un client doit écrire ce que le
  périphérique lira, c'est le pilote qui alloue la fenêtre dans sa part et
  la partage **sans** le droit `DMA` : le client ne connaît jamais une
  adresse physique.
- **Lecture défensive** : un processus qui lit une mémoire qu'un autre
  peut écrire copie d'abord, valide ensuite, et ne garde jamais de
  référence dans cette mémoire ; tout indice lu est borné. C'est imposé par
  l'API de `silex-ring` et des structures partagées (lecture par copie
  seulement).
- **Anneaux** : crate `silex-ring`, anneau un producteur / un consommateur
  à entrées de taille fixe. Disposition : indice du producteur (u32) au
  décalage 0, indice du consommateur (u32) au décalage 64 (lignes de cache
  distinctes), entrées à partir de 128. La logique (indices, plein, vide,
  débordement) est testée sur l'hôte derrière un trait d'accès ; seul
  l'accès atomique à la mémoire projetée est `unsafe`, dans `rt`, en un
  seul module commenté `// SAFETY:`.

## 8. Transport virtio 1.x sur PCI

Crate de logique `silex-virtio` (sans `unsafe`, testée sur l'hôte contre
un périphérique simulé), et une couche mince dans chaque pilote pour les
accès aux registres projetés.

### 8.1 Découverte

Les capacités PCI propres au fabricant (`0x09`) décrivent les structures
virtio : type (`1` configuration commune, `2` notification, `3` ISR, `4`
configuration du périphérique, `5` accès par l'espace de configuration),
BAR, décalage, longueur ; la capacité de notification ajoute
`notify_off_multiplier`. Le pilote les obtient par `info` (5.4) et les
valide (BAR existant, plage dans le BAR). Les structures `ISR` et `5` ne
sont pas utilisées (MSI-X seulement, accès projeté seulement).

### 8.2 Initialisation (ordre de la spécification)

1. Remise à zéro : écrire 0 dans `device_status`, attendre de relire 0
   (échéance 100 ms, sinon `failed: reset timeout`).
2. `ACKNOWLEDGE` (1), puis `DRIVER` (2).
3. Lire les fonctionnalités offertes (`device_feature_select` 0 et 1),
   écrire le sous-ensemble choisi, puis `FEATURES_OK` (8) ; relire l'état :
   si `FEATURES_OK` n'y est plus, échec.
4. `VIRTIO_F_VERSION_1` (bit 32) est exigé ; `VIRTIO_F_ACCESS_PLATFORM`
   (bit 33) n'est pas accepté (pas d'IOMMU) — un périphérique qui l'exige
   est refusé (QEMU ne l'exige pas par défaut, à vérifier). Les anneaux
   « packed » (bit 34) ne sont pas pris : anneaux scindés seulement.
   `VIRTIO_F_RING_EVENT_IDX` (bit 29) n'est pas pris à cette étape
   (simplicité ; à mesurer).
5. Pour chaque file : `queue_select`, lire `queue_size`, choisir une
   taille (puissance de deux, au plus celle offerte), placer table des
   descripteurs, anneau disponible et anneau utilisé dans la part DMA
   (alignements 16, 2 et 4 octets), écrire leurs adresses physiques
   (`memory_physical`, ajout N2), associer l'entrée MSI-X
   (`queue_msix_vector`, relire pour vérifier que le périphérique l'a
   acceptée), `queue_enable` = 1.
6. `msix_config` : entrée MSI-X des changements de configuration, ou
   `0xFFFF` (aucune).
7. `DRIVER_OK` (4).

Un état `DEVICE_NEEDS_RESET` (64) lu à tout moment fait sortir le pilote
en échec : `devmgr` le relance (6.3).

### 8.3 Files

- Anneau scindé : descripteurs de 16 octets (adresse, longueur, drapeaux
  `NEXT`/`WRITE`, suivant), anneau disponible, anneau utilisé (`id`,
  `len`). Les descripteurs indirects ne sont pas utilisés.
- La logique (liste libre de descripteurs, chaînage, publication avec
  barrière, récolte de l'anneau utilisé, validation de l'`id` et de `len`
  rendus par le périphérique) est dans `silex-virtio`, testée sur l'hôte.
  Un `id` hors table ou déjà libre rendu par le périphérique fait sortir le
  pilote en échec plutôt que de corrompre sa liste.
- Notification du périphérique : écriture de l'indice de file à
  `BAR + offset + queue_notify_off × notify_off_multiplier`.
- Interruption : le pilote attend son `Endpoint`, auquel ses
  `Notification` d'interruption sont liées (4.2 de la conception
  d'ensemble) ; à chaque réveil il récolte les anneaux utilisés, puis
  `interrupt_ack`.

## 9. `virtio-blk`

### 9.1 Périphérique

- Fonctionnalités acceptées si offertes : `VIRTIO_BLK_F_RO` (5),
  `VIRTIO_BLK_F_BLK_SIZE` (6), `VIRTIO_BLK_F_FLUSH` (9), `SEG_MAX` (2).
  `VIRTIO_BLK_F_MQ` (12) si offerte, pour les files multiples de 6.5 ;
  pas de `DISCARD` ni `WRITE_ZEROES` à cette étape (numéros de bits à
  vérifier dans la spécification).
- Une file par fil de service (une seule sans `VIRTIO_BLK_F_MQ`), 64
  entrées chacune. Requête : en-tête (type `IN` 0, `OUT` 1, `FLUSH`
  4, `GET_ID` 8 ; réservé ; secteur sur 64 bits en unités de 512 octets),
  segments de données, octet d'état (`OK` 0, `IOERR` 1, `UNSUPP` 2).
- Taille du disque : `capacity` (secteurs de 512 octets) dans la
  configuration du périphérique.
- Sans `VIRTIO_BLK_F_FLUSH`, le pilote annonce `flush: unsupported` et
  traite `flush` comme un succès immédiat, en supposant un périphérique à
  écriture immédiate (sémantique exacte à vérifier dans la
  spécification) ; `xtask` lance toujours QEMU avec un cache qui offre
  `FLUSH`.

### 9.2 Protocole `silex-proto-block` (version 1.0)

Une session = une fenêtre de données dans la part DMA du pilote, partagée
au client sans le droit `DMA`.

| Méthode | Requête | Réponse |
|---|---|---|
| `hello` | version | version |
| `open` | taille de fenêtre voulue (≤ 2 Mio, multiple de 4 Kio) | session, `Memory` de la fenêtre (`READ`, `WRITE`, `MAP`), taille de bloc logique, nombre de blocs, lecture seule ? |
| `read` | session, jusqu'à 8 segments `{lba, blocs, décalage dans la fenêtre}` | nombre de blocs lus |
| `write` | idem | nombre de blocs écrits |
| `flush` | session | — |
| `info` | — | identifiant du disque (`GET_ID`, 20 octets), taille, lecture seule |

- Appels synchrones **par fil** : chaque fil de service du pilote possède
  sa propre file virtio (6.5) ; il soumet, attend l'interruption de sa
  file (attente vers le bas, 7.4), répond. Profondeur de file = nombre de
  fils de service (une requête en vol par fil), chaque appel portant
  jusqu'à 8 segments ; plusieurs fils du client (`blocksvc`) appellent la
  même session en parallèle, sur des zones disjointes de sa fenêtre
  (règle du client). Coût si c'est faux : débit limité au-delà de
  `n` requêtes en vol ; un anneau de soumission resterait un changement
  de mineure.
- Contrôles du pilote avant toute soumission : segments dans la fenêtre,
  `lba + blocs ≤ taille`, pas d'écriture sur un disque en lecture seule.
- Taille de bloc du protocole : 512 octets (celle de virtio) ; les couches
  supérieures regroupent.

### 9.3 Preuve de l'étape

Scénario `blk` : `xtask` fabrique un disque brut de 64 Mio dont les
secteurs contiennent un motif connu (secteur `n` rempli de l'octet
`n mod 251`), le client de test lit 1 000 secteurs au hasard (générateur
déterministe), écrit puis relit 100 secteurs, appelle `flush` ; `xtask`
relit l'image sur l'hôte après l'arrêt et vérifie les écritures.

## 10. `virtio-gpu`

### 10.1 Choix du périphérique QEMU : `virtio-vga`

`xtask` lance QEMU avec `-vga none -device virtio-vga` au lieu de
l'affichage par défaut. Raison : `virtio-vga` est un `virtio-gpu` qui
expose aussi un tampon linéaire que le pilote vidéo d'OVMF sait
présenter comme GOP (`QemuVideoDxe` le reconnaît — à vérifier dans la
version d'OVMF épinglée) ; le menu de démarrage, le chargeur et `init`
gardent donc leur tampon GOP, et le pilote `virtio-gpu` prend la main en
programmant son propre scanout, comme Linux le fait. Avec
`virtio-gpu-pci` seul, le GOP dépendrait de `VirtioGpuDxe`, dont nous ne
savons pas s'il offre un tampon linéaire (à vérifier). Coût si c'est
faux : l'adresse du tampon GOP mesurée à l'étape 1 change (la règle de
la conception d'ensemble, elle, ne dépend pas de l'adresse) ; repli sur
`virtio-gpu-pci` et un écran noir jusqu'au premier scanout.

### 10.2 Périphérique

- Aucune fonctionnalité propre acceptée (`VIRGL`, `EDID`, `RESOURCE_BLOB`
  refusées) : 2D seulement.
- File de contrôle (0) et file du curseur (1), 64 entrées chacune ; deux
  vecteurs MSI-X (un par file).
- Commandes utilisées (en-tête commun : type, drapeaux, `fence_id`,
  `ctx_id`, puis un octet d'anneau et du rembourrage en virtio 1.2 — à
  vérifier) : `GET_DISPLAY_INFO`, `RESOURCE_CREATE_2D`,
  `RESOURCE_ATTACH_BACKING`, `SET_SCANOUT`, `TRANSFER_TO_HOST_2D`,
  `RESOURCE_FLUSH`, `RESOURCE_UNREF`, `RESOURCE_DETACH_BACKING` ;
  `UPDATE_CURSOR` et `MOVE_CURSOR` sur la file du curseur. Réponses
  attendues : `OK_NODATA`, `OK_DISPLAY_INFO` ; toute autre fait échouer
  l'appel du client avec `Device`.
- Format : `B8G8R8X8_UNORM` (en mémoire : octets B, G, R, X — un `u32`
  petit-boutiste `0xXXRRGGBB`, même disposition que le GOP de QEMU ; valeur
  numérique de l'énumération à vérifier dans la spécification).
- Mode : celui que `GET_DISPLAY_INFO` marque actif sur le scanout 0, sinon
  1280 × 800. Fixé au démarrage du pilote ; un changement annoncé par
  l'hôte (redimensionnement de la fenêtre QEMU) est ignoré à cette étape.
  Résolution maximale prise en charge : 1920 × 1200 (taille de la part DMA).

### 10.3 Protocole `silex-proto-display` (version 1.0)

Un seul propriétaire de l'écran à la fois (la dernière session gagne,
6.3) : la console à l'étape 3, le compositeur à l'étape 6.

| Méthode | Requête | Réponse |
|---|---|---|
| `hello` | version | version |
| `acquire` | — | session, mode (largeur, hauteur), format |
| `create_buffer` | session | `Memory` du tampon (`READ`, `WRITE`, `MAP`, sans `DMA`), pas (octets par ligne) |
| `present` | session, jusqu'à 16 rectangles | — (le tampon est relisible dès la réponse) |
| `cursor_image` | session, `Memory` 64 × 64 ARGB prémultiplié, point chaud | — |
| `cursor_move` | session, x, y, visible | — |

- `create_buffer` : le pilote alloue dans sa part DMA un tampon de la
  taille du mode, crée la ressource 2D, attache le stockage (une seule
  entrée, le tampon étant contigu), le pose en scanout. Un seul tampon par
  session : l'hôte garde sa propre copie de la ressource, donc après la
  réponse à `present` (transfert et flush terminés) le client peut
  redessiner sans déchirement visible. Pas de double tampon côté pilote.
- `present` : pour chaque rectangle (validé, rogné au mode),
  `TRANSFER_TO_HOST_2D` puis `RESOURCE_FLUSH` ; au-delà de 16 rectangles,
  le client les fusionne (la bibliothèque cliente le fait).
- Curseur matériel : la ressource 64 × 64 du curseur est dans la part DMA
  du pilote ; `cursor_image` y copie l'image du client (taille du curseur
  à vérifier dans la spécification). Bouger le pointeur ne coûte qu'un
  `MOVE_CURSOR`, jamais une recomposition.

### 10.4 Mémoire

Part DMA du pilote : 10 Mio = tampon 1920 × 1200 × 4 (8,8 Mio) + files +
curseur. À 1280 × 800 le tampon occupe 4 Mio.

### 10.5 Relance

À la relance, la session est perdue : le client reçoit `Restarted`, refait
`acquire`, `create_buffer`, redessine tout et `present` plein écran.
L'image se fige le temps de la relance (moins de 100 ms visés) ; aucune
autre trace.

### 10.6 Preuve

Scénario `gpu` : un client de test acquiert l'écran, dessine une mire
(bandes de couleurs de la charte, carré au centre), `present`, écrit
`gpu-test: presented` ; `xtask` prend une capture (`screendump`, section
17) et vérifie des sondes de pixels et la somme de contrôle de l'image.

### 10.7 Premier pixel

`init` reçoit le tampon GOP (étape 1) et le peint, en mode combinant
l'écriture (`WC`, ajout N1), de la couleur de fond de la charte
(`docs/design/desktop/charte.md`) dès son démarrage :
l'écran ne passe jamais par le noir ou le gris du micrologiciel entre le
menu et le bureau. Le pilote `virtio-gpu`, à son `acquire`, remplit le
tampon de la même couleur avant de le poser en scanout. Ce que montre
QEMU entre la remise à zéro du périphérique et le premier scanout est à
vérifier (la sortie VGA de `virtio-vga` peut rester visible).

## 11. `virtio-input`

### 11.1 Périphérique

- QEMU : `virtio-keyboard-pci` et `virtio-tablet-pci` ; un processus
  pilote par fonction.
- Configuration lue par `select` / `subsel` : nom (`0x01`), identifiants
  (`0x03`), types d'événements (`0x11`), axes absolus (`0x12` : min, max,
  `fuzz`, `flat`, résolution). Le pilote classe le périphérique :
  `keyboard` s'il annonce `EV_KEY` avec des codes de touches, `tablet`
  s'il annonce `EV_ABS` avec `ABS_X` et `ABS_Y`, ignoré sinon.
- File des événements (0) : 64 tampons de 8 octets
  (`type` u16, `code` u16, `value` u32 — codes d'événements de Linux que
  la spécification virtio reprend ; seules les valeurs numériques sont
  écrites dans nos constantes, l'en-tête `input-event-codes.h`, sous GPL,
  n'est ni copié ni inclus) déposés à l'avance, rendus par le périphérique
  puis redéposés. File d'état (1) : non utilisée (pas de diodes).

### 11.2 Protocole `silex-proto-input` (version 1.0)

| Méthode | Requête | Réponse |
|---|---|---|
| `hello` | version | version |
| `info` | — | genre (`keyboard`, `tablet`), nom, bornes des axes absolus |
| `open` | `Notification` du client (droit de signaler) | session, `Memory` de l'anneau (`READ`, `WRITE`, `MAP`) |

L'anneau (`silex-ring`, 256 entrées de 16 octets) porte
`{ time_ns: u64, type: u16, code: u16, value: i32 }`, horodaté par le
pilote au réveil par l'interruption (`clock_now`). Le pilote regroupe les
événements jusqu'à `EV_SYN`/`SYN_REPORT` avant de signaler la
notification : le client voit des trames complètes. Anneau plein : les
événements suivants sont perdus et un drapeau `overflow` est levé dans
l'en-tête ; le client relâche alors toutes les touches et tous les
boutons qu'il croyait enfoncés. Les valeurs absolues sont transmises
brutes ; la mise à l'échelle de l'écran appartient au client (bornes de
`info` ; sous QEMU, `0..32767` — à vérifier).

### 11.3 Preuve

Scénario `input` : `xtask` injecte par QMP `input-send-event` la frappe de
`s`, `i`, `l`, `e`, `x`, puis un déplacement absolu au centre et un clic
gauche ; le client de test écrit sur la série
`input-test: key 31 down`, …, `input-test: abs 16383 16383`,
`input-test: button 272 down`. Il fait aussi suivre le curseur matériel :
une capture montre le curseur au centre (sonde de pixels).

## 12. Gestionnaire de périphériques : récapitulatif de son état

Le fil de contrôle de `devmgr` (6.5) est une boucle d'événements : messages
des sessions PCI et écritures du registre, notifications de fin des
pilotes, échéances (ajout N4) ; les fils de lecture ne servent que `list`
et `open` sur l'instantané publié. Son état est une machine à états par fonction :
`Found → Matched → Starting → Ready | Failed`, `Ready → Restarting →
Starting`. La logique est pure (`silex-devmgr`), testée sur l'hôte avec un
double du noyau (création de processus, fin, échéances). `devmgr` est lui-
même surveillé par `init` ; s'il meurt, `init` tue ses pilotes (il a créé
`devmgr` avec ses quotas, les pilotes en sont des sous-quotas — ajout N8,
`process_kill` des descendants : voir le risque R4) et le relance ;
les clients des pilotes voient `Restarted`.

## 13. Ce que cette étape demande au noyau

Numérotation commune aux étapes 2 à 4 (le README des spécifications
regroupe la liste et le jalon de l'étape 1 qui la livre : tous ces
ajouts sont faits dans les jalons 1.4 à 1.8, avant que l'étape 2 ne
commence ; cette étape s'en sert).

| N° | Ajout | Pourquoi ici | Forme la plus petite |
|---|---|---|---|
| N1 | Mode de cache de la mémoire des périphériques | registres MMIO non cachés (`UC`), tampons d'affichage en combinaison d'écriture (`WC`) | `memory_derive` sur la racine des périphériques prend un mode (`UC` par défaut, `WC` permis) gardé dans l'objet ; `memory_map` l'applique. Le noyau programme le PAT au démarrage. La mémoire vive est toujours `WB`. Deux dérivations d'une même plage avec des modes différents sont une erreur de `devmgr` (seul détenteur de la racine), pas une frontière de sécurité. |
| N2 | Mémoire DMA à adresses physiques connues | anneaux virtio, tampons du disque et de l'écran | le noyau réserve au démarrage une **arène DMA** contiguë de 16 Mio (alignée sur 2 Mio, en mémoire vive) et la donne à `init` comme `Memory` portant un nouveau droit `DMA`. `memory_derive` en extrait des sous-plages (contiguës par construction) ; le droit ne se transmet que s'il n'est pas retiré. Nouvel appel `memory_physical(mem) → adresse physique de base`, qui exige `DMA`. Aucun autre objet ne révèle d'adresse physique. |
| N3 | Message MSI d'une interruption | `devmgr` programme la table MSI-X | `interrupt_msi_message(irq) → (adresse, donnée)` sur un `Interrupt` détenu avec `MANAGE` ; l'interruption est dirigée vers un processeur choisi à la création (cœur 0 jusqu'au jalon 1.8). |
| N4 | Échéances | délais des périphériques, relances, `list` du registre, répétition des touches (étape 6) | `receive`, `reply_receive` et `wait` prennent une échéance absolue optionnelle en nanosecondes de `clock_now` (monotone) et rendent `TimedOut`. Résolution : celle du battement de 10 ms du jalon 1.3 — suffisante jusqu'à l'étape 6 incluse (voir l'étape 6, section 13). |
| N5 | Heure réelle | horodatage des fichiers (étape 3), horloge du bureau (étape 6) | le chargeur lit `GetTime` des services d'exécution UEFI avant de sortir des services de démarrage et transmet l'heure UTC et le TSC du même instant dans `BootInfo` ; `clock_now` prend un argument `Monotonic` ou `Utc`. Pas de pilote RTC, pas de NTP avant l'étape 7. |
| N6 | Appel reçu puis orphelin | relance d'un pilote | si le processus qui a reçu un appel meurt avant d'y répondre, l'appelant est réveillé avec `PeerClosed`. |
| N7 | Inspection d'une poignée | vérifier les poignées reçues dans un message | `handle_info(h) → (type d'objet, droits, taille en octets pour une Memory)`. |
| N8 | Préparer un processus enfant | `devmgr` lance les pilotes ; étape 3 : chargeur en espace utilisateur | `process_grant(proc, h, droits) → indice` installe une poignée dans la table d'un processus **pas encore démarré** (droit `MANAGE` sur lui) ; `memory_map` accepte un processus cible pas encore démarré. `process_kill` d'un processus tue aussi les processus qu'il a créés et qui vivent encore (descendants), pour que la mort d'un superviseur ne laisse pas d'orphelins. |
| N9 | Projections qui gardent leurs pages | un serveur projette la mémoire d'un client | `object_destroy` et la fermeture de la dernière poignée d'une `Memory` invalident les poignées mais pas les projections existantes ; les pages sont rendues au dernier retrait. Révoquer une projection = tuer le processus qui la détient. |
| N10 | Tables ACPI pour l'espace utilisateur | MCFG | `init` reçoit une `Memory` en lecture seule couvrant les pages de la RSDP, de la XSDT et des tables qu'elle désigne (le noyau les parcourt déjà au jalon 1.3). La racine mémoire des périphériques exclut les pages de l'APIC local (et de tout ce que le noyau garde), et le noyau refuse de les projeter. |
| N12 | Étiquettes sur 64 bits | étiquettes sans état du service de fichiers (étape 3) | l'étiquette d'une poignée `SEND` est un `u64`. |

N11 et N13 à N19 (statistiques, budgets de processeur, affinité,
révocation par étiquette, priorités, stockage local aux fils, attente par
adresse, réception multi-fil) sont demandés par l'étape 3, pour les
autorisations, les quotas des applications et les services multi-fils
(les étapes 5 à 7 n'ajoutent rien) ; ils sont décrits dans l'étape 3,
section 15, et regroupés dans le README des spécifications.

## 14. Décisions

| Décision | Raison | Coût si c'est faux |
|---|---|---|
| `devmgr` = bus PCI + gestionnaire, un seul processus | même autorité ; un protocole de moins | le couper plus tard, protocoles des pilotes inchangés |
| MSI-X programmé par `devmgr`, jamais par le pilote | retirer au pilote la levée de vecteurs arbitraires | un aller-retour de plus au démarrage d'un pilote |
| Arène DMA réservée au démarrage (16 Mio) plutôt qu'allocation contiguë à la demande | pas d'allocation contiguë dans le noyau ; une seule frontière (droit `DMA`) | 16 Mio pris même si inutilisés ; un écran plus grand que 1920 × 1200 demande d'agrandir l'arène |
| Les adresses physiques ne sortent jamais d'un pilote | le client n'en a aucun usage, et elles aident une attaque | une copie là où un client voudrait partager sa propre mémoire |
| Appels synchrones vers les pilotes, une file virtio par fil de service (profondeur = nombre de fils, 8 segments) | performance par le parallélisme sans état partagé ; chaque fil reste simple et testable | débit borné par le nombre de fils ; anneau = mineure |
| « La dernière session gagne » pour les pilotes à un client | pas besoin de savoir quand un client meurt (aucun ajout au noyau) | deux clients légitimes se volent la session : le registre ne donne chaque classe qu'à un client par manifeste |
| Règle d'attente vers le bas | pas d'interblocage ; pas de réponses différées dans le noyau | anneaux + notifications pour tout ce qui monte |
| `virtio-vga` sous QEMU | le GOP reste disponible avant le pilote | adresse GOP différente ; repli possible |
| Mode fixe au démarrage | KISS | redimensionner la fenêtre QEMU n'a pas d'effet |
| `virtio-net` reporté à l'étape 7 | YAGNI | aucun |
| Chemin 2D complet de `virtio-gpu` et tablette gardés dans cette étape, bien que le bureau vienne après le compilateur (1) | la console en utilise l'essentiel ; un pilote ne se scinde pas entre deux étapes | quelques semaines de plus avant le compilateur |
| Macro déclarative pour les interfaces | aucune dépendance de compilation | déclarations plus longues |
| Lignes série des pilotes et de `devmgr` non localisées ; codes d'erreur des protocoles stables | ce sont des diagnostics lus par les scénarios ; la localisation (étape 3, section 14) s'applique à ce que voit l'utilisateur, qui associe toujours un message traduit à ces codes | aucun |
| `virtio-input` transmet des codes physiques ; la disposition du clavier est une donnée appliquée plus haut (étape 3, 14.4) | un seul pilote pour toutes les langues | aucun |

## 15. Sécurité

### 15.1 Ce que peut un composant compromis

| Composant | Peut | Ne peut pas |
|---|---|---|
| un pilote virtio | lire et écrire **toute la mémoire physique** en programmant son périphérique (DMA sans IOMMU, limite connue 4.6 de la conception d'ensemble) ; mentir à ses clients (données du disque, événements d'entrée) ; refuser de servir | à travers le noyau : projeter une autre mémoire que la sienne, lever une interruption par la table MSI-X (il ne l'a pas), lire l'ECAM, toucher une autre fonction PCI, créer des interruptions, obtenir une autre poignée que celles reçues |
| `devmgr` | tout le matériel : c'est la base de confiance des périphériques | les services et applications (il ne détient aucune de leurs capacités) |
| un client d'un pilote | envoyer des requêtes valides au pilote de sa classe ; voler la session d'un autre client de la même classe | ouvrir une classe absente de son étiquette ; désigner une plage hors de sa fenêtre ou du disque ; connaître une adresse physique |
| un périphérique (QEMU) | tout, comme tout matériel sans IOMMU | — |

**Limite assumée et affichée** : tant que l'IOMMU n'est pas gérée, un
pilote DMA compromis compromet tout le système. Les pilotes sont donc de
confiance pour ce point précis, et la surface est réduite : pilotes
petits (cibles en 16), sans `unsafe` hors de la couche des registres,
entrées des clients et réponses des périphériques validées avant usage.
L'IOMMU arrivera avec le matériel réel ; le droit `DMA` est l'endroit où
elle se branchera (une `Memory` portant `DMA` sera alors projetée dans le
domaine IOMMU du pilote, et `memory_physical` rendra une adresse de ce
domaine).

### 15.2 Périphériques et autorisations des applications

Exigence du propriétaire, conçue dans les étapes 3 et 6 : une application
n'accède au micro, à la caméra, au réseau, aux fichiers ou aux entrées
qu'avec l'autorisation explicite de l'utilisateur, accordée par le
**courtier des autorisations** (étape 6, section 9 ; forme texte à
l'étape 3). Ce que l'étape 2 en fixe :

- **Aucune application ne reçoit jamais une poignée du registre ni d'un
  pilote.** Les étiquettes du registre (6.4) ne sont fabriquées que pour
  des services système nommés dans le manifeste d'`init` : console et
  compositeur (`display`, `input`), `blocksvc` (`block`). Une application
  accède à l'écran et aux entrées par le compositeur, aux fichiers par le
  service de fichiers, jamais au matériel.
- **Classes réservées** : `audio-in`, `camera` (et `net` à l'étape 7) sont
  déjà des classes du registre, sans pilote. Quand leurs pilotes
  arriveront, seul le service système correspondant (service audio,
  service caméra) pourra les ouvrir ; il servira aux applications des
  flux obtenus par une autorisation du courtier, et lui signalera chaque
  flux ouvert ou fermé pour l'indicateur d'usage (étape 6, 9.6).
- **Capture d'écran, injection d'entrées** : impossibles par
  construction pour une application — le tampon de l'écran n'est partagé
  qu'avec son propriétaire (`display`), et aucun protocole n'injecte
  d'événements. La capture d'écran sera une autorisation servie par le
  compositeur (étape 6).

### 15.3 Validation des entrées

Tout ce qui vient d'un périphérique (anneau utilisé, configuration,
réponses de `virtio-gpu`, événements d'entrée) et tout ce qui vient d'un
client est validé avant usage, par du code de logique testé sur l'hôte.
Une incohérence d'un périphérique fait sortir le pilote en échec (relance)
plutôt que de continuer dans un état douteux.

## 16. Cibles mesurables

Sous QEMU + KVM, machine de développement ; mesurées et consignées dans le
CHANGELOG à chaque jalon (version locale), un écart y est expliqué.

| Mesure | Cible |
|---|---|
| Énumération PCI (`devmgr` démarré → toutes les fonctions listées) | < 5 ms |
| Démarrage d'un pilote (lancé → prêt) | < 10 ms |
| Premier scanout du pilote `virtio-gpu` depuis l'entrée du noyau | < 200 ms |
| Lecture d'un bloc de 4 Kio, client → pilote → client | < 100 µs |
| Débit en lecture séquentielle (segments de 128 Kio) | > 200 Mo/s |
| Événement d'entrée : interruption → notification du client | < 50 µs |
| `present` plein écran 1280 × 800 | < 4 ms |
| Taille d'un pilote (lignes de Rust hors tests) | `virtio-blk` < 800, `virtio-input` < 600, `virtio-gpu` < 1 200 ; `silex-virtio` < 1 500 ; `silex-pci` < 1 200 |
| Mémoire : `devmgr` + 4 pilotes, hors parts DMA | < 4 Mio |
| Relance d'un pilote (fin → prêt) | < 100 ms |

## 17. Banc d'essai graphique

- `xtask` lance QEMU avec un moniteur QMP sur une socket Unix
  (`-qmp unix:<chemin>,server=on,wait=off`) et parle QMP lui-même (JSON
  minimal écrit à la main : `xtask` n'a pas de dépendance tierce).
- **Capture** : `screendump` au format PPM (format par défaut) dans
  `target/`. Un scénario déclare des **sondes** (« le pixel (x, y) vaut
  la couleur C », « le rectangle R est uni de couleur C ») et, pour les
  images entièrement déterministes, une **somme de contrôle** FNV-1a
  64 bits des pixels (pas de l'en-tête). En cas d'échec, la capture est
  gardée dans `target/` et son chemin affiché. Les images de référence ne
  sont pas versionnées (trop lourdes) : la somme de contrôle l'est, et
  `cargo xtask test --bless <scénario>` la régénère après un changement
  voulu (et l'affiche pour la revue).
- **Injection** : `input-send-event` (touches par `qcode`, boutons, axes
  absolus) ; un scénario décrit une suite d'injections et d'attentes
  (ligne série attendue, ou délai).
- **Synchronisation** : un scénario ne capture qu'après une ligne série
  qui dit que l'image est prête (`gpu-test: presented`), jamais après un
  simple délai.
- QEMU exécute les captures de la même façon avec et sans KVM (à
  vérifier) ; les scénarios graphiques font partie de la porte de qualité
  locale (`cargo xtask check`) et passent aussi en émulation (TCG), pour
  les machines sans KVM. Aucune intégration continue distante n'est
  exigée avant l'étape 6 (rien n'est poussé avant que le bureau
  fonctionne).

## 18. Jalons

La numérotation suit l'étape 1 (le jalon 1.8 donne 0.8.0) : le jalon 2.N
donne la version 0.(8+N).0.

| Jalon | Version | Contenu | Preuve (scénario QEMU automatique) |
|---|---|---|---|
| 2.1 | 0.9.0 | Emploi de N1, N7, N10, N12 (livrés aux jalons 1.4 et 1.7) ; `silex-acpi` lit la MCFG ; `silex-pci` ; `devmgr` (énumération seule) lancé par `init` | scénario `pci` : la série liste exactement les fonctions attendues (`pci: 00:00.0 8086:29c0 host-bridge`, …, les trois fonctions virtio), dans l'ordre ; scénario `pci-no-mcfg` (fonctionnalité de test qui masque la MCFG) : `pci: no MCFG` et `devmgr` sort proprement |
| 2.2 | 0.10.0 | Banc graphique (`xtask` : QMP, `screendump`, sondes, somme, `--bless`, injection) ; `init` peint le tampon GOP en `WC` | scénario `splash` : capture uniforme de la couleur de fond de la charte (sonde sur 5 points + somme) ; temps du premier pixel publié |
| 2.3 | 0.11.0 | Emploi de N2, N3, N4, N8 (jalons 1.4 à 1.6) ; `silex-virtio`, `silex-ring`, `lib/ipc`, protocoles `pci`, `registry`, `block` ; MSI-X ; manifeste des pilotes ; `virtio-blk` | scénario `blk` (9.3) : lignes `blk-test: 1000 reads ok`, `blk-test: 100 writes ok`, `blk-test: flush ok`, puis vérification de l'image sur l'hôte ; scénario `blk-parallel` (6.5) : 8 lecteurs sous `-smp 8`, sommes de contrôle justes, débit publié |
| 2.4 | 0.12.0 | Emploi de N6, N9 (jalons 1.6 et 1.4) ; relance des pilotes, « la dernière session gagne », reprise côté client, versionnage (`hello`) | scénario `blk-restart` (fonctionnalité de test : le pilote se termine en faute à la 500e requête) : `devmgr: virtio-blk restarted (1)`, le client finit ses 1 000 lectures sans erreur visible ; scénario `proto-version` : un client de majeure 2 reçoit `Incompatible` ; scénario `blk-give-up` : quatre fautes en 10 s → `devmgr: virtio-blk failed, giving up` |
| 2.5 | 0.13.0 | `virtio-gpu`, protocole `display`, curseur matériel ; `virtio-vga` dans `xtask` | scénario `gpu` (10.6) : sondes + somme de la mire ; scénario `gpu-restart` : le pilote fautif est relancé, la mire revient (même somme) |
| 2.6 | 0.14.0 | Emploi de N5 (jalon 1.5) ; `virtio-input`, protocole `input` ; démonstration de fin d'étape ; mesures de la section 16 | scénario `input` (11.3) ; scénario `stage2` : mire, puis les touches injectées s'affichent en carrés colorés (un par touche, sondes) et le curseur suit le pointeur injecté ; la série publie les mesures (`measure: <nom> <valeur>`) |

À la fin de l'étape on voit, conformément à la feuille de route : une
image à l'écran, le clavier et la tablette lus, le disque lu et écrit.

## 19. Laissé aux plans

- Disposition binaire exacte des messages, de l'arène, des tables des
  manifestes ; numéros des méthodes.
- Découpage exact des crates (indicatif : `lib/pci`, `lib/virtio`,
  `lib/ring`, `lib/ipc`, `lib/proto/{pci,registry,block,display,input}`,
  `lib/devmgr`, `user/devmgr`, `user/drivers/{virtio-blk,virtio-gpu,virtio-input}`).
- Valeurs des quotas, tailles des files, échéances (ordres de grandeur
  donnés ici).
- Les noms exacts des lignes série, en respectant les formes données.

## 20. Risques

| N° | Risque | Parade |
|---|---|---|
| R1 | Le GOP de `virtio-vga` sous OVMF ne se comporte pas comme prévu | vérifié au premier jour du jalon 2.2 ; repli `virtio-gpu-pci` (écran noir jusqu'au scanout) |
| R2 | Une sortie vers QEMU par accès ECAM rend l'énumération lente | parcours récursif (5.2) ; mesure consignée |
| R3 | L'arène de 16 Mio pèse sur la cible de 64 Mio | comptée dans le budget de l'étape 6 (12 Mio utilisés au repos à 1280 × 800) ; taille réglable à la construction |
| R4 | Tuer `devmgr` sans tuer ses pilotes laisse des périphériques actifs | N8 (descendants tués) ; à défaut, `init` coupe le bus-mastering via un `devmgr` relancé qui remet à zéro toutes les fonctions avant tout |
| R5 | Les captures d'écran diffèrent entre KVM et TCG | les images testées sont des aplats et des mires sans dépendance au temps ; sondes plutôt que sommes quand un doute subsiste |
| R6 | Les numéros exacts de la spécification virtio (bits, formats, en-têtes) | chaque constante vient d'une seule crate, testée contre la spécification lue au jalon 2.3 ; les points « à vérifier » sont levés avant le code |

## 21. Points à vérifier dans les spécifications

- `VIRTIO_BLK_F_MQ`, `num_queues`, et la propriété `num-queues` de `virtio-blk-pci` dans QEMU.

- Adresse de l'ECAM de `q35` : vérifiée en 0.4.12 (`0xE000_0000`, bus 0 à 255 ; segment non relevé ; d'après la MCFG fournie par QEMU et la carte UEFI d'OVMF).
- Propriété `disable-legacy=on` pour chaque périphérique virtio utilisé, et identifiants exposés.
- Disposition des BAR de virtio-pci sous QEMU (table MSI-X dans un BAR à part).
- Prise en charge de `virtio-vga` par `QemuVideoDxe` (GOP linéaire) ; ce qu'affiche QEMU entre la remise à zéro et le premier scanout ; existence d'un tampon linéaire avec `VirtioGpuDxe`.
- `VIRTIO_F_ACCESS_PLATFORM` non exigé par QEMU par défaut.
- Numéros de bits des fonctionnalités `virtio-blk` ; sémantique sans `VIRTIO_BLK_F_FLUSH`.
- En-tête de commande `virtio-gpu` (champ d'anneau de virtio 1.2), valeur de `B8G8R8X8_UNORM`, taille du curseur (64 × 64 supposée), mode par défaut de QEMU (1280 × 800 supposé).
- Bornes des axes de `virtio-tablet` sous QEMU (`0..32767` supposées) et acheminement de `input-send-event` vers `virtio-input`.
- Présence de MSI-X sur tous les périphériques virtio modernes de QEMU.
- Constantes écrites ici sans réserve et non vérifiables dans le dépôt, à
  relire contre les spécifications au jalon 2.3 (risque R6) : identifiants
  PCI `1af4:1042/1050/1052` et types virtio 2, 16, 18 ; types des
  capacités virtio 1 à 5 ; bits d'état (1, 2, 4, 8, 64) ; bits
  `VIRTIO_F_VERSION_1` (32), `ACCESS_PLATFORM` (33), anneaux « packed »
  (34), `RING_EVENT_IDX` (29), `VIRTIO_BLK_F_MQ` (12) ; types de requête
  et codes d'état de `virtio-blk` ; sélecteurs de configuration de
  `virtio-input` (`0x01`, `0x03`, `0x11`, `0x12`) ; codes `KEY_S` = 31 et
  `BTN_LEFT` = 272 attendus par le scénario `input` ; constantes PCI
  (registre de commande bits 1, 2, 10 ; bit 15 du contrôle MSI-X ;
  identifiants de capacité `0x05`, `0x09`, `0x11` ; pointeur `0x34`).
- `virtio-gpu` : l'hôte garde sa propre copie de la ressource, de sorte
  qu'un client peut redessiner après `present` sans déchirement (10.3) ;
  prise de main par `SET_SCANOUT` alors que le GOP de `virtio-vga` est
  actif.
- QMP : syntaxe `-qmp unix:<chemin>,server=on,wait=off`, format PPM par
  défaut de `screendump`, `input-send-event` par `qcode` ; UEFI :
  `GetTime` appelable avant `ExitBootServices` (N5).
