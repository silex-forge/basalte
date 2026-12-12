# Jalon 1.6 — messages, transfert de poignées, notifications liées, interruptions livrées

**Objectif :** deux processus s'appellent par une `Endpoint` (appel
synchrone, réponse, poignées transférées), un serveur attend messages et
interruptions avec un seul fil, toute attente a une échéance, un appel
orphelin revient avec `PeerClosed`, une autorisation se révoque par
étiquette — et l'aller-retour d'un message est mesuré.

**Conception :** [conception d'ensemble](../design/2026-12-07-silex-os-design.md)
(4.2 « Identifier les clients », « Attendre plusieurs sources »,
« Plusieurs fils sur un `Endpoint` », « Durée de vie et révocation »,
« Interruptions » ; 4.3 ; 6.2 jalon 1.6 ; 6.3 « Pas de tas dans les
chemins critiques », « Mort d'un processus », « Relance sans
recâblage ») ; [README des spécifications](../design/README.md),
sections 4 (règle d'attente vers le bas) et 7 (N4, N6, N15, N19) ;
étape 2 (dépôt Silex, `docs/design/2026-12-07-silex-etape-2-pilotes.md`), sections 5.3,
6.3, 8.3 ; étape 3 (dépôt Silex, `docs/design/2026-12-07-silex-etape-3-fichiers-terminal.md`),
sections 9.1 et 13.6. Table des appels : [conception d'ensemble](../design/2026-12-07-silex-os-design.md), 4.4.

**Version livrée :** 0.6.0 ; un patch par commit à partir de 0.5.5
(0.5.1 à 0.5.4 ont servi à la clôture du jalon 1.5 ; 0.5.5 renforce deux
tests repris de cette clôture), tâche 8 → 0.6.0. Versions locales
jusqu'à 0.5.22 ; dépôt public depuis 0.5.23 (sans tag ni release).

**Livré (0.6.0).** Tâches 1 à 8 faites ; 1 à 4 relues (0.5.9 à
0.5.21) ; relecture finale indépendante du jalon à venir, tag après elle.

**Taille :** au plus 1 000 lignes de plus dans le noyau.

**Taille relevée (0.6.0, depuis 0.5.4, `git diff --shortstat`)** :
`kernel/` + 659 lignes nettes (1 187 ajoutées, 528 retirées) : tenu ;
la logique du noyau dans `basalte-cap` (hors tests) + 1 245 nettes, et
`basalte-msg` et `basalte-interleave` (tests compris) + 2 078, hors de
cette borne, qui ne visait que la crate du noyau.

## Ce que les jalons suivants attendent de ce jalon

- `init` (1.7) garde l'`Endpoint` de chaque service avec `RECEIVE`, la
  redonne au service relancé par `process_grant`, et attend la fin de ses
  enfants sur une `Notification`.
- Les pilotes (étape 2) attendent leur `Endpoint`, à laquelle leurs
  `Notification` d'interruption sont liées, puis `interrupt_ack`.
- `permd` (étape 3) révoque par `endpoint_revoke` ; `fs` sert plusieurs
  fils en réception sur une même `Endpoint` (N19).
- La mesure de l'aller-retour, refaite au jalon 1.8 sur plusieurs cœurs.

## Contraintes générales

Celles des jalons 1.4 et 1.5. En plus : **aucune allocation dans le
chemin d'un message** (6.3) : un message ne passe jamais par un tampon
du noyau ; la seule écriture possible dans le chemin est une page de
table de poignées pour un transfert, débitée au receveur.

## Repris du jalon 1.5

Écarts consignés à la clôture du jalon 1.5 (0.5.0), à fermer ici :

- **`copy_to_user` avec faute** : aucun appel du jalon 1.5 n'écrit en
  mémoire utilisateur (tous rendent leurs résultats en registres), et
  aucun appel de ce jalon non plus : `receive` et `reply` écrivent dans le
  tampon de messages du receveur par la projection physique de sa page,
  prise à la déclaration (`thread_create`). **Décision (0.5.7)** : la
  copie vers l'utilisateur, qui n'avait que l'autotest de l'anneau 0 pour
  appelant, est retirée (YAGNI) avec ses deux contrôles de l'autotest ;
  rien n'est plus à prouver ici. Un appel futur qui écrirait par une
  adresse virtuelle la réintroduira avec sa preuve depuis l'anneau 3
  (page à prendre à la demande, adresse invalide).
- **`process_grant` et les messages** : `process_grant` refuse une
  poignée vers un autre processus `Created` (`BadState`, 0.4.69 : pas de
  cycle de processus jamais démarrés qui se tiennent). Aucun objet ne
  transporte encore de poignée ; le transfert de poignées par message
  doit refaire ce contrôle (ou prouver qu'il est inutile), et
  `copy_handle`, public et sans ce contrôle, ne doit servir qu'à
  l'autotest et aux tests.
- **Révocation par pas** : `object_destroy` est borné depuis 0.5.3 (au
  plus `DESTROY_STEP` poignées par appel, objet marqué `FLAG_REVOKING`,
  le reste par la liste `revoking` du démontage). La révocation par
  étiquette (`endpoint_revoke`, N15) parcourt elle aussi des poignées :
  elle reprend ce chemin (marque des cases visées, travail confié au
  démontage) au lieu d'un parcours en un appel.

## Décisions

### Crates de logique

| Crate | Dossier | Contenu |
|---|---|---|
| `basalte-msg` | `lib/msg` | mot `info`, validation d'un message, files d'une `Endpoint` (appelants, receveurs), emplacement de réponse par fil, règles de transfert (tout ou rien), filtre de révocation, protocole « armé / en attente » d'une interruption, liaison notification ↔ `Endpoint` |
| `basalte-interleave` | `lib/interleave` | explorateur exhaustif d'entrelacements, en dépendance de développement des crates qui ont de la concurrence (voir plus bas) |

### Forme d'un message

- **Quatre mots en registres** (`mr0` à `mr3`) + **jusqu'à 256 octets**
  + **jusqu'à 4 poignées** (4.3). Mot `info` (`basalte-abi`) : bits 0 à 8
  longueur en octets (≤ 256), bits 9 à 11 nombre de poignées (≤ 4),
  bit 12 `DEADLINE` (`reply_receive` lit son échéance dans le tampon),
  bit 13 `NOTIFICATION` (en sortie seulement : réveil par la notification
  liée), bits 16 à 47 étiquette du protocole (libre) ; tout autre bit non
  nul → `InvalidArgument`.
- **Tampon de messages : une page par fil**, déclarée à `thread_create`
  (1.5), que le noyau lit et écrit par la projection physique (page prise
  à la déclaration, objet `Memory` tenu par le fil). Disposition :
  octets 0 à 255 données ; 256 à 271 quatre poignées `u32` (à envoyer ;
  à la réception, les poignées installées) ; 272 à 279 quatre masques de
  droits `u16` (0 = garder les droits) ; 280 à 287 échéance de
  `reply_receive` ; le reste appartient à `rt`. Raison : une seule copie,
  du tampon de l'émetteur vers celui du receveur, sans `stac`/`clac`, sans
  faute possible dans le chemin, sans tampon du noyau. Coût : une page
  par fil, et un fil sans tampon déclaré ne peut ni appeler ni recevoir
  (`BadState`). Les autres fils de l'émetteur peuvent modifier ses données
  pendant la copie : le receveur valide sa copie, jamais le tampon de
  l'émetteur (copier puis valider, 4.3).
- **Registres** : `call(ep, info, mr0, mr1, mr2, mr3)` dans `rdi`, `rsi`,
  `rdx`, `r10`, `r8`, `r9` ; retour : `rax` erreur, `rsi` `info` de la
  réponse, `rdx`…`r9` ses mots. `receive(ep, échéance)` rend `rdi`
  étiquette, `rsi` `info`, `rdx`…`r9` les mots. `reply(info, mr0…mr3)`
  dans `rdi`…`r8`. `reply_receive(ep, info, mr0…mr3)` rend comme
  `receive`.

### Appel, réception, réponse

- **Files d'une `Endpoint`** : appelants en attente (dans l'ordre
  d'arrivée) et receveurs en attente (dans l'ordre d'arrivée, N19).
  **Invariant : jamais les deux non vides à la fois.** Un appel trouve un
  receveur → livraison ; sinon il attend, son message restant dans son
  propre tampon (aucune copie avant la livraison).
- **Emplacement de réponse par fil (N19)** : la livraison inscrit
  l'appelant dans l'emplacement du fil receveur ; `reply` ne vaut que pour
  lui (`BadState` s'il est vide). **Un fil qui reçoit de nouveau sans
  avoir répondu libère son appelant précédent avec `PeerClosed`** : aucun
  appelant n'attend jamais une réponse qui ne peut plus venir. Un fil peut
  appeler un autre service en gardant son emplacement (règle d'attente
  vers le bas).
- **Réception** : une notification liée, si elle a des bits, passe avant
  les messages (latence des interruptions) : `info` avec `NOTIFICATION`,
  `mr0` = bits (effacés), étiquette 0. L'étiquette d'un message est celle
  de la poignée `SEND` par laquelle il a été envoyé (N12), que le client ne
  peut pas changer. Le bit `NOTIFICATION` remplace l'« étiquette réservée »
  de la conception : les 2⁶⁴ étiquettes restent libres pour les serveurs.
- **Échéances (N4)** : `receive(ep, échéance)` ; `reply_receive` lit
  l'échéance à l'octet 280 du tampon si `DEADLINE` est levé ; même roue
  et même règle que `wait` (1.5) : 0 = sans attendre (`WouldBlock`),
  `u64::MAX` = sans échéance, sinon au plus un battement de retard,
  jamais d'avance, `TimedOut`. `call` n'a pas d'échéance (la conception
  n'en donne pas : le serveur répond toujours, ou meurt → `PeerClosed`).
- **`PeerClosed` (N6 et 6.3)** : l'appelant est réveillé avec `PeerClosed`
  quand (a) le fil qui a reçu son appel meurt, son processus meurt, ou
  reçoit de nouveau sans répondre ; (b) il attend dans la file d'une
  `Endpoint` dont le nombre de détenteurs de `RECEIVE` tombe à 0 ;
  (c) l'`Endpoint` est détruite. Les receveurs en attente sur une
  `Endpoint` détruite reçoivent `InvalidHandle`. Comme `init` garde
  `RECEIVE` sur l'`Endpoint` de chaque service, un appel fait pendant une
  relance attend le nouveau serveur (étape 2, 6.3) au lieu d'échouer.

### Transfert de poignées

- **Déplacement**, jamais copie implicite : chaque poignée transférée
  exige `TRANSFER` ; elle quitte la table de l'émetteur au moment de la
  livraison et arrive chez le receveur avec ses droits, réduits par le
  masque de sa case (un masque qui ajoute un droit → `AccessDenied`), et
  son étiquette. Qui veut garder sa poignée la duplique d'abord.
- **Tout ou rien** : tout est vérifié (poignées valides, droits, place et
  quota dans la table du receveur) avant le moindre changement. Un échec
  laisse les deux tables intactes : l'appelant reçoit l'erreur
  (`InvalidHandle`, `AccessDenied`, `TableFull`, `QuotaExceeded`) et le
  receveur continue d'attendre sans rien voir.
- Tant qu'un appel attend en file, ses poignées sont encore dans la table
  de l'émetteur : `endpoint_revoke` et `object_destroy` les atteignent par
  la liste des poignées de l'objet (1.4) — « y compris dans les messages
  en file » (4.2) sans structure de plus ; la livraison échoue alors avec
  `InvalidHandle` pour l'appelant.
- Une réponse peut transférer des poignées aux mêmes conditions.
- **Amendé par la relecture finale (0.6.4, M3) : le receveur déclare ce
  qu'il accepte.** Constat : un serveur ne pouvait pas refuser les
  poignées qu'un client lui transfère ; un client hostile remplissait sa
  table (et son quota) d'objets à son nom. Décision : chaque fil écrit
  dans son tampon (`BUFFER_ACCEPT`, octets 288 à 295) le nombre de
  poignées qu'il accepte dans le prochain message reçu — appel pour un
  serveur, réponse pour un client — de 0 à 4 (au-delà, 4) ; **0 par
  défaut**, le tampon étant neuf. Un message qui en porte plus échoue
  chez son émetteur avec `AccessDenied`, vérifié avec la place et le
  quota du receveur, avant tout effet : l'appel en file est réveillé avec
  l'erreur (le receveur refait sa réception), la réponse refusée laisse
  le client attendre. Un receveur mourant n'installe rien et ne refuse
  rien. Pourquoi ce choix plutôt qu'un quota par client : la conception
  d'ensemble (4.2, capacités et principe P1) met la décision chez qui
  reçoit l'autorité ; un serveur sait ce que son protocole attend
  (souvent rien), et le noyau n'a ni à connaître les clients ni à tenir
  un compte par paire. Le quota du receveur (1.5) borne déjà la mémoire.
  Coût : une lecture d'un mot du tampon du receveur à chaque livraison,
  sous le verrou, déjà dans la page projetée ; `BUFFER_RUNTIME` passe de
  288 à 296 (huit octets de moins au programme). Compatibilité : tout
  receveur de poignées doit désormais déclarer combien il en prend
  (`init` en accepte quatre dans son tampon, `pong` l'ouvre après avoir
  refusé, ligne `transfer: 4 handles refused, then moved, rights
  reduced`). Le sens de la réponse n'était éprouvé que sur l'hôte ; depuis
  0.6.7, aussi sous QEMU : `pong` rend une poignée à `ping`, qui n'en
  accepte aucune (`AccessDenied`, la poignée reste, `ping` attend
  toujours), puis `ping` en accepte une et la reçoit (ligne allongée de
  `; reply handle refused, then moved`).
- **Précisions de la tâche 1 (0.5.6, `basalte-msg`)** : une même poignée
  deux fois dans un message → `InvalidArgument` (elle ne peut pas partir
  deux fois) ; un masque qui lève un bit qui n'est pas un droit →
  `InvalidArgument`, un masque qui ajoute un droit → `AccessDenied` ;
  l'ordre des contrôles est fixé : chaque poignée de l'émetteur (trouvée,
  pas deux fois, `TRANSFER`, masque), puis seulement la place et le quota
  du receveur. Le contrôle « processus jamais démarré » (`BadState`, comme
  `process_grant`) est rendu par la recherche de la poignée, que le noyau
  fournit (`plan_transfer(…, find, room)`) : il sera fait par `basalte-cap`
  à la tâche 2.

- **Précisions de la tâche 2 (0.5.8, `basalte-cap`)** :
  - Un appelant en file garde son message dans les registres de son cadre
    (mémoire du noyau, `rsi` le mot `info`, `rdx`…`r9` ses mots), écrits
    par `call` lui-même ; ses octets et ses poignées restent dans son
    tampon. Le mot `info` est revalidé à la livraison.
  - Un appel en file qui ne peut plus être livré (une de ses poignées
    fermée ou détruite entre-temps, place ou quota du receveur) est
    réveillé seul avec l'erreur ; la réception est refaite : le
    répartiteur fait reprendre le receveur sur son instruction `syscall`
    (deux octets, `0F 05` — fait écrit de mémoire, non sourcé ici). Une
    tentative de livraison par entrée dans le noyau : travail borné.
  - Un receveur dont le processus meurt (pas encore atteint par son
    démontage) ne reçoit rien : les poignées quittent l'émetteur et sont
    fermées (comme reçues puis perdues à la mort), aucun octet copié ; le
    receveur, fini à l'élection, libère l'appelant avec `PeerClosed`.
  - `object_destroy` d'une `Endpoint` : après ses poignées, chaque fil en
    file est congédié (appelant : `PeerClosed`, receveur : `InvalidHandle`)
    par la même révocation bornée, une unité de `DESTROY_STEP` par fil.
  - Une `Memory` dont une page sert de tampon de messages à un fil ne peut
    pas être scellée (`Busy`, comme une projection inscriptible) : le
    noyau écrit ce tampon par la projection physique, que le sceau rend
    en lecture seule. Compteur `M_BUFFERS` de la source, rendu à la fin
    du fil.
  - `reply_receive` saute la réponse quand le fil ne tient aucun appel
    (premier tour d'un serveur, appelant mort) ; `RECEIVE` sur `ep` est
    vérifié avant la réponse ; une réponse qui déplace la poignée `ep`
    elle-même laisse la réception sans poignée (`InvalidHandle`, réponse
    partie).
  - Les échéances de `receive` et de `reply_receive` sont faites ici
    (même roue que `wait`), et les cas (a) et (c) de `PeerClosed` ; la
    tâche 4 garde le cas (b) et les lignes `timeout:` et `peer:`.
  - Hypothèses mono-cœur nouvelles (jalon 1.8) : les fils congédiés par
    la révocation et l'appelant libéré par la fin d'un fil entrent dans la
    file du cœur 0.

- **Précisions de la tâche 4 (0.5.11)** :
  - Cas (b) : le compte `E_RECEIVERS` tombe à 0 dans `remove_slot`
    (fermeture, déplacement qui retire `RECEIVE`, livraison à un
    mourant, démontage, révocation) ; il ne remonte jamais (un droit ne
    s'obtient que d'une poignée qui le porte, et un déplacement insère
    avant de retirer). Si des appelants attendent, l'`Endpoint` entre
    dans une **liste de congé** du cœur 0 (lien `E_CLOSE_NEXT`, la liste
    tient une référence), quatrième genre de la liste de travail du
    démontage (`reap`, tour à tour) : un appelant congédié (`PeerClosed`)
    par unité, l'`Endpoint` relâchée après le dernier. Rien n'est congédié
    dans l'appel qui ferme (travail borné, O(1)) ; au plus un battement de
    retard, comme le démontage.
  - Sort d'un `call` sur une `Endpoint` sans détenteur de `RECEIVE` :
    s'il ne trouve aucun receveur en file, `PeerClosed` aussitôt (après
    tous les contrôles de droits, `info` et tampon) ; un receveur déjà en
    file dont la poignée a été fermée depuis attend toujours et reçoit
    l'appel.
  - Une destruction pendant le congé ne congédie personne deux fois :
    chaque pas reprend la tête de la file réelle.
  - `peer:` couvre (a) par `process_kill` (le fil serveur, tué en
    attendant la réponse d'`init` à son propre appel, finit : son appelant
    reçoit `PeerClosed`) et (b) (le serveur était le seul détenteur de
    `RECEIVE` : l'appelant en file reçoit `PeerClosed` par la liste de
    congé, un appel suivant échoue aussitôt) ; la réponse d'`init` au
    serveur mort rend `BadState`. `timeout:` : `receive` d'échéance
    30 ms, `TimedOut` jamais en avance. **Amendé (0.5.21, relecture,
    M4 et M5)** : la borne haute compte les battements de la minuterie
    reçus pendant le repos du cœur (au plus 30 ms / 10 ms + 2, au moins
    un), plus l'horloge murale, que la charge de l'hôte faussait ; l'appel
    qui suit la mort du serveur dans `peer:` est fait par un fil auxiliaire
    attendu avec échéance (`peer: FAILED (call not refused)`).
  - Entrelacement aléatoire : la racine cède parfois `RECEIVE` (elle garde
    `SEND`, `MANAGE`, `DUPLICATE`, `TRANSFER`) ; invariant ajouté : des
    appelants en file sans détenteur de `RECEIVE` sont dans la liste de
    congé. Graine de Miri refaite (1566) : les trois issues les plus rares
    (sortie de la roue par la mort, files congédiées, réceptions refaites)
    au moins une fois sous Miri, aucune graine de 1 à 2 400 ne les portant
    toutes à six en 1 200 pas.

### Chemin rapide (6.3 et 4.3)

- `call` qui trouve un receveur en attente, **dont la bande est au moins
  aussi prioritaire que le meilleur fil prêt du cœur** et dont le groupe
  de budget n'est pas épuisé, et `reply`/`reply_receive` dont l'appelant
  remplit les mêmes conditions : copie des mots et des octets, transfert
  éventuel, puis bascule directe d'un fil à l'autre (changement de `CR3`
  de la vue du noyau, avec `NOFLUSH` si l'espace a une case du cache de
  PCID ; `FS_BASE` ; état étendu ; IBPB et remplissage du RSB, puisque
  l'espace change — 1.5) sans passer par les files. `RSP0` est fixe par
  cœur depuis 1.5 : rien à réécrire. Sinon, le
  fil réveillé est mis en file et l'ordonnanceur choisit : le chemin
  rapide ne contourne jamais une priorité.
- Aucune allocation, aucun verrou autre que `KERNEL`, aucun accès à
  l'espace utilisateur hors des deux pages de messages (projection
  physique).
- **Amendé (0.5.10, tâche 3)** : (1) condition de bande **stricte** :
  le fil réveillé doit être d'une bande strictement plus prioritaire que
  tout fil prêt (ou aucun fil prêt). À bande égale, l'élection prendrait
  le plus ancien de la file ; « au moins aussi prioritaire » laisserait
  une paire client/serveur doubler indéfiniment les autres fils de sa
  bande, et le chemin rapide ne serait plus équivalent au chemin lent.
  (2) `reply` seul ne bascule pas : le serveur continue (rien à
  économiser, et basculer changerait l'ordre) ; `call` et
  `reply_receive` qui va attendre basculent. (3) Le passage direct ne sert
  ni la roue des échéances ni un pas du démontage (l'élection le fait).
  **Amendé (0.5.20, relecture, M1)** : il n'est donc pris que si ce
  service n'aurait rien fait — battement présent (lu par le répartiteur à
  l'entrée de l'appel) déjà servi par la roue des échéances et celle des
  recharges (l'horloge des budgets, posée avant elles, suit), liste de
  travail vide : aucun démontage, révocation ni congé en attente
  (`tick_quiet`). Sinon le fil réveillé entre en file et
  `run_next` sert le battement avant d'élire : une échéance due d'un fil
  plus prioritaire n'attend plus le battement suivant (inversion de
  priorité d'au plus un battement, trouvée par la relecture). Le test
  différentiel compare au vrai chemin lent (`serve_tick` puis élection).
  (4) Temps : l'appelant est compté jusqu'à son entrée dans le
  noyau, le fil désigné à partir de la bascule, à son processus et à son
  groupe, jamais à l'appelant ; le travail du noyau entre les deux n'est
  compté à personne, comme avant une élection. Équivalence prouvée par un
  test différentiel de l'hôte (mêmes séquences aléatoires sans et avec
  passage direct : même état après chaque pas).
- **Amendé par la relecture finale (0.6.3, I3, M1)** : (1) le chemin
  rapide est prouvé *pris*, pas seulement équivalent : le noyau compte
  ses passages directs par cœur (`thread_direct_switches`, lus par
  `system_stats` page `SYSTEM_STATS_SCHED`) ; `ipc-bench` exige au moins
  99 % de bascules directes sur les 200 000 de sa série (ligne
  `ipc: direct switches <d> of 200000`), `bench-trace` au plus 100
  passages lents sur 10 000 pour `call` et `reply_receive`, et le
  scénario `boot` (ligne `fast:`) au moins 300 bascules directes sur 400
  entre `init` et un serveur de même bande. Ces bornes sont des comptes,
  pas des durées : elles tiennent sans KVM. Couper le chemin rapide
  (`set_fast_path(false)`) fait échouer les trois. (2) Le contrôle
  « processus qui tourne » de `wake_direct` était redondant : un
  processus mourant est dans la liste de travail jusqu'à la fin de son
  dernier fil, et une liste non vide refuse le passage direct ; retiré,
  remplacé par une assertion de développement, et prouvé par un test à
  file vide où seule la liste de travail refuse. (3) Effet de bord
  assumé : tant que la liste de travail du cœur n'est pas vide, le chemin
  rapide est coupé pour tous ses fils, le temps du démontage (mesuré :
  22 battements pour un enfant de 600 poignées). Le borner au seul fil
  concerné n'est pas sûr : `run_next` sert ce travail avant d'élire, et
  ce service peut rendre prêt un fil plus prioritaire ; le chemin rapide
  ne serait plus équivalent au chemin lent.

### Notifications liées et interruptions livrées

- **`notification_bind(notif, ep)`** : `RECEIVE` sur les deux ; une
  notification liée à au plus une `Endpoint` et une `Endpoint` à au plus
  une notification (`Busy`) ; `wait` sur une notification liée →
  `BadState`. Déliée à la destruction de l'une ou de l'autre.
- **`interrupt_bind(irq, notif, bits)`** : `RECEIVE` sur l'interruption,
  `SEND` sur la notification ; une seule liaison (`Busy`).
  **`interrupt_ack(irq)`** : `RECEIVE`.
- **Gestionnaire d'interruption** (règle de 1.3 : ni allocation, ni
  verrou) : fin d'interruption, puis, pour le vecteur, protocole
  « armé / en attente » sur deux atomiques de la case du vecteur : si
  `armé` est vrai, il le met à faux, ajoute les bits à la notification
  (`fetch_or` sur son mot) et lève le bit du vecteur dans le masque
  « vecteurs servis » du cœur ; sinon il lève `en attente`.
  `interrupt_ack` remet `armé` à vrai, puis, si `en attente` était levé,
  le baisse et signale aussitôt. Garanties (prouvées par modèle, plus
  bas) : aucune interruption perdue, au plus un signal entre deux
  acquittements.
- **Réveils différés** : sur le chemin de sortie d'une interruption (qui
  n'arrive que depuis le mode utilisateur ou le repos : le noyau tourne
  interruptions masquées), le noyau prend `KERNEL` et sert le masque
  « vecteurs servis » : réveil des fils en `wait` sur la notification ou
  en `receive` sur l'`Endpoint` liée. Ce n'est plus le gestionnaire : il
  n'y a aucun verrou tenu par le code interrompu sur ce cœur.
- **`interrupt_trigger(irq)`** (fonctionnalité `debug-syscalls`, `MANAGE`)
  : auto-IPI du vecteur de l'interruption (registre `SELF IPI`, MSR
  0x83F, en x2APIC ; `ICR` avec le raccourci « soi-même » en xAPIC).
  C'est l'« interruption déclenchée par logiciel » de 4.2.

**Réalisé (0.5.25, tâche 5) — écarts.** (1) **Porte à un mot** au lieu des
deux atomiques : l'explorateur trouve une interruption perdue avec deux
atomiques même en cohérence séquentielle (le gestionnaire lit `armé`
faux ; `interrupt_ack` le remet vrai et lit `en attente` encore faux ;
le gestionnaire lève `en attente` : personne ne la livre), dans les deux
ordres d'écriture ; un mot à trois états (armée, signalée, en attente)
changé par compare-échange (`basalte_msg::Gates`) ne la perd pas, prouvé
en SC et en TSO. Un quatrième état, **libre**, sert l'obligation du
jalon 1.6 écrite en 6.3 : vecteur sans objet lié (jamais lié, ou rendu
à la réserve, `Machine::free_vector`), interruption comptée parasite,
jamais signalée ; masquer la source avant de fermer revient au pilote,
seul à tenir la configuration PCI (étape 2). (2) `interrupt_trigger`
passe par l'ICR avec le raccourci « soi » dans les deux modes de l'APIC
(le registre `SELF IPI` n'apporte rien ici) et prend un second argument :
0, aussitôt (reçue à la sortie vers l'anneau 3) ; 1, au prochain repos
du cœur (reçue dans l'anneau 0), seul moyen d'éprouver le réveil différé
de l'élection. (3) Réveil différé servi en deux endroits, sortie d'une
interruption de périphérique venue de l'anneau 3 et chaque tour de
l'élection ; le battement n'en sert pas (le noyau ne prend
d'interruption que dans l'anneau 3, au repos ou dans la fenêtre de
l'élection). (4) Modèles à trois interruptions, deux sous Miri (même
chemins, l'exploration à trois dépasse dix minutes sous Miri).

- **Amendé par la relecture finale (0.6.6, S1) : tempête matérielle.**
  Soupçon : sur un vecteur plus prioritaire que la minuterie (32, la
  classe la plus basse), une tempête continue (ligne coincée, MSI rejoué
  par un pilote compromis) affamait les battements, donc l'ordonnanceur.
  Instruit et prouvé : `interrupt_trigger` (noyau de développement) prend
  un mode 2, ligne coincée qui se relève à chaque fin d'interruption
  pendant N battements ; le scénario `irq-storm` la lance sur le vecteur
  du serveur (le fil ne progresse plus du tout pendant la tempête). Avec
  la minuterie sur 32, la tempête ne finit jamais (délai dépassé, mutation
  vérifiée). Défense retenue : **priorité de la minuterie garantie**, son
  vecteur passe à 254, au-dessus de toute la réserve des périphériques
  (33 à 249) et des interruptions entre processeurs (250 à 253) : l'APIC
  livre toujours le battement avant eux, l'ordonnanceur garde la main
  (20 battements servis pendant 123 664 interruptions sous KVM). **Limite
  de débit par porte** : déjà là pour les réveils — une porte ne signale
  qu'une fois par acquittement, la tempête ne coûte au noyau que le
  gestionnaire (compter, fin d'interruption), sans réveil ni verrou.
  **Écart assumé : pas de masquage de la source à la livraison.** Le
  noyau ne tient ni la configuration PCI ni la table MSI-X des
  périphériques (elles reviennent au gestionnaire de périphériques de
  l'étape 2, seul à pouvoir masquer un MSI) ; différer la fin
  d'interruption pour « masquer » le vecteur bloquerait toutes les classes
  inférieures, et la fin d'interruption non ciblée de l'APIC rendrait
  l'ordre des acquittements faux. Le coût d'une tempête reste donc le
  temps du gestionnaire, compté (interruptions de périphérique lues par
  `system_stats` page 1) ; le pilote qui la provoque peut être tué par
  qui l'a lancé, puisque l'ordonnanceur tourne.
  **Corrigé en 0.6.13 (relecture indépendante de 0.6.2 à 0.6.9, m5 et
  s1).** La dernière phrase était fausse pour une ligne saturée : les
  battements étaient servis, mais chaque retour vers l'anneau 3 était
  aussitôt interrompu, aucun fil n'exécutait une instruction et personne
  ne pouvait tuer le pilote ; le scénario ne montrait pas qu'on en sort
  (la tempête simulée finissait seule). L'écart « pas de masquage de la
  source » est fermé : le noyau étrangle à la livraison le vecteur relevé
  sans acquittement (ou sans objet lié, ou étranger) par la priorité de
  tâche de l'APIC local, jusqu'à l'acquittement du pilote, à défaut
  jusqu'au battement suivant — deux interruptions par battement au plus.
  La priorité de tâche ne demande ni fin d'interruption différée ni
  registre du périphérique : l'objection ci-dessus ne la concernait pas.
  La réserve s'arrête à 239 (aucun vecteur de périphérique dans la classe
  de la minuterie). `irq-storm` : un pilote dans un processus enfant
  coince sa ligne et n'acquitte jamais ; `init` avance à côté (350 000
  tours en 10 battements, 10 interruptions), le tue pendant la tempête,
  et la ligne devenue parasite reste bornée. Un vecteur étranger (16 à
  32, 255) n'est plus une panique. Limites écrites : retard d'un
  battement au plus pour les vecteurs des classes inférieures ou égales
  à celle du fautif ; la classe 15 (240 à 255, dont 254 forgé) ne se
  retient pas sans remappage des interruptions (IOMMU, étape 2).
- **Amendé par la relecture finale (0.6.6, S2)** : la reprise d'une
  réception à refaire (`rip` reculé sur l'instruction `syscall`) ne
  suppose plus la forme de l'entrée : `basalte_trap::syscall_restart`
  exige un cadre de `syscall` intact (vecteur `SYSCALL_VECTOR`, `rip`
  égal au `rcx` rangé, au moins deux octets) et le répartiteur panique
  sinon ; test de l'hôte.

### Révocation par étiquette (N15)

`endpoint_revoke(ep, masque, valeur)` (`MANAGE`) parcourt la liste des
poignées de l'`Endpoint` (1.4) et vide toute poignée qui porte `SEND`
sans `RECEIVE` ni `MANAGE` et dont `étiquette & masque == valeur` ; rend
le nombre vidé. **Coût écrit** : O(poignées de l'`Endpoint`), environ
20 ns chacune (à mesurer), sans rien parcourir d'autre ; c'est aussi la
latence ajoutée aux interruptions (noyau non préemptible). L'étape 3
révoque à la main de l'utilisateur : accepté.

**Réalisé (0.5.26, tâche 6) — écart.** Le coût O(poignées) en un appel
aurait ajouté aux interruptions une latence sans borne constante, ce que
`object_destroy` a corrigé en 0.5.3. `endpoint_revoke` est donc
**borné et repris** : dès le premier appel, le filtre est posé sur
l'`Endpoint` et toute poignée visée devient introuvable, dans toutes
les tables ; chaque appel examine au plus `DESTROY_STEP` (64) cases
depuis un curseur et rend le nombre vidé et `rsi` = 1 s'il reste à
faire ; `basalte_sys::endpoint_revoke` recommence jusqu'à la fin. Une
case retirée par un autre chemin fait avancer le curseur. Coût mesuré
(tâche 7) : ligne `ipc: revoke <n> ns per handle (1000 handles)`.

**Amendé par la relecture finale (0.6.2, I1, I2, M2).** Trois défauts de
0.5.26, corrigés : (I1) un appel en file, ou livré et en attente de sa
réponse, fait par une poignée visée, survivait à la révocation et était
livré avec l'étiquette révoquée ; (I2) une poignée visée créée pendant
la révocation, posée « devant le curseur », lui échappait quand le
curseur était retombé à 0 par une fermeture extérieure, et la
révocation se déclarait finie ; (M2) un autre filtre recevait `Busy`
tant que l'auteur de la révocation, mort ou arrêté, ne la reprenait
pas. Décisions :

- **Ce que coupe la révocation** : les poignées visées, puis les appels
  en file, puis les appels livrés qui attendent une réponse, faits par
  une poignée visée (droits et étiquette de la poignée notés dans le fil
  à l'appel, `T_CALL_RIGHTS` et `T_LABEL`). L'appelant coupé est
  réveillé avec `InvalidHandle` ; la réponse d'un serveur à un appel
  annulé rend `BadState`, comme à un appelant mort. Pendant la
  révocation, un appel visé en tête de file n'est plus livré (la
  réception le congédie et se refait). Trois phases, un seul curseur,
  au plus `DESTROY_STEP` entrées examinées par appel ; les appelants qui
  attendent une réponse sont chaînés dans une liste de l'`Endpoint`
  (`E_REPLY_WAIT`, liens libres pendant cette attente), chacun la
  tenant. Coût : un mot de plus par `Endpoint` (128 octets, la classe de
  slab visée), deux par fil.
- **Refus plutôt qu'examen (I2)** : pendant une révocation, aucune
  poignée visée n'est créée ni installée (duplication, `process_grant`,
  transfert par message, réduction par masque comprise) : `Busy`. Choisi
  contre une génération de révocation comparée à la création, et contre
  l'insertion sous le curseur : le refus rend l'invariant trivial
  (l'ensemble des visées ne fait que décroître, et le curseur, parti de
  la tête, les rencontre toutes), sans travail ajouté ni reprise sans
  fin ; il ne retire rien à l'appelant, la poignée aurait été morte dès
  sa création. Même raisonnement pour la file des appelants (un appel
  visé n'y entre plus, la poignée n'est plus trouvée) et la liste des
  réponses (un appel visé n'est plus livré).
- **La révocation appartient à l'`Endpoint` (M2)** : un appel avec un
  autre filtre fait avancer celle en cours d'un pas et rend `rsi` = 1 ;
  sa propre révocation commence quand l'autre est finie. `Busy` n'est
  plus jamais rendu par `endpoint_revoke`. Un révocateur arrêté en route
  ne bloque donc personne : tout détenteur de `MANAGE` l'achève, ne
  serait-ce qu'en révoquant autre chose.
- **Preuves** : tests rouges du relecteur (R1, R2) versés dans
  `lib/cap/src/tests/revoke.rs`, tests de l'annulation des réponses en
  attente, d'un appel visé en file pendant la révocation, des refus, de
  la reprise d'une révocation abandonnée, et une propriété aléatoire
  (40 graines de 1 500 pas : créations, appels, réceptions, réponses,
  fermetures, révocations par la racine ou par un enfant qui meurt en
  route, filtres mêlés) : quand un appel rend « fini », plus rien de visé
  ne vit ; aucun appel visé n'est livré après le début, aucune réponse ne
  lui parvient après la fin. Quinze mutations, quatorze tuées, la
  quinzième équivalente et retirée. Ligne `revoke:` de `boot` : un appel
  en file annulé, une création refusée entre deux reprises.

### Concurrence et preuves par modèle

- **Pas de `loom`** : ce serait la première dépendance tierce de
  l'arbre, et le noyau comme `xtask` n'en ont aucune (README des
  spécifications, section 8). **`basalte-interleave`** (sans `unsafe`,
  dépendance de développement seulement) explore **tous** les
  entrelacements d'un modèle écrit en pas atomiques : chaque fil est une
  machine à états ; l'explorateur parcourt en profondeur avec ensemble des
  états vus, vérifie un invariant à chaque état, détecte les
  interblocages (aucun fil ne peut avancer et tous n'ont pas fini) et
  contrôle une condition de fin (vivacité bornée : aucun fil bloqué alors
  que sa condition de réveil est vraie). Deux modes de mémoire : cohérence
  séquentielle, et **x86-TSO** (un tampon d'écritures FIFO par fil, vidé
  à tout pas, vidé d'office par les opérations verrouillées et `mfence`),
  le modèle réel du processeur visé. Le modèle mémoire faible de C11
  (et donc d'aarch64) n'est pas exploré : un portage devra refaire ces
  preuves.
- **Modèles de ce jalon** (dans les tests de `basalte-msg`) : gestionnaire
  contre `interrupt_ack` (aucune perte, au plus un signal par
  armement) ; gestionnaire et réveil différé contre `wait` et `receive`
  (aucun réveil perdu, y compris quand l'interruption arrive entre le
  contrôle « rien en attente » et l'endormissement — sur un cœur, ce cas
  se réduit à l'arrivée dans `sti; hlt`).

## Appels système introduits

`endpoint_revoke` (41), `call` (42), `receive` (43), `reply` (44),
`reply_receive` (45), `notification_bind` (51), `interrupt_bind` (61),
`interrupt_ack` (62), `interrupt_trigger` (73, `debug-syscalls`). Table :
conception d'ensemble.

## Ajouts au noyau livrés

| N° | Interface exacte |
|---|---|
| N4 | `receive(ep, échéance_ns)` ; `reply_receive` : échéance à l'octet 280 du tampon si `info.DEADLINE` ; `TimedOut` (`wait` : depuis 1.5) |
| N6 | `PeerClosed` dans les cas (a), (b), (c) ci-dessus |
| N15 | `endpoint_revoke(ep, masque, valeur) → nombre` |
| N19 | receveurs servis dans l'ordre d'arrivée ; un emplacement de réponse par fil ; `reply` vise le dernier appel reçu par le fil ; une nouvelle réception libère l'appelant précédent (`PeerClosed`) |

## Sortie série attendue

Après `init: started` et les lignes du jalon 1.5, avant
`init: all checks passed` :

```
ping: sending 1
pong: received 1, replying 2
ping: received 2
transfer: 4 handles refused, then moved, rights reduced
death: server died holding 1 call (peer closed), 2 queued calls kept
destroy: 2 queued callers closed, 2 queued receivers refused
multi: 3 receivers served 30 calls
notify: interrupt woke server
timeout: ok
peer: closed ok
revoke: 4 handles closed (1 queued), 1 queued call cancelled
fast: 200 round trips switched directly
```

**`fast:` (0.6.3, relecture finale, I3)** : 200 allers-retours vers un
serveur enfant de même bande ; le compteur de passages directs du noyau
doit avancer d'au moins 300 sur les 400 bascules.

**`multi:` (0.5.10)** : six appels d'`init` seul d'abord (les rangs des
receveurs tournent, période trois : ordre d'arrivée), puis trois fils
d'`init`, huit appels chacun ; trente en tout.

**Ajout (0.5.9, relecture de la tâche 2)** : `death:` et `destroy:`
prouvent sous QEMU deux sorties d'attente que seuls les tests de l'hôte
voyaient : un serveur (enfant de la bande 1) meurt en tenant un appel
pendant que deux autres attendent en file (le premier reçoit
`PeerClosed`, les deux autres restent en file et sont servis ensuite) ;
deux `Endpoint` détruites avec deux appelants en file (`PeerClosed`) et
deux receveurs en file (`InvalidHandle`). Sans hypothèse sur les
battements : un enfant de la bande 1 n'est élu que quand aucun fil
d'`init` (bande 0) n'est prêt, donc après leurs mises en file
(hypothèse mono-cœur, à revoir au jalon 1.8).

**Décision (0.5.7)** : `ping` et `pong` ne sont pas des programmes ELF
séparés à ce jalon. Ce sont deux points d'entrée de l'image d'`init`,
lancés chacun dans un **processus enfant distinct** où le texte d'`init`
est projeté, scellé, à la même adresse (même mécanisme que les sondes du
jalon 1.5 : copie dans une `Memory` anonyme, projetée exécutable chez
l'enfant). Raison : `init` est le seul programme que le noyau charge, et
aucun chargeur en espace utilisateur n'existe avant le jalon 1.7 ;
charger un second ELF ici voudrait ce chargeur, ou un second chargement
par le noyau. Les programmes séparés tirés de l'image de démarrage
arrivent au jalon 1.7 avec ce chargeur. Coût : `ping` et `pong` ne
prouvent pas le chargement d'un second programme (le jalon 1.7 le fait).
Les lignes `ping:`, `pong:` et `transfer:` restent exigées telles
qu'écrites. Le scénario `ipc-bench`
ajoute `ipc: round trip <n> ns (median of 100000, kpti <on|off>, pcid
<on|off>, ibpb <on|absent>)`. Comme tous les scénarios depuis 1.5,
ceux de ce jalon tournent dans les deux modes (`@kpti`, `@flat`). Les
indices de poignées lus dans le tampon de messages et leur nombre
passent par `IndexClamp` (Spectre v1, 1.5).

## Mesure de l'aller-retour (cible : < 1 µs)

Mesurée à **ce jalon**, puis de nouveau au jalon 1.8. Scénario
`ipc-bench` (exécuté seul, QEMU avec KVM, `-smp 1`) : deux sondes,
client et serveur, dans deux processus de même bande ; le serveur tourne
en `reply_receive` ; le client fait 1 000 appels de chauffe puis 100 000
`call` de 8 octets sans poignée, chacun encadré par `rdtsc` (lu en mode
utilisateur) ; la conversion en ns se fait par `clock_now` lu avant et
après la série. Médiane écrite et consignée dans le CHANGELOG ; sans KVM
la ligne est écrite mais non interprétée.

**Deux modes, deux chiffres.** `ipc-bench` est exécuté avec
`test-kpti-off` puis avec `test-kpti-on` ; la ligne porte le mode et les
protections actives : `ipc: round trip <n> ns (median of 100000, kpti
<on|off>, pcid <on|off>, ibpb <on|absent>)`, suivie de la ligne
`spec: cost …` de 1.5 (fonctionnalité `bench`), qui donne le prix de
chaque primitive pour expliquer l'écart. Coût attendu du mode isolé, avec
PCID : quatre écritures de `CR3` de plus par aller-retour (entrée et
sortie de chacun des deux appels), sans vidage du TLB grâce au cache de
PCID ; ordre de 0,1 à 0,3 µs, à mesurer. Sans PCID : chaque entrée et
chaque sortie vident le TLB, aller-retour de plusieurs µs attendu.
IBPB, dans les deux modes : deux par aller-retour (client → serveur →
client), prix lu sur `spec: cost`.

**Jugement de la cible**, non bloquante (2) : moins de 1 000 ns **sur un
processeur immunisé contre Meltdown** (mode `kpti off` naturel, toutes
les autres protections actives, IBPB compris). Le chiffre du mode isolé
est consigné à côté, sans cible. Conflit sécurité / performance nommé :
si IBPB seul fait manquer la cible, la cible est déclarée manquée et
consignée ; aucune protection n'est retirée pour l'atteindre. Sur un
processeur AMD qui reçoit l'IBPB à chaque entrée (`ret ibpb-entry`,
1.5), la cible n'est pas jugée.

**Clôture de la partie C (0.5.23) : cible déclarée manquée.** Décision du
contrôleur : IBPB est gardé (la sécurité passe avant la performance) ;
une seule piste bornée de plus, sans toucher aux protections. Faites, une
à la fois, mesurées avant et après (banc `bench`/`bench-trace`, KVM, Intel
Core Ultra 9 285H, QEMU fixé sur un cœur, médianes ; profil d'énergie
relevé par `powerprofilesctl get` à chaque mesure, jamais changé par la
mesure) :

1. `FS_BASE` et `KERNEL_GS_BASE` écrites seulement si elles changent
   (0.5.22) : 2 805 → 2 624 ns (power-saver).
2. Horloge sans division sur 128 bits (0.5.23) : `basalte_sched::TscScale`
   (réciproque de la fréquence précalculée, division d'un mot double par
   un mot de Möller et Granlund ; exactement `elapsed_ns`, prouvé par
   propriété contre la division sur toute la plage, six mutations tuées),
   à l'entrée de chaque appel (temps compté) et dans `call` /
   `reply_receive` (battement présent) : 2 620 → 2 519 ns en power-saver
   (cinq passages chacun) ; 1 473 → 1 392 ns en « performance » (le
   profil de la machine a changé pendant la clôture ; neuf passages
   chacun, machine chargée, charge 12 à 13).

Coûts par aller-retour en 0.5.23 (`kpti off`, profil « performance »,
marque de mesure retirée) : travail du noyau ≈ 463 ns ; IBPB ≈ 301 ;
`CR3` ≈ 152 ; état étendu ≈ 145 ; MSR `FS`/`GS` ≈ 108 ; case du cache de
PCID ≈ 47 ; RSB ≈ 34 ; sélecteurs et vues ≈ 1 ; `verw` absent ; KPTI en
plus ≈ 442 (`bench-kpti` 1 834 ns). En power-saver (0.5.22), environ 1,8
fois plus : travail du noyau ≈ 913, IBPB ≈ 527. Sans IBPB : ≈ 1 090 ns
(performance), ≈ 1 990 ns (power-saver) : la cible ne tient pas même sans
lui. Tableau complet dans le guide du développeur (« Feuille de route et
jalons »). Le chiffre de référence est celui d'`ipc-bench` (tâche 7).

**Mesure de la tâche 7 (0.5.27).** `ipc-bench` (`test-kpti-off`) et
`ipc-bench-kpti` (`test-kpti-on`), seuls sur le banc, KVM, profil
« performance » (`powerprofilesctl get` relevé à chaque passage), charge
5 à 6, neuf passages par mode : **`kpti off` 1 502 ns** (1 438 à 1 518) —
**cible manquée** ; le banc vérifie à la place, sous KVM, des bornes réalistes avec marge (`IPC_BENCH_BOUNDS_KVM` : aller-retour sous 5 000 ns, révocation sous 100 ns par poignée, dans les deux modes) ; `kpti on` 1 839 ns (1 743 à 1 951), sans cible ; `spec: cost`
écrit au démarrage, avant `init` (IBPB ≈ 135 ns, `CR3` ≈ 80 ns) plutôt
qu'après la ligne `ipc:` : même noyau, mêmes chiffres, et le banc les
exige dans cet ordre. Écart avec `bench` (1 392 ns) : deux `lfence;
rdtsc` par appel et une médiane d'appels isolés au lieu du minimum de
lots. Coût d'`endpoint_revoke` mesuré par le même banc (« à mesurer »
plus haut) : 6 ns par poignée vidée (9 en mode isolé), au lieu des
20 ns estimés ; latence ajoutée aux interruptions bornée par un appel de
64 cases (≈ 0,4 µs).

## Preuves

- **Hôte et Miri** : `basalte-msg` — `info` (bits inconnus, longueur 257,
  5 poignées refusés) ; invariant des files ; ordre d'arrivée des
  receveurs (N19) ; emplacement de réponse : seconde réception →
  `PeerClosed` de l'appelant précédent ; transfert tout ou rien (chaque
  cause d'échec laisse les deux tables identiques) ; masque qui ajoute un
  droit refusé ; filtre de révocation (poignées de serveur jamais
  touchées) ; priorité de la notification liée.
- **Modèles** (`basalte-interleave`, tests de l'hôte, hors Miri sauf des
  versions réduites) : ceux ci-dessus, en cohérence séquentielle et en
  x86-TSO ; chacun accompagné d'une variante volontairement fausse
  (ordre des deux atomiques inversé) que l'explorateur **doit** rejeter
  — preuve que le modèle voit l'erreur. **Amendé par la relecture finale
  (0.6.5, M5)** : les tests exigent le nombre exact d'états atteints et
  d'états de fin, figés (porte d'un mot : 84 états et 3 fins, en SC comme
  en TSO ; réveil différé : 538 et 3 en SC, 783 et 3 en TSO ; sous Miri,
  deux interruptions : 31 et 2, puis 197 et 2, 290 et 2) : un modèle qui
  perdrait un pas change ces nombres. L'exploration TSO du premier modèle
  est gardée et justifiée : il n'a que des compare-échanges, qui vident le
  tampon d'écriture, et TSO y atteint exactement les états de SC — ce que
  le test vérifie ; une écriture simple ajoutée le ferait diverger.
- **Échanges aléatoires et test différentiel (amendé par la relecture
  finale, 0.6.5, M4)** : les séquences mêlent aussi des révocations par
  étiquette d'un pas (poignées de client étiquetées des enfants, appels
  faits par elles), des notifications liées aux deux `Endpoint`, un
  vecteur dont la porte est jouée comme par le gestionnaire et
  `interrupt_ack`, et des poignées d'`Endpoint` transférées ; chaque
  issue est exigée (sur l'hôte, 96 graines de 2 000 pas ; test
  différentiel, 128 graines, 900 passages directs au moins), et le chemin
  rapide doit laisser le même état que le chemin lent après chaque pas,
  révocations, notifications et interruptions comprises. Les échanges
  vérifient aussi, à chaque pas, la propriété de la révocation (registre
  `Ledger`) : aucun appel fait par une poignée née avant le début d'une
  révocation qui la vise n'est livré après ce début ni répondu après sa
  fin ; à chaque fin, plus aucune poignée visée ne vit (`targeted_alive`) ;
  `endpoint_revoke` ne rend jamais `Busy` ; un appel congédié
  (`InvalidHandle`) a bien perdu sa poignée ; toute poignée annoncée au
  receveur est installée. Pour que les révocations durent plusieurs
  tirages, chaque `Endpoint` porte 72 poignées `SEND` de bourrage (plus
  qu'un pas) ; le filtre nul (une fois sur quatre) vise aussi les poignées
  sans étiquette, et la racine transfère une poignée `RECEIVE` réduite à
  `SEND` (visée une fois réduite) ; les enfants refont et transfèrent leur
  poignée de client étiquetée. Preuve : les quatorze mutations de la
  campagne de la révocation (I1, I2, M2) sont tuées par ces deux tests
  seuls (`mut/revoke-m4.log` ; avant ce registre, une seule l'était).
- **Scénarios QEMU**, avec et sans KVM :

| Scénario | Ce qu'il prouve | Comment une mise en œuvre fausse échoue |
|---|---|---|
| `boot` (modifié) | les lignes ci-dessus | `ping:`/`pong:` manquantes si la livraison ou la réponse se perd ; `transfer:` refuse un nombre ou des droits faux (`FAILED`) ; `multi:` compte les réponses reçues par chaque appelant (une réponse au mauvais appelant → `FAILED`) ; `notify:` délai dépassé si le réveil différé manque ; `timeout:` : `TimedOut` jamais en avance (horloge), au plus un battement de retard compté en battements de la minuterie (0.5.21) ; sinon `FAILED` ; `peer:` le serveur est tué entre `receive` et `reply` : sans N6, `peer: FAILED` (fil auxiliaire attendu avec échéance, 0.5.21) ; `revoke:` 3 poignées étiquetées dans 2 processus et une poignée en file : compte faux ou poignée encore utilisable → `FAILED` |
| `ipc-bench` (nouveau, exécuté seul, deux fois : `test-kpti-off` et `test-kpti-on`) | les deux mesures ci-dessus sont produites, chacune avec son mode | ligne absente ; mode écrit différent du mode forcé : `FAILED` |
| `irq-storm` (nouveau, fonctionnalité de la sonde) | 10 000 `interrupt_trigger` sans attendre l'acquittement : le serveur voit au moins un signal par acquittement et jamais deux signaux sans acquittement entre eux | perte : le serveur attend jusqu'au délai ; double signal : `FAILED` |

## Tâches

1. `basalte-msg` : `info`, disposition du tampon, files, emplacements de
   réponse, transfert, filtre de révocation (tests d'abord).
2. `call`, `receive`, `reply`, `reply_receive` par les files, transfert
   de poignées ; `ping` et `pong` ; lignes `ping:`/`pong:`/`transfer:`.
   Fait (0.5.8) avec les échéances de `receive` et `reply_receive` et
   `PeerClosed` (a) et (c), qu'exigent les sorties d'attente.
3. Chemin rapide ; `multi:` (N19).
4. `PeerClosed` (b) ; `timeout:`, `peer:` (échéances et cas (a), (c) :
   tâche 2). Fait (0.5.11).
5. `basalte-interleave` (explorateur, modes SC et x86-TSO, ses propres
   tests sur des modèles classiques : Peterson correct en SC et faux en
   TSO) ; `notification_bind`, `interrupt_bind`, `interrupt_ack`,
   `interrupt_trigger`, réveils différés et leurs modèles ; `notify:`,
   `irq-storm`.
   Fait (0.5.25), avec le vecteur libre compté parasite.
6. `endpoint_revoke` ; `revoke:`. Fait (0.5.26), borné et repris
   (écart écrit à « Révocation par étiquette »).
7. Scénario `ipc-bench` dans les deux modes ; mesures consignées avec
   `spec: cost` ; jugement de la cible sur le chiffre `kpti off`. Fait
   (0.5.27) : cible manquée, borne réaliste vérifiée sous KVM
   (`IPC_BENCH_BOUNDS_KVM`).
8. Manuel (guide du développeur : messages, schéma d'un appel avec le
   chemin rapide, transfert ; référence : `info`, tampon, erreurs),
   README, conception (4.2, 4.3, 6.1, 6.2, 6.3), version 0.6.0. Fait
   (0.6.0) : figure 8 du guide du développeur, section « Messages : mot
   `info`, tampon, erreurs » de la référence, inventaire de ce qui reste
   dans le noyau.

## Laissé aux jalons suivants

- Manifeste, supervision et relance (1.7).
- Livraison des interruptions et attente sur plusieurs cœurs (1.8 : la
  liaison d'un vecteur à une notification doit alors attendre qu'aucun
  gestionnaire ne la lise encore avant de la défaire).
- Hypothèses mono-cœur des messages, à reprendre en bloc au jalon 1.8
  (relecture du jalon 1.6, M7) : cœur 0 codé en dur dans `dismiss_one`,
  `close_endpoint` (`closing[0]`) et `thread_finished` (appelant libéré
  mis dans la file du cœur 0) ; `release_call` et `wake_with` mettent le
  fil dans la file du cœur qui sert l'appel, pas celle de son affinité ;
  `wake_direct`, `direct[cpu]` et `present[cpu]` supposent que rien ne
  change entre la désignation et `block` (vrai sous le verrou unique
  `KERNEL`).
- Envoi sans réponse (`send`) : non prévu ; l'asynchrone passe par les
  notifications et la mémoire partagée (4.3).
- Échéance sur `call` : non prévue.

## À vérifier

- ~~Registre `SELF IPI` du x2APIC et raccourci « soi-même » de
  l'`ICR`~~ — fermé (0.6.5, relecture finale, M6) : le noyau n'emploie
  que le raccourci « soi » de l'`ICR` (bits 19:18 à 01, SDM vol. 3A,
  « Interrupt Command Register »), dans les deux modes de l'APIC, et le
  scénario `irq-storm` l'éprouve sous QEMU à chaque passage (10 000
  déclenchements comptés) ; le registre `SELF IPI` n'est pas employé.
- ~~Coût d'IBPB sous KVM~~ — fermé (0.6.5, M6) : répondu dans « Mesure
  de l'aller-retour » ci-dessus (0.5.23 et 0.5.27) : IBPB à chaque
  changement d'espace est gardé, la cible de 1 µs est **manquée** (1 392 ns
  mesurés en mode « performance » sans KPTI, davantage en économie
  d'énergie), écrite telle quelle au README, au manuel et au
  CHANGELOG.
