# Jalon 1.4 — objets du noyau, capacités, quotas

**Objectif :** le noyau sait créer, nommer, partager, réduire et détruire
ses objets ; toute autorité passe par une poignée ; toute création est
débitée d'un quota de pages. Aucun code utilisateur ne tourne encore :
les appels système de ce jalon sont des fonctions du noyau, appelées par
un autotest au nom d'un processus sans fil, et que le jalon 1.5 branchera
sur l'instruction `syscall` sans les changer.

**Conception :** [conception d'ensemble](../design/2026-12-07-silex-os-design.md)
(4.2, 4.4, 4.6, 6.2 jalon 1.4, 6.3 « Mémoire du noyau », 7) ;
[README des spécifications](../design/README.md), section 7 (N1, N2, N3,
N7, N9, N11, N12) ; étape 2 (dépôt Silex, `docs/design/2026-12-07-silex-etape-2-pilotes.md`),
sections 5.3 et 13 ; étape 3 (dépôt Silex, `docs/design/2026-12-07-silex-etape-3-fichiers-terminal.md`),
sections 9.1, 13.6 et 15. Table des appels système, des droits et des
erreurs, communes aux jalons 1.4 à 1.8 : [conception d'ensemble](../design/2026-12-07-silex-os-design.md), 4.2 et 4.4.

**Version livrée :** 0.4.0. Chaque tâche est un commit qui prend la
version de correctif suivante à partir de la version courante (0.3.8
pour la tâche 1, le jalon commençant après 0.3.7) ; la tâche 8 livre
0.4.0. Versions locales, rien n'est poussé.

**Taille :** le noyau grandit d'au plus 1 100 lignes (même compte que les
1 550 actuelles : Rust hors commentaires, lignes vides et tests). La
logique va dans les crates de `lib/`.

## Ce que les jalons suivants attendent de ce jalon

- **Le type `Kernel`** derrière un seul verrou (`KERNEL: SpinLock<Kernel>`)
  : objets, comptes, tables de poignées. Le jalon 1.8 en fait le verrou
  global sans le déplacer.
- **Les fonctions d'appel système** `sys_*(&mut Kernel, caller, args) ->
  Result<Out, Error>` : le jalon 1.5 n'écrit que l'aiguillage depuis
  `syscall` et la validation des pointeurs.
- **Les espaces d'adressage** des processus (racine, projections) : le
  jalon 1.5 les active (`CR3`) et y ajoute les fils.
- **La liste des poignées de chaque objet** : `endpoint_revoke` (1.6)
  la parcourt.
- **Les numéros d'appel, d'erreur, de droits et de types** de `basalte-abi`
  : figés ici pour toute l'étape 1 (voir la conception d'ensemble).

## Contraintes générales

Celles des jalons précédents : Rust stable épinglé, noyau sans
dépendance tierce, `#![forbid(unsafe_code)]` dans les crates de logique,
`// SAFETY:` sur chaque bloc `unsafe`, tests écrits avant le code, Miri
sur chaque crate de logique, `cargo xtask check` vert avant chaque
commit, manuel et README mis à jour dans le commit qui change ce qu'ils
décrivent. Le noyau ne panique jamais sur une valeur venue d'un
processus : toute erreur est une valeur de `basalte_abi::Error`.

## Décisions

### Crates de logique créées

| Crate | Dossier | Contenu | Raison |
|---|---|---|---|
| `basalte-abi` | `lib/abi` | numéros d'appel, `Error` (`#[repr(u64)]`), `Rights`, `ObjectType`, encodage des poignées, mot `info` des messages, disposition du tampon de messages, indices des capacités de départ d'`init`, codes de sortie réservés | partagée noyau ↔ espace utilisateur (4.8 de la conception) ; un seul endroit pour les nombres figés |
| `basalte-quota` | `lib/quota` | arbre des comptes de pages | invariant de quota testable seul |
| `basalte-slab` | `lib/slab` | allocateur d'objets par compte, sur un trait `PageSource` | objets payés par leur créateur, rendus à la mort du dernier objet d'une page |
| `basalte-cap` | `lib/cap` | table de poignées, droits, règles de duplication et d'étiquette, liste des poignées d'un objet | cœur de la sécurité, testé sans matériel |
| `basalte-memobj` | `lib/memobj` | genres de `Memory`, règles de dérivation, modes de cache, liste de pages en arbre, compte des projections, racine des périphériques et ses exclusions | règles N1, N2, N9 testées sur l'hôte |

Aucune ne contient de concurrence : le noyau est sur un seul cœur et ses
objets sont tous sous `KERNEL` (pas de modèle d'entrelacements à ce
jalon).

### Comptes et quotas (`basalte-quota`)

- **Unité : la page de 4 Kio**, partout. Un compte a une limite `limit`,
  des pages débitées `used` (pages réellement prises **et** pages
  promises à une `Memory` pas encore touchée, voir plus bas) et des
  pages réservées à ses comptes enfants `reserved`. **Invariant :
  `used + reserved ≤ limit`** pour chaque compte, vérifié après chaque
  opération par un contrôle d'intégrité dans les tests.
- `create_child(parent, limit)` déplace `limit` de la part libre du
  parent vers `reserved` ; `charge(n)` / `refund(n)` ; un compte meurt
  quand son processus est mort **et** `used == 0` : sa limite revient
  alors au parent (`reserved -= limit`). Un objet qui survit à son
  créateur (une `Endpoint` détenue par d'autres) garde son compte en vie :
  coût borné par le quota de l'enfant mort.
- **Compte racine** : toutes les trames libres après le démarrage, moins
  la réserve du noyau (une page par trame de 2 Mio de la projection
  physique qui pourra être découpée au jalon 1.5, 16 pages pour l'arbre
  commun des vues utilisateur de l'isolation des tables du noyau (1.5),
  et 18 pages par processeur annoncé par la MADT, servies au jalon 1.8 —
  pile, piles de secours, GDT et TSS, page d'entrée). **Invariant global :
  trames libres ≥ somme des pages promises non encore prises** : une
  faute de page sur une `Memory` paresseuse (1.5) ne peut donc jamais
  manquer de trame.
- Ce qui est débité, toujours au compte du processus qui crée (ou, pour
  `memory_create`, au compte désigné par `charge_to`) : les pages de
  slab de ses objets, les pages de sa table de poignées, les tables de
  pages de son espace d'adressage, les pages et nœuds de ses `Memory`.

### Objets en mémoire (`basalte-slab`)

- **Pas sur le tas du noyau.** Le tas de 16 Mio (1.2) ne sert plus qu'au
  démarrage : un processus au quota de 128 Mio pourrait sinon l'épuiser
  à lui seul en petits objets (déni de service contre tous). Chaque
  compte a ses propres pages de slab, prises dans l'allocateur de trames,
  débitées à ce compte et lues par la projection physique.
- Classes 64, 128, 256, 512, 1 024 et 2 048 octets ; une page vide est
  rendue aussitôt (et remboursée). Fragmentation : au plus une page
  partielle par classe et par compte, à la charge du compte.
- Tailles visées (vérifiées par `const` asserts dans le noyau) :
  `Process` ≤ 512, `Thread` ≤ 512 (zone XSAVE à part, 1.5), `Memory` ≤
  128, `Endpoint` ≤ 128, `Notification` ≤ 64, `Interrupt` ≤ 64.

### Poignées et table de capacités (`basalte-cap`)

- **Valeur d'une poignée : `u32`.** Bits 0 à 14 : indice de case
  (1 à 32 767 ; 0 n'est jamais valide) ; bits 15 à 31 : génération de la
  case (17 bits). La génération augmente à chaque vidage de la case ; une
  case dont la génération atteint son maximum n'est plus jamais réutilisée
  (fuite d'une case de 64 octets toutes les 131 072 réutilisations : une
  valeur périmée ne désigne jamais un autre objet).
- **Case : 64 octets** : pointeur vers l'objet (adresse dans la
  projection physique), étiquette `u64`, droits `u16`, type `u8`,
  génération, et deux liens (précédente, suivante) qui chaînent **toutes
  les poignées d'un même objet** ; reste réservé. Une table = un
  répertoire d'une page (512 pointeurs) + des pages de 64 cases prises à
  la demande ; 32 767 poignées au plus par processus (`TableFull`).
- **Liste des poignées d'un objet** (choix central du jalon). Chaque
  objet tient la tête de la liste de ses poignées et leur nombre. Elle
  sert à trois choses : le compte de références (un objet meurt quand sa
  liste est vide et qu'aucune référence interne ne le tient — projection,
  fil, liaison), `object_destroy` (vider chaque case de la liste) et
  `endpoint_revoke` (1.6 : vider les cases dont l'étiquette répond au
  masque). **Aucune poignée ne survit à son objet** : il n'y a pas de
  référence périmée à détecter, donc pas d'arène globale à générations,
  et une page d'objets peut être rendue dès qu'elle est vide.
  Raison : une seule structure pour la durée de vie, la destruction et la
  révocation ; coût : 16 octets de liens par case et une destruction en
  O(poignées de l'objet) au lieu de O(1).
- **Coût de la révocation, écrit :** `object_destroy` et la fermeture de
  la dernière poignée coûtent O(n) où n est le nombre de poignées de
  l'objet (chacune payée par le quota de son détenteur), environ 20 ns
  par poignée (à mesurer, consigné dans le CHANGELOG) ; le noyau n'étant
  pas préemptible, c'est aussi la latence ajoutée aux interruptions :
  10 000 poignées ≈ 0,2 ms. Accepté : la destruction est une action rare
  (relance, autorisation retirée). La mort d'un processus (1.5) passe par
  un démontage incrémental, elle, borné par pas.
- **Droits décroissants** : `handle_duplicate(h, rights, tag, flags)`
  exige `DUPLICATE` sur `h` ; les droits demandés doivent être inclus
  dans ceux de `h` (sinon `AccessDenied`, jamais une réduction
  silencieuse : l'appelant sait ce qu'il obtient). Les droits sans
  objet pour le type sont refusés (`InvalidArgument`).
- **Étiquette (N12)** : `flags & SET_TAG` n'est permis que si `h` désigne
  une `Endpoint` et porte `RECEIVE` ou `MANAGE` ; la poignée produite
  ne garde alors que des droits parmi `SEND`, `DUPLICATE`, `TRANSFER`
  (une poignée étiquetée n'est jamais une poignée de serveur). Sans
  `SET_TAG`, la copie garde l'étiquette de `h`. Un simple détenteur de
  `SEND` ne peut ni fabriquer ni changer une étiquette (`AccessDenied`).
- **Étiquette rendue par `handle_info` (N7)** : `handle_info(h, proof)`.
  Le noyau ne peut pas savoir en O(1) si l'appelant détient `RECEIVE`
  sur la même `Endpoint` quelque part dans sa table : l'appelant le
  prouve en passant `proof`, une poignée de cette `Endpoint` portant
  `RECEIVE` ou `MANAGE`. Sinon l'étiquette rendue vaut 0 et le bit
  « étiquette cachée » est levé. Écart à la lettre de N7, même effet.
- **Case 1 = le processus lui-même.** Le noyau pose dans chaque nouvelle
  table, à l'indice 1, une poignée vers le processus avec les seuls droits
  `READ` (son état) et `MAP` (projeter dans son propre espace, y créer des
  fils au jalon 1.5) — ni `MANAGE`, ni `DUPLICATE`, ni `TRANSFER` : elle
  ne se donne pas. Pas de pseudo-poignée magique : c'est une capacité
  comme les autres, et un processus qui la ferme renonce à se projeter
  quoi que ce soit.

### Objets créés à ce jalon

Les six objets de la conception existent dès ce jalon (structures et
règles) ; ce qui les fait vivre arrive ensuite (fils 1.5, messages 1.6).

- **`Process`** : compte, table de poignées, espace d'adressage (racine
  propre dont les entrées 256 à 511 sont copiées de celle du noyau, règle
  de 1.2), liste des projections, parent et enfants, bande de priorité,
  état `Created` (rien d'autre avant 1.5). `process_create(quota, bande,
  0, 0)` : la notification de fin (arguments 3 et 4) doit valoir 0 à ce
  jalon (`NotSupported`), elle arrive au jalon 1.5. Le quota minimal est
  de 4 pages (objet, racine, répertoire et première page de poignées),
  sinon `QuotaExceeded`. Au jalon 1.5, quand l'isolation des tables du
  noyau est active, la racine devient une paire de pages alignée sur
  8 Kio (vue du noyau, vue utilisateur) : minimum 5 pages dans ce mode ;
  la fonction qui alloue la racine prend déjà l'ordre en argument.
- **`Memory`**, cinq genres (`basalte-memobj`) :
  - `Anonymous` : mémoire vive, **trames prises à la première
    utilisation** mais **débitées à la création** (pages + nœuds de la
    liste) : pas de surréservation, et un `memory_create` de 256 Mio
    coûte O(1). Liste de pages en arbre à 3 niveaux de 512 entrées, nœuds
    pris à la demande ; au plus 2²⁴ pages (64 Gio) par objet. Trames mises
    à zéro à l'allocation (règle de 1.2).
  - `Arena` : l'arène DMA et ses dérivées (N2), contiguës, jamais
    débitées (données à `init` au démarrage).
  - `Device` : une fenêtre physique hors mémoire vive, sans trame
    possédée, avec un mode de cache (N1).
  - `ReadOnlyRam` : pages de mémoire vive données en lecture seule
    (tables ACPI, image de démarrage : jalons 1.5 et 1.7).
  - `Window` : sous-plage d'une `Anonymous` partageant ses trames
    (`memory_derive` sur la mémoire ordinaire), qui garde l'objet source
    en vie.
- **`Endpoint`** : files vides, compte des détenteurs de `RECEIVE`, liste
  des poignées. Les messages arrivent au jalon 1.6.
- **`Interrupt`**, deux genres : `Root` (la réserve des vecteurs 33 à
  249, voir plus bas ; donnée à `init`) et `Vector` (un vecteur, un cœur
  cible). Liaison et acquittement : jalon 1.6.
- **`Thread`** et **`Notification`** : types figés dans `basalte-abi`,
  créés aux jalons 1.5.

### Mémoire des périphériques et arène DMA

- **Racine des périphériques** : une `Memory` `Device` qui couvre
  `[0, 2^MAXPHYADDR)` (`CPUID 0x8000_0008`, `EAX[7:0]`), avec une liste
  d'exclusions tenue par le noyau : toutes les régions de mémoire vive de
  la carte (`Usable`, `Loader`, `Kernel`, `AcpiReclaimable`, `AcpiNvs`),
  les régions du micrologiciel (nouveau genre `Firmware`, voir
  ci-dessous), la page de l'APIC local et l'arène DMA. `memory_derive`
  sur la racine refuse (`AccessDenied`) toute sous-plage qui touche une
  exclusion. **`Reserved` n'est pas exclu** : c'est là que la carte UEFI
  range la MMIO, dont l'ECAM dont l'étape 2 a besoin. *Corrigé en
  0.4.12* : sous OVMF, l'ECAM est `EfiReservedMemoryType` ; ce type a son
  genre, `FirmwareReserved`, exclu sauf l'ECAM que désigne la MCFG
  (conception, 6.3).
- **`BootInfo` version 7** (tâche 1 ; la version 6 est celle de 0.3.2,
  `cpuid_tsc_hz`) : le chargeur distingue désormais
  `Firmware` (services d'exécution UEFI, code et données, mémoire
  inutilisable) de `Reserved` (MMIO et le reste). Raison : sans cela la
  racine des périphériques aurait donné accès au code du micrologiciel.
  Coût : un genre de plus dans la carte.
- **Modes de cache (N1)** : `memory_derive(…, cache)` sur une `Device`
  prend `UC` (0, défaut) ou `WC` (1) ; sur toute autre genre, seul 0 est
  permis (`InvalidArgument`) — la mémoire vive est toujours `WB`. Le
  mode est gardé dans l'objet et appliqué par `memory_map` : `UC` par
  `PCD|PWT` (entrée 3 de la PAT, déjà vérifiée au jalon 1.3), `WC` par
  le bit PAT de l'entrée de 4 Kio (entrée 4 de la PAT). **Programmation
  de la PAT** : au démarrage, avant toute projection qui emploie l'entrée
  4, le noyau écrit `IA32_PAT` avec l'entrée 4 à `WC` (0x01), les autres
  inchangées, puis `wbinvd` et vidage complet des TLB, et relit
  (panique décrite sinon). Une projection `Device` n'est jamais
  exécutable.
- **Arène DMA (N2)** : 16 Mio contigus, alignés sur 2 Mio, en mémoire
  vive au-dessus de 1 Mio, **retirés avant l'amorçage de l'allocateur**
  (le buddy de 1.2 s'arrête à l'ordre 10, 4 Mio : il ne peut pas les
  fournir). `plan_bootstrap` (`basalte-frame-alloc`) reçoit une demande de
  découpe `(taille, alignement)` et la prend dans la première région
  assez grande ; mise à zéro ; ligne `dma: 16 MiB at <adresse>`. Pas de
  place : panique décrite `dma: no 16 MiB contiguous region` (machines
  visées : toujours de la place ; coût si faux : refus de démarrer).
  `memory_physical(h)` exige `DMA` et rend l'adresse physique de base ;
  `memory_derive` ne garde `DMA` que s'il est demandé **et** présent dans
  la source, et ne l'ajoute jamais (preuve exigée par 6.2).
- **Mémoire vive en lecture seule** : rien à ce jalon ; le genre est
  prêt pour l'image de démarrage (1.5) et les tables ACPI (1.7).

### Interruptions (N3, première partie)

- Vecteurs 33 à 249 pour les interruptions MSI ; **250 à 254 sont
  repris** pour les interruptions entre processeurs du jalon 1.8 (voir le
  conception d'ensemble : amendement de la décision « 33 à 254 » de 1.3).
- `interrupt_create(root, cpu)` : `MANAGE` sur la racine ; `cpu` = 0 seul
  permis avant le jalon 1.8 (`InvalidArgument` sinon) ; prend le plus
  petit vecteur libre (`Exhausted` quand il n'y en a plus).
- `interrupt_msi_message(irq)` (`MANAGE`) rend `adresse = 0xFEE0_0000 |
  (id APIC du cœur << 12)` (destination physique, sans redirection) et
  `donnée = vecteur` (livraison fixe, front montant). Un cœur d'identifiant
  APIC > 255 ne peut pas être visé sans remappage des interruptions :
  `NotSupported`.
- Détruire une `Interrupt` rend son vecteur à la réserve ; une
  interruption qui arriverait encore sur ce vecteur (périphérique mal
  éteint par `devmgr`) est comptée comme parasite.

### Statistiques (N11, première partie)

`process_status(proc)` (`READ`) rend dès ce jalon l'état, les pages
débitées et la limite ; le temps de processeur et les mises en attente
pour budget arrivent au jalon 1.5 (rendus à 0 d'ici là). `system_stats`
arrive au jalon 1.5 avec le temps de repos des cœurs.

## Appels système introduits

Numéros, registres et erreurs : table complète dans la conception d'ensemble. Ici : `handle_close` (1), `handle_duplicate` (2), `handle_info`
(3), `object_destroy` (4), `memory_create` (10), `memory_derive` (11),
`memory_map` (12, sans `EXECUTE` : `NotSupported` jusqu'au jalon 1.5),
`memory_unmap` (13), `memory_protect` (14, même réserve), `memory_physical`
(15), `process_create` (20, sans notification de fin), `process_status`
(25, pages seulement), `endpoint_create` (40), `interrupt_create` (60),
`interrupt_msi_message` (63). Ce sont des fonctions du noyau à ce jalon,
sans entrée `syscall`.

## Ajouts au noyau livrés

| N° | Interface exacte | Preuve |
|---|---|---|
| N1 | `memory_derive(h, off, pages, rights, cache)` ; `cache` ∈ {0 `UC`, 1 `WC`} sur `Device`, 0 ailleurs ; appliqué par `memory_map` | hôte : encodage PTE ; noyau : PAT relue |
| N2 | arène de 16 Mio (`Arena`, droit `DMA`) ; `memory_physical(h) → adresse` (`DMA`) | hôte : `DMA` jamais ajouté ; autotest : adresse dans l'arène |
| N3 | `interrupt_create(root, cpu)`, `interrupt_msi_message(irq) → (adresse, donnée)` | hôte : encodage ; autotest |
| N7 | `handle_info(h, proof) → (type, droits, drapeaux, taille, étiquette)` | hôte |
| N9 | `object_destroy` et la dernière poignée d'une `Memory` vident les poignées, pas les projections ; trames rendues au dernier retrait | autotest : trames comptées |
| N11 (1re partie) | `process_status` : état, pages débitées, limite | autotest |
| N12 | étiquette `u64` ; `SET_TAG` réservé à `RECEIVE`/`MANAGE` | hôte |

## Sortie série attendue

```
frames: <n> free of <m>
dma: 16 MiB at 0x<adresse>
heap: ok
…
timer: 10 ticks
caps: ok
boot: ok
```

`dma:` suit `frames:` (l'arène est découpée à l'amorçage de
l'allocateur ; `m` ne la compte plus). `caps: ok` est écrite après un
autotest fait à chaque démarrage : un processus de test sans fil, au
quota de 64 pages, sur lequel tournent les fonctions d'appel système
(liste dans « Preuves ») ; à la fin, tout est détruit et le compte racine
et les trames libres reviennent exactement à leur valeur de départ.

## Preuves

- **Tests de l'hôte et Miri** (tous écrits avant le code) :
  - `basalte-quota` : invariant après chaque opération d'une suite
    aléatoire (générateur déterministe maison, comme 1.2) ; limite d'un
    enfant rendue à la mort ; refus au-delà (`QuotaExceeded`).
  - `basalte-cap` : **droits décroissants** (aucune suite de duplications
    n'agrandit un ensemble de droits) ; poignée d'indice 0, hors table,
    de génération périmée ou de case vide → `InvalidHandle` ; case
    retirée à la génération maximale ; **étiquette fabriquée par un simple
    détenteur de `SEND` refusée** ; poignée étiquetée sans `RECEIVE` ni
    `MANAGE` ; liste des poignées d'un objet cohérente (liens symétriques,
    compte égal à la longueur) après des suites aléatoires d'ajouts,
    fermetures et destructions.
  - `basalte-slab` : pages rendues vides, aucune case donnée deux fois,
    débit égal aux pages tenues.
  - `basalte-memobj` : **`DMA` jamais ajouté par `memory_derive`** ; plage
    hors de la source refusée ; dépassement arithmétique refusé ; racine
    des périphériques : chaque exclusion refusée, bords compris ; `WC`
    refusé hors `Device` ; liste de pages (nœuds pris à la demande, compte
    des nœuds égal au débit promis) ; compte des projections (N9).
  - `basalte-frame-alloc` : découpe de l'arène (alignement, première région
    assez grande, refus propre sans place).
  - `basalte-boot-info` : version 7, genre `Firmware`.
- **Autotest du noyau** (`caps: ok`, à chaque démarrage) : duplication
  réduite puis tentative d'élargissement refusée ; poignée fermée
  refusée ; quota du processus de test épuisé par `memory_create` puis
  `QuotaExceeded` ; `Memory` projetée dans l'espace du processus de test,
  détruite, projection encore lisible dans ses tables, trames rendues au
  `memory_unmap` (compte de trames libres à l'appui) ; dérivation de
  l'arène sans `DMA` puis `memory_physical` → `AccessDenied` ; dérivation
  de la racine des périphériques sur une page de mémoire vive refusée ;
  `interrupt_msi_message` d'un vecteur créé ; destruction d'une `Endpoint`
  détenue dans deux tables → les deux poignées invalides.
- **Scénarios QEMU**, avec et sans KVM :

| Scénario | Ce qu'il prouve | Comment une mise en œuvre fausse échoue |
|---|---|---|
| `boot` (modifié) | `dma:` puis `caps: ok` avant `boot: ok` | autotest qui panique (`panic:` inattendu) ou ligne absente |
| `big-memory` (modifié) | l'arène et les comptes tiennent avec 8 Gio | `m` incohérent ou arène hors mémoire vive : attente non satisfaite |
| `quota-exhaust` (nouveau, fonctionnalité `selftest-quota`) | un processus dont le quota vaut toutes les trames libres crée des `Memory` dont chaque page est prise (par la fonction `back_page` que la faute de page empruntera au jalon 1.5) jusqu'au refus ; aucun refus ne vient de l'allocateur de trames avant celui du quota ; tout détruit, trames et compte racine revenus | ligne `quota: exhausted at <n> pages, frames intact` absente ; panique « frame allocator empty » si une page promise n'a pas de trame |

## Tâches

1. `basalte-abi` (nombres figés : conception, 4.2 et 4.4) ; `BootInfo` version 7 avec
   le genre `Firmware` (chargeur et noyau).
2. `basalte-quota` ; `basalte-slab` ; compte racine et objets sur pages de
   slab dans le noyau.
3. `basalte-cap` ; table de poignées dans le noyau ; `handle_close`,
   `handle_duplicate`, `handle_info`, `object_destroy`, `endpoint_create`.
4. `basalte-memobj` ; `memory_create`, `memory_derive`, `memory_physical` ;
   découpe de l'arène DMA (`basalte-frame-alloc`), ligne `dma:`.
5. `process_create` (sans fil), espaces d'adressage, `memory_map`,
   `memory_unmap`, `memory_protect` (sans `EXECUTE`) ; N9 ;
   `process_status`.
6. PAT (entrée 4 à `WC`) ; racine des périphériques et ses exclusions ;
   `interrupt_create`, `interrupt_msi_message`.
7. Autotest `caps: ok` ; scénarios `quota-exhaust`, `big-memory` adapté.
8. Manuel (guide du développeur : objets, poignées, comptes, schéma de
   la liste des poignées ; référence : erreurs, droits, lignes), README,
   conception (4.2, 4.4, 6.1, 6.2, 6.3 : amendements déjà portés), version 0.4.0, taille du noyau consignée.

## Laissé aux jalons suivants

- Entrée `syscall`, pointeurs utilisateur, projections exécutables
  (1.5) ; notification de fin d'un processus, `process_grant` (1.5).
- Messages, transfert de poignées, `endpoint_revoke`, liaison et
  acquittement des interruptions (1.6).
- Tables ACPI et image de démarrage données à `init` (1.5 et 1.7).
- Interruption dirigée vers un autre cœur que 0 (1.8).
- Pages de 2 Mio dans les projections des processus : sur mesure
  seulement.

## À vérifier

- Procédure de changement de la PAT (SDM vol. 3A, section « Programming
  the PAT ») : écrire une entrée qu'aucune projection n'emploie encore,
  puis `wbinvd` et vidage des TLB, suffit-il hors du protocole complet
  (caches coupés par `CR0.CD`) ? Décision prise : oui, au démarrage,
  avant toute projection `WC` ; à confirmer dans le SDM.
- Format du message MSI (SDM vol. 3A, « Message Signalled Interrupts »)
  : adresse `0xFEE` en bits 31:20, destination en bits 19:12, `RH` et
  `DM` à 0 ; donnée : vecteur en bits 7:0, livraison fixe (bits 10:8 à
  0), front (bit 15 à 0). Repris de mémoire : à vérifier.
- Genres de mémoire UEFI rangés dans `Firmware` par le chargeur
  (`RuntimeServicesCode`, `RuntimeServicesData`, `UnusableMemory`,
  `PalCode`) : liste à confronter à la spécification UEFI 2.10, 7.2.
