# Révocation des projections mémoire (0.38.0)

Demande OB-6 d'Opale. Un pilote confie une plage de mémoire à un client,
puis la réutilise pour un autre. Avant cette version, le premier gardait sa
projection et lisait ou écrivait chez le second.

## Ce que garantit `memory_revoke(h)`

`h` porte `REVOKE` : c'est la poignée rendue à celui qui a dérivé la
mémoire en demandant ce droit. Quand l'appel rend 0 :

- plus aucun cœur ne lit ni n'écrit par une projection de cette mémoire ni
  d'une mémoire dérivée d'elle, dans aucun processus, celui qui révoque
  compris ; les écritures parties avant sont visibles ;
- toutes leurs poignées sont mortes (`InvalidHandle`), `h` la dernière ;
- une plage de l'arène DMA attachée par sa propre poignée a quitté le
  domaine de sa fonction PCI ;
- la source garde ses poignées et ses projections : la même plage se dérive
  de nouveau.

Un accès ultérieur est une faute de page de celui qui le fait. Il en meurt,
sauf s'il a posé un relais de faute.

**Ce que l'appel ne garantit pas.**

- **Les périphériques, avec ou sans IOMMU.** La révocation arrête les
  processeurs. Un périphérique qui atteint la place par un attachement ou
  une épingle de la source y écrit encore ; sans IOMMU, il l'atteint
  toujours. Le noyau ne ferme pas ces accès : ils appartiennent à la source,
  qu'un pilote attache une fois pour tous ses clients, et il ne sait pas
  quand la carte a fini. Avant de réemployer la place, le pilote révoque
  (plus aucun travail neuf n'y est préparé), puis retire la plage des tables
  de la carte (`UNMAP_BLOB` pour virtio-gpu) ou l'arrête, et attend qu'elle
  le confirme.
- **Ce qui ne vient pas de `h`.** Une projection de la source ou une autre
  dérivée de la même plage restent. Un bloc `memory_create_dma` obtenu avec
  une plage d'arène comme autorité ne vient pas d'elle et survit.
- **Deux attachements qui se recouvrent.** Si une plage et une de ses
  dérivées sont attachées à la même fonction, la fin de la dérivée, par
  révocation ou par `handle_close`, ferme leurs pages communes : la carte
  faute ensuite sur elles. Un pilote n'attache que l'une des deux.
- **L'arrivée sur le bus.** Les écritures combinées ont quitté les cœurs,
  mais peuvent être encore en route vers la carte. Qui doit les savoir
  arrivées relit un registre de la carte.

`InvalidHandle` rendu par la poignée de l'auteur veut dire « déjà fait ».
Une poignée sans `REVOKE` rend `AccessDenied`, même pendant une révocation.

## Pourquoi un droit nouveau, et à la dérivation

`MANAGE` ne convenait pas : il se délègue, et vaut pour détruire l'objet.
Un client qui le reçoit reprendrait la mémoire aux autres. `REVOKE` (bit 10)
suit d'autres règles :

- il se demande dans les droits de `memory_derive`, même si la source ne le
  porte pas : il ne donne rien sur elle, seulement sur ce que l'appel crée.
  On ne peut donc pas révoquer ce qu'on n'a pas dérivé ;
- il ne se transmet jamais : `handle_duplicate` et `process_grant` le
  refusent (`AccessDenied`), un message aussi si le masque le laisse.
  L'auteur envoie une copie sans lui ;
- ni la création d'un objet ni les racines du démarrage ne le donnent.

## Qui projette accepte

`memory_map` d'une mémoire qu'on peut reprendre exige `ACCESS_REVOCABLE`
(bit 3 de l'accès), sinon `AccessDenied`. Sans cela, un client confierait
son tampon à un serveur, le reprendrait et le tuerait d'une faute de page.
Le bit ne donne aucun droit et n'est pas gardé. `memory_protect` le refuse.
Projeter chez un autre processus demande déjà `MANAGE` sur lui, qui permet
de le tuer.

Pour la même raison, une telle mémoire ne sert ni de tampon de messages
(le noyau y écrirait), ni de source à `memory_pin` (le périphérique y
écrirait) : `AccessDenied`. `object_destroy` la refuse aussi : celui à qui
elle est confiée viderait la poignée de l'auteur.

## Structure

Une dérivée révocable, et toute dérivée d'une telle mémoire, est *suivie* :

- son enregistrement (192 octets au lieu de 128) porte son parent, ses
  enfants, la liste de ses projections et sa place chez son auteur ;
- l'enregistrement de chacune de ses projections (80 octets au lieu de 64)
  porte deux liens ;
- un enfant tient son parent, si bien que la chaîne reste entière quand un
  maillon n'a plus ni poignée ni projection.

Huit suivies de suite au plus (`MAX_DERIVE_DEPTH`, `Exhausted` au-delà). Les
autres mémoires ne changent ni de taille ni de chemin : retrouver leur
poignée lit un mot de plus de leur en-tête.

## Invariants

1. **Rien ne naît après le début.** La première passe pose
   `FLAG_RECALLED` sur la tête. Dès lors ni elle ni une descendante n'est
   trouvée par une poignée, n'a de page prise à la faute, ni ne change
   d'accès. Ce qui reste à défaire ne fait que décroître.
2. **Par les feuilles.** Une passe défait les enfants, puis les
   projections, puis les poignées. Une mémoire qui finit n'a plus ni enfant
   ni projection.
3. **La poignée de l'auteur en dernier.** L'appel se refait avec elle et ne
   demande aucun autre état.
4. **La TLB avant le verrou.** Le verrou du noyau n'est rendu, et aucune
   trame ne l'est, qu'une fois chaque cœur acquitté (`smp::tlb_complete`).
   L'acquittement suit une instruction sérialisante, qui vide aussi les
   écritures en vol du cœur, combinées comprises.
5. **Listes exactes.** Une projection d'une mémoire suivie est dans sa liste
   une fois, de `memory_map` ou d'une coupe jusqu'à sa fin.

## Bornes

Une passe fait au plus 64 poignées, ou 8 projections, ou un parcours de
tables (`WALK_BUDGET`, 512 entrées) en plus. Une dérivée de l'arène qui
finit compte en plus un huitième de ses pages, qui se rendent une à une
(4 096 au plus). La dernière action d'une passe peut en finir une, avec les
maillons au-dessus d'elle que plus rien ne tient : huit dérivées au plus,
donc 32 768 pages d'arène au pire. Puis elle rend le verrou. Le
noyau refait l'appel de lui-même, comme `memory_pin` : le processus ne voit
jamais `WouldBlock` et peut être préempté entre deux passes.

Le nombre de passes dépend de ce que les clients ont fait de la mémoire :
poignées, dérivées et projections, toutes payées par leur compte, 4 096
projections au plus par processus. Chaque passe est bornée par une
constante ; l'appel entier l'est par ces quotas, pas par une constante. Une
mémoire de 256 pages au plus, projetée une fois et tenue par une dizaine de
poignées, se reprend en une passe.

**Un client choisit donc la durée.** Avec `MAP` seul, il peut projeter la
mémoire 4 096 fois : au moins 512 passes, chacune avec une invalidation de
tous les cœurs. L'appel n'a ni échéance ni abandon, et la mort de l'auteur
paie le même travail avant d'être annoncée. Un pilote donne à ses clients
un quota serré, qui borne leurs projections, et révoque hors du fil qui
sert l'écran ou les interruptions. Les autres processus tournent entre deux
passes.

## Mort de l'auteur

Le démontage d'un processus a une étape de plus, après ses fils et avant ses
poignées : il révoque une à une les mémoires de `P_REVOCABLE`, même celles
dont l'auteur a fermé la poignée. Sa fin n'est annoncée (`PROCESS_DEAD`,
notification de fin du processus) qu'après. Un superviseur qui attend cette
annonce, comme `init`, relance le pilote sur une place que plus aucun
processeur ne voit.

**Seuls `PROCESS_DEAD` et cette notification valent annonce.** Les fils
finissent avant la reprise. Un client en attente de réponse lit alors
`PeerClosed`, et une notification de fin de fil part. Entre ce signe et
l'annonce, ceux qui tiennent la mémoire la lisent et l'écrivent encore, et
le noyau n'empêche pas de créer un autre processus : le quota que le mourant
n'utilisait pas est rendu dès `process_kill`. Relancer sur `PeerClosed` ou une fin de
fil serait donc trop tôt.

Seules les mémoires dérivées avec `REVOKE` sont reprises. Une mémoire
prêtée sans lui garde la règle de la 0.10.2 et reste à ceux qui la
tiennent : la reprendre tuerait un serveur à la mort d'un de ses clients,
sans qu'il l'ait accepté. Un pilote qui veut la garantie demande donc
`REVOKE` pour tout ce qu'il confie.

## Courses étudiées

Chaque appel tient le verrou du noyau ; seules comptent les passes.

| Course | Issue |
|---|---|
| `memory_map` ailleurs | avant : dans la liste, défaite ; après : `InvalidHandle` |
| faute de page ailleurs | avant : l'entrée est retirée ; après : `BadAddress`, le fautif meurt |
| poignée en file dans un message | elle reste dans la table de l'émetteur jusqu'à la livraison ; la livraison échoue, rien n'arrive |
| poignée livrée | elle est chez le receveur, vidée comme les autres |
| double révocation | par la poignée de l'auteur, la seconde aide ou lit `InvalidHandle` : c'est fait |
| révocation d'un ancêtre et d'une descendante | les deux avancent, la descendante finit la première |
| projection chez celui qui révoque | retirée aussi ; il ne doit plus y toucher |
| client qui retire, coupe ou meurt entre deux passes | ses listes suivent |
| auteur tué pendant l'appel | son démontage finit le travail |

## Essais

`lib/cap/src/tests/revocable.rs` (dont une suite au hasard qui vérifie les
listes à chaque geste), et les scénarios `memory-revoke` et
`memory-revoke-smp4`. L'un de leurs temps révoque une mémoire de 400
projections, donc en plus de cinquante passes, pendant que d'autres
processus la projettent, la dérivent, la copient, l'envoient par message et
y écrivent. À quatre processeurs, l'un d'eux doit s'être vu refuser la
mémoire alors qu'une projection restait à défaire : c'est la preuve qu'un
appel a tourné entre deux passes. Mutations vues rouges : sans invalidation
des autres cœurs ou avec tout le travail en une passe, le scénario à quatre
processeurs échoue ; sans l'étape de démontage, les deux échouent.
