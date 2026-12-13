# Jalon 1.8 — plusieurs cœurs

**Objectif :** le noyau démarre tous les processeurs annoncés (64 au
plus), ordonnance sur chacun, garde les TLB cohérentes, dirige une
interruption vers le cœur choisi, et borne un processus au masque de
cœurs que lui donne son créateur. Le scénario complet passe sur 4 et
8 cœurs, 100 fois de suite sur 4.

**Conception :** [conception d'ensemble](../design/2026-12-07-silex-os-design.md)
(4.2 « Quotas du noyau », « Interruptions » ; 4.7 « Multi-fil partout où
c'est possible » ; 6.2 jalon 1.8 ; 6.3 « Ordonnanceur », « Verrouillage »,
« Mémoire du noyau » — mémoire basse réservée au code d'entrée des
autres cœurs) ; [README des spécifications](../design/README.md),
sections 5 et 7 (N3, seconde partie ; N14) ;
étape 3 (dépôt Silex, `docs/design/2026-12-07-silex-etape-3-fichiers-terminal.md`),
section 13.8 (nombre de processeurs) et 4.6 (réserve de fils). Table des
appels : [conception d'ensemble](../design/2026-12-07-silex-os-design.md), 4.4.

**Version livrée :** 0.8.0, fin de l'étape 1 ; tâche k → 0.7.k (k = 1 à
7), tâche 8 → 0.8.0. Versions locales.

**Taille :** au plus 1 250 lignes de plus dans le noyau (dont environ
150 pour l'isolation sur plusieurs cœurs et les frères SMT) ; total visé
à la fin de l'étape 1 : environ 7 850 lignes, sous la cible de 10 000.

## Contraintes générales

Celles des jalons précédents. Règle des gestionnaires (1.3) inchangée et
désormais vraiment éprouvée : un gestionnaire d'interruption, y compris
celui des interruptions entre processeurs, ne prend aucun verrou et
n'alloue rien.

## Hypothèses mono-cœur héritées du jalon 1.5

Regroupées à la clôture du jalon 1.5 (0.5.0) depuis les rapports de ses
implémenteurs et les commentaires du code (« un seul cœur jusqu'au jalon
1.8 », « cœur 0 ») ; chacune est à lever, ou à justifier, par une tâche
ci-dessous (entre crochets : la tâche).

- **État par cœur tenu en statique** (bloc par cœur sous `GS`) [2, 4] :
  `dispatch::CPU = 0`, `dispatch::CURRENT` et `EXIT` ; `entry::RUN_CONTEXT`
  et `RUNNING` (un seul `run_user`) ; `block_write`/`block_read` sur
  `entry_page(0)` ; `entry::LAST_SPACE`, `SPACE_CHANGES`,
  `LAST_USER_ROOT`, `FLUSH_USER` ; `context::LOADED` et `context::park`
  (état étendu du cœur 0) ; compteurs `dispatch::IDLE_TSC`,
  `IDLE_TIMER_WAKES`, `RUN_TSC`, `Kernel::reap_steps[cpu]`.
- **`basalte_cap::CPUS = 1`** [4] : files, roues des échéances et des
  groupes, listes de travail `reaping[cpu]` et `dying[cpu]`, horloge des
  budgets `ticks[cpu]` sont déjà par cœur et chaque appel désigne son
  cœur ; restent en dur sur le cœur 0 : le démontage (`reap_thread` : file
  et roue du cœur 0, `unthrottle(0, …)`), `kill_tree` (insère dans
  `reaping[0]`), `end_memory` (`dying[0]`), le signal de fin d'un
  processus et de fin d'un fil (fil réveillé dans la file du cœur 0 ; au
  jalon 1.8, celle de son propre cœur ; même question pour `notify`, qui
  prend le cœur de l'appelant), `system_stats` (1 cœur).
- **Invalidations locales** [5] : `pcid::CACHE`, `KERNEL_FLUSHES`,
  `USER_FLUSHES`, `STALE`, `STALE_RELOADS`, `STALE_KERNEL_PCIDS` (cœur 0) ;
  l'éviction d'un espace (`retire_space`, `memory_unmap`) ne vise que le
  cache de ce cœur ; `vmm::set_alias_writable` (sceau, découpe d'une
  grande page, alias des paramètres d'entrée) n'invalide que ce cœur
  (`invlpg` et cache PCID) : abattage vers les autres cœurs avant de
  rendre la main. Les chemins d'entrée en assembleur rechargent la vue du
  noyau du fil courant avec `NOFLUSH` sans contrôle (aucun changement de
  la moitié haute ne peut survenir entre sortie et entrée sur un seul
  cœur).
- **Mort d'un fil qui tourne ailleurs** [4] : `ensure_alive` panique si
  un fil d'un processus mourant entre dans le noyau ; sur plusieurs
  cœurs, un autre cœur pourra tuer le processus d'un fil qui tourne ici :
  `ensure_alive` devra finir le fil au lieu de paniquer (noté dans le
  code).
- **Attente** [4] : `futex_wait` et `futex_wake` sous le seul verrou
  `KERNEL` (page des seaux lue sans autre verrou) ; la reprise d'une
  élection bornée recommence `run_next` sur le cœur 0.
- **Temps** [2] : base du temps monotone commune, qui suppose des TSC
  synchrones entre cœurs (`CPUID.80000007H:EDX[8]`, TSC invariant, de
  mémoire) : contrôle du TSC de chaque cœur au démarrage.
- **Piles de secours** [3] : une NMI venue de l'anneau 3 passe désormais
  par IBRS, IBPB et la purge de l'historique des branches (0.4.73) ; elle
  reste fatale hors autotest : les NMI entre processeurs (arrêt sur
  panique) devront être servies sans panique.

## Décisions

### Verrou du noyau et modèle d'exécution

- **Un verrou unique, `KERNEL`** (6.3 « Verrouillage »), devient un verrou
  à tickets (équitable : aucun cœur n'est affamé) ; il masque les
  interruptions comme le verrou de 1.2. Tout appel système et tout réveil
  différé le prennent ; le noyau reste non préemptible. **En attendant le
  verrou, un cœur sert sa boîte aux lettres d'invalidation de TLB** (voir
  plus bas) : sinon un cœur qui attend `KERNEL` interruptions masquées et
  celui qui le tient en attendant son acquittement s'interbloqueraient.
- **Multi-fil, ce qui l'est** : files d'exécution, roue des échéances,
  battement, temps de repos, bloc par cœur, gestionnaires
  d'interruption — par cœur, sans partage. **Séquentiel par choix** :
  tout l'état des objets et des capacités, sous `KERNEL` ; l'attribution
  des capacités est un argument de sécurité (README des spécifications,
  5). Un verrouillage plus fin n'est introduit que sur mesure (6.3) : la
  mesure à faire est la part du temps passé à attendre `KERNEL` dans le
  scénario `smp-stress` (consignée dans le CHANGELOG).
- **Ordre des verrous** : `KERNEL`, puis tas, tables du noyau, trames ;
  la console peut être prise sous `KERNEL`, jamais sous le tas, les
  tables ou les trames (règle de 1.2 prolongée).

### Démarrage des autres cœurs

- **Liste** : la MADT, entrées « Local APIC » (type 0) et « Local x2APIC »
  (type 9) dont le drapeau « activé » ou « activable » est levé
  (`basalte-acpi`, étendue, sans allocation : tableau de 64 au plus ; au-delà,
  ligne `smp: <n> cpus beyond 64 ignored`). Masque des cœurs : `u64`.
- **Code d'entrée sous 1 Mio** : la mémoire basse que l'allocateur de 1.2
  n'a jamais donnée. Le noyau y prend 5 pages de mémoire vive (`Usable`)
  entre 0x1000 et 0x9F000 : une page de code et de paramètres, quatre de
  tables (racine temporaire, et niveaux 3, 2, 1 pour l'identité de la page
  de code). Raison des tables en mémoire basse : en mode protégé 32 bits,
  `CR3` ne porte qu'une adresse sous 4 Gio. Pas de place : `smp: no low
  memory for the trampoline, staying on 1 cpu`, sans panique.
- **W^X tenu** : la page de code est écrite par la projection physique,
  puis son alias passe en lecture seule (règle de 1.5) avant d'être
  projetée exécutable dans l'identité temporaire ; la racine temporaire
  porte aussi les entrées 256 à 511 de la racine du noyau. Une fois tous
  les cœurs partis, l'identité est retirée, les 5 pages remises à zéro et
  l'alias rendu inscriptible.
- **Séquence** (`basalte-smp`, testée sur l'hôte pour l'encodage) : INIT à
  chaque cœur (affirmé, niveau), une seule attente de 10 ms pour tous,
  INIT retiré, puis SIPI (vecteur = numéro de la page de code) à chaque
  cœur, 200 µs, second SIPI à ceux qui ne se sont pas annoncés, puis
  attente de leur annonce 100 ms au plus (`smp: cpu <apic id> did not
  start`, le système continue sans lui). Raison du parallèle : 10 ms par
  cœur, sept cœurs, coûteraient 70 ms sur la cible de 100 ms jusqu'au
  premier processus ; en parallèle, environ 11 ms. Chaque cœur trouve sa
  case dans la table des paramètres par son identifiant APIC.
- **Chemin d'un cœur** : mode réel → protégé → long (`CR4.PAE`,
  `EFER.LME` et `NXE`, `CR0.PG`) dans la page de code, saut vers le noyau
  en moitié haute, `CR3` du noyau ; puis, en Rust : GDT et TSS propres,
  IDT commune, `CR4` (SMEP, SMAP, UMIP, OSXSAVE…), `XCR0`, `EFER.SCE`,
  MSR de `syscall`, PAT (entrée 4 à `WC`, 1.4), `GS`, `IA32_TSC_AUX` =
  numéro du cœur, APIC local dans le mode du cœur 0, minuterie périodique
  avec le compte étalonné par le cœur 0, contrôle de l'écart du TSC, puis
  ordonnanceur.
- **Ressources par cœur**, prises dans la réserve du noyau décidée au
  jalon 1.4 (18 pages par cœur annoncé) : pile de 16 Kio avec page de
  garde (région `CPU_STACKS_BASE` = 0xFFFF_FFFF_E800_0000, pas de 20 Kio,
  vue du noyau seulement), trois piles de secours avec garde (région de
  1.3, `IST_REGION_BASE + cœur × 3 × IST_STRIDE`), page GDT et TSS, page
  d'entrée (bloc d'entrée et pile d'entrée) — ces deux pages à
  `CPU_ENTRY_BASE + cœur × 16 Kio` (1.5). Le bloc du cœur complet
  (`CpuLocal`) est pris dans le tas avant son gel (au début
  d'`objects::init`, depuis 0.4.7) : un bloc pour chaque processeur
  annoncé par la MADT, tous pris par le cœur de démarrage avant le gel ;
  un cœur réveillé n'alloue rien. **Les piles de secours et les deux
  pages d'entrée de chaque cœur sont projetées aussi dans l'arbre commun
  des vues utilisateur** avant que le cœur ne passe en mode utilisateur
  (voir « Isolation des tables du noyau sur plusieurs cœurs »).
- **TSC** : l'horloge monotone suppose un TSC synchrone et invariant
  entre cœurs. Contrôle au démarrage de chaque cœur : le cœur 0 écrit son
  TSC, le cœur démarré lit le sien aussitôt ; écart corrigé de l'aller
  retour supérieur à 100 µs → panique décrite `smp: tsc skew <n> us on
  cpu <i>`. Ligne `smp: <n> cpus online, tsc skew < <k> us`.

### Ordonnancement sur plusieurs cœurs

- Files par cœur (déjà là depuis 1.5). **Placement** : un fil nouveau va
  au cœur de son masque qui a le moins de fils prêts ; un fil réveillé
  retourne à son dernier cœur s'il est dans son masque, sinon au premier
  cœur du masque. **Vol** : un cœur qui se met au repos, et à chaque
  battement tant qu'il l'est, prend le plus ancien fil de la meilleure
  bande du cœur le plus chargé, si son masque le permet. Pas d'autre
  équilibrage (YAGNI).
- **Interruption de replanification** (vecteur 251) envoyée au cœur cible
  quand le fil réveillé y est plus prioritaire que le fil courant ou que
  le cœur est au repos. Réveil contre mise au repos : le cœur vérifie ses
  files sous `KERNEL`, rend le verrou, puis `sti; hlt` ; une interruption
  arrivée entre les deux reste en attente et réveille `hlt` (fenêtre d'une
  instruction après `sti`, 1.3). Prouvé par modèle.
- **Budget (N13) sur plusieurs cœurs** : la consommation d'un groupe est
  la somme sur les cœurs (sous `KERNEL`) ; à l'épuisement, les cœurs qui
  exécutent un fil du groupe reçoivent l'interruption de replanification.
- **Affinité (N14)** : `process_set_cpus(proc, masque)` (`MANAGE`, `proc`
  à l'état `Created`, comme le budget et la bande — 4.2 « fixés par le
  créateur avant le démarrage ») ; le masque doit être inclus dans celui de
  l'appelant (`AccessDenied`) et contenir au moins un cœur en service
  (`InvalidArgument`) ; un enfant hérite du masque de son créateur ; un
  fil n'entre que dans la file d'un cœur du masque (placement et vol
  compris). C'est le quota « nombre de processeurs » de l'étape 3 ; le
  manifeste d'`init` gagne `cpus = <masque>`.

### Isolation des tables du noyau sur plusieurs cœurs

- **Verdict commun** : le mode (isolé ou non) et les protections sont
  décidés par le cœur 0 ; chaque cœur relit `CPUID` et
  `ARCH_CAPABILITIES` et **panique** (`smp: cpu <i> differs in
  speculation features`) si son verdict diffère — un système hybride
  aux protections inégales n'est pas pris en charge.
- **Par cœur** : page GDT et TSS, page d'entrée (bloc d'entrée, pile
  d'entrée, `RSP0`), trois piles de secours, toutes projetées dans
  l'arbre commun des vues utilisateur **avant** le premier passage du
  cœur en mode utilisateur ; l'arbre commun ne fait que grandir (jamais de
  retrait, donc pas d'invalidation à son sujet). Le contrôle de la vue
  utilisateur (1.5) est refait après le démarrage de tous les cœurs :
  ligne `kpti:` avec le nouveau compte de pages.
- **PCID** : le cache de 8 cases est par cœur ; un même espace peut avoir
  des numéros différents sur deux cœurs. `CR4.PCIDE` et `ENTRY_PARAMS`
  sont communs.
- **Frères SMT** (deux processeurs logiques d'un même cœur physique,
  reconnus par les bits bas de l'identifiant x2APIC sous le décalage du
  niveau SMT de `CPUID 0xB` ou `0x1F`) : **non démarrés** si le
  processeur est concerné par MDS ou L1TF (verdict de 1.5), parce que
  `verw` ne protège pas un frère qui tourne en même temps et qu'aucune
  ordonnance par cœur physique n'est faite. Ligne `smp: <n> cpus online
  (smt off: <mds|l1tf>), …`. Coût : jusqu'à la moitié des processeurs
  logiques. Sinon, les frères démarrent et **`STIBP`** (`SPEC_CTRL`
  bit 1) est levé sur tous les cœurs dès que deux frères sont en service
  (sauf IBRS amélioré d'Intel, qui le comprend) ; coût : quelques pour
  cent sur le code à branchements indirects. **Exposition acceptée et
  nommée** : les canaux temporels entre frères (ports d'exécution,
  caches partagés) ne sont pas fermés ; l'ordonnance par cœur physique
  (« core scheduling ») est hors étape 1.

### Cohérence des TLB

- Chaque espace d'adressage tient le masque des cœurs **où il a une case
  du cache de PCID** (ou, sans PCID, où il est chargé) ; mis à jour sous
  `KERNEL` : exact.
- Après un retrait ou une réduction de droits (`memory_unmap`,
  `memory_protect`, démontage) dans un espace chargé ailleurs, et après
  tout changement de la projection physique (scellement, 1.5), le cœur qui
  tient `KERNEL` écrit une demande dans la boîte aux lettres de chaque cœur
  visé (génération, plage d'au plus 32 pages ou « tout »), leur envoie le
  vecteur 252, invalide chez lui, et attend leurs acquittements. Le
  gestionnaire (sans verrou) : si l'espace visé est celui chargé sur le
  cœur, `invlpg` par page pour une plage (PCID du noyau, et entrées
  globales de la page : SDM, `INVLPG`) **et**, en mode isolé, `INVPCID`
  de type 0 sur le PCID utilisateur de chaque page, ou à défaut le
  drapeau « vider le PCID utilisateur à la sortie » ; si l'espace a une
  case sans être chargé, la case est invalidée (vidage à la reprise) ;
  pour « tout », case invalidée et rechargement de `CR3` sans `NOFLUSH`
  plus le drapeau (espace utilisateur), ou bascule de `CR4.PGE`
  (projection physique : vide toutes les entrées, de tous les PCID) ;
  puis acquittement. **Les deux vues sont donc couvertes** : la vue du
  noyau par `invlpg` ou le vidage, la vue utilisateur par `INVPCID` ou le
  vidage de la sortie, qui précède forcément tout accès utilisateur.
  Un cœur qui attend `KERNEL` sert sa boîte en tournant. **Aucune trame
  retirée n'est rendue à l'allocateur avant tous les acquittements.**
- Coût : un aller-retour d'interruption par retrait d'une page partagée
  entre cœurs ; rien quand l'espace n'a de case que sur un cœur. Le
  cache de PCID élargit le masque (un espace quitté garde sa case) :
  quelques interruptions de plus, contre aucun vidage au retour.

### Interruptions dirigées (N3, seconde partie)

- `interrupt_create(root, cpu)` accepte tout cœur en service ; le message
  MSI vise son identifiant APIC (> 255 : `NotSupported`, faute de
  remappage). Les vecteurs restent une réserve commune (33 à 249).
- La livraison et le réveil différé se font sur le cœur cible. Défaire une
  liaison (destruction de l'`Interrupt` ou de la `Notification`) met le
  pointeur de la case du vecteur à nul, puis attend que le compteur
  « gestionnaire en cours » de la case revienne à 0 (le gestionnaire
  l'incrémente avant de lire le pointeur et le décrémente après) : aucun
  gestionnaire ne touche une notification libérée. Prouvé par modèle.
- `interrupt_trigger` (1.6) envoie une IPI fixe au cœur cible par l'`ICR`
  au lieu de l'auto-IPI.
- **Vecteurs entre processeurs** : 251 replanification, 252 invalidation
  de TLB ; 250, 253 et 254 réservés. **Arrêt sur panique** : le cœur qui
  panique lève un atomique global, puis envoie une NMI à tous les autres
  (`ICR`, livraison NMI, « tous sauf soi ») : une NMI passe même
  interruptions masquées, contrairement à un vecteur ordinaire ; le
  gestionnaire de NMI (pile de secours, sans `GS`) voit l'atomique et
  s'arrête (`cli; hlt` en boucle), sinon décrit la NMI comme avant.

### Preuves par modèle (`basalte-interleave`, x86-TSO et SC)

Modèles ajoutés, chacun avec sa variante fausse que l'explorateur doit
rejeter : verrou à tickets (exclusion, ordre d'arrivée) ; invalidation de
TLB avec cibles en mode utilisateur, au repos et en attente du verrou,
et, pour chaque cible, l'espace chargé ou seulement en case du cache de
PCID, en mode isolé ou non (aucun interblocage, aucune lecture par une
traduction périmée, de l'une ou l'autre vue, après l'acquittement) ; réveil contre mise au repos ; liaison défaite contre
gestionnaire en cours ; annonce des cœurs (chacun prend une case
distincte, le cœur 0 voit tous les cœurs ou expire) ; armement et
acquittement d'une interruption entre deux cœurs (modèle de 1.6, étendu).

## Appels système introduits

`process_set_cpus` (27). `interrupt_create` (60) accepte un cœur autre que
0. Table : conception d'ensemble.

## Ajouts au noyau livrés

| N° | Interface exacte |
|---|---|
| N3 (seconde partie) | `interrupt_create(root, cpu)` pour tout cœur en service ; message MSI vers son identifiant APIC |
| N14 | `process_set_cpus(proc, masque: u64)`, avant démarrage, masque ⊆ celui de l'appelant, hérité |

## Sortie série attendue

Après `timer: 10 ticks` :

```
smp: 4 cpus online, tsc skew < <k> us
```

(`smp: 1 cpu online` sous `-smp 1`.) La ligne `spec:` de 1.5 gagne
`, stibp <on|off|eibrs>` ; la ligne `kpti:` (mode isolé) est réécrite
après le démarrage des cœurs. La suite est celle du jalon 1.7.
Sur plusieurs cœurs, l'ordre entre les lignes de processus différents
n'est plus total : `xtask` reçoit des **contraintes d'ordre** par
scénario (`ping: sending 1` avant `pong: received 1` avant `ping:
received 2` ; `pong: received 1` avant `init: pong crashed` avant `pong:
started (restart 1)` avant `init: all checks passed`), en plus des lignes
du noyau, toujours dans l'ordre.

## Preuves

- **Hôte et Miri** : `basalte-smp` (encodage de l'`ICR` en xAPIC et
  x2APIC, table des paramètres du code d'entrée, choix des pages basses,
  décodage des demandes d'invalidation) ; `basalte-acpi` (entrées de types 0
  et 9, drapeaux, plus de 64) ; `basalte-sched` (placement, vol sous masque,
  budget sommé) ; les modèles ci-dessus.
- **Scénarios QEMU**, avec et sans KVM :

| Scénario | Ce qu'il prouve | Comment une mise en œuvre fausse échoue |
|---|---|---|
| `boot` (`-smp 1`, inchangé) | rien ne change sur un cœur | — |
| `boot-smp4`, `boot-smp8` | 6.1 sur 4 et 8 cœurs, contraintes d'ordre | cœur qui ne démarre pas : nombre faux dans `smp:` ; course : contrainte d'ordre violée ou panique |
| `probes-smp4` | les sondes de 1.5 et 1.6 sur 4 cœurs (budget sommé, attente par adresse entre cœurs, révocation, `PeerClosed`) | comme aux jalons 1.5 et 1.6 |
| `smp-repeat` (lent, `--slow`) | `boot-smp4` 100 fois de suite sans échec (6.2) | un seul échec arrête la série et le dit |
| `affinity` (`-smp 4`) | une sonde au masque `{2}` relit `rdtscp` (numéro du cœur dans `TSC_AUX`) 10 000 fois en 300 ms, avec trois concurrents non bornés : toujours 2 | un échantillon ailleurs : `FAILED` ; vol qui ignore le masque : idem |
| `shootdown` (`-smp 4`) | un fil sur le cœur 1 lit sans fin une page qu'un fil du cœur 2 retire puis signale ; toute lecture réussie après le signal est notée dans une page partagée avec `init` ; 20 répétitions, chaque fois le lecteur meurt d'une faute à l'adresse de la page, et rien n'est noté | invalidation absente ou acquittée trop tôt : lecture notée, `FAILED` |
| `irq-cpu` (`-smp 4`, fonctionnalité `selftest-irq-cpu`) | une `Interrupt` créée pour le cœur 3, déclenchée depuis le cœur 0 : le réveil différé s'écrit `irq: vector <v> on cpu 3` et le serveur, au masque `{3}`, est réveillé | vecteur servi ailleurs : numéro faux |
| `smp-stress` (`-smp 8`, exécuté seul) | 2 s de 16 processus qui s'appellent, s'attendent par adresse, se créent et se tuent : aucune panique, trames libres revenues à leur valeur de départ, temps d'attente de `KERNEL` écrit | fuite : compte de trames différent ; interblocage : délai dépassé |
| `ipc-bench-smp4` (exécuté seul) | aller-retour mesuré de nouveau, client et serveur au masque `{1}` : `ipc: round trip <n> ns (median of 100000, cpu 1)`, plus, à titre d'information, la même mesure entre les cœurs 1 et 2 | ligne absente |
| `smt-off` (`-smp 4,threads=2`, fonctionnalité `test-spec-affected` : verdict MDS forcé) | `smp: 2 cpus online (smt off: mds), …`, puis 6.1 | frère démarré : `4 cpus` ; frère mal reconnu (mauvais décalage) : mauvais cœur arrêté, nombre ou affinité faux |
| `smt-on` (`-smp 4,threads=2`, fonctionnalité `test-spec-immune`) | `smp: 4 cpus online, …`, `spec:` porte `stibp on` ; `probes-smp4` passe | `STIBP` absent : `stibp off` écrit, `FAILED` |
| `shootdown@kpti`, `probes-smp4@kpti`, `smp-stress@kpti` | les scénarios ci-dessus en mode isolé (règle des deux modes de 1.5) : invalidation des deux vues, PCID par cœur | vue utilisateur non invalidée : le lecteur du scénario `shootdown` lit après le signal, `FAILED` |
| `no-trampoline` (fonctionnalité `selftest-no-low-memory`) | sans page basse libre, `smp: no low memory for the trampoline, staying on 1 cpu`, et le reste passe | panique ou démarrage partiel |

## Tâches

**État (0.7.2) :** tâches 1 et 2 faites, sauf les contraintes d'ordre
de `xtask`, reportées à la tâche 4 : tant que les autres cœurs
n'exécutent aucun fil, l'ordre des lignes reste total. Écarts au plan :
le jalon 1.9 ayant pris 0.7.1, les tâches 1 et 2 sont livrées ensemble
en 0.7.2 ; les frères SMT sont aussi laissés éteints sans `STIBP` hors
IBRS amélioré (`smt off: stibp`) ; le cœur de démarrage garde sa pile
de départ.

**État (0.7.5) :** tâche 3 faite. La NMI est envoyée cœur par cœur aux
seuls cœurs annoncés, et non par le raccourci « tous sauf soi » prévu :
un cœur encore dans son code d'entrée la prendrait sans IDT et
réinitialiserait la machine. Scénarios `panic-smp4` et
`panic-smp4-other`. Tâches 4 à 8 à faire.

1. `basalte-smp`, `basalte-acpi` (processeurs) ; `KERNEL` en verrou à
   tickets ; modèles du verrou.
2. Code d'entrée en mémoire basse, séquence INIT-SIPI-SIPI parallèle,
   initialisation d'un cœur, contrôle du TSC ; ligne `smp:` ; `xtask` :
   `-smp`, contraintes d'ordre ; `boot-smp4`, `boot-smp8`,
   `no-trampoline`.
3. Arrêt des autres cœurs sur panique (NMI).
4. Ordonnancement multi-cœur : placement, vol, replanification, budget
   sommé, réveil contre repos et son modèle.
5. Invalidation des TLB (deux vues, PCID par cœur) et son modèle ;
   `shootdown` dans les deux modes ; pages d'entrée par cœur dans l'arbre
   commun, contrôle refait ; verdict commun ; frères SMT et `STIBP` ;
   `smt-off`, `smt-on`.
6. Affinité (`process_set_cpus`, manifeste `cpus =`) ; `affinity` ;
   interruptions dirigées, liaison défaite sous garde, `irq-cpu`.
7. `probes-smp4`, `smp-stress`, `smp-repeat`, `ipc-bench-smp4` ; mesures.
8. Manuel (guide du développeur : démarrage des cœurs avec schéma du
   code d'entrée, verrou du noyau, invalidation ; guide de l'administrateur :
   cœurs, affinité), README, conception (4.2, 4.7, 5, 6.1, 6.2, 6.3),
   mesures de fin d'étape consignées (taille du noyau, aller-retour sur un
   cœur et entre cœurs, démarrage jusqu'au premier processus, attente de
   `KERNEL`), version 0.8.0.

## Laissé à plus tard

- Verrouillage plus fin que `KERNEL` : sur mesure seulement.
- Remappage des interruptions (VT-d) et cœurs d'identifiant APIC > 255
  pour les interruptions : avec l'IOMMU et le matériel réel.
- Minuterie sans battement au repos, mise en veille des cœurs, NUMA,
  ajout et retrait de cœurs à chaud : hors étape 1.
- Ordonnance par cœur physique (frères SMT réservés à un même domaine) :
  hors étape 1 ; d'ici là, frères arrêtés sur un processeur concerné par
  MDS ou L1TF, canaux temporels entre frères acceptés ailleurs.
- Changer le masque d'un processus lancé : non prévu (conception d'ensemble).

## À vérifier

- Séquence et délais INIT-SIPI-SIPI (SDM vol. 3A, chapitre
  « Multiple-Processor Management », exemple d'initialisation du
  processeur de démarrage : INIT, 10 ms, SIPI, 200 µs, SIPI, 200 µs) :
  vérifiés seulement dans le code de démarrage de Linux
  (`arch/x86/kernel/smpboot.c` : INIT affirmé, attente `init_udelay` de
  10 ms par défaut, INIT retiré, deux SIPI espacés de 200 µs) ; numéro de
  section et nécessité du retrait d'INIT sur les processeurs récents à
  confirmer dans le SDM.
- `ICR` en x2APIC : un seul MSR 64 bits (0x830 = 0x800 + 0x300 >> 4),
  destination en bits 63:32 ; en xAPIC, écrire `ICR` haut (0x310) puis
  `ICR` bas (0x300), l'écriture du bas envoyant (codes de livraison INIT
  0x500, SIPI 0x600, NMI 0x400, relevés dans `apicdef.h` de Linux) :
  SDM à confirmer.
- Pages basses `Usable` sous OVMF entre 0x1000 et 0x9F000 (combien, où).
- TSC synchrone entre vCPU sous KVM et sous TCG ; bit « TSC invariant »
  (`CPUID 0x8000_0007`, `EDX` bit 8) non exigé, faute d'être offert par
  défaut sous KVM.
- `rdtscp` (`CPUID 0x8000_0001`, `EDX` bit 27) offert sous `max` et
  `host` ; `IA32_TSC_AUX` = MSR 0xC000_0103 (vérifié dans
  `msr-index.h` de Linux).
- Minuterie de l'APIC local à la même fréquence sur tous les cœurs
  (vrai sous QEMU ; sur matériel réel, à réétalonner par cœur).
- Reconnaissance des frères SMT : décalage du niveau SMT dans
  `CPUID 0xB`/`0x1F` (`EAX[4:0]`, type de niveau 1 dans `ECX[15:8]`),
  repris de mémoire ; topologie annoncée par QEMU pour
  `-smp 4,threads=2` sous TCG et KVM.
- IBRS amélioré d'Intel comprenant la protection de `STIBP` entre
  frères : repris de la documentation de Linux, à confirmer chez Intel ;
  même question pour l'IBRS automatique d'AMD (Linux garde `STIBP` avec
  lui).
- `CR4.PGE` basculé : invalide toutes les entrées, tous PCID compris
  (SDM vol. 3A, « Invalidation of TLBs and Paging-Structure Caches »).
