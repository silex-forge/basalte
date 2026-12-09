# Jalon 1.5 — mode utilisateur, appels système, processus, fils, ordonnanceur

**Objectif :** le noyau charge `init` depuis une image de démarrage, le
lance en mode utilisateur, sert ses appels système, et ordonnance de
façon préemptive les fils de plusieurs processus isolés, bornés par leur
quota de pages, leur bande de priorité et leur budget de processeur.

**Conception :** [conception d'ensemble](../design/2026-12-07-silex-os-design.md)
(4.2 « Fils », « Quotas du noyau », 4.4, 4.5, 4.6 « Calendrier de ces
protections », 6.2 jalon 1.5, 6.3 « Ordonnanceur », « Mémoire du noyau »,
« Mort d'un processus ») ; [README des spécifications](../design/README.md),
section 7 (N5, N8, N11, N13, N16, N17, N18) ;
étape 3 (dépôt Silex, `docs/design/2026-12-07-silex-etape-3-fichiers-terminal.md`),
sections 4.4, 5, 13.8 et 15 ;
étape 4 (dépôt Silex, `docs/design/2026-12-07-silex-etape-4-bibliotheque-standard.md`),
sections 4 et 6 ; étape 5 (dépôt Silex, `docs/design/2026-12-07-silex-etape-5-compilateur.md`),
section 8. Table des appels : [conception d'ensemble](../design/2026-12-07-silex-os-design.md), 4.2 et 4.4.

**Version livrée :** 0.5.0 ; tâche k → 0.4.k (k = 1 à 10), tâche 11 →
0.5.0 (décalé si des correctifs du jalon 1.4 ont pris des numéros). Versions locales.

**Taille :** au plus 2 700 lignes de plus dans le noyau (entrée en
assembleur comprise), dont environ 500 pour l'isolation des tables du
noyau et les protections spéculatives.

## Ce que les jalons suivants attendent de ce jalon

- **Le chemin d'entrée et de sortie unique** (`syscall`, interruption,
  exception venues du mode utilisateur) et le contexte d'un fil rangé
  dans l'objet `Thread` : le chemin rapide des messages (1.6) bascule
  d'un fil à l'autre sans toucher à la pile.
- **Le tampon de messages de chaque fil**, déclaré à `thread_create` et
  inutilisé avant 1.6.
- **La roue des échéances** : `receive`, `reply_receive` (1.6) s'y
  inscrivent comme `wait` et `futex_wait`. Au plus 64 fils échus
  réveillés (et 64 groupes rechargés) par battement servi, le reste au
  suivant (depuis 0.4.64) ; une case est encore lue en entier, un mot par
  fil non échu qu'elle porte : borné par les fils en attente du cœur, à
  reprendre par une roue à deux niveaux si une mesure le montre.
- **Des structures par cœur** (bloc par cœur sous `GS`, file
  d'exécution, roue des échéances, temps de repos) : 1.8 les multiplie.
- **`user/sys`**, enveloppes des appels, sur laquelle `init` (1.7) puis
  `rt` (étape 3) s'écrivent.

## Contraintes générales

Celles du jalon 1.4. En plus : **un seul module touche la mémoire
utilisateur** (`kernel/src/usercopy.rs`), le seul où figurent `stac` et
`clac` ; tout pointeur et toute longueur venus de l'espace utilisateur y
sont validés (`basalte-uspace`) puis copiés avant usage (4.6).

## Décisions

### Crates de logique

| Crate | Dossier | Contenu |
|---|---|---|
| `basalte-cpufeat` | `lib/cpufeat` | décodage de `CPUID` : SMEP, SMAP, UMIP, XSAVE, XSAVEOPT, AVX, RDRAND, PCID, INVPCID, `ARCH_CAPABILITIES` et bits de spéculation ; choix de `XCR0` ; verdict « processeur accepté » ; verdict d'isolation des tables du noyau et des protections spéculatives (`Mitigations`) |
| `basalte-uspace` | `lib/uspace` | bornes de l'espace utilisateur, validation d'une plage `(adresse, longueur)`, table des projections d'un espace (tableau trié sur pages), tirage des adresses aléatoires à partir de mots fournis ; cache de PCID par cœur (`PcidCache`) ; liste des pages du noyau permises dans la vue utilisateur (`entry_view_allowed`) |
| `basalte-abi` (étendue) | `lib/abi` | trait `IndexClamp` (masquage des indices, Spectre v1), mise en œuvre arithmétique pour l'hôte |
| `basalte-sched` | `lib/sched` | machine à états d'un fil, files par bande, groupes de budget, roue des échéances, seaux de l'attente par adresse ; listes intrusives par identifiant sur un trait `LinkStore` |
| `basalte-bootimg` | `lib/bootimg` | format de l'image de démarrage (lu par le noyau, écrit par `xtask`) |
| `basalte-elf` (étendue) | `lib/elf` | exécutables statiques à position indépendante : `PT_DYNAMIC`, relocations `R_X86_64_RELATIVE` seules, `PT_GNU_RELRO`, `PT_GNU_STACK` non exécutable exigé, segment W+X refusé |
| `basalte-boot-info` (étendue) | `lib/boot-info` | version 8 : image de démarrage, heure UTC et TSC du même instant ; conversion `EFI_TIME` → secondes Unix |

Espace utilisateur (cible `x86_64-unknown-none`, exécutables statiques
indépendants de la position) : `user/sys` (`basalte-sys` : `_start`,
enveloppes en `asm!`, panique → `process_exit(PANIC)`), `user/init`
(`init` de test, remplacé au jalon 1.7) et `user/probe` (programme de
test dont le rôle est choisi par l'argument `rdi` reçu au démarrage).

### Processeur : protections exigées

- **SMEP et SMAP exigés** (`CPUID.(7,0):EBX` bits 7 et 20) : sans eux, le
  noyau refuse de démarrer (`unsupported CPU: no SMEP`, `… no SMAP`),
  comme pour NX (6.3). `CR4.SMEP` (bit 20) et `CR4.SMAP` (bit 21) sont
  levés avant la création du premier espace d'adressage. `CR4.UMIP`
  (bit 11) est levé s'il existe (`CPUID.(7,0):ECX` bit 2), sans être
  exigé. Conflit sécurité / portée : des processeurs antérieurs à 2014
  sont refusés ; la sécurité l'emporte.
- **`AC` remis à zéro à chaque entrée** : `IA32_FMASK` efface `AC` pour
  `syscall`, mais une interruption ou une exception venue du mode
  utilisateur entre avec l'`AC` de l'utilisateur (qu'il peut lever
  librement) : chaque point d'entrée depuis l'anneau 3 commence par
  `clac`. Sans cela, SMAP serait désactivé dans le noyau pendant toute
  interruption choisie par un processus.
- **XSAVE exigé** (`CPUID.1:ECX` bit 26 ; `unsupported CPU: no XSAVE`
  sinon). `XCR0` = x87 | SSE | AVX (bit 2 seulement si annoncé) ; AVX-512
  et les états supérieurs ne sont **pas** activés (zone plus petite ;
  un programme qui les emploie reçoit `#UD` et meurt d'une faute). Taille
  de la zone lue dans `CPUID.(0xD,0):EBX` après l'écriture de `XCR0`
  (832 octets avec AVX), arrondie à la classe de slab (1 024 ou 2 048 ;
  au-delà : panique décrite). `CR0.EM` = 0, `CR0.MP` = 1, `CR0.TS` = 0
  toujours ; `CR4.OSFXSR`, `CR4.OSXMMEXCPT`, `CR4.OSXSAVE` (bit 18) levés.
- **Sauvegarde immédiate de l'état étendu**, à chaque changement de fil
  (`XSAVEOPT` s'il existe, sinon `XSAVE` ; `XRSTOR`), jamais paresseuse
  par `#NM` : la sauvegarde paresseuse est la faille « Lazy FP »
  (CVE-2018-3665). Conflit sécurité / performance, la sécurité
  l'emporte ; coût : environ 100 à 200 ns par changement de fil, à
  mesurer. Un nouveau fil reçoit une copie d'un gabarit fait au démarrage
  (`fninit`, `MXCSR` = 0x1F80, `XSAVE`). Le noyau, compilé sans SSE
  (cible `x86_64-unknown-none`), ne touche jamais à ces registres.
- **Meltdown et les autres fuites par exécution spéculative** : traitées
  à ce jalon, voir « Isolation des tables du noyau » et « Exécution
  spéculative » plus bas. La décision antérieure (avertissement seul,
  KPTI remise à plus tard) est **annulée** : elle faisait passer la
  performance avant la sécurité.
- `CR4.FSGSBASE` reste à 0 (décision de l'étape 4) ; `CR4.TSD` reste à
  0 : `rdtsc` permis en mode utilisateur (mesures de 1.6 ; canal de
  temps accepté).

### Entrée et sortie du noyau

- **Une pile de noyau par cœur, pas par fil** (16 Kio, celle du
  démarrage pour le cœur 0). Le noyau est à événements : un appel
  système finit toujours, ou inscrit le fil comme bloqué et laisse
  l'ordonnanceur choisir ; le résultat d'un appel bloqué est écrit dans
  le contexte sauvé du fil quand il est réveillé. Raison : 16 Kio
  épargnés par fil (légèreté), chemin des messages sans changement de
  pile (performance). Coût : aucun appel ne peut dormir au milieu de son
  travail — ce que la règle « pas de tas ni d'attente dans les chemins
  critiques » (6.3) imposait déjà ; les fautes de page sur une `Memory`
  paresseuse se servent sans attendre (trame promise, 1.4).
- **Contexte dans l'objet `Thread`** : la `TrapFrame` de 176 octets du
  jalon 1.3. **`TSS.RSP0` est fixe par cœur** et désigne le haut de la
  **pile d'entrée** du cœur (page d'entrée, voir « Isolation des tables
  du noyau »), projetée dans les deux vues : une interruption venue du
  mode utilisateur y empile son cadre matériel (5 mots, plus le code
  d'erreur) ; le point d'entrée bascule `CR3` s'il le faut, recopie ces
  6 mots dans la `TrapFrame` du fil courant (projection physique), y
  pousse les registres, puis passe sur la pile du cœur. `RSP0` n'est
  plus réécrit au changement de fil. Un seul chemin pour les deux modes
  (qualité) ; coût : 6 mots recopiés par interruption venue du mode
  utilisateur.
- **`syscall`** : `IA32_EFER.SCE` (bit 0) ; `IA32_STAR` (0xC000_0081) :
  bits 47:32 = 0x08 (code du noyau, données en 0x10), bits 63:48 = 0x10
  (`SYSRET` : données utilisateur 0x18|3, code 0x20|3 — la GDT de 1.3) ;
  `IA32_LSTAR` (0xC000_0082) = point d'entrée, dans `.entry.text` ;
  `IA32_FMASK` (0xC000_0084) = 0x4_4700 (`TF`, `IF`, `DF`, `NT`, `AC`).
  `IA32_CSTAR` reste à 0 : le mode compatibilité n'existe pas
  (anti-objectif). Le point d'entrée fait `swapgs`, range le `rsp`
  utilisateur dans le bloc d'entrée (`gs:`), bascule `CR3` vers la vue
  du noyau en mode isolé (`rsp` sert de registre de travail), charge
  dans `rsp` la fin de la `TrapFrame` du fil (pointeur du bloc
  d'entrée), y range un cadre synthétique (`rcx` comme `rip`, `r11`
  comme `rflags`, sélecteurs utilisateur) et les registres, applique les
  protections d'entrée (« Exécution spéculative »), puis passe sur la
  pile du cœur. Aucune recopie sur ce chemin.
- **`GS`** : `IA32_GS_BASE` (0xC000_0101) = bloc d'entrée du cœur, qui
  pointe le bloc complet du cœur (`CpuLocal`, pris dans le tas **avant
  son gel** : le tas est figé au début d'`objects::init` depuis 0.4.7, et
  plus rien ne s'y alloue ensuite ; un bloc par processeur annoncé par la
  MADT, tous pris avant le gel, voir 1.8),
  `IA32_KERNEL_GS_BASE` (0xC000_0102) = 0 (le `GS` utilisateur, toujours
  nul). `swapgs` à l'entrée et à la sortie de chaque passage par
  l'anneau 3, décidé par le `CS` du cadre. Les gestionnaires à pile de
  secours (double faute, NMI, erreur machine) **n'emploient jamais `GS`**
  : ils n'ont pas besoin du bloc du cœur, ce qui écarte le cas d'une NMI
  arrivée entre `syscall` et `swapgs`.
- **Retour** : par `sysretq` quand le cadre vient de `syscall`, que
  `rcx` (le `rip` de retour) est canonique et sous `USER_TOP`, sinon par
  `iretq`. `SYSRET` lève `#GP` à l'anneau 0, **pile utilisateur déjà
  chargée**, si `rcx` n'est pas canonique (SDM, `SYSRET`, « 64-Bit Mode
  Exceptions ») : d'où le contrôle, et une seconde garde : **la dernière
  page sous 2⁴⁷ n'est jamais projetable** (`USER_TOP` =
  0x0000_7FFF_FFFF_F000), si bien qu'un `syscall` placé tout en haut ne
  peut pas rendre un `rcx` hors de la moitié basse. `r11` est assaini
  avant `sysretq` : `rflags` = (sauvé & 0x24_0DD5) | 0x202 (drapeaux
  arithmétiques, `TF`, `DF`, `AC`, `ID` gardés ; `IF` levé ; `IOPL`, `NT`,
  `RF`, `VM` à 0).
- **`FS_BASE` (N17)** : valeur de chaque fil gardée dans l'objet, écrite
  dans `IA32_FS_BASE` (0xC000_0100) au changement de fil si elle diffère
  de celle du cœur ; jamais relue depuis le matériel. `thread_set_tls`
  et `thread_create` refusent une base non canonique ou au-delà de
  `USER_TOP` (`InvalidArgument`) : `wrmsr` lèverait `#GP` dans le noyau.

### Isolation des tables du noyau (contre Meltdown)

- **Quand** : décidée une fois, au tout début de `kernel_main`, avant la
  construction des tables du noyau (`basalte-cpufeat`, verdict pur à
  partir des valeurs de `CPUID` et des MSR lus). **Mode isolé** sauf si
  le processeur est déclaré immunisé : `IA32_ARCH_CAPABILITIES` (MSR
  0x10A, présent si `CPUID.(7,0):EDX` bit 29) bit 0 `RDCL_NO` levé, ou
  fabricant AMD ou Hygon (toute famille). Source de la règle des
  fabricants : la liste blanche de Linux
  (`arch/x86/kernel/cpu/common.c`, `cpu_vuln_whitelist` : `VULNWL_AMD`
  et `VULNWL_HYGON` de toute famille portent `NO_MELTDOWN` ; la même
  fonction teste ensuite `ARCH_CAP_RDCL_NO`). Les autres fabricants
  (Intel sans `RDCL_NO`, Zhaoxin, Centaur, inconnu) : mode isolé. Ligne
  `cpu: kpti on (pcid)`, `cpu: kpti on (no pcid)`, `cpu: kpti off
  (rdcl_no)` ou `cpu: kpti off (amd)` ; avec une fonctionnalité de test
  qui force le mode, `(forced)` est ajouté. Aucune option ne désactive
  l'isolation dans `cargo xtask dist`.
- **Deux vues par espace d'adressage** : en mode isolé, la racine d'un
  espace est une **paire de pages alignée sur 8 Kio** (ordre 1 du
  buddy, débitée au compte du processus : +4 Kio par processus). Page
  paire : **vue du noyau** (moitié basse de l'utilisateur, entrées 256 à
  511 du noyau, comme en 1.4). Page impaire : **vue utilisateur**,
  entrées 0 à 255 identiques à celles de la vue du noyau (toute écriture
  d'une entrée de racine sous 256 écrit les deux pages : seul point du
  code des tables qui connaît les vues), entrées 256 à 510 vides, entrée
  511 = **arbre commun** des vues utilisateur, construit une fois au
  démarrage dans la réserve du noyau (au plus 16 pages ; 1.4). En mode
  immunisé, une seule page, ordre 0, comme en 1.4.
- **Ce que l'arbre commun projette, et rien d'autre** (toutes pages
  superviseur, `U/S` = 0, non globales sauf mention) :
  - `.entry.text` (section du noyau, alignée, au plus 2 pages, R-X,
    globale) : les 256 points d'entrée des vecteurs, le point d'entrée
    de `syscall` et les chemins de sortie, jusqu'au saut vers le code
    Rust du noyau, qui n'a lieu qu'après la bascule de `CR3` ;
  - la page de l'IDT (`.entry.idt` : 256 × 16 = 4 096 octets, seule dans
    sa page ; lecture seule dans les deux vues après son écriture au
    démarrage) ;
  - la page des **paramètres d'entrée** `ENTRY_PARAMS` =
    `CPU_ENTRY_BASE` = 0xFFFF_FFFF_E400_0000 (lecture seule dans les
    deux vues, écrite une fois par l'alias de la projection physique
    avant le premier passage en mode utilisateur) : drapeaux `kpti`,
    `pcid`, `verw`, `ibrs_entry`, `ibpb_entry`, `bhb_clear`, masque
    `NOFLUSH` à appliquer à `CR3` (1 << 63 avec PCID, 0 sans), et le mot
    de sélecteur (0x10) lu par `verw` ;
  - par cœur `i`, à `CPU_ENTRY_BASE + (i + 1) × 16 Kio` : page 0 **GDT
    et TSS** (lecture seule dans les deux vues ; `GDTR` désigne cet
    alias en lecture seule ; `ltr` est fait avant, avec `GDTR` sur
    l'alias inscriptible de la projection physique, parce qu'il écrit le
    bit « occupé » ; tous les descripteurs ont le bit « accédé » déjà
    levé, pour que le processeur n'écrive jamais la GDT) ; page 1 **page
    d'entrée**, inscriptible : bloc d'entrée de 64 octets au début
    (`rsp` utilisateur, fin de la `TrapFrame` courante, drapeau « vider
    le PCID utilisateur à la sortie », pointeur vers `CpuLocal`), pile
    d'entrée au-dessus jusqu'à la fin de la page (usage maximal environ
    128 octets : cadre matériel, deux registres de travail, cadre
    `iretq` recopié) ; pages 2 et 3 sans projection (gardes) ;
  - les trois piles de secours du cœur (région de 1.3, inchangée),
    inscriptibles : une NMI, une double faute ou une erreur machine peut
    arriver pendant que `CR3` désigne encore la vue utilisateur.
  Rien d'autre : ni la projection physique, ni le tas, ni le texte ou les
  données du noyau hors `.entry.*`, ni la pile du cœur, ni l'APIC.
- **Bascule de `CR3`** : vue utilisateur = vue du noyau + 0x1000 (bit 12)
  et, avec PCID, PCID utilisateur = PCID du noyau | 0x800 (bit 11) :
  entrer, c'est effacer les bits 11 et 12 et appliquer `NOFLUSH` ; sortir,
  c'est les lever (règle de Linux, `PTI_USER_PGTABLE_BIT` et
  `X86_CR3_PTI_PCID_USER_BIT`). Aucune lecture de mémoire n'est
  nécessaire pour calculer l'autre vue : les gestionnaires à pile de
  secours, qui n'emploient pas `GS`, savent basculer. Sans PCID, les
  bits 11:5 de `CR3` sont ignorés (SDM, pagination à 4 niveaux) et le
  même calcul vaut, sans `NOFLUSH`.
- **PCID** (`CPUID.1:ECX` bit 17 ; `INVPCID` : `CPUID.(7,0):EBX` bit 10),
  employé dans les deux modes dès qu'il existe (`CR4.PCIDE`, bit 17) :
  **cache de 8 PCID par cœur** (`basalte-uspace`, `PcidCache`, pur) ; un
  espace chargé sur le cœur y prend une case (PCID du noyau 1 à 8,
  utilisateur | 0x800), la plus ancienne étant reprise. Espace déjà en
  case : `CR3` écrit avec `NOFLUSH`, aucun vidage ; nouvelle case : écrit
  sans `NOFLUSH` (vide ce PCID) et le drapeau « vider le PCID utilisateur
  à la sortie » est levé. Entrée : toujours `NOFLUSH`. Sortie : `NOFLUSH`
  sauf si le drapeau est levé (il est alors baissé). Retrait d'une page
  utilisateur dans l'espace courant : `invlpg` (PCID du noyau) plus, en
  mode isolé, `INVPCID` de type 0 sur le PCID utilisateur, ou à défaut
  d'`INVPCID` le drapeau ; dans un espace en case mais non chargé : la
  case est invalidée (vidage à la prochaine reprise). Avec ce cache, le
  chemin rapide des messages (1.6) entre deux processus ne vide aucun
  TLB. **Sans PCID** : toute écriture de `CR3` vide le TLB hors entrées
  globales ; en mode isolé, chaque entrée et chaque sortie vident donc
  le TLB (texte et données du noyau ne sont pas globaux dans ce mode).
  Coût accepté, consigné ; tout processeur Intel accepté par Silex a
  PCID et `INVPCID` (SMAP, exigé, n'existe que depuis Broadwell), si
  bien que ce cas ne se voit que sous un modèle de QEMU sans `pcid`.
- **Entrées globales** : en mode isolé, aucune projection du noyau n'est
  globale hors de `.entry.text` (une entrée globale servirait la
  traduction depuis la vue utilisateur, depuis le TLB). En mode
  immunisé, la règle de 1.2 reste.
- **Chemins** :
  - *entrée par `syscall`* : ci-dessus ; entre `syscall` et la bascule,
    les interruptions sont masquées (`FMASK`), aucune faute n'est
    possible (seules des pages de l'arbre commun sont touchées) ;
  - *entrée par interruption ou exception venue de l'anneau 3* : cadre
    sur la pile d'entrée (`RSP0`), `clac`, `swapgs`, un registre de
    travail poussé sur la pile d'entrée, bascule de `CR3`, puis comme
    plus haut ; venue de l'anneau 0 (repos, seul cas où le noyau tourne
    interruptions permises) : `CR3` est déjà la vue du noyau, rien ne
    change ;
  - *piles de secours* (NMI, double faute, erreur machine) : `CR3` lu et
    gardé sur la pile de secours ; si le bit 12 est levé, bascule vers
    la vue du noyau ; à la sortie, `CR3` gardé rétabli (`NOFLUSH` avec
    PCID) ; toujours sans `GS` ;
  - *sortie* : registres rétablis depuis la `TrapFrame`, puis, sur la
    pile d'entrée, le seul état qui doit survivre à la bascule (cadre
    `iretq`, ou `rsp` utilisateur et un registre de travail pour
    `sysretq`) ; bascule vers la vue utilisateur ; registre de travail
    rétabli ; `swapgs` ; `verw` s'il y a lieu ; `sysretq` ou `iretq`.
- **SMEP, SMAP** : inchangés et complémentaires ; les pages de l'arbre
  commun sont superviseur, la vue utilisateur ne donne aucun droit de
  plus. La règle « `clac` à chaque entrée » s'applique aux points
  d'entrée de `.entry.text`.
- **Pile unique par cœur** : elle n'est projetée que dans la vue du
  noyau ; le noyau n'y passe qu'après la bascule. Le modèle à
  événements ne change pas.
- **Contrôle de la vue utilisateur** (toujours actif en mode isolé) : au
  démarrage, parcours complet de l'arbre commun — toute feuille présente
  doit tomber dans la liste permise ci-dessus (`basalte-uspace`,
  `entry_view_allowed`, pur), être superviseur, et seules les pages de
  `.entry.text` peuvent être exécutables ou globales ; à chaque
  `process_create`, entrées 256 à 510 de la vue utilisateur vides et
  entrée 511 égale à l'arbre commun. Échec : panique décrite
  `kpti: kernel page <adresse> visible in user view`. Ligne
  `kpti: user view holds <n> kernel pages, all in the entry area`.

### Exécution spéculative

Verdict de `basalte-cpufeat` (pur, testé sur l'hôte avec des jeux de
valeurs de `CPUID` et des MSR de processeurs réels relevés dans Linux).
Règle : **la sécurité l'emporte quand le coût est borné** ; chaque
exposition acceptée est nommée et écrite sur la ligne `spec:`.

| Famille | Décision | Coût | Mode |
|---|---|---|---|
| Spectre v1 (contournement de borne) | tout indice venu de l'espace utilisateur est **masqué après le contrôle de borne** : trait `IndexClamp` de `basalte-abi` (`fn clamp(i, len) -> Option<usize>`), mis en œuvre dans le noyau par `cmp ; sbb ; and` en `asm!` (le compilateur ne peut pas supprimer le masque en déduisant `i < len`), sur l'hôte par l'arithmétique. Points : numéro d'appel (ramené dans `[0, 80)` avant l'aiguillage), indice de poignée, nombre de poignées d'un message, numéro de cœur de `system_stats`. `lfence` après le `swapgs` conditionnel des entrées par interruption (variante « swapgs » : sans fabricant exempté, coût d'environ 10 cycles) | quelques cycles par appel | toujours |
| Spectre v2 (injection de cible de branchement), noyau | **IBRS amélioré** (`ARCH_CAPABILITIES` bit 1) ou **IBRS automatique** d'AMD (`CPUID 0x8000_0021:EAX` bit 8, `EFER` bit 21) levé une fois ; à défaut, **IBRS classique** : `SPEC_CTRL.IBRS` (MSR 0x48, bit 0) levé à chaque entrée depuis l'anneau 3, avant le premier branchement indirect, et baissé à la sortie ; à défaut d'IBRS : exposition nommée (`v2 exposed`). Les **retpolines sont exclues** : `-Zretpoline` n'existe qu'en Rust instable (livre « Unstable Book », drapeau sans suivi de stabilisation) | IBRS classique : deux `wrmsr` par passage, ordre de 100 à 300 ns par appel, à mesurer | toujours |
| Spectre v2, entre processus | **IBPB** (`IA32_PRED_CMD`, MSR 0x49, bit 0) quand un cœur repasse en mode utilisateur dans un espace différent du dernier espace utilisateur qu'il a exécuté (le repos ne compte pas), chemin rapide des messages compris ; **remplissage du RSB** (32 appels) à chaque changement d'espace, IBPB ne garantissant pas le vidage du RSB (Linux, `X86_FEATURE_IBPB`) | IBPB : de quelques centaines à quelques milliers de cycles selon le processeur, deux par aller-retour de message ; RSB : environ 30 ns | toujours |
| Injection d'historique (BHI) | si Intel avec IBRS amélioré et sans `BHI_NO` (`ARCH_CAPABILITIES` bit 20) : `SPEC_CTRL.BHI_DIS_S` (bit 10) si annoncé, sinon boucle de purge de l'historique à l'entrée de `syscall` | boucle : environ 100 cycles par appel | toujours |
| Retours mal prédits (Retbleed, SRSO d'AMD) | Intel concerné sans IBRS amélioré : couvert par l'IBRS classique. AMD familles 0x17 et 0x19 sans `SRSO_NO` ni `SRSO_USER_KERNEL_NO` (`CPUID 0x8000_0021:EAX` bits 29 et 30) : **IBPB à chaque entrée depuis l'anneau 3** (`ibpb_entry`), seule protection possible sans les « thunks » de retour, qui exigent un drapeau instable du compilateur | lourd : un IBPB par appel système, à mesurer ; la cible de 1 µs n'est pas jugée sur ces processeurs | toujours |
| Meltdown | isolation des tables du noyau, ci-dessus | voir 1.6 | — |
| L1TF | **une entrée de table non présente vaut 0 en entier** : aucune adresse physique ne reste dans une entrée retirée, protégée sans droit ou promise (la trame promise est dans la liste de la `Memory`, pas dans l'entrée) ; invariant tenu par le seul module qui écrit les entrées, testé | nul | toujours |
| MDS, TAA, données périmées des E/S, RFDS | **`verw`** sur le mot de sélecteur des paramètres d'entrée, dernière instruction avant `sysretq` ou `iretq` vers l'anneau 3 (piles de secours comprises), si `CPUID.(7,0):EDX` bit 10 (`MD_CLEAR`) et pas `MDS_NO` (`ARCH_CAPABILITIES` bit 5) ; concerné sans `MD_CLEAR` (microcode absent) : exposition nommée (`mds exposed`) | quelques centaines de cycles par retour, à mesurer | toujours |
| Contournement de stockage (SSB, Spectre v4) | **exposition acceptée et nommée** (`ssb exposed`), sauf `SSB_NO` (`ARCH_CAPABILITIES` bit 4, ou AMD `CPUID 0x8000_0008:EBX` bit 26). Raison : `SSBD` global ralentit tout le code de quelques pour cent sans borne par événement ; l'attaque vise une barrière logicielle au sein d'un même espace, et l'étape 1 ne fait tourner aucun code étranger dans le même processus qu'un secret. Un attribut par processus viendra avec le premier compilateur à la volée (navigateur, hors étape 1) | — | — |
| Familles réglées par le seul microcode (GDS, SRBDS…) | **exposition acceptée** si le micrologiciel n'a pas chargé le microcode ; Silex ne charge pas de microcode à l'étape 1 | — | — |
| Frères SMT | jalon 1.8 | — | — |

Ligne, après `cpu:` : `spec: v2 <eibrs|autoibrs|ibrs|exposed>, ibpb
<on|absent>, mds <verw|immune|exposed>, ret <ok|ibpb-entry|exposed>,
bhi <immune|hw|loop>, ssb <immune|exposed>`. Sous la fonctionnalité
`bench`, le noyau mesure au démarrage 1 000 fois chaque primitive et
écrit `spec: cost ibpb <n> ns, verw <n> ns, cr3 <n> ns, ibrs <n> ns`. (Amendé en 0.4.53 : `absent` pour une primitive non offerte ou non
employée ; `ibrs` mesure la paire lever-rendre. La même fonctionnalité
donne `rdi` = 2 à l'`init` de test, qui écrit `bench: null call <n> ns,
thread switch <n> ns, process switch <n> ns` ; scénarios `bench`,
`bench-kpti` et `bench-flat`, seuls sur le banc, bornes larges valables
sans KVM ; chiffres sous KVM consignés dans le guide du développeur.)

### Mémoire utilisateur

- **Disposition** (`basalte-uspace`) : `[USER_MIN, USER_TOP)` avec
  `USER_MIN` = 0x1_0000 (les 64 premiers Kio jamais projetés : un
  pointeur nul déréférencé, même décalé, est une faute) et `USER_TOP`
  ci-dessus. Une plage est valide si `adresse + longueur` ne déborde pas
  et reste dans ces bornes ; longueur 0 permise.
- **Copies** : `copy_from_user`, `copy_to_user`, `read_user_u32` (attente
  par adresse) : plage validée, puis `stac ; rep movsb ; clac`. Une faute
  sur l'instruction de copie est rattrapée par une table d'exceptions
  (adresse de l'instruction → adresse de reprise) : page paresseuse
  permise → prise et reprise ; sinon `BadAddress`. Aucune autre
  instruction du noyau ne lit l'espace utilisateur (SMAP le garantit).
- **Travail borné par appel** (suite de `MAX_MAP_PAGES` de 1.4) : en 1.4,
  `memory_map`, `memory_unmap` et `memory_protect` couvrent au plus 512
  pages par appel parce que les pages sont présentes dès la projection.
  Avec les pages prises à la demande, cette borne limite la longueur
  d'une projection, pas le travail : une réservation de 4 Gio
  demanderait 2 048 appels et 2 048 enregistrements, chacun parcourant
  toute la liste des projections sous le verrou. Décision pour 1.5 :
  une projection paresseuse n'écrit aucune entrée de page, sa longueur
  n'est bornée que par l'espace utilisateur ; ce qui est borné par appel,
  c'est le travail : au plus 512 entrées de page écrites ou effacées et
  au plus 512 pages de tables parcourues (coût réel, constant : jusqu'à
  environ 1 M lectures de mots avec la relecture des tables vidées, et
  un passage sur au plus 4 096 projections ; doc de `walk`, 0.4.71) ;
  `memory_protect` et
  `memory_unmap` d'une plage plus longue s'arrêtent à cette borne et
  rendent le nombre de pages traitées, l'appelant reprend à la suite ; les projections d'un
  processus sont rangées dans une table triée par adresse (fait en
  0.4.26 : tableau des enregistrements dans au plus 8 pages de 512 mots
  débitées au processus, recherche par dichotomie
  `basalte_uspace::lower_bound` ; l'insertion et le retrait déplacent la
  suite de la table, au plus 4 096 mots : plus léger qu'un arbre B, et
  borné) ; un processus a au plus
  `MAX_MAPPINGS` = 4 096 projections (au-delà `Exhausted`), chacune
  débitée à son compte. Preuves : une projection de 4 Gio en un appel,
  sans entrée écrite ; 4 096 projections puis la 4 097e refusée ;
  compteur de travail du noyau de test (`TestMachine`) : jamais plus de
  512 entrées écrites par appel, quel que soit le nombre de projections ;
  recherche dans 4 096 projections en au plus 13 comparaisons (4 097
  réponses possibles : ⌈log2 4097⌉ = 13 ; le « 12 » d'origine était
  impossible).
- **Pages prises à la demande** : une faute de page utilisateur dans une
  projection d'une `Anonymous` dont la page n'a pas encore de trame et
  dont les droits permettent l'accès → trame mise à zéro, rangée dans la
  liste de la `Memory`, projetée ; sinon le processus meurt (cause
  `Fault`, vecteur et adresse gardés pour `process_status`). C'est ce
  qui donne les espaces de plusieurs Gio de l'étape 5 sans les remplir.
- **Projections exécutables** (règle de 1.2, 6.3) : une projection avec
  `EXECUTE` **scelle** la `Memory` : refusée (`Busy`) si une projection
  inscriptible de ses trames existe — dans n'importe quel processus et par
  n'importe quelle fenêtre : la source anonyme tient un compte de ses
  projections inscriptibles (`M_WRITERS`), tenu par `memory_map`,
  `memory_protect` (passage de R à RW et retour, page par page : chaque
  projection compte ses pages inscriptibles, la source compte les
  projections qui en ont au moins une), `memory_unmap` et
  `drop_address_space` ; le sceau se pose sur la source (fait en 1.4) et
  n'est accepté que si ce compte est nul. Preuves : P projette RW une
  fenêtre W de la source S, Q projette S en RX : refusé (`Busy`) ; P
  repasse W en R par `memory_protect` : accepté ; l'oracle de la
  propriété des poignées vérifie à chaque pas que le compte égale le
  nombre de projections ayant une page inscriptible. (Non ajouté en
  1.4 : la protection page par page en ferait un état que rien ne lit
  avant le sceau de 1.5, et la liste des projections est refaite ici.)
  Ensuite toute projection ou protection avec `WRITE` est refusée
  (`AccessDenied`). `rt::dl` (étape 5) écrit donc par une projection RW,
  la retire, puis projette RX. Fait en 0.4.26 ; une `ReadOnlyRam` est
  scellée dès sa naissance (0.4.27). Fait en 0.4.29 (reporté en 0.4.27) :
  au sceau, posé **avant** la projection exécutable, toutes les pages de
  la source anonyme sont prises et l'alias de chacune passe en lecture
  seule (`Machine::seal_frame` ; page de 2 Mio découpée en pages de
  4 Kio, table prise à l'allocateur de trames, jamais refusionnée ;
  `invlpg` puis `pcid::kernel_mapping_changed`) ; si une table manque,
  les alias déjà scellés sont rendus, rien n'est projeté
  (`OutOfMemory`) — depuis 0.4.42, sceau borné par appel et repris, sans
  rendre les alias (tâche 7). À la mort de la mémoire, l'alias redevient
  inscriptible (`Machine::unseal_frame`), la trame est mise à zéro puis
  rendue. Autotest à chaque démarrage, scénario `seal-alias`.
- **Placement aléatoire** : le noyau ne fournit aucun générateur aux
  processus (voir la conception d'ensemble : pas de cryptographie dans le
  noyau). Pour `init`, il tire ses adresses de `rdrand` (dix essais) ;
  sans `rdrand`, du TSC, avec la ligne `aslr: no rdrand, weak entropy`.
  Image à une base alignée sur 2 Mio dans `[4 Gio, 64 Gio)`, pile de
  256 Kio sous une page de garde dans `[64 Gio, 128 Gio)`, tampon de
  messages à part. Les processus suivants sont placés par leur créateur
  (`silex-spawn` à l'étape 3 emploie `rdrand` en mode utilisateur).

### Image de démarrage et chargement d'`init`

- **`\silex\boot.img`** sur la partition, construite par `xtask` :
  en-tête de 64 octets (`SILEXIMG`, version, nombre d'entrées, longueur),
  puis 64 entrées au plus de 64 octets (nom ASCII de 32 octets, décalage
  aligné sur 4 Kio, longueur) ; l'entrée 0 s'appelle `init`. Le chargeur
  la lit entière en pages `LOADER_DATA` et transmet adresse et longueur
  dans `BootInfo` (version 8). Le noyau la vérifie comme le `BootInfo`
  (pages projetées, bornes, entrées dans l'image, sans chevauchement) et
  garde ses pages réservées.
- **Heure (N5)** : le chargeur appelle `GetTime` juste avant de sortir
  des services de démarrage, lit le TSC aussitôt après, et transmet
  secondes Unix, nanosecondes et TSC ; un fuseau `EFI_UNSPECIFIED_TIMEZONE`
  est pris pour UTC. Échec de `GetTime` : champ marqué absent,
  `clock_now(Utc)` rend `NotSupported`.
- **Chargement d'`init` par le noyau** : seul binaire que le noyau
  charge jamais. `basalte-elf` valide. Segments en lecture seule (texte,
  données constantes) : projetés **directement depuis les pages de
  l'image de démarrage**, sans copie (décidé en 0.4.27 : plus léger, et
  les trames sont partagées), par une `ReadOnlyRam` ; trois conditions,
  tenues et testées : (a) l'image ne gagne jamais de projection
  inscriptible, dans aucun processus (`ReadOnlyRam` refusée en écriture
  par son genre, scellée dès sa naissance, `M_WRITERS` nul ; test
  `read_only_ram_is_sealed_from_birth…`) ; (b) l'alias de l'image dans la
  projection physique du noyau est en lecture seule (posé par le
  chargeur, qui passe l'image en plage non inscriptible à
  `map_physical_memory` ; vérifié page par page par le noyau, panique
  `boot image: writable alias at …` ; prouvé par le scénario
  `exec-alias`) ; (c) le mécanisme général d'une mémoire anonyme
  (projeter RW, retirer, sceller en projetant RX) existe et est testé
  (0.4.26). Segments inscriptibles : une `Memory` par segment (débitée
  au compte d'`init`), copie par la projection physique, relocations
  `RELATIVE` appliquées, `RELRO` remis en lecture seule ;
  pile, tampon de messages, fil initial avec `rdi` = 0. (Amendé en 0.4.51 :
  le tampon de messages est une page projetée sous la page de garde de la
  pile, dans la plage de la pile, tenue par le fil initial comme par
  `thread_create` ; son adresse arrive dans `rsi`.) `init` reçoit le
  compte racine (toutes les trames libres moins la réserve), la bande
  `kernel` et ses capacités de départ aux indices figés (conception d'ensemble) : 1 lui-même, 2 racine des périphériques, 3 arène DMA,
  4 tampon d'affichage, 5 racine des interruptions, 6 image de démarrage
  (`ReadOnlyRam`, `READ` et `MAP`). Une variable thread-local (`PT_TLS`)
  dans `init` est refusée : `init` n'en a pas besoin.
- **Mesure** : ligne `user: init entered at <n> ms` (TSC depuis l'entrée
  du noyau ; firmware et chargeur non comptés), écrite juste avant le
  premier `sysretq`. Cible de la conception : moins de 100 ms jusqu'au
  premier processus.

### Processus et fils

- **États d'un processus** : `Created` → `Running` (`process_start`) →
  `Dying` (sortie, mort tuée ou faute : plus aucun fil élu) → `Dead`
  (démontage fini). L'objet reste lisible par `process_status` tant
  qu'une poignée le désigne.
- **Démontage incrémental** : le démontage d'un processus (poignées
  fermées, projections retirées, trames rendues) est une liste de travail
  par cœur, servie par pas de 64 unités à chaque décision de
  l'ordonnanceur, à chaque battement (même quand le fil courant reprend :
  un fil qui calcule sans appel ne l'arrête pas, depuis 0.4.62) et au
  repos ; le fil courant d'un processus mourant cède au battement.
  Raison : le noyau n'est pas préemptible ;
  un démontage de 8 Gio d'un seul tenant bloquerait les battements des
  dizaines de millisecondes. La **notification de fin** est envoyée à
  `Dead`, quand le quota est revenu au parent (un superviseur qui relance
  aussitôt trouve son quota).
- **Notification de fin** : `process_create(quota, bande, notif, bits)` lie
  au plus une `Notification` (droit `SEND`) et le masque de bits à
  signaler. Cause et code dans `process_status` : `Exited(code)`,
  `Killed` (code `KILLED`), `Fault` (code `FAULT`, vecteur et adresse).
  Codes réservés dans `basalte-abi` : 0 succès, 1 échec, `PANIC` =
  0xFFFF_FF01, `OUT_OF_MEMORY` = 0xFFFF_FF02, `KILLED` = 0xFFFF_FF03,
  `FAULT` = 0xFFFF_FF04 (étape 3, 4.4). La fin du dernier fil est
  `Exited(0)`.
- **`process_kill` des descendants (N8)** : le processus visé passe à
  `Dying`, marqué tué avec son sous-arbre ; son démontage commence par
  ses enfants, qu'il tue (une unité par enfant), et chacun tue les siens
  à son tour : travail constant par appel, pas de récursion sur la pile
  du cœur (amendé en 0.4.43 : jusque-là, l'appel parcourait tout le
  sous-arbre). Quand un processus se termine, **ses enfants sont
  rattachés à son parent** (au début de son démontage) : un superviseur qui tue `devmgr` tue aussi
  les pilotes lancés par un intermédiaire déjà mort (risque R4 de
  l'étape 2).
- **`process_grant(proc, h, droits)` (N8)** : `MANAGE` sur `proc` à
  l'état `Created` (`BadState` sinon), `DUPLICATE` sur `h`, droits inclus
  dans ceux de `h` ; l'étiquette est gardée ; rend l'indice dans la table
  de l'enfant. `memory_map` dans un enfant est permis à tout état à qui
  tient `MAP` **et** `MANAGE` sur lui (`MANAGE` ne comprend pas `MAP` ;
  les tables et l'enregistrement sont payés par l'enfant, et débiter un
  autre compte que le sien exige `MANAGE` : règle de 1.4, depuis 0.4.5,
  conception 4.4). `memory_unmap` et `memory_protect` chez l'enfant
  exigent `MAP`.
- **`thread_create(proc, spec)`** : `spec` pointe un `ThreadSpec`
  `#[repr(C)]` de 64 octets copié puis validé : version (1), `entry`,
  `stack`, `fs_base`, `arg` (rendu dans `rdi`), tampon de messages
  (`Memory` avec `READ`, `WRITE`, `MAP`, indice de page : le noyau garde
  l'objet et la page, prise aussitôt), notification de fin du fil et ses
  bits (ce qui manquait à `std::thread::join` : le noyau signale quand le
  fil ne touche plus sa pile). Droits : `MAP` si `proc` est l'appelant
  lui-même (poignée d'indice 1), `MANAGE` sinon. Fil et zone XSAVE
  débités au compte de `proc`. Dans un processus `Created`, le fil attend
  `process_start`.
- **`Notification`** (créées à ce jalon et non à 1.6 : la fin d'un
  processus en a besoin) : mot de 64 bits ; `notify` (`SEND`) y ajoute
  des bits ; `wait` (`RECEIVE`) rend et efface tous les bits, ou bloque ;
  plusieurs fils en attente sont servis dans l'ordre d'arrivée, chacun
  recevant tous les bits présents à son réveil. La liaison à une
  `Endpoint` arrive en 1.6.

### Ordonnanceur (`basalte-sched`)

- **Bandes (N16)** : 0 `kernel` (réservée à `init` et à ce qu'il lance
  dans cette bande), 1 `services`, 2 `session`, 3 `applications`.
  `process_create` exige une bande de numéro supérieur ou égal à celle de
  l'appelant (`AccessDenied`) ; les fils ont la bande de leur processus.
- **Une file par bande et par cœur**, tourniquet d'un battement (10 ms) à
  bande égale ; la bande la plus prioritaire non vide gagne. Un réveil
  qui rend prêt un fil d'une bande plus prioritaire que le fil courant
  lève `need_resched`, servi au retour vers le mode utilisateur. Pas
  d'héritage de priorité (la règle d'attente vers le bas évite
  l'inversion entre services).
- **Groupes de budget (N13)** : chaque processus appartient à un groupe ;
  le groupe racine est illimité ; un enfant rejoint le groupe de son
  créateur. `process_set_budget(proc, temps, période)` (`MANAGE`, `proc`
  à `Created`) crée un groupe pour `proc` et ses futurs descendants ;
  refusé (`AccessDenied`) si l'appelant est lui-même dans un groupe
  limité. Bornes : période de 100 ms à 10 s, temps de 10 ms à 64 fois la
  période (somme sur les cœurs). Temps compté au TSC à chaque changement
  de fil et à chaque battement ; un groupe épuisé sort ses fils des files
  jusqu'à la période suivante, vérifiée au battement ; chaque mise en
  attente est comptée (N11). Précision : 10 ms.
- **Roue des échéances** : 256 cases d'un battement par cœur, fils
  chaînés par leur échéance ; insertion et retrait en O(1) ; à chaque
  battement, la case courante est parcourue et les fils dont l'échéance
  est atteinte sont réveillés avec `TimedOut`. Une échéance n'est jamais
  servie en avance, au plus un battement en retard. Échéance 0 = ne pas
  attendre (`WouldBlock`), `u64::MAX` = pas d'échéance.
- **Attente par adresse (N18)** : `futex_wait(adresse, valeur, échéance)`
  exige une adresse alignée sur 4 (`InvalidArgument`), lit le mot par
  `read_user_u32`, rend `WouldBlock` s'il diffère, sinon bloque ;
  `futex_wake(adresse, n)` réveille au plus `min(n, 64)` fils dans
  l'ordre d'arrivée et rend leur nombre. Clé exacte = (espace, adresse
  virtuelle) ; un processus = un espace : rien n'est partagé entre
  processus. Seaux : une page de 512 têtes de liste par processus, prise
  au premier `futex_wait` qui attend et débitée au processus, rendue à
  son démontage. Chaque clé porte sa propre file de fils (la clé est son
  premier fil). Parcours des clés d'un seau borné à 64 par appel, avec
  reprise (résultat partiel, l'enveloppe de `basalte-sys` boucle). La
  lecture et la mise en attente sont atomiques parce que tout appel passe
  sous `KERNEL` (sur plusieurs cœurs en 1.8, `futex_wake` prend le même
  verrou).
- **Temps (N5, N11)** : `clock_now(Monotonic)` = nanosecondes depuis
  l'entrée du noyau, `(tsc − tsc₀) × 10⁹ / tsc_hz` en 128 bits ;
  `clock_now(Utc)` = heure de `BootInfo` + écoulé. Temps de processeur
  par fil et par processus, temps de repos par cœur. `system_stats(root,
  cpu)` (`READ` sur la racine des interruptions) : trames libres et
  totales, repos du cœur, cœurs en service.

## Appels système introduits

`process_grant` (21), `process_start` (22), `process_exit` (23),
`process_kill` (24), `process_status` complet (25), `process_set_budget`
(26), `thread_create` (28), `thread_set_tls` (29), `thread_exit` (30),
`thread_yield` (31), `notification_create` (50), `notify` (52), `wait`
(53, avec échéance), `futex_wait` (55), `futex_wake` (56), `clock_now`
(70), `system_stats` (71), `debug_write` (72, fonctionnalité
`debug-syscalls`, absente de `cargo xtask dist`) ; `process_create` (20)
prend désormais sa notification de fin ; `memory_map` et `memory_protect`
acceptent `EXECUTE`. Registres, droits et erreurs : conception d'ensemble.

## Ajouts au noyau livrés

| N° | Interface exacte |
|---|---|
| N5 | `BootInfo` v8 (`utc_seconds: i64`, `utc_nanos: u32`, `utc_tsc: u64`, drapeau de présence) ; `clock_now(kind)` → ns (`kind` 0 `Monotonic`, 1 `Utc`) |
| N8 | `process_grant(proc, h, droits) → indice` ; `memory_map` dans un enfant ; `process_kill` du sous-arbre, enfants d'un mort rattachés au grand-parent |
| N11 | `process_status(proc)` : état et cause, code ou adresse de faute, pages, limite, ns de processeur, mises en attente ; `system_stats(root, cpu)` |
| N13 | `process_set_budget(proc, temps_ns, période_ns)` |
| N16 | `process_create(quota, bande, notif, bits)`, bande ≥ celle du créateur |
| N17 | `ThreadSpec.fs_base`, `thread_set_tls(base)`, `FS_BASE` sauvé et restauré |
| N18 | `futex_wait(adresse, valeur, échéance)`, `futex_wake(adresse, n) → n réveillés` |

## Sortie série attendue

`boot: ok` disparaît : après `caps: ok` (1.4), le noyau lance `init`.

```
caps: ok
cpu: smep smap, xsave <n> bytes
cpu: kpti <on|off> (<raison>)
spec: v2 <…>, ibpb <…>, mds <…>, ret <…>, bhi <…>, ssb <…>
kpti: user view holds <n> kernel pages, all in the entry area
user: init entered at <n> ms
init: started
sched: alternated 3 times
tls: ok
fpu: ok
futex: 2 woken
clock: utc <secondes>
vm: <n> MiB mapped, first and last page touched
kill: tree of 2 killed
fault: probe killed (page fault at 0x0)
fault: probe killed (stack overflow at 0x<adresse>)
fault: probe killed (kernel read at 0xffffffff80000000, <not present|protection>)
abi: hostile arguments refused
init: all checks passed
```

`cpu:` donne aussi `umip` s'il est actif et la taille de la zone XSAVE.
La ligne `kpti: user view…` n'existe qu'en mode isolé. La sonde de
lecture du noyau lit `KERNEL_BASE` : en mode isolé la faute est
`not present` (la page n'existe pas dans la vue utilisateur), en mode
immunisé `protection` (présente, superviseur) ; `xtask` exige le mot qui
correspond à la ligne `cpu: kpti`.
Les lignes `init:` à `abi:` sont écrites par l'`init` de test et ses
sondes, par `debug_write`. Quand `init` se termine avec le code 0, le
noyau arrête QEMU avec le code de succès ; avec tout autre code ou sur
une faute d'`init` : `kernel: init exited (<cause>)`, code d'échec.

**Amendé en 0.4.52** (tâche 10). Lignes réelles, dans l'ordre : `init:
started`, puis les lignes des tâches 6 à 9 (`pcid:`, `fault: faulty child
…`, `sched:`, `tls:`, `fpu:`, `clock:`, `wait:`, `idle:`, `futex: 2 woken by
one wake, refusals and deadline checked`, `lazy:`, `big:`, `resched:`,
`tree: kill took the subtree, …` — elle remplace `kill: tree of 2
killed`), `calls: …` (appels du jalon 1.4 servis depuis l'anneau 3,
0.4.51), les trois `fault: probe killed (…)`, `vm: <n> MiB mapped, first
and last page touched`, `abi: hostile arguments refused`, `init: all
checks passed` ; le noyau écrit ensuite `pcid: <n> reloads after an
inactive unmap, all flushed`. Écarts : (1) les sondes ne sont pas un
second programme `probe` de l'image de démarrage (`init` devrait alors
charger un ELF, travail du jalon 1.7) mais du code indépendant de sa
position copié par `init` dans un processus enfant, comme les enfants des
tâches 6 et 8 ; (2) `process_status` rend l'octet bas du code d'erreur de
l'exception (bits 24–31 de `rdi`) : c'est lui qui distingue `not present`
de `protection` et l'écriture de la pile qui déborde ; (3) le texte
d'entrée du noyau est placé à la fin du texte et non au début : au début,
la page `KERNEL_BASE` était le texte d'entrée, présent dans la vue
utilisateur, et la sonde y voyait `protection` en mode isolé ; (4) `vm:`
projette min(4 Gio, trois quarts des trames libres) et non la moitié :
avec 8 Gio, la moitié des trames libres fait 4069 Mio, sous les 4096
exigés ; (5) le mot de la sonde du noyau est vérifié par `xtask` d'après
la ligne `cpu: kpti` qui la précède, dans tout scénario
(`kernel_probe_mismatch`) ; (6) les scénarios `budget-kpti` et
`budget-flat` passent l'épreuve des budgets dans les deux modes forcés,
les autres lignes à code utilisateur l'étant déjà par `kpti-on`,
`kpti-nopcid` et `kpti-off`.

## Preuves

- **Hôte et Miri** : `basalte-cpufeat` (chaque refus, `XCR0` sans AVX,
  sans XSAVEOPT ; verdicts d'isolation et de spéculation sur des jeux de
  valeurs : Intel sans `ARCH_CAPABILITIES`, Intel avec `RDCL_NO`, AMD
  familles 0x17, 0x19 et 0x1A, Hygon, fabricant inconnu, IBRS amélioré
  sans `BHI_NO`, `MD_CLEAR` absent) ; `basalte-abi` (`IndexClamp` : bornes,
  `len` 0, `i` = `usize::MAX`) ; `basalte-uspace` (`PcidCache` : reprise de
  la plus ancienne, case invalidée, drapeau de vidage ;
  `entry_view_allowed` : chaque région permise, une page de part et
  d'autre refusée) ; `basalte-uspace` (plages au bord de
  `USER_MIN`, de `USER_TOP`, débordement, longueur 0 ; table des
  projections : chevauchement refusé, découpe d'un retrait partiel,
  recherche) ; `basalte-sched` (bandes, tourniquet, préemption, budget :
  épuisement, période suivante, imbrication refusée, roue : jamais en
  avance, au plus un tour de retard, retrait ; seaux : ordre d'arrivée,
  `n` borné) ; `basalte-elf` (PIE valide, relocation inconnue refusée,
  `RELATIVE` hors segment refusée, W+X refusé, pile exécutable refusée) ;
  `basalte-bootimg` (image tronquée, entrée qui déborde, chevauchement,
  nom non ASCII) ; `basalte-boot-info` (conversion `EFI_TIME`, années
  bissextiles, fuseau non spécifié).
- **Ce que prouvent les sondes** (scénario `boot`) : `sched:` deux
  processus qui ne cèdent jamais la main partagent une page et voient
  chacun le compteur de l'autre avancer trois fois (un ordonnanceur non
  préemptif ne rend jamais la main : délai dépassé) ; `tls:` `fs:0` lu
  dans deux fils, puis après `thread_set_tls` et des changements de
  fil ; `fpu:` deux processus gardent `xmm0`/`ymm0` différents à travers
  la préemption (une sauvegarde absente mélange leurs valeurs) ;
  `futex:` deux fils endormis, réveillés par un seul `futex_wake(…, 2)`
  qui rend 2 ; `clock:` `xtask` vérifie l'heure à une heure près de
  celle de l'hôte ; `vm:` une `Memory` de min(4 Gio, moitié de la
  mémoire libre) projetée, première et dernière page touchées ; `kill:`
  `init` tue A, dont l'enfant B meurt aussi (les deux notifications de
  fin arrivent) ; `fault:` déréférence de 0 puis débordement de la pile
  d'une sonde : `init` lit la cause et l'adresse, le système continue ;
  `abi:` pointeurs dans la moitié haute, `ThreadSpec` à `entry` non
  canonique, projection de la page sous `USER_TOP`, `fs_base` non
  canonique, droits inventés : chacun rend son erreur et le noyau ne
  panique pas.
- **Scénarios QEMU**, avec et sans KVM :

| Scénario | Ce qu'il prouve | Comment une mise en œuvre fausse échoue |
|---|---|---|
| `boot` (modifié) | les lignes ci-dessus dans l'ordre, puis arrêt en succès | une sonde qui échoue écrit `FAILED` (texte interdit) ; un noyau qui panique : `panic:` |
| `big-memory` (modifié) | `vm: 4096 MiB mapped…` avec 8 Gio | moins de 4096 : attente non satisfaite ; page promise sans trame : panique |
| `budget` (nouveau, exécuté seul) | une sonde à 20 ms par 100 ms tourne 1 s d'horloge : `budget: <n> ms of cpu in 1000 ms, throttled <k> times`, `n` entre 150 et 260, `k` ≥ 8 | budget ignoré : `n` ≈ 1000 ; jamais rendu : `n` < 150 |
| `smep` (fonctionnalité `selftest-smep`) | le noyau appelle une page exécutable d'`init` : faute décrite `instruction fetch`, `protection violation` | sans SMEP, le code utilisateur s'exécute : ligne `smep: NOT ENFORCED` |
| `smap` (fonctionnalité `selftest-smap`) | le noyau lit une page d'`init` hors de `usercopy` : faute décrite `read`, `protection violation` | sans SMAP : `smap: NOT ENFORCED` |
| `exec-alias` (fonctionnalité `selftest-exec-alias`) | le noyau écrit par la projection physique dans une trame du texte d'`init` : faute décrite `write`, `protection violation` | alias resté inscriptible : `exec-alias: STILL WRITABLE` |
| `no-smap` (`-cpu …,-smap`) | refus décrit `unsupported CPU: no SMAP`, code d'échec | démarrage poursuivi : `init: started` interdit |
| `no-xsave` (`-cpu …,-xsave`) | refus décrit `unsupported CPU: no XSAVE` | idem |
| `kpti-forced` (fonctionnalité `test-kpti-on`) | sur tout processeur : `cpu: kpti on (forced, …)`, ligne `kpti: user view holds <n> kernel pages, all in the entry area` (le parcours de la vue utilisateur d'`init` n'a trouvé que l'arbre commun), sonde de lecture du noyau tuée avec `not present`, puis toutes les lignes du scénario `boot` | noyau resté dans la vue utilisateur : `protection` au lieu de `not present`, ou panique `kpti: kernel page … visible` ; bascule de `CR3` fausse : triple faute (QEMU s'arrête sans ligne `init: all checks passed`) ; PCID utilisateur non vidé : la sonde `vm:` ou `fault:` lit une ancienne traduction et écrit `FAILED` |
| `kpti-nopcid` (`test-kpti-on`, `-cpu …,-pcid`) | même chose sans PCID : `cpu: kpti on (forced, no pcid)` | idem |
| `kpti-off` (fonctionnalité `test-kpti-off`) | mode immunisé forcé : `cpu: kpti off (forced)`, faute `protection` | chemin immunisé cassé : mêmes échecs que `boot` |

  **Deux modes pour tout** : `cargo xtask test` exécute chaque scénario
  ordinaire de ce jalon et des suivants deux fois, avec `test-kpti-on` et
  avec `test-kpti-off` (suffixes `@kpti` et `@flat` dans le rapport) ;
  le mode naturel du processeur est en plus celui du scénario `boot` sans
  fonctionnalité. Les fonctionnalités `test-kpti-*` sont refusées par
  `cargo xtask dist` (comme `debug-syscalls`). Les scénarios existants
  qui attendaient `boot: ok` attendent désormais `init: all checks
  passed`.

## Tâches

1. `basalte-cpufeat` ; SMEP, SMAP, UMIP, XSAVE (gabarit, `XCR0`), refus ;
   ligne `cpu:` ; scénarios `no-smap`, `no-xsave`.
2. Bloc par cœur sous `GS` ; MSR de `syscall` ; points d'entrée et de
   sortie (`syscall`, interruptions et exceptions depuis l'anneau 3,
   `clac`, `swapgs`, contrôle de `rcx`) dans `.entry.text`, pile
   d'entrée et `RSP0` fixe ; `basalte-uspace` (plages) ; `usercopy` avec sa
   table d'exceptions ; `IndexClamp` et `lfence` après `swapgs`.
3. Isolation des tables du noyau : verdict de `basalte-cpufeat`, paires de
   racines, arbre commun et page des paramètres d'entrée, GDT en lecture
   seule, bascules de `CR3` (entrées, sorties, piles de secours), entrées
   non globales, `PcidCache`, contrôle de la vue utilisateur ; protections
   spéculatives (IBRS, IBPB, RSB, BHI, `verw`, entrées nulles) ; lignes
   `cpu: kpti`, `spec:`, `kpti:` ; fonctionnalités `test-kpti-on` et
   `test-kpti-off`, refus dans `dist` ; `xtask` exécute les scénarios
   dans les deux modes.
4. `basalte-bootimg`, `basalte-elf` (PIE), `BootInfo` version 10 (image,
   UTC ; la 8 et la 9 sont prises par 1.4 : genre `Firmware` en 0.4.1,
   genre de la mémoire réservée par le micrologiciel en 0.4.12) dans le
   chargeur et le noyau ; `xtask` construit `user/*` et l'image ;
   `user/sys`.
5. Fils et changement de contexte (`FS_BASE`, XSAVE, PCID, IBPB et RSB au
   changement d'espace) ; le répartiteur prend la `ProcessRef` du
   processus du fil courant à l'entrée et la rend (`Kernel::put`) à la
   sortie (une référence tient son processus depuis 0.4.9) ; table
   triée des projections, `MAX_MAPPINGS` ;
   compte des projections inscriptibles par source, scellement refusé
   tant qu'il n'est pas nul ; alias en lecture seule de l'image de
   démarrage (le texte d'`init` en est projeté sans copie, voir
   « Chargement d'`init` ») ; travail borné au sens de 1.5 reporté
   (tâche 7) ; alias des trames scellées en lecture seule (0.4.29,
   scénario `seal-alias`) ;
   chargement d'`init`, placement aléatoire, `user: init entered` ;
   `debug_write` ; scénarios `smep`, `smap`, `exec-alias`, `kpti-forced`,
   `kpti-nopcid`, `kpti-off`.
6. `basalte-sched` : files, bandes, préemption au battement, roue des
   échéances ; `thread_create`, `thread_exit`, `thread_yield`,
   `thread_set_tls` ; `clock_now`. Fait en 0.4.32 à 0.4.35, avec ces
   écarts : la notification de fin d'un fil est refusée
   (`NotSupported`) jusqu'à la tâche 7, qui crée les notifications ;
   jusqu'à `process_start` (tâche 7), un fil créé dans un autre
   processus est prêt aussitôt ; la mort d'un processus autre que la
   racine (sortie, faute) le marque mourant et ses fils ne sont plus
   élus (démontage : tâche 7) ; `memory_create` et `memory_map` sont
   branchés au répartiteur pour l'`init` de test ; la roue des
   échéances existe dans `basalte-sched` mais rien ne s'y inscrit avant la
   tâche 7 (`wait`).
7. `Notification` (`notification_create`, `notify`, `wait`) ;
   `process_create` avec notification de fin, `process_grant`,
   `process_start`, `process_exit`, `process_kill`, démontage
   incrémental ; fautes utilisateur et pages paresseuses ;
   `process_status` complet, `system_stats`. Fait en 0.4.38 :
   `Notification`, `notify`, `wait` avec échéance (roue des échéances
   branchée, servie au battement et au repos), repos du cœur sans fil
   prêt, `need_resched` au retour d'un appel, `system_stats` ; ligne
   `wait: deadline never early, waiters woken in order` de l'`init` de
   test. Fait en 0.4.39 : notification de fin d'un fil dans la
   `ThreadSpec` (`SEND`, bits non nuls), signalée quand le fil a fini.
   Fait en 0.4.40 : états `Created` → `Running` → `Dying` → `Dead`,
   `process_start`, `process_grant`, `process_kill` du sous-arbre
   (itératif), notification de fin à `Dead`, `process_status` complet
   (cause, vecteur, code ou adresse, temps de processeur), démontage
   incrémental (liste de travail du cœur, pas de 64 unités à chaque
   décision et au repos), enfants d'un mort rattachés à son parent ; ligne
   `fault: faulty child killed alone, …` de l'`init` de test. Écarts et
   précisions : un processus mort garde dans son compte l'enregistrement
   (et la réserve) de ses enfants vivants, il n'est donc `Dead` qu'après
   eux (déplacer un enregistrement de dalle d'un compte à l'autre n'est
   pas possible) ; au démontage, les poignées des fils du mourant sont
   fermées partout (le fil est payé par son compte) ; la mort d'une
   `Memory` relâchée par le démontage (dernière projection) restait d'un
   tenant en 0.4.40, proportionnelle à sa taille (corrigé en 0.4.42) ;
   `process_start` et `process_kill` faisaient un pas par fil créé
   avant et par descendant (borné en 0.4.43) ; les
   files d'exécution sont doublement chaînées (`Links::prev`) pour qu'un
   fil en sorte en temps constant. Fait en 0.4.41 : pages prises à la
   demande (projection d'une `Anonymous` ou d'une `Window` sans entrée
   écrite, de longueur libre ; faute de l'anneau 3 et pager des copies
   d'`usercopy` servis par `Kernel::user_fault`), `memory_protect` (14,
   branché au répartiteur) et `memory_unmap` bornés par appel, qui rendent
   les pages traitées ; ligne `lazy: …` de l'`init` de test. Précisions :
   les genres sans arbre de trames (arène, périphérique, `ReadOnlyRam`)
   restent projetés dès l'appel, au plus 512 pages ; chaque projection a
   un seul accès (`MAP_ACCESS`) et son décalage (`MAP_OFFSET`), et
   `memory_protect` coupe les projections à ses bornes et à son arrêt
   (enregistrement neuf payé par le processus, `Exhausted` au-delà de
   `MAX_MAPPINGS`) au lieu de garder un accès par entrée : une page encore
   absente prend l'accès de sa projection ; `memory_unmap` raccourcit par
   l'avant la projection que l'arrêt coupe ; la borne des tables compte
   aussi chaque entrée absente sautée d'un niveau supérieur. Fait en 0.4.42 :
   sceau borné (au plus 512 pages par appel, `WouldBlock` sans rien
   projeter tant qu'il n'est pas fini, source non inscriptible dès le
   premier pas : `FLAG_SEALING`) et mort d'une `Memory` anonyme par pas
   dans la liste de travail du cœur (`basalte_memobj::free_step`, une page
   ou un sous-arbre vide par unité). Écart : un sceau que le noyau ne peut
   pas finir (`OutOfMemory`) ne rend plus les alias déjà scellés (travail
   proportionnel à la taille) ; la source reste en cours de scellement,
   jamais plus inscriptible, et un nouvel appel reprend. Fait en 0.4.43 :
   `process_kill` ne marque que le processus visé (`P_KILL_TREE`), son
   démontage tue ses enfants ; les enfants sont la première étape du
   démontage (et non plus la dernière) ; un mourant entre dans la liste
   de travail juste derrière sa tête (un démontage qui tue ou relâche un
   processus le garde en tête : en tête, l'entrée ajoutée pendant un
   démontage fini dans le même pas était perdue ; depuis 0.4.70, en
   queue, servi dans l'ordre des morts, alterné pas à pas avec les
   mémoires mortes) ; `process_start` rend
   prêts au plus 64 fils garés par appel, `WouldBlock` tant qu'il en
   reste (le processus est `Running` dès le premier appel). Écart : un
   descendant d'un processus tué vit jusqu'à ce que le démontage
   l'atteigne, et un appelant qui tue son ancêtre reprend. Fait en
   0.4.44 : scénarios de l'`init` de test (lignes `idle:`, `big:`,
   `resched:`, `tree:` exigées par `boot` et `kpti-*`) : repos réveillé
   par la minuterie, sceau de 600 pages repris sur `WouldBlock` et mort
   découpée en pas, `need_resched` entre deux bandes, `process_grant`,
   mise à mort de soi-même pendant un appel, `process_kill` d'un
   sous-arbre. Ajouts : `system_stats` rend aussi les repos finis par un
   battement (`r8`) et les pas de démontage (`r9`) ; `handle_close` branché
   au répartiteur. Fait en 0.4.45 : projections voisines identiques
   (contiguës, même `Memory`, décalage continu, mêmes droits permis, même
   accès) refusionnées après `memory_protect` et `memory_map`, en une passe
   bornée par le nombre de projections touchées. Écart : `memory_unmap` ne
   refuse plus une projection coupée par une borne de la plage, il la
   coupe (une plage projetée en deux appels peut n'être plus qu'une
   projection) ; rien à fusionner après `memory_unmap` (il ne rend
   contiguës aucunes projections). Fait en 0.4.46 : durée de Miri de
   `basalte-cap` réduite (boucle vide par page de `memory_map` paresseux
   retirée ; sous Miri seulement, invariants du test aléatoire vérifiés
   tous les dix pas ; quatre tests longs dans leur propre étape Miri).
8. Groupes de budget, `process_set_budget` ; scénario `budget`. Fait en
   0.4.48 (`basalte_cap::budget`, `basalte_sched::Budget`). Précisions : les
   champs d'un groupe sont dans l'enregistrement de son porteur, sans
   compte de références (chaque membre est payé par le compte de son
   créateur, membre aussi : le porteur ne peut être `Dead`, donc rendu,
   avant le dernier membre) ; un fil d'un groupe épuisé est mis de côté
   quand il cède (battement, retour d'appel, réveil, `thread_yield`) ou,
   s'il était déjà en file, à son élection (sortir d'un coup tous les fils
   du groupe serait proportionnel à leur nombre) : un fil mis de côté plus
   tard peut encore provoquer un `need_resched` ou une préemption sans
   effet ; le groupe attend sa période suivante dans une roue des groupes
   par cœur et rend au plus 64 fils par battement (`REFILL_STEP`) ; un
   dépassement est dû à la période suivante, au plus une période entière ;
   la période est arrondie au battement inférieur. Écarts : le scénario
   `budget` passe `rdi` = 1 à `init` (fonctionnalité `selftest-budget`),
   qui n'y fait que cette épreuve ; `process_set_budget` sur un processus
   `Created` déjà réglé remplace le réglage. Complété en 0.4.49 : la
   survie du porteur à tout membre est éprouvée par un test aléatoire
   (hôte et Miri), qui a trouvé une fuite hors des budgets : un processus
   `Created` dont la dernière poignée était fermée restait tenu par ses
   fils garés, sans que personne puisse le démarrer ; il meurt désormais
   tué. Une élection saute au plus 64 fils (`PICK_STEP`, travail d'une
   recharge), le répartiteur recommence sans repos tant qu'une file n'est
   pas vide ; les mises de côté à l'élection, borne haute des préemptions
   sans effet, sont comptées par cœur (`thread_late_set_asides`, pas de
   registre libre pour les rendre à l'espace utilisateur).
9. Attente par adresse. Fait en 0.4.50 (`basalte_cap::futex`). Décision
   imposée à l'implémenteur, qui amende la conception d'ensemble de ce
   plan (travail borné par appel) : attente rangée par clé exacte, file
   par clé, `futex_wake` borné à `min(n, 64)` réveils, parcours d'un seau
   borné à 64 clés avec reprise. Précisions : une clé n'est pas un
   enregistrement mais son premier fil (`T_KEY_PREV`, `T_KEY_NEXT`), aucune
   mémoire prise par attente ; chaque seau est un anneau de clés **triées
   par adresse** dont la tête tourne : l'absence d'une clé se décide
   localement (l'adresse tombe entre deux voisines), si bien que la reprise
   ne garde aucun état et reste juste quand d'autres fils font tourner le
   seau entre deux appels (un anneau non trié tournait sans fin sur une clé
   absente, et une reprise à curseur aurait été faussée par les rotations
   des autres) ; résultat partiel : `futex_wait` rend `FUTEX_AGAIN` (1,
   `basalte-abi`) sans attendre, `futex_wake` rend 0 avec `rsi` = 1 ;
   échéance 0 ou mot différent : `WouldBlock` ; adresse non alignée ou
   valeur sur plus de 32 bits : `InvalidArgument` ; mot hors de l'espace
   utilisateur ou lecture qui faute : `BadAddress`. Ligne de l'`init` de
   test : `futex: 2 woken by one wake, refusals and deadline checked`
   (scénarios `boot`, `big-memory`, `kpti-*`).
10. `init` de test et `probe` (sonde de lecture du noyau comprise) ;
    scénario `boot` et `big-memory` ; scénarios existants adaptés.
11. Manuel (guide du développeur : entrée du noyau avec schéma de la pile
    d'entrée, des deux vues et de la `TrapFrame`, ordonnanceur, quotas de
    processeur ; guide de l'administrateur : lignes `cpu: kpti` et
    `spec:` et ce que chaque exposition signifie ; référence : appels
    système, erreurs, codes de sortie, lignes), README, conception (4.4,
    4.6, 6.1, 6.2, 6.3), mesures consignées (taille du noyau, `user: init
    entered`, coût d'un changement de fil, coûts des primitives
    `spec: cost` sous KVM), version 0.5.0.

## Clôture (0.5.0) : écarts au plan et mesures

Toutes les tâches sont faites. Le code s'écarte du plan sur ces points,
chacun amendé là où il est décrit ou consigné dans la conception (6.3,
« Corrections du jalon 1.5 » et entrées datées de 0.4.61 à 0.4.73) :

- **Taille** : le noyau compte 8 848 lignes (5 945 hors commentaires et
  lignes vides), contre 3 247 à la fin du jalon 1.4 (0.4.0) : 5 601 de
  plus, plus du double des 2 700 prévues. Le dépassement vient surtout
  des contrôles écrits dans le noyau (vue utilisateur, alias, PCID,
  marques de test, autotests de l'anneau 0), des commentaires de sûreté
  et des corrections des relectures ; la cible de l'étape (moins de
  10 000 lignes) tient.
- **Sortie série** (amendé en 0.4.52, ci-dessus) : lignes réelles de
  l'`init` de test, sondes copiées par `init` et non second ELF `probe`.
- **Appels** (amendé en 0.4.51) : `process_status` rend l'octet bas du
  code d'erreur de l'exception ; `memory_map` d'une mémoire anonyme sans
  borne de longueur, pages prises à la faute (0.4.45) ; `memory_unmap` et
  `memory_protect` à travail borné (512 entrées par appel, reprise par
  l'appelant) ; `MANAGE` exigé pour couper la projection d'un autre
  processus (0.4.71) ; `process_grant` refuse une poignée vers un autre
  `Created` (0.4.69).
- **Bornes de travail** ajoutées par les relectures, toutes à 64 unités
  par pas sauf mention : démontage (`REAP_STEP`), réveils d'échéances
  (`WAKE_STEP`), recharges (`REFILL_STEP`), élection (`PICK_STEP`),
  démarrage (`START_STEP`), saut des fils de mourants par signal
  (`SIGNAL_SKIP`), clés de futex par parcours (`FUTEX_STEP`), sceau
  (`SEAL_STEP`, 512 trames), parcours des tables (`WALK_BUDGET`, 512).
- **Bits gardés d'une notification** : repassés au suivant par toute
  sortie d'attente (0.4.72) ; **roue arrêtée à sa borne** visible du
  répartiteur, budgets au battement servi (0.4.73).
- **Protections** : boucle de purge de l'historique des branches aussi
  sur le chemin des piles de secours venu de l'anneau 3, registres remis à
  zéro après `SPEC_CTRL` quel que soit le verdict, alias de la page des
  paramètres d'entrée en lecture seule (0.4.73).

Mesures consignées (KVM, machine de développement, Intel Core Ultra 9
285H, processeur immunisé contre Meltdown : `kpti off (rdcl_no)` en mode
naturel ; 0.4.73) :

| Mesure | Valeur |
|---|---|
| `user: init entered at` | 144–145 ms (scénarios `boot`, `bench*`) : cible de moins de 100 ms non tenue ; horodatage de la sortie série : 24 ms jusqu'à `apic:`, 100 ms d'autotest de la minuterie (`timer: 10 ticks`), 20 ms de périphériques, capacités et entrée ; corrigé en 0.5.2 (contrôle à 1 kHz, 10 ms) : 55 à 56 ms |
| appel nul / changement de fil / changement de processus, mode naturel (`bench`) | 90 / 348 / 600 ns |
| idem, immunisé forcé (`bench-flat`) | 90 / 351 / 601 ns |
| idem, isolé forcé avec PCID (`bench-kpti`) | 210 / 477 / 743 ns |
| `spec: cost` (`bench`) | IBPB 107 ns, `verw` absent (processeur non concerné), recharge de `CR3` 65 ns (85 ns en mode isolé), IBRS lever-rendre 99 ns |

Tailles des binaires et durées de la suite : rapport de clôture du jalon
et entrée 0.5.0 de `CHANGELOG.md`.

## Laissé aux jalons suivants

- Messages, liaison d'une notification à une `Endpoint`, interruptions
  livrées (1.6) ; `init` réel et manifeste (1.7).
- Plusieurs cœurs, affinité, interruptions entre processeurs (1.8).
- Pages de 2 Mio pour l'espace utilisateur : sur mesure, hors étape 1.
- Frères SMT et `STIBP` ; isolation des tables du noyau sur plusieurs
  cœurs (pages d'entrée par cœur, invalidation des deux vues) : 1.8.
- Attribut `SSBD` par processus : avec le premier compilateur à la
  volée (hors étape 1). Chargement du microcode par Silex : hors
  étape 1.
- Mesure de l'aller-retour des messages dans les deux modes : 1.6.
- Changer le quota, le budget ou l'affinité d'un processus déjà lancé :
  pas d'appel (voir la conception d'ensemble) ; l'étape 3 relance.
- Écarts consignés à la clôture : un vecteur de 16 à 31 programmé par le
  détenteur de la racine des périphériques arrive sans code d'erreur
  (remappage des interruptions de l'IOMMU, étape 2) ; `copy_to_user` avec
  faute, jamais exercé depuis l'anneau 3 (retiré en 0.5.7 : aucun appel
  du jalon 1.6 n'écrit par une adresse utilisateur) ; contrôle de `process_grant` (pas de poignée
  vers un autre `Created`) à refaire pour le transfert de poignées par
  message (1.6) ; `object_destroy`, qui vide toutes les poignées de
  l'objet en un appel (renvoyé au jalon 1.6, corrigé avant la fusion en
  0.5.3 : au plus 64 par appel, le reste par le démontage) ;
  démarrage jusqu'au premier processus en 144 ms au lieu de 100 et
  archive `dist` dont l'`init` de test s'arrête à sa première ligne
  (renvoyés au jalon 1.7, corrigés avant la fusion : `init` de
  distribution et scénario `dist-boot` en 0.5.1, contrôle de la minuterie
  à 1 kHz et borne vérifiée par les bancs en 0.5.2). Hypothèses
  mono-cœur : regroupées dans le plan du jalon 1.8.

## À vérifier

- QEMU sans KVM, modèle `max` : SMEP, SMAP, UMIP, XSAVE, XSAVEOPT, AVX et
  `rdrand` sont-ils offerts ? Les refus décidés supposent que oui ; un
  « non » obligerait à ajouter la propriété au modèle de `xtask`.
- `XSAVEOPT` et le gabarit copié dans la zone d'un nouveau fil : le
  premier `XRSTOR` depuis cette zone rend-il le suivi des états modifiés
  sûr (SDM vol. 1, chapitre 13, « XSAVEOPT ») ? Décision prise : oui ;
  repli si non : `XSAVE` seul.
- `MXCSR` chargé depuis la zone même quand `XSTATE_BV[1]` vaut 0 (SDM
  vol. 1, 13.8) : sans importance pour le gabarit, qui a `XSTATE_BV` à 3.
- Sortie par défaut de la cible `x86_64-unknown-none` : exécutable
  statique indépendant de la position, sans `PT_INTERP` (vérifier avec la
  version 1.96 épinglée et `rust-lld`).
- Fuseau et résolution rendus par `GetTime` sous OVMF (secondes
  seulement attendues).
- Isolation et spéculation, vérifié dans Linux (`msr-index.h`,
  `cpufeatures.h`, `cpu/common.c`) mais pas dans le SDM ni l'APM d'AMD :
  `SPEC_CTRL` 0x48 (IBRS 0, STIBP 1, SSBD 2, BHI_DIS_S 10),
  `PRED_CMD` 0x49 (IBPB 0), `ARCH_CAPABILITIES` 0x10A (RDCL_NO 0,
  IBRS_ALL 1, SSB_NO 4, MDS_NO 5, BHI_NO 20), `EFER.AUTOIBRS` bit 21,
  `CPUID 0x8000_0008:EBX` (IBPB 12, IBRS 14, STIBP 15, SSBD 24, SSB_NO
  26), liste blanche AMD/Hygon `NO_MELTDOWN`.
- Repris de mémoire, non vus dans une source : `CPUID.(7,0):EDX` bits 26
  (IBRS/IBPB), 27 (STIBP), 29 (`ARCH_CAPABILITIES`), 31 (SSBD) — seul le
  bit 10 (`MD_CLEAR`) a été vu ; `CPUID.(7,2):EDX` bit 4 (`BHI_CTRL`) ;
  `CPUID 0x8000_0021:EAX` bits 8, 29, 30 (vus comme mots de Linux, leaf à
  confirmer) ; PCID `CPUID.1:ECX` bit 17, `INVPCID` `CPUID.(7,0):EBX`
  bit 10.
- Bits 11:5 de `CR3` ignorés sans `CR4.PCIDE` ; `NOFLUSH` (bit 63)
  réservé sans `PCIDE` ; le processeur n'écrit jamais une GDT dont les
  descripteurs ont « accédé » levé (SDM vol. 3A, chapitre 3).
- Séquence exacte de purge de l'historique des branches (Intel, « Branch
  History Injection », boucle `clear_bhb_loop` de Linux) et familles
  Intel concernées par BHI.
- Coût réel d'IBPB, `verw`, `wrmsr SPEC_CTRL` et `mov cr3` sous KVM sur
  la machine de développement (mesuré par `spec: cost`).
- QEMU sans KVM (`max`) : fabricant annoncé, `pcid`, `invpcid`,
  `arch-capabilities` et ses bits, `md-clear` — décide le mode naturel
  sous TCG ; les fonctionnalités `test-kpti-*` rendent les scénarios
  indépendants de la réponse.
- Retpolines en Rust stable : seul `-Zretpoline` (instable, sans suivi)
  existe d'après le « Unstable Book » ; à revérifier à chaque mise à jour
  de la chaîne épinglée.
