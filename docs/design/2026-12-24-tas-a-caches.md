# Tas de processus à caches (0.34.0)

Première étape de la suite approuvée le 23 décembre 2026 (voir
`2026-12-23-tic-et-verrou-global.md`). But : que des fils qui allouent
ensemble ne passent plus tous par un seul verrou. Critère de sortie fixé
par le coordinateur : dans les quatre colonnes (1 et 4 processeurs, avec
et sans KVM), pas plus lent que le tas de 0.29.0 (`thread_yield`), et sur
4 processeurs sous KVM pas plus lent que sur 1 (le contrôle de Pyrite).

## Ce qui change

- **Page des futex réservée.** Le noyau prend la page des seaux de futex
  d'un processus à la création de son deuxième fil (`thread_create`),
  et non plus à son premier sommeil. Un processus à un seul fil ne la
  paie pas. Compte plein à ce moment : `thread_create` est refusé en
  entier (`QuotaExceeded`), rien n'est créé ni débité ; les erreurs de la
  spécification passent avant, comme en 0.33 : tampon de messages, sa
  poignée et l'indice de sa page (`InvalidArgument` pour une page hors de
  la mémoire ; relecture de f7c47dc, m-b : l'indice n'était contrôlé
  qu'après la page des futex). Dès lors, un fil d'un processus à plusieurs fils n'a jamais de
  sommeil refusé faute de compte.
- **Caches devant le tas central.** Le tas d'un processus garde son tas
  central (`basalte_heap::SizedHeap` et ses tranches, sous le
  `FutexLock` de 0.33.2) et place devant lui `SHARDS` = 64 caches
  (`basalte_heap::Cache`), **communs à tous les fils**. Chaque cache
  tient, par classe de taille, une liste de blocs libres d'au plus
  `cache_limit(classe)` blocs : 16 Kio, au moins 32 blocs
  (`CACHE_HELD_BYTES` = 192 Kio en tout). L'algorithme est écrit deux
  fois : `basalte_heap::shards`, sans `unsafe`, éprouvé sur l'hôte et
  sous Miri, et `basalte_sys::heap::ProcessHeap`, qui le suit pas à pas
  sans passer par ses traits (voir « Pourquoi deux fois »).
  - Allouer un petit bloc (au plus 2 Kio) : prendre le cache désigné, en
    sortir un bloc ; cache vide, y verser un lot pris au tas central (la
    moitié de la borne).
  - Libérer : le remettre dans le cache désigné ; borne dépassée, rendre
    au tas central de quoi revenir à la moitié.
  - Gros blocs : le tas central directement.
  - Tas central à court pour une classe : chaque cache lui est rendu tour
    à tour, et la demande est refaite dans le même passage au tas central
    que chaque vidage (relecture de 5c86716, M1 : refaite une seule fois
    après le dernier, un autre fil pouvait reprendre les blocs rendus
    entre-temps, et la demande échouait alors qu'il en restait). Le tas
    central compte les petits blocs qu'on lui rend
    (`SizedHeap::returns`) : si d'autres fils lui en ont rendu pendant le
    passage, un bloc a pu passer d'un cache pas encore vidé à un cache
    déjà vidé (relecture de f7c47dc, m-a), et un nouveau passage est fait,
    trois au plus (`DRAIN_PASSES`). Un bloc gardé par un cache pendant
    tout l'appel est trouvé ; trois passages traversés chacun par des
    rendus d'autres fils, l'échec est rendu : c'est une borne du travail,
    pas une garantie.

## Pourquoi un cache désigné par la pile, pas par fil

Un cache par fil demande de savoir, sans appel au noyau, quel fil on
est : un stockage propre au fil. Le registre `fs` appartient au
programme (la std de Pyrite y place ses variables de fil, `thread_set_tls`)
et le tas ne connaît pas sa disposition ; Basalte n'offre pas d'autre
registre par fil (la base de `FS` n'est posée que par les programmes qui
ont des variables de fil, et `rdfsbase` est interdit). Les piles des fils
sont disjointes par construction : la tranche de 16 Kio de `rsp` désigne
le cache, sans rien demander. Elle est mêlée par un hachage de Fibonacci
(`rsp >> 14` multiplié par le nombre d'or, bits hauts) : des piles
alignées sur une même puissance de deux ne tombent pas sur le même cache.

Jusqu'à la relecture de f7c47dc (M-A), c'était la page de `rsp`
(`rsp >> 12`) : un fil seul qui allouait à une profondeur et rendait à
une autre, à plus de 4 Kio d'écart, remplissait un cache par page de
pile, et les blocs dormaient dans l'un pendant qu'un autre découpait des
pages neuves. Mesuré par le scénario `heap-tight` (tas de 2 Mio, un fil,
huit profondeurs de 4 Kio, 48 blocs de 2 Kio vivants) : 108 pages
découpées avec la page de `rsp`, 47 à 59 avec sa tranche de 16 Kio (72
au plus admis). **Un identifiant stable n'existe pas sans appel au noyau** :
la tranche est un repli, choisi par la mesure (seconde machine, KVM,
onze mesures, rapports au tas de 0.33.0) :

| choix du cache | `heap-tight` | KVM 1 processeur, série / ensemble | KVM 4 processeurs, série / ensemble |
|---|---|---|---|
| page de `rsp` (`>> 12`) | 108 pages, refusé | 0,97 / 0,96 | 0,96 / 0,18 |
| tranche de 16 Kio (`>> 14`) | 47 à 59 pages | 0,96 à 0,99 / 0,96 à 0,99 | 0,98 à 1,03 / 0,17 à 0,21 |
| tranche de 64 Kio (`>> 16`) | 48 pages | 0,95 / 0,98 | 0,98 à 1,01 / **1,10 à 1,16, refusé** |
| processeur courant (`rdpid`) | vert | **1,02 à 1,07 / 1,10 à 1,14, refusé** | 1,04 à 1,07 / 0,20 à 0,22 |

La tranche de 64 Kio faisait partager un cache aux piles de 32 Kio
voisines de `heap-scale` (225 000 caches trouvés pris par mesure) ; le
processeur courant mettait tous les fils d'un processeur sur un cache et
coûtait la lecture de `TSC_AUX` à chaque demande.

**Limite** : un fil remplit au moins un cache par tranche de 16 Kio de
pile que traversent ses allocations et ses rendus, plus ceux des sondes
(`PROBES`) : un fil dont le cache désigné est pris garde ses blocs dans
l'un des trois suivants. Une pile de 64 Kio touche 5 tranches au plus
(4 si elle est alignée), soit 960 Kio gardés au pire par leurs caches
désignés ; une pile de 2 Mio peut en toucher 129, donc les 64 caches,
12 Mio, la borne de l'ensemble, vraie quels que soient les fils et les
sondes. Un cache garde au plus 192 Kio : 16 pages de blocs de 2 Kio
(32 blocs), 48 pages toutes classes. Deux fils peuvent partager un cache
désigné : si leurs piles tombent dans la même tranche de 16 Kio, ou par
collision du hachage ; le second prend alors le suivant libre s'il est
pris. Mesuré par `heap-tight` (un fil, quatre profondeurs voisines dans
chacune de trois régions éloignées, blocs de 1 Kio, une classe que rien
n'a découpée avant) : 30 pages pour 4 tranches vues, 43 à 45 pour 6,
sous la borne de l'essai (8 pages de blocs de 1 Kio par tranche vue, ce
qu'un cache garde au plus de cette classe, plus les blocs vivants, ce
que le tas avait découpé avant et 4 pages d'autres classes).
Cette borne est celle de l'essai, pas la limite écrite ; la page de
`rsp` (f7c47dc), qui donne un cache à chaque profondeur, la dépasse :
77 pages pour 4 à 6 tranches vues (borne 48 à 64).

**Vrai correctif, plus tard** (pas dans cette version) : un indice de
cache stable par fil, posé à la création du fil. Soit un emplacement fixe
en haut de pile, avec des piles alignées sur leur taille (le tas trouve
le haut par `rsp`), soit une base de `FS` posée pour tous les programmes
(le noyau ou `basalte-sys` y mettrait un bloc par fil, que la std de
Pyrite prolongerait).

Conséquences :

- **Un cache n'appartient à aucun fil** : il est protégé par un drapeau
  pris par compare-échange, **jamais attendu** sur le chemin d'une
  demande. Deux fils qui tombent sur le même : le second le trouve pris,
  essaie les trois suivants (`PROBES` = 4), puis va au tas central. Le
  drapeau est rendu par une simple écriture : sans attendant possible,
  rien à réveiller (le rendu atomique d'un verrou qui dort coûtait 3,7 ns
  par prise, mesuré en 0.33.2, et faisait la différence sur un
  processeur). Seul le vidage sur pénurie attend un cache pris : 64 tours
  d'attente active, puis `thread_yield` à chaque tour.
- **Tous les caches dès le départ.** Avec un nombre fixé par la taille
  du tas (un par tranche de 2 Mio, essayé d'abord), quatre fils sur huit
  caches se les disputaient : plus d'un million de caches trouvés pris par
  mesure de `heap-scale`, et des centaines de sommeils au tas central.
  Ouverts à la demande (un au départ, deux fois plus à chaque cache pris,
  essayé après la relecture pour borner la mémoire), quatre fils en
  ouvraient 32 et la phase « ensemble » coûtait 0,32 du tas de 0.29.0
  au lieu de 0,26 : retiré. Avec 64 caches, 0 à 5 caches trouvés pris par
  mesure, 0 dans deux mesures sur trois.
- **Rien à rendre quand un fil finit** : ses blocs restent dans un cache
  que d'autres fils servent ; le vidage sur pénurie les rend au tas
  central. Aucun crochet de fin de fil (qu'un programme sortant par
  `process_exit` ou une autre bibliothèque ne passerait pas toujours).

## Limite : mémoire découpée pour de bon

Une page découpée en petits blocs n'est jamais rendue au stock de pages
(`SizedHeap` ne recompose pas une page dont tous les blocs sont libres),
avec ou sans caches. Les caches découpent en plus ce qu'ils gardent : au
plus `CACHE_HELD_BYTES` (192 Kio) par cache, 12 Mio au pire pour les 64,
quel que soit le nombre de fils ; un fil seul en remplit un par tranche
de 16 Kio de pile que traversent ses allocations et ses rendus (voir
plus haut, relecture de f7c47dc, M-A ; jusque-là, un par page de 4 Kio,
et cette phrase disait à tort « un seul »). Mesuré
sur l'hôte, quatre fils sur quatre caches : 260 Kio de plus que sans
caches. Vider les caches avant une grosse allocation ne rendrait aucune
page : les blocs rendus resteraient dans les listes du tas central.

Remèdes essayés après la relecture de 5c86716, et retirés parce qu'ils
coûtaient du temps sous KVM sur 4 processeurs (seconde machine au repos,
dix passes alternées, rapport série au tas de 0.29.0) : caches d'une page
par classe, 4 blocs au moins (52 Kio mesurés ; 1,10) ou 16 (132 Kio ;
1,06), ouverture à la demande (ensemble 0,32 au lieu de 0,26).

**Le remède à faire** : rendre au stock une page dont tous les blocs sont
revenus. `SizedHeap` tiendrait par page découpée le nombre de ses blocs
libres (un compteur de 16 bits par page, dans la table des pages) ; à
`deallocate_class`, la page pleine de blocs libres est retirée de la
liste de sa classe et rendue (`free_pages`), ce qui demande des listes
doublement chaînées par page ou un balayage borné de la liste. Un cache
qui se vide (`spill`, `drain`) rendrait alors des pages entières. Autre
voie, celle de la feuille de route : des caches par fil, quand Basalte
aura un registre par fil pour le tas, vidés à la fin du fil.

## Pourquoi deux fois

Après la relecture, l'algorithme était passé dans `basalte_heap::shards`
pour que les essais de l'hôte portent sur le code du tas réel. Bissection
(seconde machine au repos, `heap-scale-smp4` sous KVM, dix passes
alternées, rapport série au tas de 0.29.0) : 5c86716 0,97 à 0,99 ;
correctifs de correction portés dans son code (M1, m1, m3, m4) 0,99 ;
les mêmes par `shards` 1,02 à 1,07, quelles que soient la taille et
l'ouverture des caches. Au désassemblage, `ProcessHeap::alloc` construisait
à chaque appel une vue des caches et une vue du tas central sur la pile
(4 écritures, un cadre de 48 octets) ; implémenter les traits sur le tas
lui-même ôte ces écritures, mais il restait 1,01 à 1,02 (deux échecs du
contrôle sur dix). Le tas réel garde donc son propre code, et **les
essais de l'hôte de `shards` ne le couvrent pas** : ils éprouvent
l'algorithme, que `ProcessHeap` suit pas à pas (mêmes étapes, mêmes
noms : `alloc_elsewhere`, `refill`, `keep`, `spill`, `after_drain` pour
`drain_then_alloc`).

## Pourquoi un seul verrou pour le tas central

La suite approuvée prévoyait un verrou par classe de taille au tas
central. Les classes partagent la table des pages (une classe vide prend
une page neuve) : il faudrait un verrou de classe et un verrou de pages.
Mesuré : avec les caches, la phase « ensemble » de `heap-scale` ne fait
presque plus de `futex_wait` ni de `futex_wake`. Le verrou par classe
n'est pas fait (YAGNI).

## Ordre des verrous

1. Drapeau d'un cache.
2. Verrou du tas central.

Toujours dans cet ordre, jamais deux caches à la fois. Le vidage sur
pénurie prend chaque cache tour à tour (cache, puis central, rendus,
cache suivant) ; il attend un cache pris sans tenir le tas central : son
détenteur ne fait qu'un pas borné, au plus en attendant le tas central.
Les seuls appels au noyau sous un verrou du tas sont `memory_create` et
`memory_map` (tas central, tranches), et `futex_wait`, `futex_wake` et
`thread_yield` du verrou central lui-même.

## Essais

- Refus définitif d'un fil seul : `a_lone_thread_refusal_is_final_and_comes_after_every_free_block`
  (`basalte-heap`) — après des fils mêlés et des rendus dans des caches
  tirés, un fil seul obtient exactement ce qui reste libre puis est
  refusé à chaque demande ; `heap-tight` vérifie à chaque refus du fil
  seul qu'aucun bloc de 2 Kio ne reste libre (`ProcessHeap::free_for`).

- `basalte-heap`, sur l'hôte et sous Miri (algorithme de `shards`, pas
  `ProcessHeap` lui-même) : bornes des caches, lot pris
  à un cache vide, débordement rendu jusqu'à la moitié, vidage complet,
  central à court ; `shards` avec un voleur qui reprend les blocs rendus
  entre deux passages (rouge sur l'algorithme de 5c86716) ; quatre fils,
  huit caches : aucun bloc donné deux fois et, tout rendu, chaque octet
  des pages découpées revenu ; quatre fils à la limite du tas, dix fois ;
  surcoût mesuré contre le tas sans caches ; blocs passés d'un cache pas
  encore vidé à un cache déjà vidé pendant le vidage (rouge sur
  f7c47dc, m-a).
- Verrou du tas central (`basalte_uspace::lock`) : modèle exhaustif refait
  après la relecture de la 0.33.2 (deux passages, refus, file FIFO), et
  son en-tête dit ce qu'il ne voit pas ; réveil étranger sans effet sur
  le compte des dormeurs.
- Scénarios `heap-scale` et `heap-scale-smp4` : l'essai forcé (verrou
  central tenu 50 ms) emploie des blocs d'une page, que seul le tas
  central sert ; puis onze mesures de chaque tas en alternance, le tas du
  processus et le tas de 0.29.0 (`YieldHeap`, fonctionnalité
  `test-hooks`), dans la même machine : médianes comparées, marge de
  10 %, rapport ensemble / série d'au plus 150 centièmes, caches trouvés
  pris et appels au noyau de la phase série dits ; onze mesures par
  médiane, scénarios exécutés seuls. Ce tas de référence est celui de la
  dernière version publiée, 0.33.0 (la 0.33.1 et la 0.33.2 n'ont pas été
  étiquetées ; relecture de f7c47dc, m-d). Le tas à futex de 0.33.2 a été
  mesuré une fois contre lui (`heap-scale`, trois tas en alternance,
  seconde machine) : plus lent dans chaque colonne (série 1,2 fois, avec
  et sans KVM ; ensemble 1,3 à 1,4 fois sur 1 processeur, 1,3 fois sans
  KVM et 5,4 fois sous KVM sur 4) ; ne pas être
  plus lent que le tas de 0.33.0 est donc plus strict.
- Scénario `heap-tight` (relecture de f7c47dc, M-A et m-e), sur le vrai
  `ProcessHeap` borné à 2 Mio : un fil seul à huit profondeurs de pile ne
  découpe pas plus que ce que gardent trois caches pleins de blocs de
  2 Kio (24 + 48 = 72 pages ; relecture de 54f2558, m1), et un bloc
  de 1,5 Mio tient encore (rouge avec la page de `rsp`) ; à quatre
  profondeurs voisines dans chacune de trois régions éloignées, le
  surplus de blocs de 1 Kio reste sous 8 pages par tranche vue plus une
  marge nommée (m2, rouge avec la page de `rsp`) ; trois fils qui allouent
  ensemble jusqu'au refus passent par `after_drain`, chaque refus est
  jugé (m5 : au refus d'un fil, les fils tiennent ce qu'un fil seul
  obtient ensuite, à une recharge en cours par autre fil près) et ils
  tiennent à la fin autant de blocs qu'un fil seul.
- Vidage au refus (relecture de 54f2558, m3) : entre deux caches, seul un
  bloc déjà libre est pris (`SizedHeap::take_listed`) ; une page neuve
  n'est demandée qu'une fois par passage, à sa fin, et non plus à chaque
  cache (65 appels au noyau par passage sous le verrou central).
  Essai hôte `a_refusal_asks_for_a_new_page_once_per_pass_not_once_per_cache`.
- Verrou du tas central : un sommeil refusé qui dure (compte épuisé ou
  erreur durable de `futex_wait`) cède le processeur après chaque recul
  le plus long (relecture de f7c47dc, m-f).
