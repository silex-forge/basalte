# Changelog

> **Renommage (0.5.12).** Ce dépôt s'appelait Silex ; le noyau en est
> devenu un projet à part, **Basalte**. Les entrées jusqu'à 0.5.11 sont
> gardées telles quelles : elles nomment les crates `silex-*`, les
> variables `SILEX_*` et l'archive `silex-<version>-esp.tar.gz`, devenues
> `basalte-*`, `BASALTE_*` et `basalte-<version>-esp.tar.gz`.

## 0.44.1 — 2026-12-27 · « Ce qui est prouvé »

**Sujet sensible (IOMMU, mémoire réservée) : corrections d'après deux relectures
de la 0.43.0 et de la 0.44.0.**

- **`dma_confined` répond 0 pour toute fonction hors du bus 0.** Il pouvait
  répondre 1 derrière un commutateur ou un pont, où deux cartes peuvent s'écrire sans
  passer par l'IOMMU, ou se confondre. L'attache (`memory_attach`) n'y change
  pas.
- **Promesses ramenées à ce qui est prouvé** : l'IOMMU n'autorise pas la carte
  graphique à écrire dans sa mémoire volée, ce que QEMU vérifie ; qu'une vraie
  carte passe par l'IOMMU pour cette mémoire n'est pas vérifié, et le contraire
  est soupçonné. Vaut aussi pour les 0.42.1 et 0.42.2.
- **Écrit** : la mémoire volée peut contenir autre chose que l'image ; rien n'est
  effacé d'un titulaire à l'autre ; la table d'adresses garde son contenu après
  son titulaire (dette) ; le type de cache est à la charge de qui dérive.
- L'autotest exige que la mémoire volée contienne tout le tampon d'écran, et non
  une de ses pages, et que la fenêtre du noyau existe et soit bien en écriture
  combinée.
- Scénario `display-recorded` (152 en tout) : les registres relevés sur la
  machine d'essai, décodés de bout en bout. Essais de l'hôte seulement : une unité arrêtée
  après une première réponse, une seconde unité à l'arrêt, une fonction derrière
  un pont.

## 0.44.0 — 2026-12-27 · « De quoi écrire »

**Sujet sensible (mémoire réservée, IOMMU, types de cache) : à relire avant
publication.** Demandes 1 et 2 du pilote Intel. Essayé sur l'hôte avec les
valeurs relevées, et sous QEMU avec des plages simulées ; jamais sur la carte.

- **La mémoire volée des puces 8086:7d51 et 8086:7d55 se dérive** de la racine
  des périphériques, sans la partie que la carte se réserve. Refusée, avec la
  raison au journal, si la carte la dit fermée au processeur ou si cette partie
  n'en est pas exactement le sommet.
- **Leur table d'adresses aussi, si le DMA de la carte est traduit** : qui
  l'écrit choisit ce que la carte lit et écrit en mémoire. Sans IOMMU, refusée ;
  mais le premier BAR y mène aussi, et le noyau le donne comme tout BAR : ce
  refus n'est une barrière que si le gestionnaire ne prête pas ce BAR.
- **Mémoire volée et tampon d'écran d'une seule dérivation**, en écriture
  combinée. Le noyau projetait l'écran avec un autre type de cache : il emploie
  désormais le même.
- **L'autotest arrêtait le démarrage** si le tampon d'écran touchait une page
  prêtée : ces pages voisines ne sont plus tenues pour interdites.
- Une mémoire volée qui partage une page avec la FACS ou une table ACPI est
  refusée, comme l'OpRegion l'était.
- L'IOMMU n'autorise toujours pas la carte à écrire dans la mémoire volée ; non
  vérifié sur une vraie carte.
- Scénarios `display-over-screen` et `display-table` (151 en tout).
  `quota-exhaust-iommu` demande maintenant l'IOMMU sans remappage des
  interruptions : une version de QEMU l'activait d'elle-même.

## 0.43.0 — 2026-12-27 · « Confinée, vraiment ? »

**Sujet sensible (IOMMU) : à relire avant publication.**
Demande 9 de Quartz (sa dette D7) : le gestionnaire de périphériques ne pouvait
voir qu'une unité déclarée dans la DMAR, pas une traduction en marche.

- **Appel `dma_confined(page de configuration)`** (numéro 6, droit `READ`) : 1 si
  les requêtes DMA de cette fonction PCI sont traduites, 0 sinon. Lu dans les
  registres à chaque appel ; une seule unité arrêtée, et la réponse est 0 pour
  toute carte. Aucun appel existant ne change.
- `basalte_sys::dma_confined`. Scénarios `iommu` et `iommu-none` : la réponse,
  puis la carte qui la confirme.

## 0.42.2 — 2026-12-27 · « Huit secondes, pas moins »

**Sujet sensible (IOMMU) : à relire.** Corrections d'après les secondes
relectures de la 0.42.1.

- **Une plage réservée au nom de la seule carte graphique n'est plus ouverte aux
  autres cartes**, même quand le noyau ne connaît pas l'image du micrologiciel.
  Reste ouverte à une carte jamais attachée, comme avant : une plage qui en
  nomme d'autres, et qui couvrirait une image inconnue du noyau.
- **Écrit** : aucune attache ne permet à la carte graphique d'écrire dans la
  mémoire volée que le noyau connaît ; les tampons d'un pilote viennent de
  l'arène. Une carte que son micrologiciel fait écrire dans cette mémoire
  (compression d'image, par exemple) se le voit refuser : soupçonné, jamais
  observé. Au premier essai réel, chercher `iommu: blocked write by 00:02.0`.
- `trial-deadline` : les battements du contrôle de la minuterie ne comptent
  plus ; l'échéance pouvait tomber un dixième de seconde trop tôt. Le scénario
  refuse désormais moins de 7,95 s pour 8.
- Un cœur qui n'attend que sa propre minuterie ne dit plus `while waiting for a
  core`.
- `quiet-screen` : chaque caractère écrit par le chargeur doit être encore à
  l'écran ; un seul point gris suffisait.

## 0.42.1 — 2026-12-27 · « Lire, et rien de plus »

**Sujet sensible (IOMMU, arrêt de la machine) : corrections d'après deux
relectures des 0.40.0 à 0.42.0, à relire.**

- **L'image du micrologiciel, quand le noyau la connaît, n'est ouverte ni en
  écriture ni à une autre carte.** Une plage réservée (RMRR) qui la recouvrait rendait l'écriture à la
  carte graphique, et l'image à toute carte jamais attachée. Cette partie reste
  fermée, dans tous les domaines, et le journal le dit : `iommu: reserved range
  … overlaps the firmware image`.
- **Première attache de la carte graphique bien moins chère** : les tables de
  l'image, faites une fois au démarrage, sont reprises par le domaine du pilote
  au lieu d'être refaites, interruptions masquées, à chaque attache. Pour
  136 Mio : 70 écritures au lieu de 34 886, 3 tables à sa charge au lieu de 71 ;
  mesuré une fois sous KVM, à 3 GHz : 0,2 ms au lieu de 9.
- **Rien ne s'ouvre qui ne soit décrit d'un bout à l'autre par la carte
  mémoire** ; un trou, et la plage entière est refusée. Les registres du premier
  BAR ne sont lus que s'il est en mémoire, sur 64 bits, dans les adresses du
  processeur et hors de la mémoire vive.
- Une plage trop haute pour l'unité est dite, et n'emporte plus le tampon
  d'écran qu'elle contient ; l'annonce des plages gardées attend que l'unité de
  la carte traduise ; sans image à garder, aucun identifiant de domaine n'est
  réservé.
- **`trial-deadline`** : compte aussi les battements, pour un TSC dont la
  fréquence change ; supporte un TSC qui reboucle ; la troisième panique
  redémarre sans repasser par la console ; `system_power` n'essaie le port
  0xCF9 qu'une fois. Un cœur qui attend le dit : `trial deadline reached while
  waiting for a core`.
- **Écrit** : qui tient la carte graphique peut lire l'écran par elle, et un
  travail laissé dans la carte le peut encore après son pilote.
- Essais : écriture refusée dans chacun des trois états, bords de la mémoire
  volée, plage réservée recouvrante (`iommu-inherited-overlap`), panique
  silencieuse (`trial-panic-silent`), verrou réellement tenu (`trial-frozen`),
  écran du chargeur intact et non plus seulement sans texte du noyau
  (`quiet-screen`).

## 0.42.0 — 2026-12-27 · « Revenir toute seule »

**Sujet sensible (arrêt de la machine) : à relire avant publication.**
Demande D-ESSAI-RETOUR de l'assemblage : la machine d'essai n'a pas de chien
de garde matériel qui morde ; un noyau figé la perdait jusqu'à un appui long.

- **Construction d'essai `trial-deadline`** : 240 s après la mise en route de la
  minuterie, la machine redémarre, quoi qu'il tourne. Rien ne repousse
  l'échéance, et elle ne prend aucun verrou. Chaque cœur la regarde à chaque
  interruption de sa minuterie et à chaque tour d'attente d'un verrou ou d'une
  invalidation : un cœur figé qui tient le verrou du noyau n'arrête plus tout.
- Une panique, même avant la minuterie, et la fin ou la mort d'`init`
  redémarrent aussitôt, journal écrit.
- Port 0xCF9 d'abord, à chaud, pour garder le journal en mémoire ; puis le
  registre de l'ACPI, puis une triple faute. `system_power` suit le même ordre
  dans cette construction.
- Au journal : `diagnostic: trial deadline 240 s, …`, puis
  `diagnostic: trial deadline reached, warm reboot`.
- Hors d'atteinte : un blocage avant la minuterie, ou tous les cœurs figés à la
  fois hors d'une attente. Aucun redémarrage n'a été essayé sur une vraie
  machine.
- Un noyau livré ne change pas : tout est retiré à la compilation.
- Scénarios `trial-deadline`, `trial-frozen`, `trial-panic` et `trial-end`.

## 0.41.0 — 2026-12-27 · « Ne pas toucher à l'écran »

Demande D-ESSAI-CONSOLE de l'assemblage : pendant un essai de la carte
graphique en lecture seule, ce qui change à l'écran ne doit rien au noyau.

- **Construction d'essai `trial-quiet-screen`** : le noyau ne projette jamais le
  tampon d'écran et n'y écrit aucun point, ni ligne, ni jalon, ni panique. Le
  journal, sa copie en mémoire et le port série reçoivent tout, et la ligne
  `screen: … never drawn by this trial kernel` le dit. Un service peut toujours
  projeter le tampon ; le chargeur a peint ses jalons avant.
- Comme toute construction d'essai, elle porte la marque que `dist` refuse.
- Scénarios `quiet-screen` et `quiet-screen-panic`, jugés sur une capture de
  l'écran.

## 0.40.0 — 2026-12-27 · « L'écran reste allumé »

**Sujet sensible (IOMMU) : à relire avant publication.**
Demande D-ESSAI-IOMMU de l'assemblage : sur la machine d'essai, aucune plage
réservée n'est déclarée pour la carte graphique. En activant la traduction, le
noyau lui aurait refusé la lecture de l'image du micrologiciel, et l'écran
pouvait s'éteindre. Le refus a été reproduit sous QEMU avant la correction.

- **La carte graphique intégrée (00:02.0) garde la lecture de son image** : la
  mémoire que le micrologiciel lui a donnée, et le tampon d'écran s'il est
  ailleurs en mémoire réservée. Lecture seule ; aucune autre carte ne la voit.
  Un pilote qui l'attache la garde ; il part, elle reste.
- Cette mémoire se lit dans les registres de la carte sur les puces 8086:7d51
  et 8086:7d55, dont l'espace de configuration ne la donne plus. Elle n'y est
  pas encore dérivable par un pilote.
- Au journal : `iommu: display 00:02.0 keeps reading <début>-<fin>, the firmware
  image`, ou `… has no known image in memory, its screen may go dark`.
- Table DMAR : 16 portées par unité au lieu de 8, au-delà desquelles le noyau
  renonce à l'IOMMU.
- Scénario `iommu-inherited-screen`. Rien n'est prouvé sur une vraie carte
  graphique.

## 0.39.0 — 2026-12-26 · « À l'heure dite »

**Sujet sensible (ordonnanceur, minuterie) : relu avant publication, et
corrigé d'après la relecture.**
Demande B-BATTEMENT de l'assemblage : un appel borné à 5 ms rendait la main
après 5 à 23 ms, parce que les échéances attendaient le battement de 10 ms.

- **Échéances à 10 µs** : attentes, pauses et appels bornés finissent à leur
  échéance, arrondie au-dessus à 10 µs, jamais avant. Retard médian mesuré
  sous KVM : 12 à 23 µs, à 1 et 4 cœurs ; 99 sur 100 en 61 µs au plus, sauf
  dans une passe sur vingt (jusqu'à 4 ms, sans doute un cœur repris par l'hôte).
- **Minuterie armée à la demande**, en mode « une fois », sur chaque cœur. Le
  battement d'ordonnancement reste à 10 ms ; sans échéance proche, un cœur au
  repos ne se réveille pas plus qu'avant.
- **Un cœur en retard n'emporte pas les échéances des autres** : une échéance
  n'est laissée à un autre cœur que s'il a une interruption armée pour elle
  et la prend à l'heure ; le battement de chaque cœur sert de filet.
- **Repli, cœur par cœur** : sans ARAT, sans TSC invariant, ou si la minuterie
  « une fois » manque son essai de démarrage, le cœur garde la minuterie
  périodique de la 0.38.1. Le noyau le dit : `timer: fine deadlines: yes`, ou
  `no on …` avec la raison. Sous QEMU, il faut `-cpu host,+invtsc` ; sans KVM,
  le repli s'impose toujours.
- **Une minuterie qui se tait est relancée** par les autres cœurs ; une
  horloge qui recule ne prive plus un cœur de ses battements. Un cœur resté
  sourd à dix relances est signalé une fois au journal
  (`timer: cpu <n> silent after …`).
- **Pas d'abus par des échéances rapprochées** : sur un cœur qui exécute un
  fil, 50 à 300 µs séparent deux interruptions d'échéance, et chacune
  réveille au plus 64 fils. Ce temps n'est pas compté au fil interrompu.
- `stats_read`, page d'un cœur : trois mots de plus (interruptions
  d'échéance, échéances perdues, échéances fines servies ou non). Les dix
  premiers ne changent pas.
- **Un cœur retenu pendant qu'il s'arme n'est plus en retard** : l'heure et
  le départ de la minuterie viennent d'une seule lecture du TSC, et un
  décompte écrit trop tard est refait. Sans cela, une échéance pouvait
  attendre le battement suivant.
- Scénarios `deadline-lag`, `deadline-lag-smp4`, `deadline-no-arat`,
  `deadline-no-invariant-tsc`, `timer-faults` et `deadline-held` : aucune échéance en avance,
  aucune perdue, plancher exercé, chaque cœur bat encore à la fin. Les deux
  derniers sont sautés, et `xtask` l'écrit, là où les échéances fines ne
  peuvent pas exister (sans KVM, sans TSC invariant ou sans ARAT). Sur un hôte
  lui-même virtuel, les bornes de temps sont dites sans être jugées.
- Conception, invariants et mesures :
  `docs/design/2026-12-26-echeances-fines.md`.

## 0.38.1 — 2026-12-26 · « Une valeur que tout hôte accepte »

Reprend la 0.38.0, poussée sans être étiquetée : sa CI était rouge.

- Scénario `adverse-start` : son code d'injection laissait à `sysenter` une
  pile et une entrée sur 64 bits, que l'hôte AMD de la CI refuse (faute de
  protection générale, vue aussi sur l'étiquette v0.36.0). Il y laisse des
  valeurs non nulles sur 32 bits ; le noyau doit toujours les effacer. Ni la
  révocation ni le noyau livré n'étaient en cause.

## 0.38.0 — 2026-12-26 · « Prêter, puis reprendre »

**Sujet sensible (droits, démontage, TLB) : à relire avant publication.**
Demande OB-6 d'Opale : un client qui gardait la projection d'une mémoire
partagée lisait ensuite celle qui avait pris sa place.

- **`memory_revoke` (appel 5)** : au retour, plus aucun cœur ne lit ni
  n'écrit par une projection de cette mémoire ou d'une de ses dérivées, et
  toutes leurs poignées sont mortes. Un accès ultérieur est une faute de
  page de celui qui le fait. L'appel avance par passes bornées, que le
  noyau refait lui-même.
- **Les périphériques ne sont pas arrêtés**, avec ou sans IOMMU, s'ils
  atteignent la place par un attachement ou une épingle de la source.
  Avant de la réemployer, le pilote la retire des tables de la carte ou
  arrête celle-ci, après la révocation, et attend sa confirmation.
- **Droit `REVOKE` (bit 10)** : se demande à `memory_derive`, ne porte que
  sur la mémoire dérivée, ne se copie, ne se confie ni ne s'envoie.
- **Mort de l'auteur** : ce qu'il a dérivé avec `REVOKE` est repris avant
  que sa fin ne soit annoncée (`PROCESS_DEAD`, notification de fin du
  processus). `PeerClosed` et les fins de fil viennent avant la reprise :
  ne pas relancer dessus. Une mémoire dérivée sans ce droit reste à
  ceux qui la tiennent, comme avant.
- **`ACCESS_REVOCABLE` (accès 8)** : `memory_map` l'exige pour une mémoire
  révocable ou dérivée d'une telle (`AccessDenied` sinon). Un serveur ne
  meurt donc pas du tampon d'un client sans l'avoir accepté.
- Une telle mémoire ne sert ni de tampon de messages ni de source à
  `memory_pin`, et `object_destroy` la refuse ; huit dérivations de suite au
  plus (`Exhausted`).
- Les mémoires ordinaires gardent leur taille et leur comportement.
  `ABI_REVISION` reste à 2 : rien n'a changé de sens.
- Scénarios `memory-revoke` et `memory-revoke-smp4`, 134 en tout.
- **`heap-scale` juge essai par essai.** Il comparait deux médianes : quand
  l'hôte changeait de cadence au milieu des essais, elles tombaient de part
  et d'autre, et le scénario refusait un tas plus rapide dans presque
  chaque paire. Il prend la médiane des rapports. Le tas ne change pas.
- CI : `miri-cap` prenait 84 minutes pour une coupure à 90. Ses 21 essais
  les plus longs passent dans `miri-cap-long`, ceux de la révocation dans
  `miri-cap-revocable` ; aucun essai n'est retiré.
- Conception, invariants et courses :
  `docs/design/2026-12-26-revocation-des-projections.md`.

## 0.37.0 — 2026-12-25 · « À qui est chaque page »

- **Rupture d'ABI : `ABI_REVISION` passe à 2.** Un nombre change de sens :
  `memory_derive` avec 0, depuis une plage de périphérique en écriture
  combinée, rend de l'écriture combinée et non plus une plage sans cache.
  Et `CACHE_WRITE_COMBINING` depuis une plage sans cache est refusé.
  Depuis la racine des périphériques, rien ne change.
  - Rien n'est refusé au démarrage : ni le noyau ni `init` ne lisent la
    révision d'un programme. Ceux bâtis avec la révision 1 tournent tels
    quels, sans reconstruction, s'ils ne redérivent pas une plage combinée et
    ne demandent pas l'écriture combinée à une plage sans cache.
  - À relire en changeant d'épingle : tout `memory_derive` dont la source
    n'est pas la racine. Des registres pris avec 0 dans une plage combinée
    verraient leurs écritures regroupées et réordonnées : les dériver de la
    racine. Quartz ne dérive que de racines.
- **`stats_read`, page 3 (`STATS_KERNEL`)** : mémoire vive de la machine,
  trames distribuées, libres, prises par les processus, prises par le noyau,
  arène DMA. Distribuées = libres + processus + noyau. Demande du Moniteur :
  il déduisait la part du noyau des pages débitées, qui comptent les mémoires
  créées et jamais touchées, et affichait 0.
- **`boot-entry:<entrée>+give`** au manifeste (demande du shell) : le
  service reçoit cette entrée de l'image avec `EXECUTE`, `DUPLICATE` et
  `TRANSFER` en plus de `READ` et `MAP`. Il peut lancer le programme
  (`Loader::spawn_from`) et le confier, sans voir ni l'image ni ses autres
  entrées. Refusé par défaut, entrée par entrée ; toujours refusé à la
  priorité `app`. Une entrée qui n'est pas un programme (`wifi.conf`) ne se
  confie jamais : la construction de l'image refuse le manifeste, `init`
  refuse de lancer le service. Scénarios `boot-entry-give` et
  `boot-entry-data`.
- **`peer:<service>`** au manifeste : l'indice d'un autre service, par son
  nom, au bloc de départ (`StartBlock::peer`), sans poignée vers lui ni
  obligation qu'il déclare `receive`. C'est l'étiquette que portent ses
  appels : un serveur reconnaît un client sans compter les lignes du
  manifeste. L'étiquette prouve de qui vient la poignée, pas qui appelle :
  avec `endpoint:<serveur>+give`, les programmes lancés par ce client la
  portent aussi, et une relance la garde. `peer:` est refusé à un service visé
  par un `registry:`, dont l'étiquette est un masque de classes. Un service
  construit avec un `basalte-sys` plus ancien refuse
  un bloc de départ qui en porte. Demande d'Opale (OB-7), scénario
  `call-deadline`.
- **Grande mémoire de carte** : scénario `device-window`, 132 en tout. Une
  BAR de 256 Mio au-dessus de 4 Gio se dérive en un appel, se redérive par
  morceaux, s'écrit et se relit. Rien n'a changé dans le noyau pour cela
  (OB-2). Les modes de cache y sont chronométrés sans être jugés : lancé une
  fois à la main avec `honor-guest-pat=on`, 128 Kio s'écrivent en 4,3 ms sans
  cache et en 4 µs en écriture combinée (OB-4, premier cœur seulement) ; sans
  cette option, KVM ignore la PAT de l'invité et les deux temps sont égaux.
- **`memory_derive`, mode de cache hérité** : il se choisit en dérivant de la
  racine des périphériques, comme avant ; une dérivée d'une plage de
  périphérique garde celui de sa source. 0 (`CACHE_DEFAULT`, nouveau nom de
  la même valeur) hérite, là où il rendait la plage sans cache ;
  `CACHE_WRITE_COMBINING` depuis une plage sans cache : `AccessDenied`. Qui
  ne tient qu'une plage ne peut plus donner deux modes à une même page ; qui
  tient la racine le peut toujours. Demande d'Opale
  (OB-5).
- **`handle_info` d'une `Memory`** dit son mode de cache, bits 26 et 27 du
  mot (`INFO_CACHE_*`). Un programme qui compare le mot entier d'une mémoire
  de périphérique doit en tenir compte.
- **`process_status`, page 3 (`PROCESS_STATUS_QUOTA`)** : pages débitées,
  pages réservées aux processus créés, limite, lues au même instant
  (`basalte_sys::process_quota`). Demande de Pyrite. La page 0 et la
  structure `Status` ne changent pas.
- Les autres pages de `stats_read` ne changent pas ; `STATS_VERSION` reste 1.
- Le noyau compte les trames qu'il prend pour les processus, tables de
  l'IOMMU débitées comprises. Un noyau de développement s'arrête si ce compte
  dérive.

## 0.36.0 — 2026-12-24 · « Chacun son tour, chacun sa part »

**Sujet sensible (démontage, droits, interruptions, IOMMU, entrée du
noyau) : à relire avant publication.** Suites de l'audit du noyau, constat
par constat dans `docs/audit/2026-12-24-noyau.md`.

Ce qui change pour les programmes :

- **`process_create`** : arbre de 16 niveaux au plus (`QuotaExceeded` au-delà).
- **`memory_derive`** d'une plage de la racine de l'arène DMA : `Busy` tant
  qu'une dérivée la tient. La racine de l'arène ne se projette ni ne
  s'attache plus (`AccessDenied`), et une arène a 4 096 pages au plus.
- **`memory_map` et `memory_protect` en exécution** : la première, qui
  scelle, exige `WRITE` sur la poignée et la mémoire entière, pas une
  fenêtre (`AccessDenied`). Une mémoire déjà scellée se projette comme avant.
- **`object_destroy`** : `AccessDenied` sur les objets posés par le noyau
  (`Clock`, `Power`, racines, arène).
- **`process_kill`** d'un processus mourant ou mort : tue ceux qu'il a créés.
- **Une carte qui n'est pas attachée** n'atteint plus l'arène DMA :
  `memory_attach` est nécessaire avant tout accès, avec une IOMMU.
- **`ioports_derive`** : le DMA ISA, l'horloge (0x70-0x77) et les alias du
  PIC et du PIT sur les ponts d'Intel sont réservés, avec les registres
  d'alimentation de l'ACPI (liste dans la référence) ; sur le port 0x64, les
  commandes qui réinitialisent la machine sont refusées.
- **Poignées** : une valeur peut revenir après près de 2³² fermetures, quand
  la table a donné tous ses indices ; jamais faute de quota.
- **`ABI_REVISION` reste à 1.** Elle ne compte que les ruptures de forme :
  numéro d'appel, structure ou convention changés. Aucun ne l'est ici. Des
  appels admis hier sont refusés, avec des codes d'erreur que chacun rendait
  déjà possibles ; un pilote qui projetait ou attachait la racine de l'arène
  est à reprendre.

Ce qui change dans le noyau :

- **Démontage équitable** : chaque créateur a son tour à chaque niveau de
  l'arbre ; tuer des enfants en masse ne retarde plus les autres. Un tour
  vaut 64 unités au plus. Sous KVM, noyau optimisé, démonter un enfant
  direct de la racine prend 6,9 µs avec 16 poignées et 43,7 µs avec 4 096,
  comme en 0.35.0 (7,5 et 48,2 µs) ; plus profond, seuls les accès mémoire
  sont comptés, au plus 1,53 fois ceux de la 0.35.0.
- **Interruptions** : un vecteur inondé est fermé seul dans la table de
  l'IOMMU jusqu'au battement ; un vecteur rendu n'a plus d'entrée. Une
  interruption reçue par un autre cœur que le sien est étranglée là, au-delà
  de huit par battement. La carte d'un pilote mort n'écrit plus au journal.
- **NMI** que la carte n'explique pas : comptée et dite (`traps: unexplained
  NMI ignored (<n> so far)`), plus d'arrêt. Tables isolées, seule la page du
  haut de chaque pile de secours reste visible des processus : les registres
  de l'interrompu n'y restent plus. Son cadre y reste : ce qu'il révèle, et
  ce que risque une machine qui continue après une NMI grave que l'ACPI seul
  annonce, sont dans l'audit.
- **Échéances** : roue à deux étages, les échéances lointaines n'allongent
  plus un battement.
- **Page d'entrée** effacée au changement d'espace sous tables isolées ;
  `sysenter` et la table locale fermés sur chaque cœur ; `CR0.WP` et
  `CR0.NE` posés, `EFER.NXE` exigé.
- **`memory_pin`** par pas de 512 pages, sans changement pour l'appelant ;
  une seule invalidation de l'IOMMU par attache et par fin d'épingle.
- **`log_write`** : la ligne sort verrou du noyau rendu. Deux fils sur deux
  cœurs peuvent voir leurs lignes sortir dans l'ordre inverse de leur
  acceptation, et `lines dropped` séparé de la ligne qu'il précède.
- **Placement d'`init`** : `rdrand`, `rdseed` et le TSC mêlés, sources dites
  (`aslr: entropy from …`).
- **IOMMU** : 256 trames de plus à la réserve du noyau pour les tables de
  contexte ; une unité dont les registres dépassent une page est refusée.
- **Essai `stats`** : ne prend plus un service déjà fini pour un service pas
  encore créé (deux échecs sur 60).
- **Scénarios** : cinq de plus, 129 en tout : `adverse-start` (le pire état
  laissé par le micrologiciel), `no-nxe`, `iommu-none-kpti`,
  `quota-exhaust-iommu`, `spawn-smp4`.
- **Miri** : cinq essais longs de `basalte-cap` ont leur étape, pour tenir
  dans les 90 minutes de la CI. Deux essais font moins de tours sous Miri,
  mêmes assertions : les échéances lointaines et les quarante démontages
  (complets sur l'hôte).

## 0.35.0 — 2026-12-24 · « Ce qui est promis est payé d'avance »

**Sujet sensible (mémoire, quotas, notifications du noyau) : à relire
avant publication.**

- **Tables de pages réservées à la projection.** Une projection
  paresseuse (mémoire anonyme ou fenêtre) prend ses tables de pages à
  `memory_map` (`reserve_tables` : une feuille par tranche de 2 Mio, et
  les niveaux au-dessus), et non plus à la première faute. Un compte qui
  ne peut pas les payer refuse la projection (`QuotaExceeded`, rien
  gardé) ; une faute ne prend plus que sa trame (et les nœuds de l'arbre
  des trames de la mémoire). Avant, une table manquante à la faute,
  compte épuisé, donnait une faute de page au quota, parfois à la
  première instruction d'un processus.
- **Borne d'une projection paresseuse : 1 Gio** (`MAX_LAZY_MAP_PAGES` =
  512 × 512 pages, nouvelle constante de l'ABI ; `InvalidArgument`
  au-delà). La réserve coûte au plus 2 Mio de tables. Les essais qui
  projetaient 4 Gio d'un coup projettent 1 Gio, ou deux fois 1 Gio.
- **Retirer une partie garde les tables du reste** : `prune_at` ne rend
  une table que si sa portée ne touche aucune projection vivante hors de
  la plage retirée ; retirer le tout rend toutes les tables, la
  projection et la table des projections.
- **Quota d'un processus mourant rendu aussitôt** (constat de l'équipe
  Pyrite) : `mark_dying` rend au parent, tout de suite, la part du quota
  ni prise ni réservée (`shed`) ; le reste revient avec le démontage,
  comme avant. Reproduit d'abord : juste après la fermeture d'un enfant
  créé et jamais démarré, le compte du parent gardait `reserved` à 256
  (rouge) ; le « jamais rendu » de Pyrite n'est pas reproduit (le quota
  revenait au démontage, essai de 40 tours vert avant le correctif).
- **Notification orpheline (demande P1 de Pyrite).** Une `Notification`
  compte ceux qui peuvent la signaler (`N_SENDERS`) : ses poignées avec
  `SEND`, comptées dans `insert` et `remove_slot` (création, duplication,
  `process_grant`, transfert, fermeture, démontage, révocation), et les
  tenues du noyau (fin d'un processus, fin d'un fil, vecteur lié). Le
  transfert par message inscrit la poignée chez le receveur avant de la
  retirer chez l'émetteur : jamais de 0 passager. Passé de 1 à 0, elle
  est orpheline pour toujours : ses fils en attente sont réveillés, un
  par pas de la liste de travail du démontage (cinquième genre,
  `orphan_step`), avec les bits présents et `NOTIFY_ORPHANED` (bit 63,
  nouvelle constante de l'ABI) ; ensuite tout `wait` rend aussitôt
  `NOTIFY_ORPHANED` et les bits présents, l'échéance 0 comprise. Le bit
  63 est refusé à `notify`, à `interrupt_bind`, aux bits de fin d'un fil
  et d'un processus (`InvalidArgument`). Liée à un `Endpoint`,
  l'orpheline arrive une seule fois au receveur ; lier une orpheline est
  refusé (`BadState`). `handle_info` d'une `Notification` rend le compte
  dans la taille et le bit `INFO_ORPHANED` (25) dans le mot.
- **Changement visible** : un fil qui attend une notification dont il
  était le dernier émetteur (par sa fin, par exemple) reçoit ses bits
  avec `NOTIFY_ORPHANED` ; l'essai de la fin d'un fil l'attend désormais.
- **Essais** (`lib/cap/src/tests/orphan.rs`, `lib/cap/src/tests.rs`) :
  compte à chaque chemin, trois fils réveillés, `wait` aussitôt ensuite,
  bits présents rendus une fois, mort d'un détenteur, destruction,
  notification de fin tenue par le noyau, transfert sans 0 passager,
  orpheline liée ; tables prises d'avance, faute sans table, retrait
  partiel et total, borne de 1 Gio ; quota d'un enfant jamais démarré.
  L'invariant `check` vérifie qu'une notification est orpheline si et
  seulement si son compte est nul, et qu'il couvre ses poignées `SEND`.
  **Vus rouges** : 6 essais de (a) contre l'`aspace.rs` de la 0.34.0 ;
  7 essais de P1 sur un mutant qui ne rend jamais orpheline, et l'essai
  du transfert sur un mutant qui retire avant d'inscrire ; l'essai du
  quota d'un enfant jamais démarré, avant le correctif.
- **Battements du noyau qui reculaient (défaut présent depuis la
  0.32.0).** `stats-smp4` tombait une fois sur 15 à 30 passes
  (« stats-probe: FAILED (ticks went back) »), sur la 0.34.0 comme ici.
  Les battements « dans le noyau » d'un cœur étaient déduits (total moins
  repos moins processus), trois compteurs lus séparément depuis un autre
  cœur ; le total comptait le battement avant le compteur du processus,
  et une lecture tombée entre les deux voyait un battement de noyau en
  trop, repris à la lecture suivante. `timer::tick` compte désormais
  chaque battement dans le compteur de ce qu'il interrompt (processus si
  l'entrée vient de l'anneau 3, repos si le cœur est dans son `hlt`,
  noyau sinon) : trois compteurs croissants, plus rien de déduit. Le
  repos compte chaque battement reçu au repos et non plus un seul par
  repos. La sonde relit désormais chaque cœur sans cesse pendant ses
  100 ms : **vue rouge 10 fois sur 10** sur l'ancien noyau, verte
  ensuite (compte plus bas).
- **Suites de la relecture indépendante** (cinq mineurs, sur `6ee0e45`) :
  - `notification_bind` refuse (`Busy`) une notification que des fils
    attendent. Liée sous eux, elle n'en réveillait qu'un en devenant
    orpheline ; les autres dormaient sans fin. Vu rouge.
  - `memory_map` compte les tables manquantes d'une projection paresseuse
    avant d'en prendre une. Un compte trop court est refusé sans rien
    prendre ; avant, jusqu'à 516 tables étaient prises, mises à zéro puis
    rendues sous le verrou du noyau. Vu rouge. Une projection de 1 Gio
    acceptée prend toujours ses tables en un appel : durée non mesurée.
  - Commentaires de `user_fault` et de `memory_map` corrigés.
  - Manuel : ce que `NOTIFY_ORPHANED` demande à qui attend en boucle, et ce
    que `handle_info` montre d'une notification.
  - Sous Miri, l'essai `a_long_sparse_range_walks_at_most_512_tables_per_call`
    n'a que 32 tables : la reprise de `memory_unmap` et de `memory_protect`
    après 512 tables n'est exercée que par l'essai d'hôte.
- **À faire par les programmes** : une boucle qui ignore les bits inconnus
  de `wait` tourne à vide quand sa notification devient orpheline, même avec
  une échéance. Reconnaître `NOTIFY_ORPHANED` et cesser d'attendre. Un
  programme qui garde une poignée avec `SEND` n'est pas concerné.
- **Limites** : la page de l'horloge prend encore sa table à la première
  lecture ; une projection paresseuse de plus de 1 Gio se fait en
  plusieurs projections. La liste de travail du démontage reste unique et
  affamable (constat B1 de l'audit du 24 décembre, corrigé en 0.36.0) ;
  les orphelines y ajoutent un cinquième genre, servi à tour de rôle avec
  les autres. `stats-smp4` échoue aussi, 2 fois sur 60 passes (une sur la 0.34.0,
  une ici), sur « stats-blind never ended ». Cause probable, lue mais pas
  prouvée : la sonde prend l'absence de `stats-blind` dans la liste pour
  « pas encore créé » tant qu'elle ne l'a pas vu une fois ; sur 4 cœurs,
  `stats-blind` peut naître, finir et être rendu entre deux relevés
  (10 ms). La sonde attend alors 5 s et échoue. À instruire en 0.36.0.
- **Constats ouverts de l'audit du 24 décembre**, déjà présents dans la
  0.34.0 et corrigés dans la version suivante, avec B1 :
  - B2 : une case de poignée fermée 2³² fois ne resert plus jamais ; un
    serveur qu'on y pousse finit par ne plus avoir de case.
  - B3 : les processus créés par un enfant mort échappent à son créateur et
    gardent leur quota, sans `PROCESS_SUPERVISOR`.
  - D-3 : qui n'a que `MAP` et `EXECUTE` sur une mémoire partagée peut la
    sceller, donc la figer pour les autres.
  - C1 : un pilote qui inonde un vecteur MSI haut retient les interruptions
    de tous les périphériques du même cœur.
  - D-1 : un détenteur de la racine de l'arène DMA peut redériver une plage
    qu'un autre pilote tient, la vider puis la lire.
- **Noté pour plus tard, sans code** (`docs/design/README.md`,
  section 7) : arrêter depuis un terminal tout un groupe de processus,
  un programme `no_std` attaché au terminal ne pouvant pas être arrêté
  au clavier.

## 0.34.0 — 2026-12-23 · « Des caches devant le tas »

**Version étiquetée qui porte les corrections de la 0.33.1 et de la
0.33.2**, aucune des deux n'ayant été étiquetée ; le commit de la 0.33.2
part avec elle, sans étiquette (relu par codex avec la chaîne de la
0.34.0, ses constats corrigés ici seulement) : la 0.33.2 restait plus
lente que le tas de la 0.29.0 (`thread_yield`) sous KVM, sur 1 et sur 4
processeurs. Avec des caches devant le tas central, le tas du processus
ne l'est plus dans aucune des quatre colonnes.

- **Caches devant le tas central** (`basalte_sys::heap::ProcessHeap`,
  `basalte_heap::Cache`). Ce ne sont **pas des caches par fil** : 64
  caches de petits blocs (au plus 2 Kio), **communs à tous les fils**,
  chacun sur sa ligne de 128 octets. Un fil prend celui que désigne
  l'adresse de sa pile (tranche de 16 Kio de `rsp`, hachage de
  Fibonacci ; la page de `rsp` jusqu'à la relecture de f7c47dc) : Basalte
  n'a pas de registre par fil libre (`fs` appartient au programme, à la
  std de Pyrite), et les piles sont disjointes ; rien n'appartient à un
  fil, un bloc peut être rendu par un autre, et rien n'est à rendre quand
  un fil finit. **Deux fils sur le même cache** : il n'y a pas de verrou
  à attendre, un drapeau pris par compare-échange ; le second le trouve
  pris, essaie les trois suivants, puis va au tas central (mesuré dans
  `heap-scale`, 4 fils : 0 à 5 caches trouvés pris par mesure, 0 dans
  deux mesures sur trois). Par classe, un cache garde au plus 16 Kio et
  au moins 32 blocs (`cache_limit`, `CACHE_HELD_BYTES` = 192 Kio en
  tout). Cache vide : un lot du tas central (la moitié de la borne) ;
  borne dépassée : le surplus lui est rendu jusqu'à la moitié. Gros
  blocs : le tas central. Ordre des verrous : un cache, puis le tas
  central. Le chemin court reste dans l'appelant, le reste est à part
  (`#[cold]`). Note de conception : `docs/design/2026-12-24-tas-a-caches.md`.
- **L'algorithme est écrit deux fois.** `basalte_heap::shards` le tient
  sans `unsafe`, éprouvé sur l'hôte et sous Miri (essais rouges de la
  relecture, quatre fils sur huit caches) ; `ProcessHeap` le suit pas à
  pas dans son propre code. **Les essais de l'hôte de `shards` ne
  couvrent donc pas le tas réel.** Passer par les deux traits de
  `shards` coûtait 2 à 7 % en série sous KVM sur 4 processeurs (bissection
  ci-dessous), même implémentés par le tas lui-même ; le tas réel est
  éprouvé par les scénarios `heap-probe`, `heap-guard`, `heap-tight`,
  `heap-scale` et `heap-scale-smp4`.
- **Limite : mémoire découpée pour de bon** (relecture de 5c86716, M2).
  Une page découpée en petits blocs n'est jamais rendue au stock de
  pages, ni sans caches ni avec ; les caches découpent en plus ce qu'ils
  gardent : **au plus 192 Kio par cache, jamais rendus au stock de
  pages ; 12 Mio au pire pour les 64**, quel que soit le nombre de fils.
  **Un fil seul en remplit au moins un par tranche de 16 Kio de pile**
  que traversent ses allocations et ses rendus, plus ceux des sondes si
  son cache désigné est pris : une pile de 64 Kio touche 5 tranches au
  plus (960 Kio au pire pour leurs caches désignés), une pile de 2 Mio
  peut toucher les 64 caches (12 Mio, vrai avec les sondes). Deux fils
  peuvent partager un cache : piles dans la même tranche, ou collision du
  hachage.
  (La première rédaction disait « un seul fil n'en remplit qu'un » : faux,
  relecture de f7c47dc, M-A.) Mesuré sur l'hôte
  (`caches_split_at_most_what_they_can_hold_beyond_the_plain_heap`, 4
  fils sur 4 caches, blocs de toutes les classes) : 260 Kio découpés de
  plus que sans caches. Remèdes essayés et retirés, parce qu'ils coûtaient
  du temps (mesuré) : des caches d'une page par classe (4 ou 16 blocs au
  moins ; 52 et 132 Kio mesurés), et des caches ouverts à la demande
  (rapport ensemble 0,32 au lieu de 0,26). Vider les caches avant une
  grosse allocation ne rendrait aucune page
  (`small_blocks_given_back_never_make_a_page_again`). Le vrai remède,
  rendre au stock une page dont tous les blocs sont revenus, est décrit
  dans la note de conception.
- **Mesures, seconde machine au repos** (QEMU 10.0.13, 6 cœurs physiques
  réservés pour 4 processeurs simulés au plus, charge de l'hôte 1,1 à
  2,2), cinq lancements de `heap-scale` par colonne, chacun mesurant onze
  fois en alternance le tas du processus et le tas de 0.29.0
  (`YieldHeap`) dans la même machine ; médiane des médianes, en ms (4
  fils × 400 000 tours), et médiane des rapports par lancement ; aucun
  des 20 lancements refusé :

  | colonne | série, 0.34.0 | série, 0.29.0 | ensemble, 0.34.0 | ensemble, 0.29.0 | rapport série | rapport ensemble |
  |---|---|---|---|---|---|---|
  | sans KVM, 1 processeur | 677 | 799 | 696 | 791 | 0,88 | 0,88 |
  | sans KVM, 4 processeurs | 737 | 868 | 208 | 977 | 0,86 | 0,21 |
  | KVM, 1 processeur | 49,7 | 50,9 | 49,6 | 50,9 | 0,98 | 0,98 |
  | KVM, 4 processeurs | 56,0 | 57,8 | 17,8 | 82,1 | 0,97 | 0,21 |

  Contrôle de Pyrite (4 processeurs contre 1, KVM, fils ensemble) :
  17,8 / 49,6 = **0,36** (glibc sur l'hôte : 0,62). Le programme de
  Pyrite lui-même n'a pas été relancé ici. **Bissection** de la
  colonne « KVM, 4 processeurs » (dix passes alternées, rapport médian
  série / ensemble, refus sur dix) : 5c86716 0,97 à 0,99 / 0,22 à 0,25,
  0 ou 1 refus ; correctifs de la relecture par `shards` avec des caches
  d'une page, 4 blocs, ouverts à la demande 1,10 / 0,34, 5 ; 16 blocs
  1,06 / 0,31, 2 ; tailles de 5c86716, 64 ouverts 1,07 / 0,26, 3 ;
  ouverts à la demande 1,07 / 0,32, 2 ; petites tailles, 64 ouverts
  1,06 / 0,26, 3 ; traits de `shards` tenus par le tas lui-même 1,01 /
  0,26, 2 ; correctifs portés dans le code de 5c86716 0,99 / 0,22, 0 ;
  cette version, onze mesures par médiane, 0,96 / 0,22, 0 (5c86716 dans
  les mêmes conditions : 0,98 / 0,20, 0). Aucun appel au noyau du tas
  dans la phase série (20 pour les deux tas, ceux des fils). Aucun des
  refus n'est une passe plantée, figée ou hors délai : tous sont le
  contrôle de vitesse.
- **`heap-scale` compare au tas de 0.29.0**, celui de la dernière version
  publiée, v0.33.0 (la 0.33.1 et la 0.33.2 n'ont pas été étiquetées ;
  relecture de f7c47dc, m-d). Le tas à futex de 0.33.2, mesuré une fois
  comme troisième tas en alternance, est plus lent que lui dans chaque
  colonne (série 1,2 fois ; ensemble 1,3 à 1,4 fois sur 1 processeur,
  1,3 fois sans KVM et 5,4 fois sous KVM sur 4) : la comparaison au tas de
  0.33.0 est la plus stricte, et le troisième tas n'est pas gardé (sans
  KVM, `heap-scale-smp4` passait à 61 s). La sonde garde l'essai
  forcé (verrou du tas central tenu 50 ms ; ses fils allouent désormais
  des blocs d'une page, que seul le tas central sert) et le compte des
  réveils, puis mesure **onze fois** chaque tas en alternance et échoue si
  une médiane du tas du processus, en série ou ensemble, dépasse de plus
  de 10 % celle du tas de 0.29.0. Le rapport ensemble / série revient à
  un seuil serré : 150 centièmes au lieu de 400 (le meilleur des mesures
  est comparé). Elle compte aussi tous les appels au noyau de la phase
  série (20, ceux des fils : le tas n'en fait aucun sans dispute).
  `YieldHeap`, fonctionnalité `test-hooks`, est le tas de 0.29.0 tel
  quel, sur sa propre région (768 Gio).
- **Banc rendu honnête, critère inchangé.** Le contrôle de vitesse est
  bloquant dans la porte locale (`cargo xtask check`, étape `qemu-test`)
  et dans la CI, sous KVM quand la machine hébergée l'offre, en émulation
  sinon (`BASALTE_NO_KVM=1`). Avec cinq mesures par médiane, il refusait
  le tas de 5c86716 lui-même une fois sur dix (deux lancements sur trois,
  seconde machine au repos). Désormais **onze mesures par médiane**, et
  les deux scénarios **exécutés seuls** (`serial`, jamais en même temps
  qu'un autre scénario de la porte) ; seuil de 10 % inchangé. Taux
  d'échec sur 5c86716 : 2 sur 30 avec cinq mesures, 0 sur 10 avec onze ;
  sur cette version, 2 sur 10 avec cinq mesures (variante voisine), 0 sur
  30 avec onze (dix passes sous KVM sur 4 processeurs, vingt dans les
  quatre colonnes). 42 s au plus sans KVM, sous le délai par défaut de
  60 s (300 s en CI ; la première rédaction disait 90 s, à tort).
- **Page des futex réservée à la création du deuxième fil**
  (`thread_create`) au lieu du premier sommeil : un fil d'un processus à
  plusieurs fils n'a plus jamais de sommeil refusé faute de compte ;
  compte plein, `thread_create` est refusé en entier, rien n'est créé ni
  débité (deux essais rouges d'abord, dans `basalte-cap`).
- **Relecture indépendante de 409cf00..aa7559d**, chaque constat tranché
  par un essai :
  - *heap_scale rendrait la main avec des piles encore servies* :
    **inexact**. Deuxième fil de l'essai forcé refusé (pile invalide) :
    `heap-scale: FAILED (thread_create)`, processus terminé avant toute
    mesure.
  - *L'attente active ne s'adapte jamais* : **exact**. L'estimation
    entière restait à 0 (`n / 8`) ; essai rouge (budget figé à 4),
    estimation en virgule fixe (`ESTIMATE_ONE` = 16, pas arrondi au
    dessus), essai vert.
  - *Réveils vides sans borne* : **exact**. Après quatre réveils vides
    de suite, le fil qui rend le verrou cède le processeur
    (`Futex::yield_now`, `thread_yield`) au lieu de pauser ; essai avec
    un dormeur qui n'atteint le noyau qu'au dixième réveil.
  - *Modèle trop étroit* : **exact**. Modèle refait : deux et trois
    passages par fil, relectures réelles, effacement du bit de réveil
    puis relecture séparée, file FIFO, sommeils refusés ; mutants
    toujours rejetés.
  - *Le mot du futex lu par `rep movsb`* : **exact**. Lecture alignée
    unique (`basalte_read_user_u32`, `mov eax, dword ptr [rdi]` avec
    reprise de faute) ; adresse non alignée refusée (`BadAddress`).
  - *Famine du fil réveillé* : **partiel**. Essai de l'hôte, quatre fils
    sans répit : 534 à 942 sommeils, au plus 4,5 à 8,3 ms pour une
    prise ; pas de famine sans fin. Pas de réservation : le verrou ne
    sert plus qu'au tas central.
  - *Écritures inutiles de l'estimation* : **exact**, corrigé (rien
    n'est écrit si elle ne change pas).
  - *Compteurs d'instrumentation* : sans objet avec les caches (aucun
    appel au noyau dans la phase « ensemble »).
  - *Seuil de 400* : comparaison des médianes entrelacées ajoutée, seuil
    ramené à 150.
- **Bornes de l'attente active remesurées** sur la seconde machine
  (QEMU 10.0.13), caches coupés pour mesurer le verrou seul, deux
  lancements par borne et par colonne. Le verrou seul reste plus lent que
  `thread_yield` sous KVM quelle que soit la borne (temps ensemble sur
  celui du tas de 0.29.0, 4 processeurs : 0/0 3,2 à 4,2 ; 4/16 5,0 à 5,5 ;
  4/64 5,3 à 5,4 ; 4/256 5,2 à 5,8 ; 8/32 6,6 à 7,4 ; 16/1024 6,5 à 7,2 ;
  1 processeur : 1,3 à 1,7 pour toutes), à égalité sans KVM (0,8 à 1,25).
  Aucune borne ne le rattrape : la réponse est de ne plus le disputer.
  Avec les caches, la phase « ensemble » ne fait aucun appel au futex ;
  les bornes restent 4 à 16 relectures.
- **Porte.** Sur la seconde machine (QEMU 10.0.13, cœurs 0-11, aucun
  autre agent) : fmt, clippy, essais de l'hôte, documentation, std,
  clippy du noyau et tous les scénarios QEMU sous KVM verts, sauf
  `bench-regression` : ses valeurs nominales (`BENCH_NOMINALS`) sont
  relevées sur la machine de développement, et sur un processeur plus
  rapide la régression injectée (×1,5) reste sous la marge. **Ce
  scénario ne vaut que sur la machine de calibrage** ; rejoué là
  (charge 6,4), il refuse la régression. Après la relecture, porte courte
  sur la seconde machine (`cargo xtask check --changed 5c86716`, 122
  scénarios sous KVM verts, même seule exception) ; Miri de
  `basalte-heap`, `basalte-uspace` et `basalte-cap` vert (cap en 14
  parts). Après la relecture de f7c47dc, porte courte sur la seconde
  machine (`cargo xtask check --changed f7c47dc` : fmt, clippy, essais de
  l'hôte, documentation, std, clippy du noyau, 123 des 124 scénarios sous
  KVM verts, même seule exception) ; Miri de `basalte-heap` (31 essais)
  et `basalte-uspace` (40) vert, de `basalte-cap` sur l'essai neuf. La
  suite sans KVM et Miri entier : la CI.
- **Relecture indépendante de 5c86716** (première rédaction de cette
  version), chaque constat tranché par un essai :
  - *M1, vidage puis demande refaite une seule fois : un autre fil
    reprend les blocs rendus* : **exact**. Essai rouge (un voleur reprend
    tout entre deux passages au tas central : `None` alors que la mémoire
    était là), puis la demande est refaite dans le passage même de chaque
    vidage (`shards::drain_then_alloc`, et de même dans
    `ProcessHeap::after_drain`), essai vert sur `shards`.
  - *M2, les lots découpent des pages pour de bon* : **exact** sur le
    surcoût (260 Kio mesurés pour 4 fils, 12 Mio au pire), **inopérant**
    sur le correctif proposé : vider les caches avant une grosse
    allocation ne rend aucune page, `SizedHeap` ne recompose pas une page
    découpée (`small_blocks_given_back_never_make_a_page_again` : tous
    les petits blocs d'un tas de 4 pages rendus, une page reste refusée).
    Remèdes essayés (caches plus petits, ouverts à la demande), plus lents
    que le tas de 0.29.0 sous KVM (bissection ci-dessus), et retirés :
    **écrit comme limite**, chiffrée ci-dessus, remède dans la note de
    conception.
  - *Documentation : pas des caches par fil* : **exact**. CHANGELOG,
    titre, README, manuel, note de conception et commentaires corrigés ;
    ce qui arrive à deux fils sur le même cache est dit et mesuré (caches
    trouvés pris, dans `heap-scale`).
  - *m1, `futex_wake` étranger* : **exact**. Essai rouge (un réveil venu
    d'ailleurs, sans dormeur, faisait passer le compte des dormeurs
    sous zéro), `FutexLock::leave_waking` ne retire que ce qui est là ;
    l'effet d'un réveil étranger est borné à un passage de plus.
  - *m2, boucle de réveil sans fin* : **inatteignable**, écrit dans
    `FutexLock::wake` : aucun appel ne tue ni ne suspend un fil seul, un
    dormeur inscrit finit donc par prendre le verrou ; un tel appel devra
    désinscrire le fil ou borner la boucle.
  - *m3, attente sans céder pendant le vidage* : **exact**, 64 tours
    actifs puis `thread_yield` à chaque tour.
  - *m4, ordre des erreurs de `thread_create`* : **exact**. Essai rouge
    (`QuotaExceeded` au lieu de `InvalidHandle` pour un tampon de
    messages invalide, compte plein), validation remise avant la page des
    futex, comme en 0.33.
  - *m5, essais trop faibles* : **exact**. Quatre fils sur huit caches :
    chaque octet des pages découpées revient ; quatre fils à la limite du
    tas, dix fois ; chaque bloc rendu à la limite, même par un autre
    cache, tout sur `shards`. `ProcessHeap` ne tourne pas sur l'hôte, et
    il ne passe pas par `shards` (coût mesuré) : ces essais ne le couvrent
    pas ; son code suit celui de `shards` pas à pas.
  - *m6, ce que le modèle ne voit pas* : **exact**, dit en tête du modèle
    du verrou (boucles sans fin, pauses et reculs, attente active réelle,
    réveil étranger, ordre mémoire au-delà de TSO).
- **Relecture indépendante de f7c47dc** (première version annoncée),
  chaque constat tranché par un essai rouge d'abord :
  - *M-A, un fil seul remplit plusieurs caches* : **exact**. Le cache
    était choisi par la page de `rsp` : un fil qui alloue à une
    profondeur et rend à une autre remplissait un cache par page de pile.
    Scénario neuf `heap-tight` (vrai `ProcessHeap` borné à 2 Mio, la
    taille d'un pilote), rouge : 108 pages découpées pour 72 au plus. Aucun
    identifiant de fil stable n'existe sans appel au noyau (la base de
    `FS` n'est posée que par les programmes à variables de fil,
    `rdfsbase` est interdit). Mesuré sur la seconde machine (KVM, onze
    mesures, rapports au tas de 0.33.0) : tranche de 64 Kio refusée par le
    contrôle de vitesse sur 4 processeurs (ensemble 1,10 à 1,16 : des piles
    de 32 Kio voisines partagent un cache) ; processeur courant (`rdpid`)
    refusé sur 1 processeur (série 1,02 à 1,07, ensemble 1,10 à 1,14) ;
    **tranche de 16 Kio retenue** : `heap-tight` vert (47 à 59 pages),
    vitesse tenue. Limite écrite juste ci-dessus, et mesurée (première
    rédaction : 63 à 79 pages pour 4 à 5 tranches de pile vues, sous les
    120 à 144 de la borne de l'essai, 24 pages par cache, qui n'était pas
    la limite ; mesure refaite à la relecture de 54f2558, m2, ci-dessous).
    Deux passes de l'arbre final sous
    KVM : série / ensemble 0,98 à 0,99 / 0,96 à 0,99 sur 1 processeur,
    1,00 à 1,03 / 0,20 à 0,21 sur 4 (0,98 / 0,98 et 0,97 / 0,21 au
    tableau).
  - *m-a, M1 incomplet* : **exact**. Essai rouge sur `shards` (des blocs
    passent d'un cache pas encore vidé, par le tas central, dans un cache
    déjà vidé : `None`). Le tas central compte les blocs qu'on lui rend
    (`SizedHeap::returns`) ; si d'autres fils lui en ont rendu pendant le
    passage, un nouveau passage, trois au plus (`DRAIN_PASSES`), dans
    `shards` et dans `ProcessHeap::after_drain`. « Toujours trouvé »
    retiré : au-delà de trois passages traversés par de tels rendus,
    l'échec est rendu (borne du travail).
  - *m-b, ordre des erreurs de `thread_create`* : **exact**. Essai rouge
    (`QuotaExceeded` au lieu de `InvalidArgument` pour une page du tampon
    de messages hors de sa mémoire, compte plein) ; l'indice est contrôlé
    avec la poignée, avant la page des futex ; note de conception corrigée.
  - *m-c, description périmée* : **exact**, `heap-scale` dit 150 centièmes
    et onze mesures.
  - *m-d, référence du banc* : **inexact** (ci-dessus : v0.33.0 est la
    dernière publiée, son tas est la référence) ; écrit.
  - *m-e, `after_drain` jamais atteint* : **exact**. `heap-tight` fait
    allouer trois fils ensemble jusqu'au refus : vidages comptés
    (`cache_drains`, fonctionnalité `test-hooks`), et les fils tiennent
    autant de blocs qu'un fil seul en obtient ensuite.
  - *m-f, erreur durable de `futex_wait`* : **exact**. Essai rouge, puis
    au recul le plus long le fil cède le processeur (`Futex::yield_now`,
    `thread_yield`) après chaque recul ; l'attente reste sans borne tant
    que le verrou n'est pas rendu, mais n'est plus seulement active.
  - *`thread_yield` rend-il la main au détenteur d'un cache ?* Oui : la
    bande est celle du processus, détenteur et attendant en ont donc la
    même ; le rendu met l'attendant au bout de sa bande. Un détenteur
    évincé par un processus d'une bande plus haute attend celui-ci, comme
    pour tout verrou.
- **Relecture indépendante de 54f2558** (version annoncée prête), aucun
  constat grave ni moyen, six mineurs, chacun tranché :
  - *m1, « ce que gardent deux caches »* : **exact**, la formule comptait
    une recharge que rien ne fait (une recharge n'a lieu que si la classe
    est vide). Borne de la phase 1 de `heap-tight` récrite : les blocs
    vivants plus **trois caches pleins de blocs de 2 Kio** (16 pages
    chacun), toujours 72 pages ; mesuré 47 à 60.
  - *m2, la phase 2 ne mesurait la limite qu'à 50 % près* : **exact**.
    Première reprise (16 pages de blocs de 2 Kio par tranche) **pas rouge**
    avec la page de `rsp` : les blocs de 2 Kio laissés libres par la
    phase 1 la nourrissaient (153 pages pour 234 admises). Refaite :
    **blocs de 1 Kio**, une classe que rien n'a découpée avant, quatre
    profondeurs voisines dans chacune de trois régions éloignées ; borne :
    8 pages (32 blocs) par tranche de 16 Kio vue, plus les blocs vivants,
    ce qui était découpé avant et 4 pages d'autres classes nommées ; la
    tranche de `rsp − 1 Kio` est notée aussi (le cadre qui note n'est pas
    celui de l'allocateur). Mesuré : 30 pages pour 4 tranches (borne
    48 au-delà d'avant), 43 à 45 pour 6 (borne 64). **Vu rouge** avec la
    page de `rsp` (seconde machine, trois lancements) : 77 pages au-delà
    d'avant pour 4 à 6 tranches (borne 48 à 64).
  - *m3, un refus coûte trois fois plus* : **exact**. Entre deux caches,
    le vidage ne prend plus qu'un bloc déjà libre
    (`SizedHeap::take_listed`, dont `allocate_class` se sert aussi) ; une
    page neuve n'est demandée qu'une fois par passage, à sa fin, au lieu
    d'une fois par cache (65 demandes par passage sous le verrou
    central). Essai de l'hôte
    `a_refusal_asks_for_a_new_page_once_per_pass_not_once_per_cache`
    **vu rouge** sur 54f2558, vert ensuite. `heap-tight` affiche le coût
    d'un refus au tas plein en cycles, sans seuil ; **non mesuré** contre
    54f2558 : la machine de travail était chargée (charge 6 à 9), et rien
    ne se chronomètre sur une machine chargée.
  - *m4, ordre des erreurs, résidu* : **exact**. La trame du tampon de
    messages est prise (`back_frame`) avant la page des futex : compte
    plein et stock vide, `OutOfMemory` comme en 0.33, plus
    `QuotaExceeded`. Essai
    `a_message_page_the_stock_cannot_back_is_reported_before_the_futex_page_quota`
    **vu rouge** sur 54f2558, vert ensuite. Une page soutenue reste à sa
    mémoire si la création échoue ensuite, comme toute page soutenue. Le
    contrôle d'indice redondant de `message_memory` est retiré
    (`back_frame` le fait).
  - *m5, seul le dernier refus était jugé* : **exact**. Chaque fil note,
    à son refus, les blocs que tiennent tous les fils ; chaque refus doit
    en voir au moins ce qu'un fil seul obtient ensuite, moins une recharge
    en cours (16 blocs) et un bloc pas encore compté par autre fil. Jugé
    avant le compte final. **Vu rouge** sur un mutant qui ne vide que le
    premier cache (seconde machine) : une fois sur deux par ce jugement
    (877 blocs vus à un refus, 926 pour le fil seul), l'autre fois par le
    compte final. Le fil seul vérifie aussi qu'aucun
    bloc ne lui est donné deux fois, et qu'aucun ne vient après son refus.
  - *m6, limite écrite trop catégorique* : **exact**. Note de conception,
    README et `home_shard` : un fil remplit **au moins** un cache par
    tranche de 16 Kio de pile, plus ceux des sondes ; deux fils **peuvent**
    partager un cache (même tranche, ou collision du hachage) ; 16 pages
    de blocs de 2 Kio, 48 toutes classes, par cache ; les 24 pages de la
    première rédaction étaient la borne de l'essai, pas la limite.
  - **Un bloc accordé après le refus du fil seul : vu deux fois, jamais
    reproduit.** Sur les deux premiers lancements de l'arbre en cours
    d'amendement (machine de travail, charge 6 à 9 ; l'un était le mutant
    « page de `rsp` » de m2, l'autre affichait encore l'ancien relevé), le
    fil seul de la phase 3 a été refusé puis servi à l'appel suivant
    (refus après 928 blocs). Les trois lectures examinées :
    (1) un refus qui peut se démentir — écarté : à ce moment, un seul fil
    tourne (les trois autres ont signalé leur fin) et rien n'est rendu
    entre le refus et l'appel suivant ; le refus d'un fil seul est
    définitif par construction, et l'essai de l'hôte
    `a_lone_thread_refusal_is_final_and_comes_after_every_free_block`
    (300 ordres tirés, blocs rendus dans des caches tirés) le vérifie :
    le fil seul obtient exactement ce qui reste libre, puis 16 refus ; vu
    rouge sur un mutant dont le vidage saute un cache. (2) un refus rendu
    alors qu'un bloc restait libre — le scénario le cherche désormais à
    chaque refus du fil seul (`ProcessHeap::free_for` : tas central,
    caches, caches pris, pages jamais prises ; tout doit valoir 0, sinon
    « a refusal with a block of 2 KiB still free ») : jamais vu.
    (3) démarrage à froid — chaque passe démarre un QEMU neuf avec des
    variables OVMF neuves : 150 passes à froid vertes, 50 sous charge
    (charge 7 à 8, les essais de `basalte-heap` en boucle sur les mêmes
    cœurs) et 100 au calme (charge 0,5 à 1,8), sur la machine de travail.
    Avec les 84 d'avant : 234 passes vertes depuis les deux rouges. Cause
    **non établie, vus seulement sur des arbres non commités** ; si cela revient, le scénario dit ce
    qui était libre au refus, si le bloc était déjà donné, et les vidages
    et caches trouvés pris entre le refus et l'octroi.
- **Tempête de réveils dans l'essai du verrou : défaut du futex d'essai.**
  `lock_tests::four_threads_lose_no_update_and_all_finish` tombait sous
  charge (« wakes 10239 calls 3612 », puis « wakes 8352 calls 3068 », pour
  une borne de `2 × appels + 4`) : 4 rouges sur 8 passes de la suite sur
  4 cœurs occupés. Ce sont des réveils vides, sans mise à jour perdue : un
  rendu dont le réveil ne trouve personne d'endormi (l'inscrit est
  préempté entre son inscription et son `futex_wait`) recommence après
  une pause, puis cède le processeur pour laisser l'inscrit atteindre le
  noyau. Le futex de l'essai ne cédait rien (`yield_now` vide par défaut
  du trait), d'où une boucle serrée que le verrou réel ne fait pas
  (`KernelFutex::yield_now` appelle `thread_yield`). Le futex d'essai cède
  désormais le processeur comme lui, et l'échec sépare réveils utiles et
  vides : 8 passes sur 8 vertes dans les mêmes conditions. Borne
  inchangée. Le recommencement reste sans borne en nombre tant que
  l'inscrit ne reprend pas un cœur (nécessaire au protocole actuel :
  variante `WakeOnce` du modèle) ; l'éviter demande d'interdire de dormir
  sur un mot qui porte « réveil en route », changement du protocole et du
  modèle exhaustif prévu en 0.35.x.
- **Limites.** Rien sur matériel réel. Les blocs d'un fil fini restent
  dans un cache commun jusqu'à ce qu'un autre fil s'en serve ou qu'une
  pénurie les rende. Mémoire découpée pour de bon : 192 Kio par cache,
  12 Mio au pire, au moins un cache par tranche de 16 Kio de pile qu'un
  fil traverse, plus les sondes (ci-dessus). Les essais de l'hôte de `shards` ne
  couvrent pas `ProcessHeap`.

## 0.33.2 — 2026-12-23 · « Réveiller qui dort »

**La 0.33.1 n'a jamais été étiquetée.** Poussée sur `main` (c948fbe),
sa publication a été suspendue avant l'étiquette : Pyrite a mesuré
qu'elle était plus lente que la 0.29.0 (attente par `thread_yield`)
dans les quatre colonnes de son reproducteur (`tas-concurrent`, 4 fils,
médianes de 3 : sans KVM 2 187 ms contre 1 990 sur 1 cœur, 7 041 contre
3 601 sur 4 ; avec KVM 346 contre 240, 1 855 contre 471). Cette version
la remplace.

- **Cause, reproduite ici.** Le verrou de la 0.33.1 (mutex 2 de Drepper)
  garde le mot à « disputé » dès qu'un fil a dormi, et le fil réveillé
  le reprend à « disputé » : tant que la contention dure, chaque rendu
  appelle `futex_wake`, même sans personne d'endormi. Mesuré sur
  c948fbe, sous KVM sur 4 processeurs : 124 280 à 188 687 `futex_wake`
  pour 53 186 à 92 889 `futex_wait` par mesure, chacun sous le verrou
  global du noyau. La sonde `heap-scale` fait la même boucle que
  `tas-concurrent` (blocs de 16 à 2 047 octets, huit gardés par fil),
  400 000 tours au lieu de 2 000 000 ; le programme de Pyrite lui-même
  n'a pas été lancé ici (il demande sa chaîne `std`).
- **Pourquoi `heap-scale` ne le voyait pas.** Il comparait les fils
  ensemble aux fils l'un après l'autre dans la même machine, contre un
  seuil large (200 centièmes), sur trois cœurs d'un hôte chargé, et ne
  comptait aucun appel au noyau. Il compte maintenant `futex_wait`,
  `futex_wake` et `thread_yield` de la phase « ensemble » et échoue au
  delà de deux réveils par sommeil plus 64 : c948fbe échoue 18 fois sur
  18 (KVM et sans KVM, 1 et 4 processeurs), la 0.33.2 passe.
- **Le verrou refait** (`basalte_uspace::lock::FutexLock`). Un mot :
  bit « pris », bit « réveil en route », nombre de dormeurs inscrits.
  Libre (0), pris (1), pris avec dormeurs : l'état « disputé » retombe
  quand le dernier dormeur sort. Le rendu retire « pris » par une seule
  opération atomique et n'appelle `futex_wake` que si un dormeur est
  inscrit, qu'aucun réveil n'est en route et que personne n'a repris le
  verrou ; le fil réveillé baisse « réveil en route » en se
  désinscrivant (le noyau lui rend `Ok` ; `Futex::wait` rend désormais
  `Woken`, `Changed` ou `Refused`, `wake_one` dit s'il a réveillé
  quelqu'un). Un réveil qui ne trouve personne d'endormi (l'inscrit
  n'a pas encore atteint le noyau) baisse le bit et recommence après une
  pause qui double (64 à 16 384 `spin_loop`) : la première écriture,
  qui ne recommençait pas, laissait un fil endormi pour toujours, trouvé
  par le modèle (variante `WakeOnce`, gardée comme faute à rejeter).
- **Attente active adaptative, bornes mesurées.** Avant de s'inscrire,
  un fil relit le mot au plus `2 × estimation + SPIN_MIN` fois, au plus
  `SPIN_MAX` ; l'estimation suit les attentes réussies (d'un huitième de
  l'écart) et se divise par deux à chaque attente vaine. Bornes essayées
  (min/max/pause) : 0/0, 2/8, 4/16, 8/32, 16/64, 4/8 pause 64, 4/12 pause
  256, 4/16 pause 4, 4/64 pause 4096, 16/256 pause 1024, 16/1024 pause 1
  et 256. Retenu 4/16 sans pause : le meilleur ou à 10 % du meilleur dans
  chaque colonne ; sans attente, 10 à 40 % plus lent sur 4 processeurs ;
  plus long, la ligne du mot disputée coûte plus que le sommeil évité.
- **Essais.** Le modèle exhaustif (SC et TSO, 2 et 3 fils, avec et sans
  attente) suit le nouveau protocole : exclusion, compte des dormeurs
  égal aux inscrits à chaque état, aucun réveil double, mot à 0 à la
  fin. Fautes rejetées : rendu en deux temps, réveil sans retrait de la
  file, réveil vide non refait. Un noyau qui endormirait sans relire le
  mot n'est plus une faute de ce verrou (le rendu refait son réveil tant
  qu'un inscrit ne dort pas et que le verrou reste libre) : le modèle
  l'accepte, l'essai ne le demande plus. Nouveaux essais : l'état
  retombe sans dormeur (un seul réveil pour cent rendus), réveil vide
  refait jusqu'au dormeur, quatre fils de l'hôte avec au plus deux
  réveils par appel. L'essai forcé de `heap-scale` (verrou tenu 50 ms,
  0 `thread_yield`, des sommeils) reste vert.
- **Mesures** (`heap-scale`, 4 fils × 400 000 tours, temps de la phase
  « ensemble », médianes de 27 mesures entrelacées, cœurs 9 à 11 d'un
  hôte chargé, charge 6 à 12) :

  | tas | sans KVM, 1 proc. | sans KVM, 4 | KVM, 1 | KVM, 4 |
  |---|---|---|---|---|
  | `thread_yield` (0.29.0 à 0.33.0) | 465 ms | 592 ms | 95 ms | 137 ms |
  | 0.33.1 (c948fbe) | 515 ms | 627 ms | 111 ms | 268 ms |
  | 0.33.2 | 580 ms | 536 ms | 128 ms | 273 ms |

  Appels (KVM, 4 processeurs, médianes) : 0.33.1 213 938 `futex_wake`
  pour 136 593 `futex_wait` ; 0.33.2 40 308 pour 38 550. Sans KVM sur 4
  processeurs : 84 763 pour 26 585, puis 1 872 pour 1 600.
- **Plus lente que la 0.29.0 dans trois colonnes sur quatre, dit
  honnêtement.** Sans KVM sur 4 processeurs, la 0.33.2 est la plus
  rapide. Sur 1 processeur (avec et sans KVM), 10 à 25 % plus lente que
  `thread_yield` : la phase « série », sans contention, l'est déjà de
  10 à 15 % ; le rendu par opération atomique (le prix d'un verrou qui
  peut dormir sans perdre de réveil) coûte 3,7 ns de plus par prise et
  rendu qu'une simple écriture (banc de l'hôte, 3,2 millions de tours),
  soit environ 12 ms sur 3,2 millions de prises. Sous KVM sur 4
  processeurs, deux fois plus lente que `thread_yield`, et pas plus
  rapide que la 0.33.1. Écarté par mesure : le sommeil (bornes 16/1024
  pause 256 : 300 sommeils au lieu de 40 000, même temps), le réveil
  des cœurs au repos (interruptions envoyées après le verrou du noyau,
  attente active de 100 µs avant `hlt` sans interruption : même temps),
  l'attente du verrou du noyau (moindre qu'avec `thread_yield`), le
  partage de ligne entre le mot et l'état du tas (mot sur sa ligne :
  même temps). Non prouvé : le coût du rendu atomique sur une ligne
  disputée, et 4 processeurs simulés par 3 cœurs chargés (les fils qui
  attendent dans le noyau par `thread_yield` laissent peut-être le
  détenteur seul plus longtemps). La réponse est la 0.34.0 : un cache
  par fil, sans verrou pour la plupart des allocations.
- **Seuil du rapport.** Le seuil de 200 centièmes échouait une fois sur
  trois sur cet hôte, sans défaut du tas (0.33.2 de 229 à 290 sous KVM
  sur 4 processeurs, 0.33.1 de 240 à 280, `thread_yield` de 128 à 168) :
  porté à 400, il n'arrête plus que l'effondrement ; les réveils de trop
  sont arrêtés par le compte, qui ne dépend pas de la charge de l'hôte.
- **`futex_wait` et `futex_wake` restent sous le verrou global du
  noyau.** L'argument « aucun réveil perdu » du futex du noyau repose sur
  ce verrou (relecture du mot et mise en file atomiques face au réveil) ;
  les en sortir demande un verrou par file, prévu avec les verrous par
  objet (0.34.0 et 0.35.0), pas dans un correctif.
- `MEASURE_PREFIXES` de `xtask` montre les lignes `heap-scale:` sous les
  scénarios réussis.

## 0.33.1 — 2026-12-23 · « Attendre sans frapper »

Défaut mesuré par Pyrite (sa CI rouge 4 fois sur 7) : sur plusieurs
cœurs, des fils qui allouent ensemble allaient plus lentement que sur un
seul.

- **Cause, vérifiée.** `basalte_sys::heap::ProcessHeap` prenait son
  verrou par compare-échange et, s'il était pris, appelait `thread_yield`
  en boucle : un appel au noyau par tour, et chaque appel prend le verrou
  global du noyau dès l'entrée (`dispatch::syscall`), comme le battement
  de chaque cœur (`dispatch::tick`) et chaque réveil d'un cœur au repos.
- **Correction : `basalte_uspace::lock::FutexLock`.** Verrou d'espace
  utilisateur à trois états (libre, pris, pris avec des attendants :
  le mutex 2 de Drepper, celui de la std de Rust sur futex) : sans
  contention, un compare-échange et aucun appel ; avec, onze relectures
  du mot avec une attente qui double entre elles (1 à 1 024
  `spin_loop`, environ deux mille en tout), puis sommeil par
  `futex_wait` ; le rendu qui voit des attendants en réveille un
  (`futex_wake`). Le tas l'emploie (fonctionnalité `alloc`, qui prend
  `basalte-uspace`). Aucune file d'arrivée : un fil réveillé peut perdre
  le verrou au profit d'un fil qui arrive, mais seulement si un autre le
  prend (pas de blocage) ; aucune priorité héritée, mais un détenteur
  préempté n'est plus disputé en boucle. Pourquoi le recul : sans lui
  (une relecture à chaque `spin_loop`, de 100 à 50 000 tours), les
  attendants se disputent la ligne du verrou et le rapport mesuré sous
  KVM monte à 261 à 315 centièmes, pire que `thread_yield`.
- **Essais du verrou** (`lib/uspace/src/lock_tests.rs`) : quatre fils de
  l'hôte qui incrémentent en deux temps sous le verrou (aussi sous Miri),
  aucun appel au futex sans contention, et un modèle exhaustif du
  protocole avec le futex du noyau (verrou du noyau, file des dormeurs,
  drapeau de réveil par fil), SC et TSO, deux et trois fils, avec et sans
  attente active : exclusion à chaque état, aucun dormeur oublié
  (réveil perdu), aucun réveil resté levé (réveil double). Il rejette un
  noyau qui endort sans relire le mot et un rendu en deux temps
  (lecture puis écriture), chacun un réveil perdu.
- **Autres attentes de `basalte-sys` revues.** Le tas était le seul
  verrou de la bibliothèque. `spin_delay` appelle `clock_now` à chaque
  tour et le garde : lire la page de l'horloge peut, à la première
  lecture, demander une table de pages au compte du processus, et un
  pilote au compte épuisé fauterait au lieu d'attendre (relecture) ; ses
  délais sont bornés à 2 ms, hors du chemin chaud. Les boucles
  de `thread_yield` qui restent sont dans les sondes des scénarios
  (`user/probes`), qui attendent un état précis d'un autre fil ; aucune
  bibliothèque. `basalte-heap`, `basalte-manifest`, `basalte-elf` et
  `basalte-abi` n'ont pas de verrou.
- **Relecture indépendante, huit points, tous exacts, tous corrigés**
  (tableau au journal de travail) :
  - *Sommeil refusé.* `futex_wait` prend la page des futex du processus
    au premier sommeil ; compte épuisé, il rend `QuotaExceeded` ou
    `OutOfMemory`, et l'ancien `KernelFutex::wait` l'ignorait : le mot
    restant à 2, l'attendant redemandait à chaque tour. `Futex::wait`
    rend maintenant faux sur refus (distinct de `WouldBlock` et
    `TimedOut`), et le verrou recule de 1 024 à 65 536 `spin_loop` en
    doublant, même mot à 2, remis à zéro après un vrai sommeil. Essais :
    refus persistant (suite exacte des reculs, verrou pris au rendu) et
    refus intermittent. Réserver la page à `thread_create` est écarté
    pour un correctif (tout processus à plusieurs fils paierait une page
    même sans futex), noté pour 0.34.0.
  - *Pile des fils.* Le noyau pose `rsp` sur le sommet donné, aligné sur
    16 ; une fonction `extern "C"` suppose `rsp + 8` aligné à son
    entrée. `heap-scale`, `heap`, `clock` et 34 fonctions de fil des sondes entraient
    directement dans une telle fonction : pile décalée de 8. Nouveau
    `basalte_sys::thread_entry!(nom => main)`, un tremplin `call`, et le
    type `ThreadEntry` pour les aides des sondes ; `heap-scale` vérifie
    `rsp` dans le corps du fil (rouge avant le tremplin). Les entrées en
    assembleur (`_start`, enfants copiés, `fuzz_thread_entry`) étaient
    justes.
  - *Essai qui voit un retour à `thread_yield`.* Fonctionnalité
    `test-hooks` de `basalte-sys` : appels au noyau comptés par numéro
    (`syscall_count`) et `ProcessHeap::hold` (verrou du tas tenu). Au
    début de `heap-scale`, le fil principal tient le verrou 50 ms, deux
    fils allouent : exigé 0 `thread_yield`, au moins 2 `futex_wait` et
    1 `futex_wake`, les deux fils finis après le rendu, sur 1 et 4
    processeurs (rouge avec l'ancienne attente).
  - *Modèle et essais de concurrence.* Le réveil du modèle écrivait 1 :
    deux réveils du même dormeur passaient. Il ajoute maintenant 1, un
    invariant refuse 2, et un noyau qui réveille sans retirer le dormeur
    de sa file est rejeté. Essai de l'hôte : un détenteur et deux
    dormeurs forcés, compteurs à part (appels, mises en file, réveils
    demandés, réveils reçus, prises), passage un par un, plus longue
    attente mesurée.
  - *Sonde.* Chaque bloc garde la marque attendue (fil, tour), comparée
    aux deux bouts (un écrasement uniforme passait) ; les poignées des
    fils créés sont fermées.
  - *Documenté* (`ProcessHeap`, manuel) : un gestionnaire de faute
    n'alloue pas ; si le fil interrompu ne peut pas reprendre, le
    processus se termine, le verrou du tas n'est jamais remis à zéro.
- **Scénarios `heap-scale` et `heap-scale-smp4`** (122 et 123) : quatre
  fils, 400 000 tours chacun, lancés l'un après l'autre puis ensemble,
  trois fois ; rapport du temps ensemble sur le temps en série, et temps
  de processeur ensemble sur celui de la série (lu par `stats_read`) ;
  exigé : meilleur rapport au plus 200 centièmes. Mesures sur 3 cœurs de
  l'hôte (`lourd 9-11`), charge 5 à 10 sur 16 cœurs, chaque mesure :

  | 4 processeurs | sans KVM | avec KVM |
  |---|---|---|
  | `thread_yield` (0.33.0) | 93 à 160 | 121 à 189 |
  | futex, relecture à chaque tour | 104 à 132 | 261 à 315 |
  | futex avec recul (0.33.1) | 74 à 121 | 112 à 223 |

  Sur 1 processeur, 61 à 123 dans tous les cas. Temps de processeur
  ensemble sur série, 4 processeurs : 224 à 546 avec le recul, 325 à 658
  avec `thread_yield`. **Limite** : sur cet hôte, l'écart entre
  `thread_yield` et le futex est plus petit que le bruit, et le défaut
  n'est pas reproduit à l'ampleur que Pyrite a mesurée (1 973 ms sur 1
  cœur contre 3 215 ms sur 4) : 4 processeurs simulés sur 3 cœurs de
  l'hôte chargé. Preuve de cette explication : pendant la même porte, le
  scénario `smp` (calcul sans tas ni verrou) n'a tiré de 4 fils que 159
  à 160 centièmes de la vitesse d'un seul, contre 362 à 383 à la porte de
  0.33.0 ; il n'y avait guère plus d'un cœur et demi de vrai parallélisme,
  donc peu de contention vraie sur le tas. L'essai forcé, lui, ne dépend
  pas de l'hôte. Le seuil de 200 arrête la relecture à chaque tour, pas
  l'ancienne attente ; la preuve de passage à l'échelle reste le contrôle
  de Pyrite (`scripts/passage-echelle.sh`), à rejouer sur un hôte libre.
- **Battement et verrou global** : note de conception
  `docs/design/2026-12-23-tic-et-verrou-global.md` (ce qui prend le
  verrou, ce qui a été mesuré, cinq propositions chiffrées, et la suite
  approuvée : 0.34.0 tas à caches par fil, 0.35.0 files de fils prêts
  par cœur et fin du battement au repos, puis appels entre services, avec
  des cibles proposées, dont ×3 sur 4 processeurs pour du travail
  indépendant). Rien n'est changé dans le noyau. Un fil
  seul sur 1 et sur 4 processeurs, avec KVM : médiane 112 ms contre
  117 ms (+4 %, dans le bruit). Constat : les battements « dans le
  noyau » de `stats_read` valent toujours 0, le noyau tournant
  interruptions masquées. Le +4 % de `thread_yield` de 0.32.0 n'a pas de
  lien avec le tas (ce banc n'alloue pas).
- Documentation : README, manuel (tas de processus, `basalte-uspace`,
  scénarios), CHANGELOG.

## 0.33.0 — 2026-12-22 · « Comptes rendus »

Les deux dettes basses de l'audit de 0.28.0 (`docs/audit/2026-12-19-abi.md`),
chacune avec un test qui échoue avant.

- **B3, tables de l'IOMMU débitées et rendues.** Les tables d'un domaine
  (racine comprise) étaient prises hors de tout compte et gardées jusqu'à
  l'arrêt. Elles sont débitées au compte qui paie la mémoire attachée
  (`Machine::dma_attach` et `dma_attach_frames` reçoivent le compte et sa
  place libre, et rendent les tables prises), `OutOfMemory` sans place,
  rien d'attaché ni de débité. Le domaine compte ses pages ouvertes : à la
  sortie de la dernière (`dma_detach`, `dma_detach_frames`, mort d'une
  fenêtre, d'un bloc ou d'une épingle, échec d'une attache par lots), le
  contexte de la fonction est retiré, l'unité invalidée, toutes ses
  tables rendues (`basalte_iommu::free_tables`) et remboursées, son
  identifiant de domaine resservi. Une fonction dont le domaine est rendu
  ne revient pas au domaine commun (qui couvre l'arène) : tout accès lui
  est refusé jusqu'à sa prochaine attache. Un domaine appartient à un
  seul compte : `Busy` pour une mémoire payée par un autre. Un échec de
  `domain()` (plage réservée, place) rend sa racine et ses tables.
  Journal : `iommu: domain of 00:03.0 released, 4 tables returned to its
  account`, exigée par le scénario `iommu`. Tests :
  `audit_b3_the_tables_of_a_domain_are_charged_to_the_payer_and_given_back`
  (`lib/cap`, machine d'essai qui simule une racine et une table par
  2 Mio) et `freeing_a_domain_gives_back_every_table_and_no_mapped_page`
  (`lib/iommu`, 3 et 4 niveaux).
- **D2, génération dans le mot de porte.** Entre `GATES.fire` et
  `SERVED.mark` sur un cœur, un autre pouvait fermer l'`Interrupt` et
  lier le même vecteur : la nouvelle notification recevait un signal de
  trop. Le mot de porte porte maintenant l'état dans ses deux bits bas et
  une génération au-dessus, accrue par `Gates::free` et `Gates::reset`
  (`gate_freed`, `gate_rebound`) ; `Fired::Signal(génération)` la donne
  au gestionnaire, `Served::mark(v, génération)` la garde au plus grand
  (`fetch_max`, pour qu'une marque tardive de l'ancienne liaison
  n'efface pas la nouvelle), et `Served::take(&GATES)` ne livre un bit
  que si sa marque est la génération de la porte. Tests :
  `a_signal_of_the_old_binding_never_reaches_the_new_one` et le modèle
  d'entrelacements 3 (`a_rebound_vector_…`, SC et TSO, avec et sans
  interruption de la nouvelle liaison : 59 à 247 états), qui rejette la
  variante sans génération (signal ancien livré) et la marque écrite
  telle quelle (signal nouveau perdu).
- Documentation : rapport d'audit (B3 et D2 corrigés), README (limites de
  l'IOMMU), manuel (`memory_attach` : `Busy` et `OutOfMemory` nouveaux,
  tables au quota ; scénario `iommu`).

## 0.32.0 — 2026-12-22 · « Ce que fait la machine »

Demande du moniteur système de Jaspe : temps des cœurs, mémoire et liste
des processus, en lecture seule, sans bloquer le noyau ni rien révéler à
qui ne tient pas la capacité.

- **`stats_read(stats, page, argument)`** (appel 80) : une page écrite au
  début du tampon de messages, versionnée (`STATS_VERSION` = 1), bornée,
  jamais bloquante. Page d'un cœur (`STATS_CPU`, 10 mots) : cœurs en
  service, battements au repos, dans un processus et dans le noyau,
  durée d'un battement, interruptions de périphérique, appels `call`
  reçus, passages directs. Page de la mémoire (`STATS_MEMORY`, 6 mots) :
  pages totales, libres, débitées aux processus, réservées pour leurs
  enfants, nombre de processus. Liste des processus (`STATS_PROCESSES`) :
  trois fiches de 72 octets au plus par lecture (identifiant, parent,
  état et cause, temps de processeur, pages débitées, limite, poignées,
  nom), dans l'ordre de création ; le fil qui lit tient le prochain
  processus (une référence), rendue à la lecture suivante ou à sa fin :
  un processus qui finit pendant la lecture est lu une fois, mort, puis
  rendu.
- **Objet `Stats`** (type 11) à l'indice 14 d'`init` (`INIT_STATS`),
  `READ` et `DUPLICATE` ; capacité **`stats`** au manifeste (genre 19) :
  `READ` seul, refusée à la bande `app`, jamais `+give`.
- **`process_name(proc, nom)`** (appel 81) : `MANAGE` sur le processus,
  alphabet d'un nom de journal, 15 octets au plus. Un processus ne se
  nomme pas lui-même (sa poignée sur lui n'a pas `MANAGE`). Le noyau
  nomme la racine `init` ; `init` nomme chaque service du nom du
  manifeste ; `basalte_sys::spawn` nomme chaque enfant d'après son premier
  argument (`basalte_uspace::process_name_of`).
- **Coût** : les battements sont classés au battement de la minuterie
  (dans un processus à l'entrée depuis l'anneau 3, au repos par le réveil
  du `hlt`, le reste dans le noyau) ; un compteur par cœur dans `call` ;
  les sommes des comptes tenues à chaque écriture d'un compte. Chemin
  rapide inchangé : `ipc-bench` sous KVM, cinq passes alternées, médiane
  3 311 ns avant, 3 285 ns après ; `bench-trace`, segments de `call`
  égaux. `bench` montre en revanche un changement de fil par
  `thread_yield` plus lent de 4 % (rapport à la référence, médianes de
  cinq passes alternées : 2 315 ‰ avant, 2 404 ‰ après), sans
  instruction ajoutée sur ce chemin ; écartés par expérience : la taille
  de l'enregistrement d'un processus, celle de la structure du noyau, le
  compte des battements, l'objet posé au démarrage. `stats_read` et
  `process_name` sont hors de la fonction d'aiguillage (`inline(never)`),
  ce qui ramenait l'écart de 7 à 4 %. Écart noté, sous la marge des
  bancs (25 %).
- **Bancs** : la porte refusait une fois sur deux `bench-regression`
  (régression injectée de ×1,5 non vue au démarrage) : le démarrage est
  de 15 à 20 % plus court qu'en 0.24.0, quand ses valeurs nominales ont
  été relevées ; relevé de nouveau (médiane de cinq passes de chacun des
  sept bancs).
- L'enregistrement d'un processus passe de 512 à 1 024 octets (liste de
  tous les processus, nom, nombre de poignées) ; débité comme avant à
  celui qui le crée.
- Tests qui échouaient avant : droits et refus de `stats_read`, page d'un
  cœur, page de la mémoire (somme des comptes à toute création et fin),
  liste par pages de trois avec noms, processus mort sous le curseur
  (lu, puis rendu ; curseur rendu à la fin du fil), `process_name`
  (droits, alphabet), nom de la racine ; l'invariant des essais vérifie
  à chaque pas les totaux, la liste et le nombre de poignées ; forme texte
  et binaire de `stats`, table des appels et des types, nom d'un enfant
  tiré de son premier argument.
- **Scénarios `stats` et `stats-smp4`** (1 et 4 cœurs) : `stats-probe`
  lit chaque cœur avant et après 100 ms de calcul, la mémoire et toute la
  liste ; `stats-blind`, sans la capacité, ne lit rien par aucune
  poignée. Mutation vue rouge (battements des processus jamais comptés).
  121 scénarios.
- Porte complète verte ; suite complète sans KVM verte (121 scénarios).
- Manuel (référence : appels 80 et 81, section « Statistiques du
  système » : ce que la capacité révèle et qui doit la tenir ;
  administration ; développement) et README.

## 0.31.0 — 2026-12-22 · « Relire le journal »

Demande du Terminal de Jaspe : afficher le journal du système, que
Basalte ne permettait pas de relire par un appel.

- **`log_read(racine, curseur)`** (appel 79) : relit le journal du noyau
  à partir d'un curseur (octets écrits depuis le démarrage) ; au plus
  256 octets copiés au début du tampon de messages, le curseur suivant et
  les octets perdus (recouverts avant d'être lus : la lecture reprend au
  plus ancien gardé). Jamais bloquant ; le noyau ne garde rien par
  lecteur ; l'écrivain n'attend jamais un lecteur, seulement une copie
  bornée sous le verrou de la console. Curseur au-delà de l'écrit :
  `InvalidArgument`.
- **Capacité `log-read`** au manifeste (genre 18) : la racine des
  journaux avec `READ` seul, ni `MANAGE` (aucun journal créé) ni
  `DUPLICATE`. Refusée à la bande `app`, jamais `+give`. La racine
  d'`init` porte désormais `MANAGE`, `READ` et `DUPLICATE` ; `READ` est un
  droit valable pour `Log`. Un journal de service ne relit rien.
- **Secrets** : le journal porte toutes les lignes du noyau (matériel,
  adresses physiques, protections du processeur, pannes) et des services
  (ce que chacun écrit), et la sortie de `debug_write` dans un noyau de
  développement. La référence dit ce qui peut s'y trouver et qui doit
  tenir la capacité : le seul service qui montre le journal à
  l'administrateur ; un service ne journalise jamais un secret.
- `basalte_boot_info::dmesg::Journal::read_from` (lecture par curseur,
  sans rien changer au journal), `basalte_sys::log_read` et `LogRead`.
- Tests qui échouaient avant : lecture par curseur du journal (bouclage,
  perte, deux curseurs, curseur trop loin), droits de `log_read` (racine
  avec `READ`, copie en lecture seule qui ne crée rien, journal de
  service, racine sans `READ`, sans tampon), forme texte et binaire de
  `log-read`, table des appels.
- **Scénario `log-read`** : `log-reader` relit le démarrage et sa propre
  ligne depuis le curseur 0, une lecture vide au bout sans attendre, la
  ligne suivante, un second curseur, les octets perdus après plus de
  64 Kio, le refus d'un curseur trop loin ; `log-blind`, sans la
  capacité, ne relit par aucune poignée. Vert avec KVM, sans KVM et sur
  4 processeurs ; mutation vue rouge (curseur ignoré). 119 scénarios.
- Porte complète verte ; suite complète sans KVM verte (119 scénarios).
- Manuel (référence : appel 79, droit `READ` des journaux, section
  « Relire le journal » ; administration ; développement) et README.
## 0.30.1 — 2026-12-22 · « Une pile qui ne coûte rien de plus »

La CI de la 0.30.0 a échoué une fois, sans KVM, sur `spawn` :
`spawner: FAILED (quota not back)`. Cause prouvée, sans lien avec les
appels à échéance : le compte du lanceur, pas ses enfants.

- **Cause.** La pile d'un processus est projetée à la demande ; son
  sommet est tiré au hasard à la page près. Une fois sur 448 environ, la
  plage tampon de messages, garde et pile coupait une frontière de 2 Mio.
  Quand la pile la passait plus tard (ici pendant un lancement, après la
  mesure du compte), la faute prenait une table de pages de plus, débitée
  au processus et gardée jusqu'à sa mort : une page de plus au compte,
  pour toujours.
- **Preuves.** Reproduit sans KVM, six machines sur deux cœurs (charge de
  la CI) : une fois en 366 démarrages, tableau du compte relevé par un
  noyau d'essai (même slab, mêmes poignées, une table de plus). Puis
  forcé à coup sûr : sommet posé une page au-dessus d'une frontière de
  2 Mio, `quota not back` à chaque fois (deux tables sous la pile) ; à
  deux ou trois pages, jamais. Ni le noyau ni le scénario n'avaient tort
  sur leur compte : c'est le placement qui était en cause.
- **Correctif.** `basalte_uspace::init_layout` (placement d'`init` et de
  tout processus lancé par `basalte_sys::spawn`) tire désormais la plage
  entière dans une seule page de 2 Mio : 447 places par page de 2 Mio,
  32 768 pages, toujours à la page près. Une seule table, prise au
  premier appel du fil ; creuser la pile ne débite plus rien.
- Essai qui échouait avant :
  `the_message_buffer_guard_and_stack_never_cross_a_2_mib_boundary`
  (5 004 tirages, plages toutes distinctes, bornes de la plage).
- Après le correctif : `spawn` rejoué sans KVM à la même charge,
  240 démarrages sans échec ; porte complète verte ; suite complète sans
  KVM (118 scénarios) verte sur le commit final, ce qui comble l'écart
  signalé pour la 0.30.0.
- Manuel (développement : placement de la pile) à jour.

## 0.30.0 — 2026-12-22 · « Un appel qui n'attend pas sans fin »

Demande de l'audit de l'assemblage : un service bloqué (un pilote) gelait
sans fin son appelant, donc l'arrêt et le bureau.

- **`call` à échéance** : `call` accepte `DEADLINE` dans `info` (refusé
  avant, `InvalidArgument`), échéance absolue en ns monotones lue à
  l'octet 280 du tampon, comme `reply_receive`. Elle couvre tout l'appel :
  en file, l'appelant en sort avec `TimedOut` et son appel n'est jamais
  livré ; livré, il en sort de même, et la réponse tardive du serveur
  rend `BadState`, comme pour un appelant mort — le serveur continue de
  servir, rien d'autre ne change pour lui. Une réponse à temps retire
  l'échéance.
- Noyau : `Blocker::call` et `Blocker::reply` portent le battement de
  l'échéance ; la réception d'un appel en file le réinscrit dans la roue
  quand l'appelant passe à l'attente de la réponse ; `leave_reply_wait`
  retire le fil de la roue (mort de l'appelant pendant l'attente).
- **Chemin rapide** : sans `DEADLINE`, un test de bit de plus et rien
  d'autre ; banc `ipc-bench` sous KVM : aller-retour de 3 076 ns avant, 3 035 ns
  après (médianes de cinq passes alternées).
- `basalte_sys::call_until(tampon, ep, info, mots, échéance)` ;
  `BUFFER_DEADLINE` et `INFO_DEADLINE` réexportés.
- Tests (qui échouaient tous avant) : appel en file échu, appel échu en
  attente de la réponse et réponse tardive refusée, échéance qui survit au
  passage de la file à l'attente de la réponse, réponse à temps qui
  retire l'échéance, appelant à échéance tué ; l'essai aléatoire des
  messages fait un appel sur trois à échéance (2 120 appels à échéance,
  1 294 sortis par elle, sur 96 graines). Sous Miri, sa graine (14014)
  n'atteignait plus que cinq `PeerClosed` sur les six exigés : quatre de
  ses appels sortent désormais à l'échéance avant d'être congédiés,
  invariants intacts ; elle est gardée comme cas de régression, avec une
  seconde graine (66263, choisie parmi 120 000) qui tient tous les
  critères, dont les deux nouveaux ; comptes exigés sur la somme.
- **Scénarios `call-deadline` et `call-deadline-smp4`** : un client
  appelle un serveur lent par `call_until` : servi à temps ; gardé une
  seconde par le serveur, sorti à 100 ms (109 ms mesurés) ; en file
  pendant que le serveur ne reçoit plus, sorti à 50 ms, jamais livré ;
  réponse tardive refusée, serveur toujours là. Mutation vue rouge :
  appel en file inscrit sans échéance. 118 scénarios.
- **`virtio-probe`, cause prouvée** (correction de la cause « probable »
  de 0.29.0) : ce n'est pas une demande du microprogramme. Au passage à
  `DRIVER_OK`, QEMU se notifie lui-même la file (trace
  `virtio_queue_notify` sans écriture du pilote), de façon asynchrone ; si
  ce coup arrive après la publication de l'anneau, le tampon est rempli et
  l'interruption part avant la notification du pilote. Reproduction
  forcée : anneau publié juste après `DRIVER_OK` et jamais notifié, rempli
  avec interruption à chaque essai (deux sous KVM, trois sans). La
  correction de 0.29.0 (vérifier avant de publier) tient ; commentaire de
  la sonde corrigé.
- Manuel (référence, développement, administration) et README à jour.

## 0.29.0 — 2026-12-22 · « Une entrée de l'image »

Demande de l'audit de l'assemblage (`docs/audit/2026-12-19-assemblage.md`
du dépôt os) : `boot-image` donne toute l'image de démarrage, si bien que
le pilote Wi-Fi, qui n'a besoin que de son micrologiciel, pouvait lire
aussi le réseau enregistré avec sa phrase de passe quand la clé en porte
un.

- **`boot-entry:<entrée>`** au manifeste : `init` dérive de l'image la
  fenêtre des seules pages de l'entrée nommée et la donne avec `READ` et
  `MAP`, sans `DUPLICATE` ni `TRANSFER` ; ni la table de l'image ni les
  autres entrées ne sont visibles. Refusée à la bande `app`, jamais
  `+give`. Une capacité par entrée.
- **Désignation** : `Cap::BootEntry(empreinte)`, genre 17 de la forme
  binaire, l'argument étant l'empreinte FNV-1a sur 32 bits du nom
  (`basalte_manifest::entry_tag`) ; formats du manifeste et du bloc de
  départ inchangés pour tout manifeste qui ne la déclare pas.
- **Longueur exacte** au bloc de départ : `start::Grant::bytes` (les
  4 derniers octets d'une entrée du bloc, nuls pour toute autre
  capacité, refusés sinon), `StartBlock::entry(nom)`, `Grant::entry`.
- **Vérifiée à la construction** : `basalte-image` (donc `cargo xtask
  image`) refuse une `boot-entry:` dont l'entrée manque à l'image ou dont
  l'empreinte en désigne plusieurs ; `init` refuse de même au lancement
  (`boot entry absent`, `ambiguous`, `size`).
- **Scénario `boot-entry`** : image avec `firmware` (deux pages et
  123 octets) et `wifi.conf` (phrase de passe d'essai) ; `entry-probe`
  reçoit sa seule capacité, `READ` et `MAP`, la fenêtre des trois pages,
  la longueur exacte, les octets de l'entrée puis des zéros, ni
  `SILEXIMG` ni la phrase de passe ; projection et dérivation au-delà de
  la fenêtre, écriture, copie de la poignée refusées, aucune autre
  poignée dans sa table. Mutation vue rouge : une page de plus à la
  fenêtre. 116 scénarios.
- Tests : forme texte et binaire, octets parasites du genre 17,
  empreintes de référence, bloc de départ, composition (entrée absente,
  collision « liquid » et « costarring »).
- **`virtio-probe` sans KVM** : la sonde a échoué une fois dans la suite
  sans KVM (`interrupt before any request`). Cause probable : une demande
  d'aléa du microprogramme encore en vol, que QEMU n'annule pas à la
  remise à zéro du périphérique, remplit le tampon dès que l'anneau est
  publié, avant la notification. L'absence d'interruption est vérifiée
  avant la publication ; noyau inchangé.
- Manuel (administration, développement, référence) et README à jour ;
  demande W3 : le pilote peut déclarer `boot-entry:` de son
  micrologiciel au lieu de passer par `boot-image+give`.

## 0.28.0 — 2026-12-19 · « Audit de l'ABI »

Audit de sécurité du noyau, appel par appel, et des chemins DMA et IOMMU
récents : rapport `docs/audit/2026-12-19-abi.md` (gravité, preuve,
correctif ou raison de ne rien changer pour chaque constat). Chaque
correctif vient avec un test qui échouait sur 0.27.0.

- **A1, critique** : `memory_map` et `memory_protect` acceptaient
  `R | W | X` sur une mémoire encore sans écrivain : une page inscriptible
  et exécutable à la fois, pour tout processus. `check_access` refuse
  désormais l'écriture et l'exécution ensemble (`InvalidArgument`), avant
  tout effet.
- **B1, moyenne** : `memory_attach` ouvrait toujours la mémoire au
  périphérique en écriture ; elle ne l'est plus que si la poignée porte
  `WRITE`. Le pilote d'essai `iommu-edu` en profitait sans le savoir (page
  de copie dérivée sans `WRITE`, écrite par `edu`) : il demande `WRITE`.
- **D1, moyenne** : l'appel en file d'un processus tué, avant que son
  démontage n'atteigne ses fils, était encore livré au serveur avec ses
  poignées ; il sort maintenant avec `PeerClosed`.
- **B2, moyenne** : `iommu::attach` n'invalidait pas l'IOTLB quand
  l'ouverture d'une plage échouait à mi-chemin.
- **C1, basse** : un fil dont le processus venait d'être tué par un autre
  cœur pouvait encore prendre son relais de faute et reprendre dans
  l'anneau 3.
- **C3, basse** : `thread_set_fault_handler` a les bornes de
  `thread_create` (de `USER_START` à `USER_END`).
- **B4, basse** : le port 0x92 (réinitialisation rapide, A20) est réservé.
- Documentation du verrou du noyau corrigée (boucle d'attente
  interruptions masquées).
- Non corrigés, avec leur raison dans le rapport : tables des domaines de
  l'IOMMU hors compte (B3), réveil parasite d'un vecteur relié pendant
  une interruption sur un autre cœur (D2), boucle de copie utilisateur
  théoriquement non bornée (C2, inatteignable).
- **Fuzz de l'ABI** : scénario `abi-fuzz` (115 scénarios), sur 4
  processeurs : des enfants de quatre fils appellent le noyau au hasard
  avec des arguments hostiles ; le noyau ne doit jamais paniquer, chaque
  enfant tué doit mourir, tout le quota doit revenir. Version courte dans
  la porte, avec et sans KVM ; `BASALTE_FUZZ_CHILDREN`,
  `BASALTE_FUZZ_CALLS`, `BASALTE_FUZZ_SEED` pour la version longue (300
  enfants sous KVM et 150 sans KVM passés avant publication).

## 0.27.0 — 2026-12-19 · « Trente-deux capacités par service »

Le bureau avait atteint deux fois la borne de 8 capacités par service, et
l'assemblage l'avait contournée par un relais. La borne venait du seul
manifeste (`MAX_CAPS`, 8 emplacements par enregistrement binaire) et du
bloc de départ (8 entrées) : ni le noyau, ni la table des poignées d'un
processus, ni l'ABI d'`init` ne la portaient.

- `MAX_CAPS` passe à 32. Forme texte inchangée : tout manifeste existant
  se lit tel quel ; la 33e capacité reste refusée (`TooManyCaps`).
- Manifeste binaire version 2 : 352 octets par service (160 avant), 32
  emplacements de capacités ; écrit et relu par la même construction
  qu'`init`, la version 1 n'est plus lue.
- Bloc de départ : version 2 inchangée, à l'octet près, pour 8
  capacités au plus, si bien que les services construits contre une
  version antérieure de `basalte-sys` le lisent toujours ; version 3
  (552 octets, même page, sous la marque du bloc de lancement) au-delà.
  `StartBlock::read` lit les deux ; `START_BYTES` est la plus grande
  taille, `START_BYTES_V2` l'ancienne.
- Coût : celui d'`init` seul (manifeste en mémoire un peu plus grand) ;
  aucun processus ne paie une page ou une poignée de plus.
- Scénario `many-caps` (114 scénarios) : un service déclare seize
  capacités, les retrouve aux poignées 2 à 17 et se sert de chacune
  par son propre appel.

## 0.26.0 — 2026-12-19 · « Une interruption pour le cœur de son choix »

Demande K6 : une interruption de périphérique dirigée vers un cœur choisi,
par le remappage de la 0.21.0, et par le message compatible sans IOMMU.

- `interrupt_create(racine, cœur)` (appel 60) accepte tout cœur qui sert
  des fils (le cœur 0 seul jusqu'ici) ; autre cœur : `InvalidArgument`.
  Le mot du vecteur garde l'identifiant APIC du cœur (bits 32 à 63).
- Nouvelles méthodes du trait `Machine` : `apic_id_of(cœur)` et
  `route_vector(vecteur, cœur, identifiant)`. Interruptions remappées,
  l'entrée du vecteur désigne ce cœur (`iommu::direct`, cache des
  entrées invalidé) ; identifiant au-delà de 255 : `NotSupported`, rien
  n'est pris. Sans remappage, `interrupt_msi_message` rend l'adresse de
  l'APIC local de ce cœur.
- Le noyau tient le cœur de chaque vecteur (`trap::owner`) : ce cœur le
  sert, et l'étranglement est désormais par cœur (`trap::throttle_of`),
  relâché par le battement de chaque cœur. Un vecteur reçu ailleurs que
  sur son cœur est compté parasite et clos, comme avant hors du cœur 0.
  Fermé, le vecteur revient au cœur 0, entrée remappée comprise.
- `system_stats`, page `SYSTEM_STATS_SCHED`, `rsi` : interruptions de
  périphérique reçues par le cœur demandé (toutes avant).
- Pilote `iommu-edu` : un vecteur par cœur en service, le MSI d'`edu`
  programmé de son message, reçu par ce cœur et lui seul ; ligne
  `edu: MSI directed to each of <n> cpus, taken there only`. Nouveaux
  scénarios `iommu-smp4` (table de remappage) et `iommu-none-smp4`
  (message compatible), sur 4 processeurs ; 113 scénarios.
- Sonde `boot` : le refus d'`interrupt_create` porte sur le cœur 64.
- Sonde `orphan:` (défaut de la sonde, noyau hors de cause) : sans KVM
  sur 4 cœurs, `boot-smp4-kpti` a rougi une fois (« kill result plus
  one 0 ») : le démontage du parent, servi par un autre cœur, finit
  l'enfant avant qu'il n'écrive le résultat de `process_kill`. Rejoué à
  coup sûr en retardant cette écriture (`boot` et `boot-smp4-kpti`
  rouges), vert une fois corrigé : 0 (fini avant) est accepté, la mort
  du parent par `process_kill` restant exigée.

## 0.25.0 — 2026-12-19 · « Une pile par cœur, gardée et assez grande »

Le noyau construit par Pyrite (Cranelift) ne démarrait pas sur 4 cœurs :
double faute dans la sonde de pile de `refill_groups` (cadre de 4 104
octets), sur le chemin du minuteur, chaque autre cœur n'ayant que 16 Kio
de pile. Même remède que pour la pile de démarrage en 0.17.2.

- Pile de chacun des autres cœurs : 64 pages (256 Kio, comme celle du
  cœur 0) au-dessus d'une page de garde jamais projetée
  (`layout::CPU_STACK_PAGES`, `CPU_STACK_STRIDE`, `cpu_stack_guard`),
  garde vérifiée vide et pile peinte avant le départ du cœur
  (`bootstack::prepare_cpu_stack`).
- Piles de secours (IST) : 64 Kio chacune au lieu de 16, de quoi
  paniquer avec les cadres de Cranelift ; leur garde reste dessous.
- Débordement nommé : une faute de page ou une double faute dans la
  garde d'une pile du noyau ou d'une pile de secours est la panique
  `kernel stack overflow (cr2 …, <pile>)` avec `loader stack`, `cpu <n>
  stack` ou `cpu <n> IST <k>` (`basalte_trap::overflowed_stack`, testée ;
  sans allocation), jamais une double faute muette.
- Mesure : `stack: cpu 1 <n>, cpu 2 <n>, … bytes used of 262144` à la fin
  d'`init`, exigée par `boot-smp2`, `boot-smp4` et `boot-smp8`. Relevé
  avec LLVM (`boot-smp4`, `boot-smp4-kpti`, `boot-smp8`, avec et sans
  KVM) : 7 416 à 12 328 octets par cœur, jusqu'aux trois quarts des
  16 Kio d'avant ; quatre fois plus gros, environ 50 Kio, cinq fois moins
  que la nouvelle taille.
- Scénarios `stack-overflow-cpu` et `stack-overflow-ist` (fonctionnalités
  `selftest-stack-overflow-cpu` et `-ist`) : sur 4 cœurs, le cœur 2
  récurse sur sa pile, ou sur sa pile de secours des NMI ; la panique
  nomme `cpu 2 stack` ou `cpu 2 IST 2`, les autres cœurs s'arrêtent.
  `stack-overflow` attend désormais `cpu 0 stack`.
- README, manuel (développeur, administrateur, référence : 111
  scénarios, 67 variantes) à jour.

## 0.24.0 — 2026-12-19 · « Des bancs qui ne dépendent plus de l'hôte »

Les bornes des bancs étaient en ns : une marge de 2 ms sur une limite de
100 ms pour le démarrage, et un changement de processus qui passait de
1 720 à 4 260 ns d'un lancement à l'autre (et dans un même démarrage),
selon la fréquence que l'hôte donnait au cœur ; la porte ne passait
qu'en attendant le calme.

- `basalte_abi::reference` : un travail de référence (chaîne dépendante
  de 256 multiplications et lectures dans une table de 4 Kio, sans appel
  système), `reference_round`, `reference_steps`.
- Sondes : chaque tranche d'une mesure est suivie du travail de
  référence ; le rapport (‰) de la tranche à sa référence, qui tournent à
  la même fréquence, est retenu à la médiane des dix tranches. Nouvelles
  lignes `bench: reference <n> ns`, `bench: relative null call …, thread
  switch …, process switch … (per mille of the reference)` et `ipc:
  relative round trip …, revoke of 1000 handles … (…)` ; la révocation
  est mesurée dix fois.
- Noyau de banc : `bench: boot work <n> us outside the clock waits`, le
  démarrage sans les attentes réglées sur l'horloge (étalonnage et
  contrôle de la minuterie, départ des autres cœurs).
- `xtask` : valeurs nominales par banc (`BENCH_NOMINALS`, relevées sur la
  machine de développement, médiane de cinq passes des sept bancs), marge
  de 25 % pour les rapports (écarts relevés sous 3 %) et de 30 % pour le
  démarrage en tours de référence (36 lancements sur 41 sous 3 %, les
  autres jusqu'à +34 %) ; tous les dépassements dans un seul message ;
  un dépassement est relancé, huit lancements au plus (`best_bench_of`,
  remplace `best_boot_of`). Sur un hôte virtualisé, les bornes absolues
  d'avant s'appliquent (les valeurs nominales y valent pour un autre
  processeur).
- Scénario `bench-regression` (fonctionnalité de noyau
  `bench-regression`) : le démarrage et chaque changement d'espace
  coûtent moitié plus, en pas du travail de référence ; il réussit si les
  valeurs nominales de `bench` refusent le démarrage (64 ms contre 44,
  borne 57,6) et le changement de processus (6 520 à 6 750 ‰ contre
  4 321, borne 5 401).
- README, manuel (développeur, référence, administrateur : 109
  scénarios, 65 variantes) à jour.

## 0.23.0 — 2026-12-19 · « L'OpRegion et la mémoire volée, dérivables »

Demande K5 : le pilote graphique de la machine d'essai doit lire la table
de description de l'affichage (dans l'OpRegion) et atteindre la mémoire
que le micrologiciel prend à la mémoire vive pour la carte ; toutes deux
sont dans de la mémoire que la racine des périphériques exclut.

- `basalte_boot_info::display` (fonctions pures) : `display_registers`
  lit l'espace de configuration d'une fonction (classe 03h, du seul
  fabricant dont ces registres ont ce sens ; OpRegion au registre `0xFC` ;
  base de la mémoire volée au registre `0x5C`, sinon `0xC0` sur 64 bits,
  sa taille au registre de contrôle graphique `0x50`) ; `opregion_span`
  (8 Kio, de sa page, permise hors carte, en MMIO, mémoire réservée ou
  ACPI NVS) ; `stolen_span` (sa taille, pas plus, en mémoire réservée) ;
  `shares_page`. `screen_span` passe par la même règle (`span_within`).
- `basalte_acpi` : `AcpiTables::facs`, l'adresse de la FACS lue dans la
  FADT (`X_FIRMWARE_CTRL`, sinon `FIRMWARE_CTRL`) ; une OpRegion dont une
  page porte la FACS ou une table ACPI est refusée (`devices: display
  OpRegion refused (shares a page with the FACS or an ACPI table)`).
- Noyau (`kernel/src/display.rs`) : lit la fonction 00:02.0 du segment 0
  par l'ECAM, perce exactement les plages retenues dans les exclusions de
  la racine (l'OpRegion aussi dans l'ACPI NVS), dit chaque décision au
  journal ; l'autotest dérive la première et la dernière page de chacune
  (`devices: display OpRegion … derivable`, `devices: display stolen
  memory … derivable`) et refuse les pages voisines et le reste de
  l'ACPI NVS.
- **Preuve sous QEMU** : scénario `display-regions`, noyau compilé avec
  `selftest-display-regions` (fonction simulée : OpRegion à 0x18 octets
  dans la première région ACPI NVS d'OVMF, mémoire volée au début de sa
  mémoire réservée hors ECAM) ; sans elle, `devices: no display function
  at 00:02.0`. 108 scénarios.
- Coût dit au manuel de l'administrateur : le noyau croit le
  micrologiciel sur ces adresses. Rien sur matériel réel.
- README, manuel (administrateur, référence, développeur) et conception
  à jour.

## 0.22.0 — 2026-12-19 · « Des pages tenues tant que la carte les lit »

Demande K3 : le pilote graphique importe sans copie la surface d'une
application, par la poignée de lecture seule que lui passe le compositeur.

- Appel 18 `memory_pin(autorité, source)` : épingle d'une mémoire vive
  anonyme ou d'une fenêtre (`READ` exigé), qui peut venir d'un autre
  processus ; autorité : l'arène avec `DMA`. Toutes les pages de la
  source sont prises à l'appel (au plus `PIN_PAGES_MAX`, 8 192) et
  tenues tant que l'épingle vit, même si toutes les autres poignées sont
  fermées ou l'objet détruit. Nouveau genre `Lent` (`basalte-memobj`) :
  droits `READ`, `DMA`, et `WRITE` si la poignée source l'avait ; ni
  projection, ni dérivée, ni transfert.
- Appel 19 `memory_pin_page(épingle, page)` : adresse physique d'une page
  (`memory_physical` refuse une épingle : ses pages sont éparses).
- `WRITE` seulement si la source n'est pas scellée ; une épingle
  inscriptible compte comme une projection inscriptible (`M_WRITERS`) :
  la source ne se scelle pas tant qu'elle vit. Jamais de DMA en écriture
  dans du code.
- `memory_attach` attache une épingle par lots de 64 pages (une
  invalidation de l'IOMMU par lot, `Machine::dma_attach_frames`), en
  lecture seule sans `WRITE` ; une page déjà ouverte à la fonction (une
  autre épingle des mêmes pages) : `Busy`, rien d'ouvert. Sa fin la
  retire du domaine par lots avant de relâcher la source.
  `Machine::dma_attach` et `basalte_iommu::map` prennent l'accès en
  écriture.
- `basalte_sys::memory_pin`, `memory_pin_page`, `PIN_PAGES_MAX`.
- **Preuve sous QEMU** (scénario `iommu`) : une surface de 4 pages,
  épinglée par une poignée de lecture seule, attachée à `edu`, toutes ses
  poignées fermées ; l'écriture de `edu` dans une page est refusée et
  journalisée, chaque page est relue par DMA, et l'épingle fermée, une
  lecture est refusée. `iommu-none` : relue de même, l'écriture y arrive.
  Le passage de la poignée d'un processus à l'autre est essayé par les
  essais unitaires (source fermée et détruite par son propriétaire).
- README, manuel (référence, développeur) et conception à jour.

## 0.21.0 — 2026-12-19 · « Les interruptions passent par l'IOMMU »

Reste de la demande K1 : le remappage des interruptions VT-d. Il ferme
aussi la limite connue depuis 0.6.13 (les vecteurs 240 à 255, que la
priorité de tâche ne peut pas retenir).

- **File d'invalidation** (`basalte_iommu::ir::Queue`) : une page de
  descripteurs, chaque soumission close par une attente que l'unité
  écrit en mémoire ; descripteur refusé (`IQE`) ou attente sans réponse :
  unité bloquée. Une file laissée en marche par le micrologiciel est
  d'abord éteinte. Une fois en marche, toute invalidation (contextes,
  TLB, entrées d'interruption) passe par elle.
- **Remappage** : si chaque unité prend en charge la file et le
  remappage, table d'une page, l'indice d'une entrée est son vecteur ;
  33 à 239 posés vers le cœur 0, format compatible refusé ; ligne
  `iommu: interrupts remapped, vectors 33 to 239 only`, sinon
  `iommu: interrupts not remapped, <raison>`.
- `interrupt_msi_message` (63) rend alors le message au format
  remappable qui désigne l'entrée du vecteur (`basalte_apic::msi_remapped`,
  `Machine::interrupts_remapped`) ; une broche d'IOAPIC est programmée au
  format remappable (`Line::program_remapped`), et son entrée prend le
  déclenchement par niveau quand la ligne en est une, rendu au front à sa
  fin.
- Fautes : `iommu: blocked interrupt by <bdf> (entry <n>, reason 0x<r>)`
  (`Fault::interrupt`).
- **Preuve sous QEMU** (`intel-iommu,intremap=on`,
  `kernel-irqchip=split`) : scénario `iommu` étendu, `edu` lève un MSI
  avec le message du noyau, reçu par notification ; deux messages forgés
  (entrée 250, absente ; entrée 300, au-delà de la table) sont refusés
  et journalisés, le vrai passe encore. `iommu-none` : le MSI arrive au
  format compatible. Nouveaux `irq-line-remapped` et
  `irq-line-level-remapped` : une ligne ISA, sur front et sur niveau, à
  travers la table. Le refus du format compatible n'est pas prouvé :
  QEMU le laisse passer.
- Limites : source non vérifiée, tout vers le cœur 0, identifiant APIC
  sur 8 bits.
- README, manuel (référence, développeur, administrateur) et conception à
  jour.

## 0.20.0 — 2026-12-19 · « L'heure murale, lue par tous, réglée par un seul »

Demande K4 : la vérification des certificats TLS et le journal ont besoin
de l'heure murale, lisible par un service sans privilège et réglable par
le seul service de l'heure (NTP plus tard).

- **Page de l'horloge** : septième mot `CLOCK_UTC_BASE` (octet 48),
  l'origine UTC (heure murale en ns depuis 1970 à l'instant 0 de
  l'horloge monotone), valide avec le drapeau `CLOCK_UTC`.
  `basalte_abi::clock_read_utc` en tire l'heure ; `clock_words` prend
  l'origine. Au démarrage, l'origine vient de l'heure lue par le chargeur
  (RTC, `GetTime`).
- **Lecture sans capacité** : `basalte_sys::clock_utc` (page, sinon
  `clock_now(1)`), dans tout processus.
- **Réglage** : capacité `Clock` (type 10), un seul objet à l'indice 13
  d'`init` (`INIT_CLOCK`, `MANAGE` et `DUPLICATE`) ; appel 78
  `clock_set(capacité, utc_ns)` : nouvelle origine republiée dans la page
  sous sa séquence et gardée par le noyau pour `clock_now(1)` ; une heure
  antérieure au démarrage est refusée. Manifeste : `caps = [clock]`,
  donnée avec `MANAGE` seul, refusée à la bande `app`.
- Le noyau n'en garde qu'un mot (`kernel/src/wallclock.rs`) ; il ne lit
  ni n'écrit la RTC lui-même.
- **Preuve sous QEMU** : scénario `wall-clock`, le même programme lancé
  deux fois. Le service de l'heure lit l'heure du démarrage (page et
  appel d'accord), la règle au 1er janvier 2030 ; une application sans
  aucune capacité voit 2030 par la page et par l'appel, et `clock_set`
  lui est refusé. Vert sous KVM et sans KVM.
- Essais : page (lecture, absence, saturation), capacité (pose unique,
  droits, refus sans `MANAGE`, don à un enfant), manifeste (genre
  `clock`, forme binaire, bande `app`).
- README, manuel (référence : appel 78, « Heure murale » ; développeur ;
  administrateur : `clock`) et conception à jour.

## 0.19.0 — 2026-12-19 · « Des blocs DMA à la demande »

Demande W2 du pilote Wi-Fi de Quartz : une file de réception rtw89 prend
environ 6 Mio, au-delà des 512 pages d'une réclamation et du tiers de
l'arène fixe de 16 Mio.

- **`memory_create_dma(autorité, pages)` (appel 17)** : un bloc contigu de
  mémoire vive pris hors de l'arène, aligné sur sa taille et mis à zéro,
  de 1 à `DMA_BLOCK_PAGES_MAX` (1 024) pages (4 Mio, l'ordre maximal de
  l'allocateur), arrondies à la puissance de deux supérieure. Autorité :
  une poignée de l'arène (ou d'une dérivée) avec `DMA` ; quota : le compte
  de l'appelant, débité du bloc entier et remboursé à sa fin, autant de
  blocs que ce quota le permet. `QuotaExceeded` au-delà ; `OutOfMemory`
  sans bloc libre assez grand, rien de pris ni de débité.
- Nouveau genre `Pinned` (`basalte-memobj`, 6) : droits lecture,
  écriture, projection, `DUPLICATE`, `TRANSFER`, `DMA`, jamais
  exécutable ; `memory_physical` et `memory_attach` l'acceptent ;
  `memory_derive` le refuse. Sa fin le retire de son domaine de l'IOMMU
  avant de rendre le bloc (TLB vidées de tous les cœurs). Avec l'IOMMU, un
  bloc n'est atteint que par la fonction à laquelle il est attaché.
- `Machine::alloc_block` et `free_block` (`basalte-cap`), bloc du buddy
  dans le noyau ; `SimMachine::alloc_block` (`basalte-slab`) pour les
  essais : contigu, aligné, quota, refus sans bloc, attache et retrait
  avant le retour des trames, projection, mort du processus.
- `basalte_sys::memory_create_dma` ; `DMA_BLOCK_PAGES_MAX` exporté.
- **Preuve sous QEMU** : le service `iommu-edu` (quota porté à 8 Mio)
  prend un bloc de 1 024 pages, l'attache à `edu`, qui copie 64 octets
  dans sa dernière page ; un second bloc est refusé par le quota.
  Scénarios `iommu` et `iommu-none`, sous KVM et sans KVM.
- README, CHANGELOG, manuel (référence : appel 17 ; développeur :
  « Pilotes PCI », scénarios ; administrateur : quota et DMA) et
  conception à jour.

## 0.18.0 — 2026-12-18 · « Un périphérique ne touche plus que sa mémoire »

Demandes W1, W3 et W4 du pilote Wi-Fi de Quartz (RTL8851BE) : sans
IOMMU, une carte fautive, ou son micrologiciel fermé, peut écrire toute la
mémoire physique.

- **IOMMU Intel (VT-d)**. `basalte-acpi` lit la DMAR (module `dmar` :
  unités DRHD, `INCLUDE_PCI_ALL`, plages réservées RMRR, portées d'un pas ;
  `BadDmarEntry` pour une structure malformée, la table portée à part dans
  `AcpiTables::dmar`). Nouvelle crate `basalte-iommu`, sans matériel :
  capacités, entrées racine et de contexte, tables de second niveau,
  invalidations globales, activation, relevé des fautes ; essais sur une
  unité simulée. Le noyau (`kernel/src/iommu.rs`) projette les registres
  de chaque unité (retirés de la racine des périphériques dans tous les
  cas), construit un domaine commun — l'arène DMA et les RMRR, à
  l'identique — et met la traduction en marche :
  `iommu: 1 unit, translation on (4 levels), common domain: DMA arena and 0 reserved ranges`.
  Sans DMAR : `iommu: none, DMA not confined`, comme avant ; une DMAR
  inutilisable le dit avec sa cause.
- **`memory_attach` (appel 16)** : une mémoire DMA (droit `DMA`, arène)
  et la page de configuration d'une fonction (droit `WRITE`) ; la
  fonction passe dans son propre domaine, où n'entrent que ses mémoires
  attachées et ses RMRR ; la fin de la mémoire l'en retire (TLB de
  l'unité invalidé avant que la plage ne resserve). `Busy` pour une
  mémoire déjà attachée, `InvalidArgument` hors de l'arène ou hors de
  l'ECAM ; sans unité, réussit sans effet. `Machine::dma_attach` et
  `dma_detach` dans `basalte-cap`, essais de l'ouverture, de la fermeture
  et des refus.
- **Fautes** : relevées par le cœur 0 avant chaque repos et écrites au
  journal, `iommu: blocked write by 00:03.0 at 0xa01000 (reason 5)` ; le
  périphérique n'est pas arrêté.
- **Preuve sous QEMU** : scénario `iommu` (`intel-iommu,intremap=on`,
  `kernel-irqchip=split`, périphérique d'école `edu` à masque DMA de
  64 bits), service `iommu-edu` : copie par DMA dans sa page attachée et
  retour, écriture hors de la page refusée et journalisée (page voisine
  intacte), le périphérique copie encore, puis sa page fermée, son
  écriture y est refusée aussi. Scénario `iommu-none` : sans IOMMU, les
  mêmes écritures arrivent en mémoire. Vert sous KVM et sans KVM.
- **W3, micrologiciel** : rien de neuf dans le noyau ; une entrée
  `--data` de l'image de démarrage, dont le gestionnaire de périphériques
  donne la seule fenêtre au pilote (0.17.0). Documenté.
- **W4, remise à zéro** : Basalte ne remet jamais une fonction PCI à
  zéro (ni FLR, ni bus) ; l'espace de configuration est à qui tient sa
  page, la liste d'exceptions (`10ec:b851`) appartient au gestionnaire de
  périphériques. Documenté.
- Sonde `big` (scénarios `boot-*`) : la mort de la mémoire de 600 pages
  était attendue 20 ms d'un bloc ; sous un hôte chargé, `boot-smp8` a vu
  ses processeurs simulés suspendus plus longtemps (`big: FAILED (death
  not cut into steps)`). Attente par tranches de 20 ms jusqu'aux pas
  attendus, 10 s au plus ; une mort d'un seul pas échoue toujours.
- Limites : VT-d seulement, segment 0, portées d'un pas, pas de
  remappage des interruptions, une fonction jamais attachée voit toute
  l'arène ; rien d'essayé sur machine réelle.
- README, manuel (référence : appel 16, lignes `iommu:` ; développeur :
  crates, scénarios, « Pilotes PCI » ; administrateur) et conception à
  jour.

## 0.17.3 — 2026-12-18 · « Un verrou qui ne fait plus la queue »

`boot-smp8` sans KVM ne finissait pas sous forte charge de l'hôte (limite
notée en 0.17.1). Reproduit sur 0.17.1 : quatre boucles de calcul sur les
quatre cœurs de l'essai, plus de 600 s sans dépasser `init: started`.

- Cause : le verrou du noyau (`kernel/src/sync.rs`) servait les cœurs
  dans l'ordre de leurs tickets. Quand l'hôte suspend le processeur
  simulé dont c'est le tour, tous les autres l'attendent, et le suivant
  peut être suspendu à son tour : l'engorgement dure autant que l'hôte
  est chargé.
- Le verrou devient un drapeau sans file (`basalte_smp::SpinFlag`,
  à la place de `Tickets`) : un cœur ne le prend que s'il le voit libre,
  par une comparaison-échange ; un cœur suspendu en attente ne retient
  plus personne. Même choix que Linux sous hyperviseur
  (`virt_spin_lock`). L'équité stricte est perdue ; les sections tenues
  restent courtes et bornées. Le modèle vérifié de `lib/smp`
  (exclusion mutuelle, sous les ordres séquentiel et TSO, avec la
  mutation d'une prise sans comparaison) remplace celui des tickets.
- Cœurs inactifs : quand toute la liste de travail attend un fil qui
  tourne sur un autre cœur (démontage d'un processus tué pendant son
  calcul), `Kernel::reap` rend faux et le cœur sans fil se repose au lieu
  de reprendre le verrou sans fin ; avant, chaque tour réveillait aussi
  le cœur du fil, qui ne prenait plus le verrou sous un hôte chargé (fins
  d'enfants en retard de plus de 10 s, vues par la sonde). Essai de
  `basalte-cap` sur la nouvelle règle.
- Démarrage des autres cœurs : chaque attente (annonce, tours de mesure
  de l'horloge, contrôle) est bornée à 1 s au lieu de 100 ms : un hôte
  surchargé suspend un processeur simulé plus longtemps, et le cœur était
  déclaré absent (`smp: cpu <n> did not start`).
- Sondes (`probes`), sans changement des propriétés éprouvées : les
  échéances d'attente d'un événement passent de 2 s à 10 s
  (`PATIENCE_NS`), celles des contrôles `smp` de 20 s à 60 s, la fin du
  fileur de `reap` prend la patience commune ; les contrôles qui
  supposent des fils déjà en attente laissent 50 ms au lieu de 20 ms, et
  `multi` les laisse s'installer avant chaque appel quand il y a
  plusieurs cœurs ; `revoke` attend que son fil appelant soit en file
  (sur plusieurs cœurs, la sentinelle pouvait finir avant : quatre rendus
  au lieu de cinq) ; `destroy` dit quelle attente a échoué, `reap` et
  `tree` disent, en échec, ce qui est arrivé et quand.
- Preuve, `boot-smp8` sans KVM, délai 600 s, quatre cœurs de l'hôte :
  quatre boucles de calcul (la charge de 0.17.1), dix passes sur dix, de
  20 à 26 s ; huit boucles, en alternance avec v0.17.1 : 0.17.1 échoue
  trois fois sur trois (`ping: FAILED (never ended)`, 71 à 92 s), 0.17.3
  passe trois fois sur trois (36 à 40 s) ; deux boucles, `boot-smp2/4/8`
  au délai de la CI, trente sur trente moins une course de la sonde
  `revoke`, corrigée ci-dessus.
## 0.17.2 — 2026-12-18 · « Une pile de démarrage qui ne dépend plus du compilateur »

Le noyau compilé par le compilateur de Silex (Pyrite, arrière Cranelift)
paniquait au démarrage, « kernel stack overflow » dans
`basalte_cap::Kernel::new`, juste après `smp: 1 cpu online` : les cadres
de Cranelift sont plusieurs fois plus gros que ceux de LLVM (32 Kio pour
`Kernel::new`, 47 Kio pour `objects::init`) et dépassaient la pile de
64 Kio du chargeur. Un noyau ne doit pas dépendre de la taille des
cadres d'un optimiseur.

- `Kernel` construit en place : `Kernel::empty` (`const fn`, sans rien
  prendre à la machine) et `Kernel::start` (processus racine, sur place) ;
  `Kernel::new` les enchaîne pour les essais. Le noyau pose
  `objects::KERNEL` vide dès la compilation et `objects::init` le
  complète sous son verrou : plus aucun `Kernel` temporaire sur la pile.
- Pile du cœur 0 à lui : sitôt trames, tas et piles de secours prêts, le
  noyau projette 64 pages (256 Kio) au-dessus d'une page de garde jamais
  projetée (`layout::BSP_STACK_GUARD`, `0xFFFF_FFFF_C800_0000`), et y
  continue (`bootstack::switch`, suite du démarrage dans
  `boot_continued`) ; les entrées du cœur 0 dans le noyau s'y tiennent
  aussi. Le contrat avec le chargeur ne change pas (`KERNEL_STACK_PAGES`
  reste 16). Un débordement de l'une ou l'autre pile est la panique
  nommée `kernel stack overflow (cr2 …)` ; le scénario `stack-overflow`
  attend désormais la nouvelle garde.
- Mesure à chaque démarrage, par peinture des piles
  (`basalte_trap::stack_depth`, testée) : ligne
  `stack: boot <n> bytes used of 262144, loader stack <m> of 65536 before the switch`.
  Noyau habituel (LLVM), sous QEMU : **avant, 34 656 octets** sur les
  64 Kio du chargeur ; **après, 2 688 octets** sur la pile du chargeur et
  **10 312** sur les 256 Kio du cœur 0.
- Manuel (développeur, administrateur, référence) et conception à jour.

## 0.17.1 — 2026-12-17 · « L'accélération exigée seulement là où l'hôte la donne »

La CI déclenchée par le tag v0.16.0 a échoué sur `boot-smp8` (sans KVM,
exécuteur GitHub partagé) : « threads ran a computation <n> avec 130 <= n ».
Le seuil d'accélération ne tient pas sur une machine dont on ne maîtrise
ni les cœurs réels ni la charge : test instable, pas une régression.

- `xtask` : l'accélération d'au moins 130 centièmes de `boot-smp2`,
  `boot-smp4`, `boot-smp8` et `boot-smp4-kpti` n'est exigée que sous KVM
  et si l'hôte a au moins autant de cœurs physiques libres que de
  processeurs simulés. Les cœurs libres : processeurs permis
  (`Cpus_allowed_list`), inactifs à 80 % au moins sur un quart de seconde
  (`/proc/stat`), comptés une fois par cœur (`thread_siblings_list`) —
  nouveau module `xtask/src/cores.rs`, `scenario::with_speedup`. Sinon la
  mesure est affichée sous le scénario, sans seuil, avec
  « accélération non exigée : sans KVM » ou « … : <f> cœurs physiques
  libres pour <n> processeurs simulés ». Les lignes qui prouvent la
  correction (tous les cœurs servent, course sous verrou sans perte,
  horloge, retrait de page, mort pendant le calcul) restent exigées.
- En local sous KVM (cœurs 12-15) : `boot-smp2` et `boot-smp4` gardent
  le seuil ; `boot-smp8` (8 processeurs pour 4 cœurs) l'affiche. Mutation
  du seuil à 300 : `boot-smp4` rouge sous KVM, vert sans KVM.
- Sonde `fast:` (`probes`) : la seconde série suppose la liste de travail
  encore pleine à sa fin ; sous charge, un cœur pas encore occupé la
  vidait avant (vu une fois sur dix, `boot-smp8` sans KVM :
  « 0 teardown steps left FAILED »). La série est refaite avec un nouvel
  objet, cinq fois au plus.
- Preuve : dix passes de `boot-smp2/4/8` sans KVM, délai de la CI
  (300 s), deux boucles de calcul sur les quatre cœurs : 30 sur 30, avec
  des accélérations de 0,38 à 3 fois (beaucoup sous 1,3, refusées avant).
- Limite vue, non corrigée ici : `boot-smp8` sans KVM avec quatre
  boucles sur quatre cœurs (trois fils de l'hôte par cœur) ne finit pas
  en 1 500 s, toujours juste après `init: started`, et finit quand la
  charge est levée : engorgement du verrou à tickets du noyau quand
  l'hôte désordonnance les processeurs simulés, pas un interblocage.

## 0.17.0 — 2026-12-17 · « Une image partagée, jamais inscriptible »

Demande A1 de Pyrite : lancer `rustc` sous Silex relisait puis copiait
son exécutable (82,7 Mo, 17 s sous KVM, 43 % de la compilation). Un
fichier déjà en mémoire se projette désormais chez qui le lit, en lecture
seule (et exécutable pour du code), partagé entre processus, sans copie.
Le noyau avait le mécanisme ; aucun appel système n'est ajouté.

- **Image de démarrage exécutable et transmissible** (`basalte-cap`) :
  la poignée d'`init` (indice 6) porte `READ`, `MAP`, `EXECUTE`,
  `DUPLICATE` et `TRANSFER`, jamais `WRITE`. Une fenêtre (`memory_derive`)
  d'un fichier de l'image se projette exécutable dans plusieurs
  processus sur les mêmes trames ; ne leur sont débitées que leurs
  tables. Aucun droit d'écriture ne s'en déduit ; une `ReadOnlyRam` reste
  refusée en écriture par son genre, et son alias de la projection
  physique est en lecture seule. Le journal du noyau garde `READ`, `MAP`
  et `DUPLICATE`.
- **`boot-image+give`** (`basalte-manifest`, `init`) : un service reçoit
  l'image avec `READ`, `MAP` et `EXECUTE` ; avec `+give`, aussi
  `DUPLICATE` et `TRANSFER`, pour en dériver la fenêtre d'un fichier et
  la donner à un enfant ou par message.
- **Chargeur qui projette** (`basalte-sys`, `basalte-elf`) :
  `Loader::spawn_from(cmd, mounts, Shared { memory, first_page })`
  projette chez l'enfant chaque segment que `Pie::projectable` désigne
  (ni inscriptible, donc sans relocation, au début d'une page du fichier,
  tout entier dans le fichier), en lecture et exécution, et ne copie que
  les segments inscriptibles. `Loader::load_from`,
  `Loader::project_segment` et `spawn::map_pieces` (projection par
  morceaux de 512 pages) sont publics.
- **Entrées de données dans l'image (A25)** (`basalte-image`, `xtask`) :
  `cargo xtask image … --data <nom>=<fichier>` et
  `boot_image_with_data` rangent un fichier tel quel après les
  programmes, au début d'une page, sans le vérifier comme exécutable ;
  `init` ne le lance jamais ; un nom déjà pris est refusé
  (`entrée <nom> donnée deux fois`).
- **Scénarios `shared-image` et `shared-image-smp4`** : `sharer`
  (`boot-image+give`) projette une entrée de données de 64 Mio sans
  copie, plus vite que la copie, en ne payant que 34 pages de tables ;
  deux enfants `shared`, au texte projeté depuis l'image, lisent en même
  temps les mêmes octets par la fenêtre donnée ; une écriture dans la
  fenêtre ou dans le texte projeté faute (page présente, écriture,
  utilisateur) ; un enfant projeté coûte moins qu'un enfant copié ; le
  quota revient. Mesures, 64 Mio : copie 24 ms, projection 2,4 ms sous
  KVM ; 190 à 260 ms contre 4 à 5 ms sous émulation, sur un et quatre
  cœurs.
- **Mutations vues rouges** : entrée de page inscriptible pour une
  projection en lecture seule (le lecteur n'a pas fauté), dérivée de
  l'image avec `WRITE`, chargeur qui projette un segment avec l'écriture
  (refusé par le noyau), segment inscriptible tenu pour projetable
  (essai de l'hôte).
- Conception (4.4, « Image partagée en lecture seule »), manuel et README
  à jour ; 102 scénarios.

## 0.16.0 — 2026-12-17 · « Les fils sur tous les cœurs »

Jalon 1.8, tâches 4 et 5 : jusqu'ici le cœur 0 servait seul les fils des
processus, les autres démarraient puis restaient au repos. Désormais
chaque cœur démarré sert les fils ; le noyau reste sérialisé par son
verrou unique `KERNEL`. L'interface ne change pas : `cpu_count()` rend
simplement le vrai nombre de cœurs.

- **Ordonnanceur sur plusieurs cœurs** (`basalte-cap`) : une file par
  cœur (`CPUS` = 16), placement d'un fil rendu prêt (son dernier cœur
  s'il se repose, sinon un cœur au repos, sinon son dernier cœur), vol
  de la tête de la meilleure bande par un cœur sans travail, réveil d'un
  cœur au repos par interruption entre processeurs (vecteur 251),
  battement local sur chaque cœur. Le fil qui cède, seul en file sur son
  cœur, y reste (le déplacer à chaque cession portait le changement de
  fil de 0,4 à 1,7 µs sur quatre cœurs). Les fils d'`init` restent au
  cœur 0. Aucune affinité offerte (rien ne la demande).
- **Invalidation des TLB entre cœurs** (vecteur 252) : une traduction
  retirée est vidée sur tous les cœurs, accusés attendus, avant qu'une
  trame ne revienne et avant que le verrou ne soit rendu ; un espace
  retiré l'est partout. Un cœur qui attend le verrou sert les demandes
  (pas d'interblocage). Caches de PCID, état étendu chargé et dernier
  espace : par cœur ; l'état étendu est rangé avant que le verrou ne
  soit rendu.
- **Fins en concurrence réelle** : un processus tué dont un fil tourne
  ailleurs n'est démonté qu'une fois ce fil entré dans le noyau (cœur
  réveillé, processus remis en fin de liste) ; son espace n'est retiré
  qu'ensuite (sinon la vue utilisateur disparaissait sous ce fil : triple
  faute vue sous KPTI). Un appel est vérifié vivant sous le verrou même
  qui le sert (sinon un mourant recevait encore un message).
- **Fautes devancées** : deux fils qui fautent ensemble sur la même page
  paresseuse (ou la page de l'horloge) : le second reprend si l'entrée
  posée permet l'accès (sinon `AccessDenied`, comme avant). Vu : un
  serveur à trois receveurs mourait de cette course.
- **Périphériques** : servis par le cœur 0 seul ; un pilote qui
  acquitte d'un autre cœur fait recharger la priorité de tâche du cœur 0
  (elle était écrite dans l'APIC du mauvais cœur) ; IOAPIC sous verrou.
  Le périphérique simulé des appels de débogage, déclenché d'un autre
  cœur, est servi sur place, l'étranglement compris.
- **`system_stats`** : repos, passages directs et battements du cœur
  demandé (tout cœur en service).
- **Page de l'horloge** : l'accord entre cœurs repose sur la
  synchronisation des TSC contrôlée au démarrage (écart > 100 µs :
  panique), une seule origine publiée ; éprouvé.
- **Sondes `smp:`** (`probes`) : cœurs en service, accélération d'un
  calcul sur n fils (ligne de mesure `speedup:`, meilleure de trois
  mesures, chacune écrite sur une ligne `smp: one thread … us, shared …
  us`), 20 passes d'une course
  sur un compteur sous verrou futex sans incrément perdu, page de
  l'horloge jamais en recul sur 10 000 passages de main entre deux fils,
  page retirée pendant qu'un autre fil la lit (faute propre à son
  adresse, jamais une lecture de la trame réemployée), processus tué
  pendant que ses fils calculent. Sondes existantes corrigées de leurs
  hypothèses d'un seul cœur (`wait:`, `futex:`, `fast:`, `uaf:`,
  `nmi-user`, `irq-storm`, `spawn`).
- **Scénarios** (100) : `boot-smp2` ajouté ; `boot-smp2/4/8` exigent n
  cœurs en service et une accélération d'au moins 130 centièmes.
  `BASALTE_TEST_SMP=<n>` (1 à 16) passe toute la suite sur n cœurs
  (sans exiger d'accélération : les machines lancées ensemble se
  partagent l'hôte).
- README, conception et manuel (référence, développeur, administrateur)
  à jour.
- **Levée d'un sceau partout** : `unseal_frame` rend l'alias physique
  inscriptible sur tous les cœurs (`kernel_mapping_changed` puis
  demande d'invalidation), comme le sceau. Une TLB d'un autre cœur qui
  gardait l'alias en lecture seule faisait fauter la mise à zéro de la
  trame reprise : panique vue une fois sur cent scénarios à quatre cœurs.
- **Sonde `death:`/`destroy:`** sur plusieurs cœurs : les appels restants
  sont attendus avec une échéance et les destructions attendent que
  chaque fil d'`init` soit entré dans son attente (la sentinelle de la
  bande 1 ne le prouve plus quand elle tourne sur un autre cœur).
- **Délai de chaque étape de `cargo xtask check`** : `qemu-test`
  3 600 s, `miri-*` 9 000 s, les autres 1 800 s, en horloge monotone ;
  passé, l'étape et tous ses descendants sont tués et la porte échoue
  (« délai de n s dépassé »). Une porte était restée figée quatorze heures :
  la machine s'était mise en veille pendant Miri, rien n'était bloqué,
  mais rien ne l'aurait coupée sinon. Le manuel conseille
  `systemd-inhibit --what=sleep` pour une porte longue.

## 0.15.0 — 2026-12-16 · « L'heure sans appel »

Demande A24 de Pyrite : `Instant::now()` coûtait un appel au noyau
(`clock_now`), de 0,18 µs sous KVM à près de 8 µs sous émulation avec
KPTI sans PCID. L'interface s'enrichit, rien n'est retiré.

- **Page de l'horloge** à `CLOCK_PAGE` (`USER_END`, la dernière page sous
  le trou canonique, hors de ce que `memory_map` projette) : projetée en
  lecture seule, jamais exécutable, dans chaque processus à sa première
  lecture (`user_fault`, aucun enregistrement ; tables débitées au
  processus et rendues à son démontage ; trame gardée par le noyau à
  vie). Le noyau y écrit au démarrage, avant le premier processus, une
  séquence, des drapeaux (`CLOCK_TSC`, `CLOCK_INVARIANT`), le TSC de son
  entrée et la conversion `TscScale` ; il écrit
  `clock: readable without a system call at 0x7ffffffff000 (invariant
  TSC: yes|no)`.
- **`basalte_sys::clock_monotonic`** : `lfence; rdtsc` et la conversion de
  `basalte_abi::clock_read`, exactement `clock_now(0)` au même instant ;
  repli sur l'appel sans `CLOCK_TSC` ou si la séquence reste impaire
  (`CLOCK_TRIES` lectures). Exige un noyau 0.15.0 ou plus.
- **`TscScale`** passe de `basalte-sched` (qui la réexporte) à
  `basalte-abi`, pour que chaque processus refasse la conversion du noyau
  à l'identique. `basalte_tsc::invariant_tsc_with_cpuid` lit l'invariance
  (feuille 0x8000_0007, seulement si elle est annoncée).
- **Décisions** (conception) : le repli ne dépend pas de l'invariance du
  TSC (`clock_now` lit le même TSC, et l'émulation n'annonce jamais un TSC
  invariant) ; `CR4.TSD` reste nul (`rdtsc` déjà permis en anneau 3, la
  page n'ajoute qu'une origine et une échelle, les mêmes pour tous, aucune
  donnée d'un processus) ; entre cœurs, l'accord repose sur la
  synchronisation des TSC mesurée au démarrage, le cœur 0 servant seul
  les fils aujourd'hui.
- **Essais de l'hôte** : lecture identique au calcul du noyau, relecture
  sur séquence impaire ou changée, jamais un état mêlé avec un écrivain
  concurrent (Miri), page posée une fois, projetée en lecture seule à la
  première lecture, refusée en écriture et en exécution, hors de
  `memory_map`, `memory_protect` et `memory_unmap`, tables rendues à la
  mort du lecteur et trame jamais ; invariance lue d'une feuille annoncée
  seulement. Mutations vues rouges : faute de l'horloge ignorée, séquence
  non relue.
- **Scénario** (99) : `clock-page`, sur quatre processeurs — accord avec
  `clock_now` sur 10 000 lectures encadrées, 800 000 lectures sur quatre
  fils préemptés sans recul, coût mesuré : 34 ns contre 428 ns pour
  l'appel sous KVM, 130 ns contre 1 039 ns sans KVM ; rouge si le noyau
  publie une origine décalée.
- **Scénario `log-rate` corrigé** : sans KVM, avec quatre scénarios à la
  fois, il dépassait son délai. Une ligne (série et écran) y prenait plus
  que ce que 8 Kio/s mettent à la regarnir, et `Busy` ne venait jamais.
  Chaque rafale s'arrête désormais au premier `Busy` ou après 8 s. Les
  bornes comptent le temps passé : plus d'octets que le défaut n'en
  permettrait jamais, pas plus que le débit accordé. Le scénario reste
  rouge si `init` ignore le débit.
- README, conception et manuel (référence, développeur, administrateur)
  à jour.

## 0.14.0 — 2026-12-16 · « Un point de réception qui étiquette, un journal plus rapide »

Proposition d'Ardoise 0.16.0 : son service de fichiers étiquetait ses
poignées bornées à un sous-arbre sur un second point de réception, derrière
un relais (un aller-retour de plus par demande), faute de droits sur celui
qu'`init` lui donne. Et la demande A23 de Pyrite : un débit de journal
suffisant pour son exécuteur d'essais. Deux règles du noyau s'élargissent,
rien n'est retiré.

- **`receive+tag`** au manifeste (drapeau `CAP_TAG`, bit 1 de la
  capacité, `receive` seulement, jamais par défaut ; `Service::tags`) :
  `init` donne au service, sur son propre point de réception, `RECEIVE`
  et `SEND`, `DUPLICATE`, `TRANSFER` — de quoi étiqueter
  (`DUPLICATE_SET_TAG`), copier et passer ses poignées. Jamais `MANAGE` :
  le service ne peut ni détruire son point de réception ni couper les
  clients qu'`init` lui a donnés. `+tag` ailleurs, ou avec `+give`, est
  refusé (texte et forme binaire).
- **`endpoint_revoke` par le serveur** : un détenteur de `RECEIVE` sans
  `MANAGE` peut révoquer quand masque et valeur portent `SERVER_TAG`
  (bit 63, nouvelle constante de `basalte-abi`) ; `init` n'étiquette
  jamais dans cet espace. Hors de lui : `AccessDenied`, comme avant.
- **Débit de journal accordé** (A23 de Pyrite) : `log:rate=<n>K` au
  manifeste (`Service::log_rate`, argument de la capacité `log` dans la
  forme binaire) ; `log_create` prend le débit en quatrième argument
  (0 : le défaut, que gardent les appelants existants ;
  `basalte_sys::log_create_rate`), du défaut (2 Kio/s) à `LOG_RATE_MAX`
  = 8 Kio/s, sous ce qu'écrit la ligne série ; au-delà, `InvalidArgument`
  et manifeste refusé. La rafale vaut deux secondes de débit (4 Kio au
  défaut, inchangée).
- **Conception** : la forme, ses raisons, et ce qu'un serveur peut savoir
  de la mort d'un enfant de son client — aucun signal du noyau
  aujourd'hui (`PeerClosed` ne va qu'aux appelants) ; le lanceur renonce
  à la dérivée à la fin de l'enfant ; ce qu'il faudrait (une veille par
  étiquette signalée quand sa dernière poignée se ferme), non fait.
- **Scénarios** (98) : `log-rate` (`log:rate=8K` : rafale et
  regarnissage au débit accordé, avec et sans KVM ; rouge si `init`
  ignore le débit ; le défaut reste vérifié par `service-log`) ;
  `receive-tag` (étiqueter, copier, révoquer ses
  propres étiquettes ; révoquer hors de son espace et détruire refusés) ;
  `start-caps` : `receive` sans `+tag` ne peut rien étiqueter. Mutations
  vues rouges : `+tag` ignoré par `init`, filtre non confiné, révocation
  refusée à `RECEIVE`. Essais de l'hôte vus rouges avant le code :
  `a_receiver_revokes_only_its_own_tag_space`,
  `a_log_rate_is_granted_at_creation_within_the_kernel_ceiling`.

## 0.13.0 — 2026-12-16 · « Transmettre, nommer les chemins »

Trois demandes de Pyrite 0.5.0 : A21, A22 et A4. Rien n'est retiré : le
format du manifeste et celui du bloc de lancement s'enrichissent, et
leurs anciennes formes restent lues et écrites à l'identique.

- **Capacités transmissibles** (A22) : au manifeste, `log+give` et
  `endpoint:<service>+give` font donner la capacité avec `DUPLICATE` ;
  le service peut alors la redonner à ses enfants (`process_grant`).
  Jamais par défaut, et seulement ces deux genres : `+give` ailleurs est
  une erreur de valeur. Forme binaire : octet de drapeaux de la
  capacité (bit 0, `CAP_GIVE`), tout autre bit refusé.
  `Service::gives`, `Cap::transmissible`. Un journal transmis écrit sous
  le nom du service ; un `endpoint:` transmis garde son étiquette.
- **Espace de noms** (A4) : le bloc de lancement de version 2 porte un
  drapeau héritable (`NAMESPACE_INHERIT`) et jusqu'à 32 entrées (préfixe
  absolu normalisé, poignée), toutes validées à la lecture
  (`LaunchError::BadNamespace`). `Namespace`, `LaunchSpec::size_in`,
  `write_in`, `Launch::namespace`, `Launch::inherits` ;
  `basalte_sys::spawn::Loader::spawn_in` avec `Mounts` et `Mount`
  (`Command` ne change pas). Sans espace de noms, le bloc reste en
  version 1, identique à l'octet. Le sens des entrées est d'Ardoise
  (sous-arbre servi) et de Pyrite (résolution, règle d'héritage), écrit
  dans la conception ; le drapeau n'est qu'une convention, la capacité
  décide.
- **`basalte-bootimg` sous `std`** (A21) : fonctionnalité
  `rustc-dep-of-std` ; `cargo xtask std-dep` la construit (vue rouge
  avant l'ajout).
- **Scénarios** : `spawn` (déclaré `log+give`) donne son journal à un
  enfant qui y écrit une ligne, sous le nom du parent, et relit son
  espace de noms héritable ; `service-log` vérifie qu'un journal déclaré
  sans `+give` ne passe à aucun enfant (`AccessDenied`). Mutations vues
  rouges : `+give` ignoré par `init` (`spawn`), `DUPLICATE` toujours
  donné (`service-log`).
- Essais de l'hôte : `+give` permis pour `log` et `endpoint:` seulement,
  drapeau gardé par la forme binaire, drapeaux inconnus ou mal placés
  refusés ; espace de noms écrit et relu, préfixes refusés (relatif, `/`
  final, composant vide, `.`, `..`, octet nul, trop long), doublons,
  nombre, drapeau inconnu, toutes les troncatures.

## 0.12.0 — 2026-12-16 · « Lancer, nommer, apprendre sa faute »

Ce qu'il faut à Pyrite pour son jalon 4.4 (processus, tuyaux,
`std::os::silex`) : A18, A19, A20, le bloc de démarrage et le lancement
depuis un processus. L'ABI s'enrichit, rien n'est retiré
(`ABI_REVISION` reste 1).

- **Nombre de cœurs sans capacité** (A18) : `system_info`, page
  `SYSTEM_INFO_CPUS` = 1, rend en `rax` le nombre de cœurs qui servent
  des fils (celui de `system_stats` ; les autres cœurs démarrés n'en
  servent pas et ne comptent pas, scénarios `boot-smp4` et `boot-smp8`) ;
  `basalte_sys::cpu_count()`.
- **Identifiant d'un processus** : donné par le noyau à la création,
  croissant, jamais nul ni réutilisé ; `process_status(proc,
  PROCESS_STATUS_ID = 2)` le rend en `rsi`, `basalte_sys::process_id`. Un
  processus lit le sien par sa poignée sur lui-même : aucun lanceur ne
  peut le forger. Il est rangé dans les bits hauts du mot d'état
  (l'enregistrement du processus est plein).
- **Faute apprise par le processus** (A19) : appel 32
  `thread_set_fault_handler(entrée, pile)` (`basalte_sys::
  thread_set_fault_handler`). La prochaine faute du fil courant le fait
  reprendre une fois à `entrée` sur la pile de secours (alignée sur 16
  moins 8), avec l'adresse, l'instruction, le vecteur et le code d'erreur
  en `rdi`, `rsi`, `rdx`, `rcx` ; le relais est alors retiré, une faute
  dedans finit le processus. Adresses hors de l'espace utilisateur ou
  pile inférieure à 16 : `InvalidArgument` ; entrée 0 : relais retiré.
  Le parent voyait déjà la faute (`process_status` : cause `FAULT`,
  vecteur ; page 1 : adresse et instruction).
- **Bloc de lancement** (`basalte-manifest::launch`) : arguments,
  environnement, dossier courant et poignées nommées, deux pages au-dessus
  du bloc de départ, annoncés par une marque `BSLTLNCH` à l'octet 2048 de
  la page du bloc de départ (les lecteurs de la version 2 ne la voient
  pas). Bornes : 256 arguments et 64 Kio, 1 024 variables et 64 Kio,
  dossier de 4 Kio, 32 poignées nommées ; tout est validé à la lecture
  (UTF-8, clés sans `=` ni NUL, poignées et noms distincts, longueurs,
  octets de trop). Lecture : `basalte_sys::start::launch_block(mot)`
  (`Launch::EMPTY` sans marque).
- **Lancer depuis un processus** : `basalte_sys::spawn` (fonctionnalité
  `spawn`) est le chargeur d'`init` rendu commun (`Loader`, sur une
  fenêtre de travail à contrat) ; `Loader::spawn(&Command)` crée l'enfant
  sur le quota du lanceur, charge l'image, ne lui donne que les poignées
  nommées (aux droits choisis, inclus dans les siens), écrit blocs de
  départ et de lancement, crée le fil et démarre ; tout échec ferme
  l'enfant commencé. `init` s'en sert, sans changement de comportement.
  `basalte-elf` et `basalte-uspace` gagnent `rustc-dep-of-std`, et
  `cargo xtask std-dep` construit `basalte-sys` avec `spawn`.
- **Conception** : tuyaux faits par la `std` sur une mémoire partagée et
  deux notifications, sans objet de plus ; restitution progressive de la
  mémoire au quota (A20) décrite, gardée progressive (la rendre avant les
  trames ferait promettre plus que la limite).
- **Scénario `spawn`** (96 en tout) : `spawner`, qui ne tient que
  l'image de démarrage, lance `spawned` trois fois : l'enfant reçoit ses
  arguments, son environnement, son dossier et une poignée nommée qu'il
  signale, lit son identifiant et le nombre de cœurs, sort avec son
  identifiant que le parent compare ; un enfant déborde de sa pile et
  l'écrit lui-même depuis son relais ; un enfant meurt d'une faute à
  0x10 que le parent lit ; une poignée que le lanceur n'a pas et un quota
  au-delà du sien sont refusés ; le quota revient. Couper le relais du
  noyau ou la marque du bloc fait échouer le scénario. Scénario `boot` :
  page 2 de `process_status` et nombre de cœurs sans capacité vérifiés.
- Essais de l'hôte : identifiant jamais réutilisé, relais pris une fois
  et refusé hors de l'espace utilisateur, bloc de lancement (aller-retour,
  refus de l'écrivain, blocs hostiles et toutes leurs troncatures).

## 0.11.0 — 2026-12-16 · « Pour la std de Silex »

Deux exigences de Pyrite, la `std` de Silex : A3 (variables locales aux
fils) et A8 (crates de l'exécution sous `std`). L'ABI s'enrichit, rien
n'est retiré.

- **`PT_TLS` accepté** (A3) par `basalte-elf::pie` : un segment au plus,
  alignement puissance de deux d'au plus 4 Kio (0 vaut 1), `p_memsz ≥
  p_filesz`, au plus 1 Mio (`MAX_TLS_SIZE`), `.tdata` entière dans les
  octets du fichier d'un segment `PT_LOAD`, aucune relocation à cheval sur
  elle. Tout segment hostile rend `ElfError::ThreadLocal`, dont le sens
  s'élargit (« invalid thread-local storage segment ») : aucune variante
  ajoutée, les `match` des autres dépôts restent justes. Nouveaux :
  `Tls`, `Pie::tls`, `Pie::eh_frame`, `Pie::write_tls_block`,
  `MAX_TLS_SIZE`, `MAX_TLS_ALIGN`, `TCB_SIZE`.
- **Bloc du fil initial** : variante II d'x86-64. `.tdata` est copiée puis
  relogée (les `R_X86_64_RELATIVE` qui y tombent), `.tbss` est mise à zéro
  sous le pointeur de fil. Le pointeur est aligné sur l'alignement du
  segment (16 au moins), avec `tp − décalage ≡ p_vaddr` modulo cet
  alignement (règle de musl). Au pointeur, un bloc de contrôle de 32
  octets : `fs:0` le pointeur lui-même, `fs:8` l'adresse de
  `.eh_frame_hdr` (`PT_GNU_EH_FRAME`, désormais vérifié dans un segment
  chargé), `fs:16` sa taille, `fs:24` zéro.
- **`init` prépare ce bloc** pour chaque service à `PT_TLS` : une `Memory`
  au compte du service, projetée en lecture et écriture une page de garde
  après l'image, et `FS` posé au premier fil (`ThreadSpec.fs_base`). Un
  service sans `PT_TLS` est chargé comme avant, sans page de plus. Le
  noyau refuse toujours un `init` à `PT_TLS`, par une panique nommée.
- **Fonctionnalité `rustc-dep-of-std`** (A8) sur `basalte-abi`,
  `basalte-arch`, `basalte-heap`, `basalte-manifest` et `basalte-sys`,
  avec la dépendance facultative `core = { package =
  "rustc-std-workspace-core" }`. Sous elle, `basalte-sys` ne définit ni
  `_start` ni `#[panic_handler]`. C'est le correctif que Pyrite
  appliquait à sa copie de Basalte (`toolchain/amont/`), qu'il peut
  retirer. `Cargo.lock` nomme `rustc-std-workspace-core` 1.0.1, qui n'est
  jamais téléchargé ni compilé hors de la fonctionnalité : la construction
  de `std` le remplace par ses propres sources (`docs/dependencies.md`).
- **`cargo xtask std-dep`**, nouvelle étape `std-dep` de la porte et de
  l'intégration continue. Elle construit ces crates comme le fait `std` :
  espace jetable, `rustc-std-workspace-core` des sources du nightly de
  Miri, programme qui a son propre `_start` et son propre gestionnaire de
  panique. Une construction `-Zbuild-std=core` dans l'espace du dépôt
  échoue (E0464, deux `core`), d'où cet espace à part.
- **Preuves** :
  - essais de l'hôte de `basalte-elf` écrits d'abord, rouges (API
    absente), puis verts ; ils couvrent le bloc relogé, `.tbss`, le bloc
    de contrôle, `.eh_frame_hdr`, les alignements de 1 à 4096 et douze
    segments hostiles ; Miri vert ;
  - scénario `services` : `ping` a un vrai `PT_TLS` (`.tdata` avec une
    marque et un pointeur absolu relogé, `.tbss`), qu'il lit et écrit par
    `fs:[x@tpoff]` (le modèle de `#[thread_local]`, instable sur la chaîne
    stable). Rouge avec l'`init` de 0.10.2 (`init: check ping failed`),
    vert avec le chargeur ;
  - `std-dep` : un `_start` laissé sous la fonctionnalité fait échouer
    l'édition des liens (« duplicate symbol: _start »), un gestionnaire de
    panique laissé fait échouer la compilation (E0152) : les deux
    mutations sont tuées.
- README, conception (binaires, bibliothèque d'exécution), dépendances et
  manuel du développeur à jour.

## 0.10.2 — 2026-12-16 · « La fin d'un prêteur »

- **Défaut corrigé** (constat d'Ardoise 0.13.0, vu sous QEMU) : un
  processus qui finissait alors qu'un autre tenait encore une mémoire
  qu'il lui avait confiée (la « fenêtre » d'un client du relais de disque
  de Quartz) n'était jamais vu fini : `init` n'écrivait aucune ligne de
  sortie et ne le relançait pas. Cause : `Dying → Dead` exigeait un compte
  vide, or un objet reste débité à son créateur tant qu'un autre le tient
  (poignée ou projection). Même défaut pour une `Endpoint` tenue ailleurs
  ou un parent sorti avant son enfant vivant.
- **Désormais** un mourant passe `Dead`, et sa notification de fin est
  signalée, dès son démontage fini et les fins qu'il entraîne menées par
  le noyau seul (ses mémoires en libération, ses enfants tués morts :
  compteur `P_ENDING`, dernier mot libre de l'enregistrement). Ce qu'un
  autre tient encore lui reste débité : sa limite est réduite à ce reste,
  le surplus rendu à la réserve de son créateur avant la notification,
  chaque page rendue plus tard remonte de même (jusqu'au premier ancêtre
  vivant) ; son enregistrement est rendu compte vide et plus tenu. Sans
  rien de prêté, l'ordre d'avant est gardé : limite entière revenue, puis
  notification.
- **Sécurité gardée** : les pages prêtées ne sont ni rendues ni
  réutilisées tant qu'une projection les montre, et aucun tiers ne les
  reçoit : toute opération neuve sur une `Memory` dont le payeur (ou
  celui de la source d'une fenêtre) est mourant ou mort rend `PeerClosed`
  — projection, tampon de messages, dérivation, double, copie,
  `process_grant`, envoi dans un message, adresse physique. La décrire, la
  fermer et retirer ses projections restent permis. Aucun numéro d'ABI
  ajouté ni retiré : `PeerClosed` existait, ce cas est documenté.
- `process_status` d'un mort : la limite rendue est celle qu'il tient
  encore (0 une fois tout rendu).
- **Preuves.** Sonde `lend:` du scénario `boot` : un enfant confie quatre
  pages marquées à `init`, qui les projette, puis meurt par sortie, par
  panique, par panique après avoir épuisé son quota ; vue rouge pour
  chacune avant le correctif (fin jamais signalée en 2 s), verte après :
  fin signalée, projection intacte même après une mémoire neuve écrite,
  `PeerClosed` sur projection, double et dérivation, toutes les trames
  libres revenues. Six essais de l'hôte (`basalte-cap`, `tests/lend.rs`)
  vus rouges puis verts (tuée, sortie, panique, quota épuisé, faute ;
  fenêtre tirée de la mémoire prêtée ; envoi refusé ; limite entière avant
  la notification quand rien n'est prêté ; enfant tué fini avant son
  créateur) ; trois mutations tuées. Trois essais anciens réécrits à la
  nouvelle règle (objet tenu ailleurs, parent sorti avant son enfant,
  superviseur dont les descendants sont tenus).
- Pour Quartz et Ardoise : `ext4d` n'a plus besoin de reprendre sa
  fenêtre avant de finir pour être relancé ; le relais de disque peut
  traiter `PeerClosed` sur la fenêtre d'un client fini comme « client
  parti » et la fermer.

## 0.10.1 — 2026-12-15 · « Le README relu contre ce qui est livré »

- **Version documentaire, code inchangé.** Chaque affirmation du README
  a été confrontée au dépôt ; celles qui ne tenaient plus sont
  corrigées :
  - versions publiées : les tags `v*` (0.8.1), et non plus « 0.1.0 et
    0.6.6 » ;
  - journal préservé : le chargeur épinglé réserve bien la région (le
    noyau dit `dmesg: preserved…` sous QEMU) ; le README disait le
    contraire. Dit aussi : aucun scénario d'ici ne joue deux démarrages
    de suite ;
  - démarrage de diagnostic : le bit est levé par un noyau de test,
    l'entrée de diagnostic du chargeur n'est jouée par aucun scénario
    d'ici ;
  - autres cœurs : une panique les arrête depuis 0.7.5 ; la liste des
    limites disait encore que non ;
  - matériel réel : ce que l'assemblage rapporte (bureau et arrêt sur un
    portable avec le noyau 0.7.16) est distingué de ce que ce dépôt
    vérifie (rien hors QEMU) ; rien de postérieur à 0.7.16 n'y a tourné ;
  - banc `ipc-bench` : la plage vue (1,3 à 1,6 µs), au lieu d'un nombre
    daté ; le coût par poignée révoquée, non revérifié, est retiré ;
  - sortie d'exemple du scénario `boot` : reprise d'une exécution réelle
    de cette version (lignes `kernel:` et `smbios:`).
- Guide de l'utilisateur : les trois lignes `smbios:` du noyau sont
  expliquées.

## 0.10.0 — 2026-12-15 · « Le noyau dit sa variante »

- **Ligne de démarrage `kernel: …`** (demande B-8 de l'assemblage), juste
  après la bannière : `kernel: shipped (no development system calls)`
  pour un noyau sans `debug-syscalls`, `kernel: development (debug system
  calls present)` sinon. Elle vient de `dispatch::DEVELOPMENT`, la
  condition de compilation des bras de développement de la table des
  appels : elle ne peut pas dire autre chose que ce qui est compilé.
- **Scénarios** : `boot` exige `development` ; `dist-boot`, `dist-checks`
  et `service-log` exigent `shipped` et interdisent `development`. Dans
  `service-log`, le même démarrage montre aussi un service à qui
  `debug_write` est refusé. Mutation vue rouge : condition inversée.
- Pour l'assemblage : exiger `kernel: shipped` dans le scénario du bureau
  suffit à prouver que l'image ne porte pas le noyau de développement.
  La ligne arrive aussi dans le journal préservé et à l'écran.

## 0.9.1 — 2026-12-15 · « Deux services, aucun ordre promis »

- **Correctif de banc, noyau inchangé.** Le passage sans KVM de 0.9.0 a
  vu `smbios-refused` rouge une fois sur 95 scénarios : la ligne du
  service `smbios-probe` est sortie avant celle de `bystander`, et le
  scénario les exigeait dans l'ordre du manifeste. Les deux services sont
  indépendants ; rien dans le noyau ni dans `init` ne promet cet ordre.
- **`Expect::AnyOrder`** : un groupe d'attentes satisfaites sur des lignes
  distinctes, dans un ordre quelconque ; la suite ne reprend qu'après la
  dernière, un membre manquant est nommé seul. Une seule règle
  d'avancement (`Progress`) pour le verdict et pour le suivi en direct.
  Les quatre scénarios `smbios*` s'en servent pour les lignes des deux
  services.
- **Vu** : les quatre scénarios `smbios*` cinq fois de suite sans KVM
  (20 verts) et une fois sous KVM.

## 0.9.0 — 2026-12-15 · « Les tables SMBIOS, pour un seul service »

- **Ajout d'ABI : capacité `smbios`, indice 12 d'`init`
  (`INIT_SMBIOS_TABLES`).** Une copie scellée, en lecture seule, du point
  d'entrée SMBIOS et de sa table de structures (64 Kio au plus ; format :
  en-tête `SMB1` de 32 octets, point d'entrée sur 32, table à l'octet 64).
  `init` la donne avec `READ` et `MAP` seuls au service dont le manifeste
  déclare `smbios`. **Un seul service** par manifeste : un second est
  refusé à la construction (`SmbiosShared`), texte comme binaire ; jamais
  une application.
- **Le noyau lit le champ du contrat de 0.8.2** (`BOOT_INFO_SMBIOS`,
  version 11 conservée). Sans le drapeau il ne lit rien au-delà du
  `BootInfo` et dit `smbios: not given by the loader`. Avec : l'adresse
  transmise, puis la table, doivent tenir chacune dans une seule région
  que la carte mémoire donne au micrologiciel pour ses données, avant
  toute lecture ; ancre, longueur, sommes de contrôle, table non vide et
  bornée. Un échec : `smbios: refused (<raison>), nothing handed`, indice
  12 vide, le service reçoit sa capacité « déclarée, non remise ».
- **Numéros de série.** Ces tables en portent ; le noyau ne les analyse
  pas. La référence et le guide du développeur disent que le service ne
  doit exposer que le fabricant et la version du micrologiciel.
- **Scénarios** (noyau livré, sonde `smbios-probe` lancée deux fois) :
  `smbios-absent` — le bloc du chargeur épinglé, sans drapeau : démarrage
  comme avant, rien de remis ; `smbios` et `smbios-v3` — avec : la copie
  est remise, le service la relit et dit `SMBIOS 2.8, 9 structures` puis
  `firmware vendor "EDK II" version "unknown"` (sous QEMU), le service
  sans la capacité ne tient aucune mémoire ; `smbios-refused` — adresse
  dans la mémoire distribuable : refusée sans lecture. 95 scénarios.
- **Limite de la preuve** : le chargeur épinglé ne transmet pas encore le
  point d'entrée. Dans `smbios`, `smbios-v3` et `smbios-refused`, un noyau
  de test (`selftest-smbios*`) joue le chargeur — il cherche lui-même
  l'ancre dans les régions du micrologiciel, ou fabrique une mauvaise
  adresse. La lecture du champ écrit par un vrai chargeur n'est donc
  prouvée par aucun scénario ; une mutation montre seulement qu'un champ
  lu à tort est refusé par la carte. À rejouer quand Galet le remplira.
  Rien sur matériel réel.
- **Mutations vues rouges** : carte mémoire ignorée, `DUPLICATE` laissé
  à la copie, drapeau lu à l'envers. `cargo mutants` sur
  `basalte_acpi::smbios` (47 tués, 4 non viables) et sur les trois aides
  de `basalte-boot-info` (15 tués).
- **Banc** : champ `machine` des scénarios (options ajoutées à
  `-machine q35`), pour demander à QEMU un point d'entrée SMBIOS 3.

## 0.8.2 — 2026-12-15 · « Le point d'entrée SMBIOS au contrat de démarrage »

La forme seulement : le noyau ne lit pas encore ce champ (0.9.0).

- **Contrat de démarrage, version 11 conservée.** Drapeau
  `BOOT_INFO_SMBIOS` (bit 5 de `BootInfo::flags`) et suite
  `BootInfoSmbios { entry: u64 }` placée juste après le `BootInfo`
  (décalage `BOOT_INFO_SMBIOS_OFFSET`, la taille du `BootInfo`) :
  l'adresse physique du point d'entrée SMBIOS lue dans la table de
  configuration de l'UEFI (GUID SMBIOS 3 d'abord, sinon SMBIOS). Le
  `BootInfo` ne change ni de taille ni de champs. Sans le bit, rien n'est
  lu au-delà : un chargeur plus ancien démarre comme avant ; un noyau plus
  ancien ignore le bit. Type d'aide pour le chargeur :
  `BootInfoWithSmbios { info, smbios }`.
- `basalte_boot_info::in_firmware_data` : une plage tient-elle entière
  dans une seule région que le micrologiciel garde pour ses données.
- `basalte_acpi::smbios::locate` : point d'entrée `_SM3_` ou `_SM_`
  vérifié (ancre, longueur, sommes de contrôle), table bornée à 64 Kio
  avec la copie, rien de lu que la carte mémoire n'ait permis. Essais sur
  l'hôte seulement ; aucun scénario QEMU, rien n'appelle encore ce code.

## 0.8.1 — 2026-12-15 · « Deux sondes qui accusaient le noyau à tort »

Les deux échecs vus une fois sous surcharge en 0.7.17 (suite sans KVM,
12 à la fois sur 3 cœurs) sont des défauts de sonde. Noyau inchangé.

- **`irq-storm: (interrupt lost) FAILED`.** Le fil principal lisait
  `STORM_DONE`, puis exigeait un signal de plus dans les cinq secondes.
  Or le dernier déclenchement peut être servi et acquitté avant que le
  fil déclencheur n'ait écrit `STORM_DONE` : plus rien n'est dû ensuite.
  **Rejoué à coup sûr** sous KVM en faisant céder huit fois le fil
  déclencheur avant son dernier déclenchement : même ligne, cinq secondes
  plus tard. Aucune interruption n'était perdue. La sonde n'exige plus de
  signal tant que le fil déclenche (attentes de 10 ms, `(storm stalled)`
  après cinq secondes sans signal ni fin) ; le déclenchement d'après le
  repos reste dû. Même entrelacement forcé : vert. Contre-épreuve : un
  noyau dont l'acquittement ne livre plus l'interruption en attente est
  toujours rouge sur `(interrupt lost)`.
- **`orphan: FAILED (setup or kill)`.** La ligne dit désormais ses trois
  mots ; reprise sous la même surcharge (une fois en 6 passages, scénario
  `heap-guard`, un seul cœur) : `parent ready 0, child loaded 1, kill
  result plus one 1`. Tout avait réussi ; l'enfant avait tué son parent
  avant que celui-ci n'écrive « prêt », qu'il écrivait après le retour de
  `process_start`. **Rejoué à coup sûr** en retardant cette écriture :
  même ligne. Le parent écrit « prêt » avant de démarrer l'enfant ; même
  retard forcé : vert ; un démarrage qui échoue reste rouge
  (`orphan: FAILED (end)`).
- **Non prouvé** : que les deux échecs de 0.7.17 (`boot-smp8`,
  `irq-storm`) étaient bien ces entrelacements — ils portaient les mêmes
  lignes, et celui d'`orphan:` a été repris avec ses mots ; celui
  d'`irq-storm` n'a pas été revu naturellement.

## 0.8.0 — 2026-12-15 · « La mémoire de la machine, lue sans capacité »

- **Ajout d'ABI : `system_info(page)` (77).** Page 0
  (`SYSTEM_INFO_MEMORY`) : `rdi` = octets utilisables (ce que le noyau
  distribue, la ligne `memory: <n> MiB usable`), `rsi` = octets de mémoire
  vive de la carte du micrologiciel (utilisable, noyau, chargeur, journal
  préservé, réserves de l'ACPI). L'appel ne prend aucune poignée : tout
  processus le fait, sans capacité. Il ne rend que des faits figés au
  démarrage — rien qui varie dans le temps (pas de mémoire libre), aucune
  adresse. Page inconnue : `InvalidArgument`.
- **Limite dite** : le second nombre est inférieur à la mémoire
  installée — les zones gardées par le micrologiciel et la mémoire vive
  hors de la projection physique n'y sont pas.
- `basalte_boot_info::ram_bytes` (essais sur l'hôte),
  `basalte_sys::system_memory()` et `system_info`.
- **Preuve** : dans les quatre scénarios `power-*` (noyau livré), le
  service `bystander`, qui ne tient que son journal, écrit
  `bystander: memory <n> MiB usable of <m> MiB, read without a capability`
  (bornes : 128 à 256 Mio) après avoir vérifié `n <= m`, des multiples de
  page, deux lectures égales et trois pages inconnues refusées. Mutations
  vues rouges : nombres échangés, page 2 acceptée. Le banc ne compare pas
  ce nombre à la ligne `memory:` du noyau (249 Mio sous QEMU) : les deux
  viennent de la même variable.
- Rien sur matériel réel.

## 0.7.17 — 2026-12-14 · « Deux inexpliqués de la 0.7.16, expliqués »

- **`peer: FAILED` en émulation pure** (`screen-reserved`, une fois sur
  trois passages de la suite en 0.7.16). Reproduit sous plus de charge
  (suite sans KVM, 12 à la fois sur 3 cœurs) : 5 scénarios rouges en
  3 passages, tous sur cette ligne. La sonde, instrumentée, dit ce qu'est
  devenu le serveur : `state 259 code 2`, mort de lui-même. Il avait reçu
  l'autre appel en premier — celui qui ne portait pas la poignée de
  synchronisation — et son appel à `init` échouait. **Défaut d'ordre de
  la sonde**, pas l'échéance de 2 s ni le noyau : elle supposait le fil 0
  en file avant le fil 1, ce que rien ne garantit (un battement qui
  suspend le fil 0 avant son appel est l'explication probable ; non
  observé directement). Les deux appelants offrent désormais chacun une
  poignée, le serveur prend celle de l'appel qu'il tient. Même charge
  ensuite : aucun `peer: FAILED` en 3 passages. Chaque point d'échec de
  `peer:` a sa ligne.
- **`miri-acpi` lent** : chronométré par essai, 1 212 s tiennent à un
  seul, `tables_past_4_mib_in_all_are_skipped_for_the_copy_limit` (5 Mio
  lus et sommés octet par octet), les 61 autres à une cinquantaine de
  secondes. L'essai date du jalon 1.7 : `miri-acpi` a toujours duré de 730
  à 1 575 s. **Le « 41 s avant 0.7.14 » écrit en 0.7.16 était faux**, et
  il n'y avait pas d'« autre essai lent de 0.7.14 ». La crate interdit
  `unsafe` : l'essai est ignoré sous Miri, joué sur l'hôte. `miri-acpi`
  mesuré ensuite : 30 s.
- **Vu sous la même surcharge, non étudié** : au troisième passage avec
  la sonde corrigée, `boot-smp8` (`orphan: FAILED (setup or kill)`) et
  `irq-storm` (`irq-storm: (interrupt lost) FAILED`), une fois chacun.
  Jamais vus à 6 à la fois sur 6 cœurs (8 passages sans KVM) ni à
  l'intégration continue.

## 0.7.16 — 2026-12-14 · « Des battements perdus ne sont pas une minuterie lente »

- **Dette reproduite** : `panic: timer: 10 ticks at 1000 Hz took … us at
  best in 20 windows`, vue de temps en temps pendant la suite. La suite
  lancée à 32 scénarios à la fois sur 2 cœurs la produit à volonté : 36
  scénarios rouges sur 90, dont 29 arrêtés par une panique ; la ligne de
  celle-ci paraît 49 fois au journal (plus courte fenêtre de 17 562 à
  80 135 µs). Cause : une machine virtuelle privée du
  processeur perd des battements (ceux qui échoient en son absence n'en
  font qu'un) ; toutes les fenêtres s'allongent, et le contrôle concluait
  à une minuterie lente.
- **Correctif** (`basalte_apic::check_ticks`) : l'attente relève l'écart
  entre deux battements servis. Si aucune fenêtre n'est dans les bornes,
  que la plus courte est trop longue et que le plus petit écart vu tient
  en 1 500 µs (`MAX_TICK_GAP_US`), le verdict est `TickVerdict::Loaded` :
  le noyau écrit `timer: 10 ticks at 1000 Hz in <n> us at best in 20
  windows, ticks lost to a busy host (shortest gap <g> us)` et démarre.
  Une minuterie dont tous les écarts sont longs, ou trop rapide, reste une
  panique. Même charge après le correctif : aucune panique de la
  minuterie sur 91 démarrages.
- **Limite dite** : une minuterie réellement lente sur un hôte chargé peut
  montrer un écart court et passer pour chargée. Sans vol de processeur
  (machine réelle, hôte calme) le contrôle reste exact.
- **Scénario `tick-stolen`** : noyau de test qui se prive du processeur
  9 ms sur 12 pendant le contrôle, interruptions masquées ; il exige la
  ligne nouvelle et un démarrage complet. Mutation vue rouge : sans le
  verdict `Loaded`, panique (`took 26000 us at best in 20 windows`).
  91 scénarios, 61 variantes.
- **`service-log` rouge en émulation pure** (intégration continue de
  0.7.15, sans KVM : `log-probe: FAILED burst size`). Reproduit quatre
  fois sur quatre avec `BASALTE_NO_KVM=1`. Deux causes, aucune dans le
  noyau. (1) La sonde bornait la rafale à 26 lignes plus 4 sans compter ce
  que le journal regagne pendant qu'elle dure : en émulation elle dure
  435 à 569 ms et le noyau accepte 31 à 33 lignes, soit exactement 26
  plus les 5 à 7 regagnées au débit prévu — le compte du noyau est juste.
  La borne haute ajoute désormais ce regain, calculé sur la durée
  mesurée ; la sonde écrit sa mesure (`log-probe: burst of <n> lines in
  <d> ms, <r> refilled`). Mutation vue rouge : regain un million de fois
  trop rapide. (2) Une fois la sonde passée, la capture de l'écran tombait
  au milieu du défilement de la dernière ligne (le noyau écrit sur le port
  série avant de dessiner, et un écran plein défile à chaque ligne) : la
  capture d'un écran plein attend 2 s, le noyau étant au repos (20 fois ce
  qui suffit ici : vert dès 100 ms). Dix-sept passages verts sur dix-sept
  du scénario seul en émulation pure, et trois passages de la suite
  entière (91 scénarios, 6 à la fois) où il est vert. La même sonde échouait aussi sous KVM sur un hôte
  saturé (suite à 32 sur 2 cœurs).
- **Reste, non expliqué** : sur ces trois passages de la suite en
  émulation pure, `screen-reserved` a été rouge une fois (`peer: FAILED`,
  7,2 s au lieu de 5,3 s) ; vert six fois sur six lancé seul. Cause non
  établie — l'échéance de 2 s de la sonde `peer:` est soupçonnée, pas
  prouvée ; l'intégration continue ne l'a pas montré sur 0.7.15.
- **Manque de la porte** : les portes rapides de 0.7.13 à 0.7.15 n'ont
  jamais lancé `service-log` sans KVM ; l'intégration continue l'a vu
  avant moi.
- `timer::check` écrit lui-même sa ligne ; rien d'autre ne change dans le
  noyau livré quand l'hôte n'est pas chargé.
- **Porte complète** : l'essai des 1 200 décalages de `_S5` (0.7.14)
  faisait passer `miri-acpi` de 41 s à 1 575 s ; sous Miri, lui et son
  jumeau de la plus longue forme ne gardent que les décalages qui coupent
  le paquet à une frontière de morceau. Sur l'hôte, toujours les 1 200.
  Mesuré ensuite : 648 s, pas les 41 s d'avant — un autre essai lent de
  0.7.14 reste à trouver.
- **Mutations de clôture** (`cargo mutants` sur les fichiers de
  bibliothèque touchés depuis 0.7.13 : `basalte-abi`, `basalte-acpi`
  (`power.rs`), `basalte-apic`, `basalte-cap` (`log.rs`, `power.rs`),
  `basalte-manifest`) : essais ajoutés pour chaque mutant survivant qui
  changeait un comportement — recouvrement des morceaux de la DSDT sur la
  plus longue forme de `_S5`, écart moyen de battements vus ensemble,
  étalonnage entre milieux d'encadrement, trois plages de ports réservées,
  octets égarés d'un enregistrement de capacité, bornes des noms, des
  sources, des relances et des budgets, 63 services, dépendances
  remises dans l'ordre de lancement, poignée de 32 bits dans un registre,
  lecture d'une description de fil. Restent des mutants équivalents
  (`|` contre `^` sur des champs disjoints, tampon plus grand, égalité
  entre deux fenêtres). `sys_log_write` : l'instant du dernier
  regarnissage suit simplement l'horloge (condition sans effet retirée).

## 0.7.15 — 2026-12-13 · « Une ligne déjà levée, un écran qui se passe »

- **Scénario dû : ligne ISA déjà levée à la liaison.** Les scénarios
  `irq-line`, `irq-line-smp4` et `irq-line-level` reçoivent une troisième
  touche quand personne ne tient IRQ 1, puis la sonde réserve la ligne et
  se lie. Sur front : rien n'est signalé pendant 400 ms, relâchement
  compris (`irq-line: raised before bind, silent until drained`) ; la
  lecture de l'octet en attente fait venir l'interruption du suivant. Sur
  niveau : la liaison signale aussitôt (`… signalled at bind`). Une
  quatrième touche est ensuite reçue par interruption. Le noyau ne change
  pas : c'est la règle déjà écrite au manuel (un pilote vide son
  périphérique après s'être lié), désormais éprouvée, sous KVM et en
  émulation. Mutation vue rouge : sans la remise à neuf de la porte à la
  liaison.
- **Le tampon d'écran se passe par message** (demande QB-15) : la poignée
  de l'indice 4 d'`init` porte `TRANSFER` en plus de `READ`, `WRITE`, `MAP`
  et `DUPLICATE`, et le service qui déclare `framebuffer` la reçoit avec.
  Un pilote d'écran peut la donner à un compositeur ; qui tient le tampon
  décide de qui le reçoit. Essai de `basalte-cap` : un double part dans
  une réponse, le receveur le projette et l'écrit, l'émetteur ne le tient
  plus (vu rouge sans le droit). Sous QEMU : `framebuffer-rw` (scénario
  `boot`) et `caps-probe` (scénario `start-caps`) exigent le droit ;
  mutation vue rouge. Le voyage lui-même sous QEMU n'est éprouvé que pour
  la mémoire ordinaire (`transfer:`, `surface:`), pas pour le tampon
  d'écran.

## 0.7.14 — 2026-12-13 · « Éteindre et redémarrer, avec la capacité »

- **Appel `system_power` (76)** : un service qui tient la capacité d'arrêt
  éteint la machine (demande 0) ou la redémarre (demande 1). Dans tout
  noyau, livré compris.
- **Capacité d'arrêt** : objet `Power` (type 9), un seul, à l'indice 11
  d'`init` (`INIT_POWER`) avec `MANAGE` et `DUPLICATE`. Le manifeste la
  demande par `caps = [power]`, refusé à la bande `app` ; `init` la donne
  avec `MANAGE` seul : le service demande, il ne la redonne pas.
  L'autorisation est vérifiée avant la demande ; sans elle, rien n'est
  écrit nulle part.
- **Arrêt par l'état S5 de l'ACPI**, sans interpréteur AML : `basalte-acpi`
  lit dans la FADT les blocs de contrôle PM1a et PM1b, le port et la valeur
  d'activation de l'ACPI, et dans la DSDT les deux types de sommeil du
  paquet `\_S5` (`Name (_S5, Package () { a, b, … })`, cherché par
  morceaux de 512 octets, DSDT d'1 Mio au plus). Le noyau active le mode
  ACPI si `SCI_EN` est nul (1 s au plus), puis écrit type et `SLP_EN`, les
  autres bits gardés.
- **Repli documenté** : sans FADT assez longue, en ACPI réduit au matériel,
  avec un bloc de contrôle hors des ports, sans DSDT lisible ou sans paquet
  `_S5` de cette forme, le noyau n'écrit rien et rend `NotSupported` ;
  la raison est au journal dès le démarrage. Une écriture sans effet rend
  `TimedOut` après 2 s. Dans les deux cas le système continue.
- **Redémarrage par trois moyens**, chacun annoncé : registre de
  réinitialisation de la FADT, port `0xCF9`, puis triple faute. Le
  redémarrage de diagnostic emploie les mêmes écritures (`kernel/src/power.rs`),
  dans son ordre à lui (à chaud d'abord).
- **Les ports qui éteignent la machine ne se donnent plus** : blocs de
  contrôle PM1 et port SMI de la FADT s'ajoutent à ce que la racine des
  ports refuse de dériver.
- **Lignes** : `power: off by ACPI S5 (PM1a <port> type <n>), reboot by
  <moyens>` ou `power: no ACPI power off (<raison>), reboot by <moyens>` au
  démarrage, après `smp:` ; `power: off requested, entering ACPI S5`,
  `power: the machine did not power off`, `power: reboot requested`,
  `power: reset by …` à la demande.
- **Ce qu'`init` et les services voient changer** : une capacité de départ
  de plus (`init: kept 0 start capabilities, closed 10`), `Cap::Power`
  dans le bloc de départ (genre 14), `basalte_sys::system_power`,
  `POWER_OFF`, `POWER_REBOOT`, `INIT_POWER`.
- **Scénarios** (90, 60 variantes) : `power-off` (un service sans la
  capacité présente 64 poignées pour les deux demandes, toutes refusées ;
  le détenteur éteint, QEMU finit de lui-même), `power-off-stuck` (arrêt
  sans effet, `TimedOut`, le système continue), `power-reboot` (registre
  de l'ACPI), `power-reboot-fallback` (triple faute). Mutations vues
  rouges : autorisation retirée, écriture retirée, `SLP_EN` oublié, triple
  faute retirée.
- **Limites** : rien sur matériel réel. `\_PTS` n'est pas appelée, `_S5`
  dans une SSDT ou calculé par une méthode n'est pas lu, l'ACPI réduit au
  matériel (registres de sommeil) n'est pas pris en charge, aucun service
  du micrologiciel n'est appelé. Sous QEMU `q35` le registre de l'ACPI est
  le port `0xCF9` : son écriture à 0x02 puis 0x06 n'est éprouvée que par
  les scénarios `diag-*`. Le noyau ne prévient aucun service avant
  d'éteindre.
- **Méthode** : les tests de `basalte-acpi` et de `basalte-cap` de cette
  version ont été écrits avec le code et vus verts d'emblée ; leur valeur
  tient aux quatre mutations ci-dessus.

## 0.7.13 — 2026-12-13 · « Le journal des services dans un noyau livré »

- **Besoin** (demande B-3 de l'assemblage) : `debug_write` n'existe que dans un noyau `debug-syscalls`. Dans un noyau livré, `init` et les services étaient muets, et la clé d'essai embarquait donc un noyau de développement.
- **Objet `Log`** (type 8, `basalte_cap::log`) : le journal d'un service. Sa racine est à l'indice 10 d'`init` (`INIT_LOG_ROOT`, `MANAGE` seul, elle ne s'écrit pas). Appels `log_create(racine, nom)` (74) et `log_write(journal, texte)` (75), **présents dans tout noyau**. Le noyau écrit `nom: texte` : le nom est fixé à la création (15 octets au plus, minuscules, chiffres, tirets), la ligne fait 120 octets au plus, une fin de ligne finale est retirée et tout autre octet hors de l'ASCII imprimable devient `?` — un service ne peut pas imiter la ligne d'un autre ni celle du noyau.
- **Débit borné**, par journal et non par poignée : rafale de 4 096 octets, 2 048 octets par seconde, 32 octets de coût fixe par ligne. Au-delà `log_write` rend `Busy`, la ligne est perdue, et la prochaine acceptée est précédée de `nom: <n> lines dropped`.
- **Manifeste** : `caps = [log]` (`Cap::Log`, genre 13), permise à la bande `app` : `init` crée le journal au nom du service et le donne avec `WRITE` seul. `basalte_sys::{log_create, log_write}`, poignée par `block.handle(Cap::Log)`.
- **`init` parle dans un noyau livré** : quand `debug_write` est refusé, ses lignes passent par un journal `init` tiré de la racine à sa première ligne. Les scénarios `dist-boot` et `dist-checks` exigent maintenant `init: started` (ils interdisaient toute ligne `init:`).
- **L'écran reste au noyau jusqu'à ce qu'un service le prenne.** Le noyau cessait de dessiner à l'entrée d'`init` ; il dessine désormais jusqu'à la première projection du tampon d'écran (`memory_map` d'une mémoire de périphérique qui le recouvre, `Kernel::device_span`), et écrit alors `screen: handed to a service after <n> us of drawing` (**la ligne `screen: handed to init` disparaît**, comme `kernel lines until init starts`, devenue `until a service maps it`). Les lignes d'`init` et des services se lisent donc à l'écran avant le bureau. Coût : chaque ligne d'un service est dessinée dans son appel tant que l'écran n'est pas pris (33 à 38 ms de dessin en tout pour la suite des sondes sous QEMU, au lieu de 2).
- **`init: kept <n> start capabilities, closed <m>`** compte une capacité de départ de plus (la racine des journaux) : `closed 9` au lieu de `closed 8` pour les sondes.
- **Banc de test** : scénario `service-log` (noyau de `dist`, sonde `log-probe` de `user/drivers`, capture d'écran comparée ligne à ligne, `ScreenKind::Lines`), 86 scénarios. Quatre mutations vues rouges : débit ignoré, journal créé sous un autre nom, octets non remplacés, écran rendu dès l'entrée d'`init`. Essais de l'hôte : `basalte-cap` (journal : 4 ; plage d'une mémoire de périphérique : 1), `basalte-manifest` (1), `xtask` (1).
- **Scénarios modifiés** : `screen-panic-late` panique à la première ligne écrite une fois l'écran pris (et non plus à la première ligne d'`init`). `screen-high` s'arrête à `init: started` : à l'adresse sans mémoire que QEMU lui donne, chaque point dessiné sort de la machine virtuelle, les sondes chronométrées échouent avant la sonde de l'écran cédé, qui n'est donc **plus atteinte dans ce scénario** (couverture perdue : la relecture d'un point par un processus à cette adresse).
- **Honnêteté de la méthode** : le scénario `service-log` et l'essai de `device_span` ont été verts à leur première exécution (code écrit avant de les lancer) ; leur valeur est prouvée par les mutations ci-dessus, pas par un rouge initial. `ABI_REVISION` reste 1 (ajouts seulement), mais `init` et les services doivent venir de la même révision (une capacité de départ de plus).
- **Non vérifié** : rien sur matériel réel.

## 0.7.12 — 2026-12-13 · « Un écran pour le bureau quand le micrologiciel réserve son tampon »

- **Défaut vu sur matériel réel** : avec Galet 0.4.4 le noyau 0.7.11 démarre en entier sur un portable (x2APIC, 16 processeurs, clavier PS/2), mais `init` ne reçoit pas d'écran : `framebuffer: none (not derivable, AccessDenied)`, et le bureau de l'assemblage s'arrête (`bureau: FAILED no screen`). Le micrologiciel y range le tampon du GOP dans une plage `EfiReservedMemoryType` (mémoire prise à la mémoire vive pour le processeur graphique intégré), que la racine des périphériques exclut ; sous QEMU le tampon est dans un trou de la carte, dérivable. Cause reproduite sous QEMU par une carte construite pour l'essai (même ligne, au caractère près) ; le genre de la plage sur la machine elle-même n'a pas été lu.
- **Règle** (`basalte_boot_info::screen_span`, fonction pure) : la plage du tampon annoncé par le chargeur, pas × hauteur × 4 octets arrondie à la page, est dérivable si aucune de ses pages n'est dans une région d'un genre autre que `Reserved` (MMIO) ou `FirmwareReserved` — donc jamais de mémoire utilisable, du noyau, du chargeur, de l'ACPI, des services d'exécution ni du journal préservé. Tout ou rien, cette plage seule : le noyau la retire des exclusions comme il le fait de l'ECAM, et les autres morceaux réservés restent refusés. Les pages de l'APIC local, des IOAPIC et des tables ACPI restent exclues même dedans.
- **Coût** : le noyau croit le micrologiciel sur l'adresse et la taille de l'affichage ; un tampon annoncé sur de la mémoire réservée que le micrologiciel utilise lui-même deviendrait inscriptible par le détenteur de l'écran. Le noyau y écrivait déjà ses lignes. Dit dans le manuel (administrateur, « Tampon d'écran en mémoire réservée »).
- **Débordement corrigé** : la taille du tampon était calculée par `u32 × u32 × 4` sur 64 bits, tenu à tort pour sans débordement (un pas et une hauteur de 2^31 le font déborder) ; la plage vient désormais de `screen_span`, à arithmétique contrôlée (`framebuffer: none (range out of bounds)`).
- **Refus plus lisible** : `framebuffer: none (not derivable, inside a <genre> region)` nomme le genre de la région de la carte que le tampon touche ; `devices: screen <début>-<fin> derivable inside reserved firmware memory` quand l'exception sert.
- **ECAM** : `devices: no ECAM derivable` ne dit que « aucune ECAM tirée de la mémoire réservée » ; une ECAM déclarée en MMIO ou hors carte est dérivable sans exception. L'autotest écrit maintenant, pour chaque fenêtre de la MCFG, `devices: MCFG ECAM <début>-<fin> derivable` ou `refused`, ou `devices: MCFG names no ECAM`, sans rien exiger : la prochaine photo dira ce qu'il en est sur la machine.
- **Banc de test** : scénario `screen-reserved` (Galet 0.4.6, fonctionnalité `selftest-reserved-framebuffer` : tampon, seize pages avant et seize après en `FirmwareReserved`), vu rouge avant le code ; l'autotest essaie la page d'avant et la page d'après le tampon ; 85 scénarios. Essais de l'hôte pour chaque bord (hors carte, dans la mémoire réservée, à cheval sur réservé et trou, chevauchement d'une page avec chaque genre exclu, voisine non touchée, arrondi de la dernière page, taille nulle, adresse non alignée, débordements). Quinze mutations manuelles vues rouges (onze de la règle, quatre du noyau).
- **`galet.rev`** passe de Galet 0.4.2 à 0.4.6 (`4c136af`) : les scénarios éprouvent le chargeur sans type de mémoire propre (0.4.3) et ses messages de chaînage (0.4.4).
- **Non vérifié** : rien sur matériel réel ; la table MCFG de la machine n'a pas été lue.

## 0.7.11 — 2026-12-13 · « Des jalons à l'écran dès la première instruction »

- **Contexte : un gel non expliqué.** Sur un portable réel (trois essais, noyaux 0.6.22, 0.6.29 puis 0.7.9), l'écran reste indéfiniment sur la dernière ligne du chargeur, sans une ligne du noyau ni redémarrage. Deuxième enquête, **sans cause trouvée** : la piste d'un tampon d'image au-dessus de 4 Gio (celui de la machine est à `0x40_0000_0000`) est **réfutée sous QEMU** — avec un tampon annoncé à cette adresse, le noyau projette sa fenêtre sur la bonne adresse physique (`gva2gpa`), ne faute pas et démarre, sous KVM comme en émulation. Cette version ne corrige donc aucune cause : elle fait dire au noyau, à l'écran, qu'il a été atteint.
- **Jalons du noyau** (`kernel/src/marks.rs`, `basalte_boot_info::handoff`) : le chargeur (Galet 0.4.2) projette désormais le tampon d'image dans les tables du noyau (bit 4 de `BootInfo::flags`, `BOOT_INFO_SCREEN_MAPPED`, fenêtre à `SCREEN_WINDOW_BASE` = `0xFFFF_FFFE_8000_0000`) et laisse cinq pavés de couleur en bas à droite de l'écran. Le noyau peint les siens à la suite, par cette fenêtre, sans rien projeter : **cyan** à l'entrée de `_start`, avant `trap::load` ; **vert** une fois GDT, TSS et IDT chargés ; **bleu** après l'ouverture de l'écran par la console, en démarrage de diagnostic seulement. Le dernier pavé visible situe un gel.
- **`start: handoff marks: <n> of 7 visible`** : après la bannière, le noyau relit à l'écran le point central des sept premiers pavés et le dit au journal.
- **Contrat de démarrage** : ajout compatible, version 11 inchangée. Un noyau plus ancien ignore le bit ; sans le bit, ce noyau ne peint ni ne relit rien. La console garde sa propre fenêtre (`window::map_large`).
- **Chargeur épinglé : Galet 0.4.2** (`galet.rev`), au lieu d'une révision d'avant son menu graphique. Les scénarios éprouvent enfin le chargeur réellement livré (sortie des services de démarrage par Galet, région du journal préservé, diagnostic). Un seul ajustement, côté Galet : la carte tronquée de `selftest-truncate` porte 8 régions au lieu de 4.
- **Banc de test** : scénario `handoff-marks` (vu rouge avant le code, `7 of 7 visible` après) ; scénario `screen-high` (tampon annoncé à 256 Gio : écran projeté à `0x4000000000`, pas de faute, `init` atteint). 84 scénarios, tous verts ; 57 variantes.
- **Non prouvé** : rien de ceci n'a été vu sur matériel réel ; la cause du gel reste inconnue. Constat de l'enquête : avec une image de démarrage dont `init` ne se met jamais au repos (un bureau), un démarrage de diagnostic réussi ne redémarre pas la machine — un écran figé sans redémarrage ne prouve donc pas que le noyau est arrêté.

## 0.7.10 — 2026-12-13 · « Le bloc de départ liste les capacités »

Demande B-4 de l'assemblage du premier bureau : les poignées d'un service
suivaient l'ordre de `caps` (2, 3, …, `receive` d'abord) sans que rien
vérifie l'accord entre le manifeste et le programme.

- **Bloc de départ, version 2** (`basalte_manifest::start`, 168 octets) :
  après la géométrie du tampon d'écran, la liste des capacités données —
  genre et argument comme dans le manifeste, poignée chez le service, ou
  aucune quand la machine n'a pas la ressource (`Grant`).
  `StartBlock::handle(cap)`, `find`, `grants()` ; une liste fausse est
  refusée à la lecture (`StartError::BadCapabilities` : nombre, genre,
  poignée sous 2 ou en double, bourrage). **Rupture de format** : un
  service construit contre la version 1 refuse ce bloc (`BadVersion`) ;
  `init` et les services se prennent à la même révision. Les indices des
  poignées, eux, ne changent pas.
- **`init`** écrit le bloc après avoir donné les capacités, avec ce qu'il
  a réellement donné.
- **`basalte_sys::start`** (fonctionnalité `start`) : `start_block(mot)`
  relit et valide le bloc ; `Cap`, `Grant`, `StartBlock`, `StartWord`
  réexportés, une seule dépendance pour un service.
- **Scénario `start-caps`** (82 scénarios) : un service dont le manifeste
  écrit `receive` en dernier lit ses six poignées dans le bloc, vérifie le
  type de chaque objet, lit un port par la poignée listée pour lui, et
  constate qu'aucune poignée n'existe hors de la liste. Mutations d'`init`
  vues rouges : poignée décalée, présence inversée, liste écourtée.
- Trois tests de plus pour `basalte-manifest` ; manuel (« Écrire un
  service », crates, scénarios), README.

## 0.7.9 — 2026-12-13 · « Un tas pour les processus »

Demande B-2 de l'assemblage du premier bureau : `basalte-sys` ne donnait
aucun tas, et `basalte-heap` s'arrêtait à 16 Mio.

- **`basalte_sys::heap::ProcessHeap`** (fonctionnalité `alloc`) : un
  `GlobalAlloc` prêt, dont le programme déclare la borne —
  `static HEAP: ProcessHeap<{ heap_words(64 << 20) }> = ProcessHeap::new();`
  sous `#[global_allocator]`. Borne en tranches de 2 Mio, 4 Gio au plus,
  vérifiée à la compilation. Région à `HEAP_BASE` (512 Gio). Rien n'est
  pris avant la première allocation ; chaque tranche est une `Memory`
  créée par `memory_create`, donc débitée au compte du processus, puis
  projetée, sa poignée refermée. Un refus (borne ou compte) rend nul et
  laisse le tas utilisable ; les tranches ne sont jamais rendues, un bloc
  libéré ressert. Verrou entre fils (le fil qui attend cède le cœur).
  `reserved_bytes()`, `used_bytes()`. Tout l'`unsafe` du tas est dans
  `user/sys/src/heap.rs` : lecture et écriture d'un lien, accès à l'état
  sous le verrou, engagement de `GlobalAlloc`, chacun justifié.
- **`basalte-heap`** : `SizedHeap<WORDS>`, le même tas dimensionné par sa
  table (64 pages par mot ; `Heap`, celui du noyau, en est l'alias à
  16 Mio, inchangé), et `Chunked`, mémoire servie par tranches sur le
  trait `ChunkMemory`. Cinq tests de plus sur l'hôte et sous Miri (bloc de
  20 Mio, tranches dans l'ordre, refus sans dégât, adresse sous la
  région).
- **Scénario `heap-probe`** (81 scénarios) : un service au tas déclaré à
  64 Mio et au compte de 32 Mio — premier bloc dans la région et 2 Mio
  pris, 17 Mio d'un seul tenant écrits page par page, refus par la borne
  sans rien prendre, refus par le compte puis service continu, bloc rendu
  réemployé, deux fils sur le même tas. Mutations vues rouges : refus du
  compte ignoré (`heap: FAILED beyond the quota granted`), verrou retiré
  (`heap: FAILED corrupted block`, six fois sur six).
- Manuel : « Écrire un service », crates `basalte-heap` et `basalte-sys`,
  tableau des scénarios ; README.

## 0.7.8 — 2026-12-13 · « Assembler une image de démarrage hors du dépôt »

Demande B-1 de l'assemblage du premier bureau, qui rejoint QB-14 de Quartz :
la composition d'une image était enfermée dans le binaire `xtask`.

- **Bibliothèque `basalte-image`** (`lib/image/`, hôte, sans `unsafe`,
  aucune dépendance tierce) : `boot_image(programmes, texte du manifeste)`
  vérifie chaque programme comme le noyau le fera, compile le manifeste
  contre eux, le relit comme `init` le relira et le range en dernière
  entrée (`MANIFEST_ENTRY`) ; `compile_manifest`, `program_pages`, `pack`
  (entrées rangées telles quelles, image relue) ; erreurs nommées
  `ImageError` et `ManifestError`. Drapeaux de construction exportés :
  `TARGET`, `USER_RUSTFLAGS`, `KERNEL_RUSTFLAGS`, et `encoded_rustflags`
  qui les place après les drapeaux hérités, au format de
  `CARGO_ENCODED_RUSTFLAGS`. Partition : `esp_files(chargeur, noyau,
  image)`. Onze tests, sur un exécutable minimal fabriqué à la main.
- **`xtask` s'en sert, sans double** : `build.rs` et `manifest.rs` perdent
  leur copie de la composition, des drapeaux et des chemins de l'ESP. Un
  programme qui n'est pas un exécutable accepté est maintenant refusé par
  son nom (`<nom> refusé : …`) avant la compilation du manifeste, et une
  image dont la première entrée n'est pas `init` est refusée à l'écriture.
- **Commandes** `cargo xtask image --manifest <fichier.silex> --program
  <nom>=<elf>… --out <boot.img>` (compile `init` et le range en tête, sauf
  `--program init=…`) et `cargo xtask esp --loader <efi> --image <boot.img>
  --out <dossier> [--debug-syscalls]` (compile le noyau, pose les trois
  fichiers, ne vide pas le dossier). Arguments lus strictement, erreurs
  nommées suivies de l'usage.
- **`CARGO_TARGET_DIR` respecté** par toutes les commandes : dossier cible
  de chaque compilation, clone de Galet, partitions et captures des
  scénarios. Rien n'est alors écrit dans le dépôt (vérifié : aucun fichier
  du clone modifié par `image` puis `esp`). Sans la variable, `target/`
  comme avant.
- **Scénario `image-outside`** (80 scénarios) : un programme
  (`xtask/fixtures/outside/`) copié hors de l'espace de travail, compilé
  par son propre cargo avec `USER_RUSTFLAGS`, rangé avec `init` par la
  commande `image`, démarre et dit sa ligne.
- Intégration continue : étape `miri-image`. Manuel : référence des deux
  commandes, guide du développeur (« Consommer l'interface depuis un autre
  dépôt », crate, `compose.rs`, scénario), README.
- **Scénario `panic-smp4-other` rendu déterministe** : le cœur 2
  paniquait dès que le cœur 0 le libérait, pendant que celui-ci écrivait
  `smp: 4 cpus online` ; selon l'avance d'un cœur sur l'autre, la NMI
  d'arrêt coupait la ligne (`s` puis `panic:`), et le scénario, vert en
  0.7.5 à 0.7.7, est devenu rouge sept fois sur sept sur cet arbre. Le
  cœur 2 attend maintenant que la ligne soit écrite (drapeau posé
  seulement avec `selftest-panic-other` ; noyau livré inchangé).

## 0.7.7 — 2026-12-13 · « Une surface partagée entre deux processus, prouvée »

- **Ligne `surface:` des sondes** : `ping` crée une page, la projette en
  écriture, en envoie un double `READ | MAP` à `pong` dans un message et
  garde sa poignée ; `pong` vérifie les droits reçus, se voit refuser la
  projection en écriture, projette en lecture seule et lit ce que `ping` a
  écrit avant l'appel, puis ce qu'il a écrit après, sans nouvel échange.
  C'est le chemin des surfaces de fenêtres entre une application et le
  compositeur ; le noyau n'a pas changé.
- Vue rouge avant d'être écrite (ligne attendue absente), puis une
  mutation tuée : le double envoyé avec `WRITE` donne `surface: FAILED
  (received handle)`.
- Manuel : paragraphe « Mémoire partagée entre deux processus » du guide du
  développeur, ligne ajoutée à la référence.

## 0.7.6 — 2026-12-13 · « Un pilote virtio de bout en bout en espace utilisateur »

- **Scénario `virtio-probe`** : la machine reçoit un `virtio-rng-pci`
  moderne et un service lancé par `init` avec `caps = [acpi, device-root,
  dma, irq-root]` le pilote sans rien d'autre. Il lit la MCFG dans la copie
  des tables ACPI, dérive de la racine des périphériques les pages de la
  fenêtre ECAM, trouve la fonction (`virtio: rng found at 00:03.0`), lit ses
  capacités PCI, projette les registres de ses BAR, range une file de 8
  descripteurs dans une page de l'arène DMA dont `memory_physical` donne
  l'adresse, écrit dans la table MSI-X le message d'un vecteur lié à une
  notification, puis reçoit 64 octets d'aléa sur cette interruption. Le
  noyau n'a pas changé : c'est la preuve que les exigences QB-3, QB-4, QB-5
  et QB-9 de Quartz tiennent ensemble sur un périphérique réel, sous KVM
  comme sous TCG.
- **Deux mutations de la sonde tuées** : MSI-X jamais activé (`virtio:
  FAILED (no interrupt)`) ; adresse virtuelle donnée au périphérique à la
  place de l'adresse physique (`virtio: FAILED (used index)`).
- **`xtask`** : un scénario peut ajouter des périphériques à la machine
  (`devices`, un `-device` chacun) ; image `VirtioProbe`, deuxième binaire
  `virtio-rng` du paquet `basalte-drivers`, manifeste
  `user/init/manifests/virtio-probe.silex`. 79 scénarios.
- README, manuel (administrateur : le manifeste ; développeur : le
  scénario) et plan du jalon 1.9 à jour.

## 0.7.5 — 2026-12-13 · « Une panique arrête les autres cœurs, jalon 1.8 (tâche 3) »

- Le cœur qui panique arrête les autres avant d'écrire : il envoie une
  NMI à chaque cœur entré dans le noyau, attend leur arrêt (attente
  bornée), puis écrit sa panique et `smp: <n> of <m> other cpus
  stopped`. Jusque-là les autres cœurs continuaient de tourner, et de
  servir leur minuterie, pendant et après l'écriture.
- Le gestionnaire de NMI, sur sa pile de secours et sans `GS`, compte
  son arrêt et reste dans `cli; hlt` sans rien écrire. Sans panique en
  cours, une NMI est décrite comme avant.
- Deux paniques en même temps : la première inscrite est seule décrite,
  l'autre cœur s'arrête. Une panique imbriquée sur le même cœur
  n'envoie rien de plus.
- Écart au plan : la NMI part cœur par cœur (`basalte_smp::Ipi::Nmi`),
  aux seuls cœurs annoncés, et non par le raccourci « tous sauf soi ».
  Un cœur encore dans son code d'entrée la prendrait sans IDT et
  réinitialiserait la machine, panique perdue.
- Deux scénarios, 78 en tout : `panic-smp4` (le cœur 0 panique, trois
  cœurs arrêtés) et `panic-smp4-other` (le cœur 2 panique pendant que
  le cœur 0 démarre les services ; le cœur 0 s'arrête aussi). Chacun
  exige une seule ligne `panic: `.
- Mutation tuée : sans l'arrêt dans le gestionnaire de NMI,
  `panic-smp4` lit `smp: 0 of 3 other cpus stopped`.
- Sur un seul cœur rien ne change : aucune ligne `smp:` après la
  panique.
- Plan du jalon 1.9 : ce qui reste des exigences de Quartz (QB-6, QB-8,
  QB-11) et le coût de l'IOMMU (QB-7), placé en jalon 1.10 après la
  clôture de 1.8.

## 0.7.4 — 2026-12-13 · « Relecture de 0.7.0 à 0.7.3 : fronts perdus, étranglement sur plusieurs cœurs »

Relecture critique des versions 0.7.0 à 0.7.3, écrites par une autre
session. Deux défauts, chacun vu rouge puis vert.

- **Une ligne ISA sur front n'est plus masquée entre la livraison et
  l'acquittement.** L'IOAPIC ignore un front reçu sous le masque, et le
  contrôleur i8042 tient sa ligne levée tant que son octet n'est pas
  lu : un octet arrivé avant `interrupt_ack` ne produisait aucune
  interruption, ni alors ni ensuite, et le clavier comme la souris se
  figeaient. Le front est désormais retenu par la porte du vecteur,
  comme pour un MSI, et `interrupt_ack` le signale une fois : aucune
  perte, au plus un signal entre deux acquittements. Seules les lignes
  de niveau restent masquées de la livraison à l'acquittement.
- **Sur plusieurs cœurs, le battement d'un autre cœur ne lève plus
  l'étranglement du cœur 0.** Il vidait l'ensemble des vecteurs
  étranglés sans baisser la priorité de tâche du cœur 0, que plus rien
  ne baissait ensuite : la classe du vecteur ne passait plus, et un
  pilote ne recevait plus rien après une seule interruption retenue.
- Une interruption de périphérique reçue par un autre cœur que le
  cœur 0 (seul un message MSI écrit par un pilote fautif en produit
  avant les interruptions dirigées) est comptée et close sans toucher
  aux portes, à l'étranglement ni aux registres des IOAPIC, qui sont
  l'état du cœur 0.
- Contrôle de démarrage `smp::check` : le cœur 0 fait servir un
  battement puis un vecteur de périphérique au premier autre cœur et
  vérifie que son étranglement n'a pas bougé. Paniques `smp: another
  core's tick lifted the throttle of cpu 0`, `smp: a device interrupt
  on another core touched cpu 0`, `smp: cpu <id> did not serve …`.
- Trois scénarios, 76 en tout. `irq-line` exige `irq-line: held until
  ack, signalled once, ready again`. `irq-line-level` (noyau
  `selftest-isa-level`, lignes ISA programmées sur niveau) exige
  `irq-line: masked until ack, ready again`. `irq-line-smp4` rejoue
  `irq-line` sur 4 processeurs. `boot-smp4-kpti` démarre 4 processeurs
  avec l'isolation des tables forcée, jamais essayée ensemble.
- Mutations tuées : ligne de niveau jamais masquée (`irq-line-level`
  échoue sur son compte d'interruptions) ; interruption de périphérique
  traitée sur un autre cœur comme sur le cœur 0 (`boot-smp4` panique).
- Relu sans défaut trouvé : objets `IoPorts`, réservation des lignes,
  mort des descendants d'un superviseur, code d'entrée des autres
  cœurs, verrou à tickets, lecture de la MADT, `init`, correctif de
  `screen-fault`. La fenêtre ECAM de la MCFG est dérivable depuis la
  racine des périphériques depuis le jalon 1.4 et n'a pas changé.
- Remarques laissées : les ports 0x70, 0x71 et 0x92 ne sont pas dans la
  liste réservée (seul `init` dérive une plage, d'après le manifeste) ;
  les registres des IOAPIC s'écrivent sans verrou, ce qui tient tant
  que seul le cœur 0 reçoit des périphériques (à verrouiller avec les
  interruptions dirigées).

## 0.7.3 — 2026-12-13 · screen-fault faute sur tout processeur

- Le scénario `screen-fault` échouait en intégration continue, où il
  tournait pour la première fois (0.6.29 à 0.7.2 poussées ensemble) :
  le noyau de test plaçait le tampon d'écran à 2^51 et comptait sur un
  bit réservé. Sur un processeur à 52 bits d'adresse physique (AMD EPYC
  de la CI) ce bit est valide, aucune faute ne venait et le noyau
  poursuivait son démarrage jusqu'au délai. Il passait en local, sur 46
  bits.
- Le noyau de test projette désormais la fenêtre de l'écran en lecture
  seule : la première écriture d'un point est une faute de protection,
  quelle que soit la largeur d'adresse. Le tampon garde son adresse
  réelle ; `is_addressable` n'a plus d'exception de test.
- Le noyau ordinaire ne change pas. Vérifié avec et sans KVM en local ;
  la preuve sur 52 bits est le passage en CI.

## 0.7.2 — 2026-12-13 · Les autres cœurs démarrent, jalon 1.8 (tâches 1 et 2)

- Le noyau démarre tous les processeurs annoncés par la MADT (64 au
  plus) : INIT à chacun, une seule attente de 10 ms, deux SIPI espacés
  de 200 µs, puis 100 ms au plus pour leur annonce. Le code d'entrée
  tient dans une page de mémoire basse, en lecture seule une fois
  écrite ; quatre autres pages portent l'identité temporaire. Les cinq
  sont remises à zéro quand tous les cœurs se sont annoncés.
- Chaque cœur charge sa GDT et son TSS, prend sa page d'entrée, sa pile
  et ses piles de secours, règle ses MSR, son APIC local et sa
  minuterie, puis se met au repos. **Aucun fil n'y tourne encore** :
  l'ordonnancement sur plusieurs cœurs est la tâche 4 du jalon.
- Le noyau contrôle l'écart du TSC de chaque cœur en cinq allers-retours
  (`panic: smp: tsc skew <n> us on cpu <i>` au-delà de 100 µs) et écrit
  `smp: <n> cpus online, tsc skew < <k> us`, ou `smp: 1 cpu online`.
  Un cœur qui ne s'annonce pas est nommé (`smp: cpu <id> did not
  start`) et laissé de côté. Sans page basse libre : `smp: no low
  memory for the trampoline, staying on 1 cpu`.
- Un cœur dont le verdict sur l'exécution spéculative diffère de celui
  du cœur 0 arrête le démarrage (`panic: smp: cpu <i> differs in
  speculation features`). Les frères SMT ne sont pas démarrés sur un
  processeur concerné par MDS ou L1TF, ni sans `STIBP` hors IBRS
  amélioré : `(smt off: <mds|l1tf|stibp>)`. Quand des frères sont en
  service, `STIBP` est levé ; la ligne `spec:` finit par `, stibp
  <on|off|eibrs>`.
- `KERNEL` devient un verrou à tickets, servi dans l'ordre d'arrivée.
  Le temps passé à l'attendre est compté dès qu'un second cœur est en
  service.
- Nouvelle bibliothèque `basalte-smp`, sans `unsafe`, testée sur l'hôte :
  choix des processeurs (doublons, diffusion, frères), mot de l'`ICR` en
  xAPIC et x2APIC, choix des pages basses, page des paramètres du code
  d'entrée, écart du TSC, tickets. Deux modèles, chacun avec sa variante
  fausse que l'explorateur rejette : tickets, annonce des cœurs.
  `basalte-acpi` donne les identifiants APIC des entrées de types 0 et 9.
- `xtask` : `Scenario::smp` passe `-smp` à QEMU. Trois scénarios portent
  la suite à 73 : `boot-smp4` et `boot-smp8` exigent tout ce qu'exige
  `boot` et le compte des cœurs ; `no-trampoline` exige le refus dit et
  un seul cœur. `boot` exige désormais `smp: 1 cpu online`. Passés avec
  et sans KVM, quinze fois de suite sur 4 et 8 cœurs.
- Deux mutations tuées : un cœur privé de SIPI fait échouer `boot-smp4`
  (`did not start`), la fonctionnalité `selftest-no-low-memory` ignorée
  fait échouer `no-trampoline` (`4 cpus online`).
- Pas fait, dit : les contraintes d'ordre de `xtask` (sans objet tant
  que les autres cœurs n'exécutent aucun fil), l'arrêt des autres cœurs
  sur panique (tâche 3), l'invalidation des TLB entre cœurs (tâche 5),
  les scénarios `smt-off` et `smt-on` (tâche 5).

## 0.7.1 — 2026-12-13 · Premiers pilotes en espace utilisateur, jalon 1.9

- `interrupt_create_line` réserve une broche de l'IOAPIC pour une IRQ ISA.
  Le noyau traite les redirections de la MADT, refuse les alias occupés et
  garde la minuterie et la cascade. Il masque la broche avant la fin
  d'interruption et la démasque à l'acquittement.
- `IoPorts` est le type 7. La racine de départ d'indice 9 ne donne aucun
  accès direct. `ioports_derive`, `ioports_read` et `ioports_write`
  contrôlent les plages, les droits et la largeur des arguments avant
  toute instruction d'entrée-sortie. `init` traduit `ports:0x60+1` et
  `irq:1` en droits limités. Aucun numéro existant de l'ABI ne change.
- `spin_delay` attend à l'horloge monotone, en espace utilisateur, pour
  les délais de contrôleur allant jusqu'à 2 ms. Le fil reste préemptible
  et le temps de calcul est débité de son budget.
- Chaque service lancé par `init` est un superviseur. Sa mort entraîne
  le démontage de ses descendants, même après une faute ou une sortie
  volontaire. Les processus ordinaires gardent la règle de rattachement.
- Quatre essais portent la suite à 70 scénarios. `ioports` vérifie les
  accès et mesure le délai. `irq-line` compte les interruptions reçues
  pendant que le service retarde l'acquittement. `keyboard-probe` lit
  les deux codes de la touche injectée. Dans `supervisor-death`, chaque
  relance reprend l'IRQ qu'un enfant en calcul conservait auparavant.

## 0.7.0 — 2026-12-13 · Supervision des services, jalon 1.7

- Le même `init` démarre les scénarios et l'archive. Le manifeste
  `dist.silex` confie au seul service `status` l'écran à l'indice 2. Une
  fois les contrôles et le dessin terminés, il retire la projection,
  ferme sa poignée et se met au repos. Les sondes restent hors de l'archive.
- Une préparation, un démarrage ou une relance impossibles ferment le
  point de réception après la remise des poignées aux clients. Dans
  `start-failed`, `pong` demande 512 Mio sur 256. Avant la correction
  `ping` restait bloqué. Il reçoit à présent `PeerClosed`. Une vérification
  terminée ferme aussi son point de réception.
- `init` retire la projection de l'image après la dernière relance
  possible. Un service de vérification ne lui fait conserver aucune
  capacité de départ. La fenêtre de copie est libérée même si le
  remplissage échoue. Le journal ne donne un décalage d'instruction que
  dans les limites du binaire.
- La sonde de lecture à zéro exige l'adresse exacte de l'instruction
  fautive. Elle vérifie aussi le refus de trois pages inconnues de
  `process_status`, dont une qui ne tient pas sur 32 bits.
- `xtask` construit une seule fois les images de démarrage des scénarios
  demandés. Le manuel et la conception décrivent le lancement, la
  relance et la distribution.

## 0.6.33 — 2026-12-12 · « où le service a fauté »

Dernière exigence du réalignement du jalon 1.7 (K4, demande de Pyrite) :
la ligne de faute d'`init` dit quelle instruction a fauté.

- **Noyau.** La fin d'un processus par une faute garde, à part de
  l'adresse de la faute (`CR2` d'une faute de page), l'adresse de
  l'instruction fautive (`P_FAULT_RIP`, 8 octets de plus par processus).
- **Appel `process_status` (25) : second argument, la page.** Les sept
  registres de retour étaient pris. Page 0 (`PROCESS_STATUS_ACCOUNT`) :
  inchangée. Page 1 (`PROCESS_STATUS_FAULT`) : `rdi` l'état, `rsi`
  l'adresse de la faute, `rdx` l'instruction fautive (0 sans faute).
  Toute autre valeur : `InvalidArgument`. **Compatibilité** : `rsi`
  était ignoré ; un appelant qui y laissait autre chose que 0 est
  maintenant refusé. `basalte-sys` y a toujours mis 0 : `ABI_REVISION`
  reste à 1, et la règle de compatibilité du manuel dit désormais ce
  cas (un argument jusque-là ignoré qui reçoit un sens) — décision de
  l'écrivain, à confirmer. Enveloppe `basalte_sys::process_fault`.
- **`init`.** `init: <service> crashed at 0x<n>, restarting`, où `<n>`
  est l'instruction comptée depuis l'adresse de chargement du binaire :
  la même faute donne la même ligne à chaque démarrage, et l'adresse
  tirée au hasard n'entre pas dans le journal. Un service tué garde
  `crashed, restarting`.
- Preuves : test de l'hôte de `basalte-cap` (instruction gardée, nulle
  sans faute) ; scénarios `services` et `restart-limit` exigent la
  nouvelle ligne (vus rouges d'abord). Relevé : `pong crashed at 0x16e1`,
  dans le texte de `pong`, dont les relocalisations en lecture seule —
  l'adresse de la faute — commencent à `0x2000`.
- **Non prouvé** : le refus d'une page inconnue (`InvalidArgument`) n'a
  ni test de l'hôte ni sonde (il est décidé dans la répartition des
  appels du noyau, hors de `basalte-cap`) ; aucun mutant ne distingue,
  sous QEMU, l'instruction fautive de l'adresse de la faute — seul le
  relevé ci-dessus le fait.
- Conception (6.1), plan du jalon, manuel et référence des appels à jour.

## 0.6.32 — 2026-12-12 · « init ne garde que de quoi relancer »

Deux exigences du réalignement du jalon 1.7 que la tâche 4 (0.6.28)
n'avait pas faites, et les deux guides de la tâche 6.

- **Sortie définitive (E7).** Un service qui sort avec le code 3
  (`basalte_manifest::EXIT_DEFINITIVE`) n'est jamais relancé, quelle que
  soit sa politique : `init: <service> exited (3), not restarted`, puis
  abandon (point de réception fermé, appelants en `PeerClosed`).
  Jusqu'ici `init` le relançait comme toute sortie non nulle.
- **Capacités de départ fermées (V2).** `init` gardait toutes ses
  capacités de départ sans limite de durée. Il construit maintenant tous
  les services (capacités données), ferme chaque capacité de départ
  (indices 2 à 8) qu'aucun service encore relançable ne déclare — et
  l'image de démarrage s'il n'y a rien à relancer —, écrit `init: kept
  <n> start capabilities, closed <m>`, puis seulement démarre les
  services. À chaque abandon, fin sans relance ou sortie définitive, il
  recalcule et ferme, avant de fermer le point de réception du service.
  Chaque capacité fermée est vérifiée morte (`handle_info`), sinon
  `init` s'arrête.
- **Défaut corrigé** dans `basalte-manifest` :
  `Manifest::start_caps_needed` rendait un masque de 8 bits, alors que
  `kernel-log` est à l'indice 8 depuis 0.6.25 — débordement pour un
  service relançable qui le déclare. Masque de 16 bits, test de l'hôte.
  Sans effet jusqu'ici : `init` n'appelait pas encore ce calcul.
- Scénarios : `boot` exige `init: kept 0 start capabilities, closed 7`
  (les sondes ne se relancent pas) ; `services` exige `kept 1 …, closed
  6`, puis, quand `pong` relancé deux fois sort avec le code 3, la ligne
  de sortie définitive, `kept 0 …, closed 1` et un quatrième appel de
  `ping` fini en `PeerClosed` ; `restart-limit` exige la fermeture de
  l'image à l'abandon. 65 scénarios verts ; sept mutations tuées (jamais
  fermée, fermeture sautée, pas de recalcul, morts comptés vivants,
  code 3 relancé, image non gardée, masque étroit).
- Manuel : guide de l'administrateur, section « Services : manifeste,
  relance, lignes d'`init` » ; guide du développeur, « Écrire un service
  de l'étape 1 » ; référence des lignes ; plan du jalon.
- **Pas fait, dit** : l'adresse de l'instruction fautive dans la ligne
  de faute (K4). Les sept registres de retour de `process_status` sont
  pris ; il faut un second mode de l'appel, décision d'interface qui
  n'est pas prise ici. Le jalon 1.7 n'est pas clos.

## 0.6.31 — 2026-12-12 · « dettes du jalon 1.7 : trois preuves »

Trois points laissés « non prouvé » par les tâches 3 à 5, fermés par des
scénarios ; aucun comportement du noyau ni d'`init` ne change.

- **Sortie avec un code non nul, puis relance.** `pong` relancé une fois
  sort avec le code 7 après sa première réponse ; `init` écrit `init:
  pong exited (7), restarting`, le relance, et `ping` — qui appelle
  maintenant trois fois par la même poignée — reçoit sa troisième
  réponse du `pong` relancé deux fois. Le scénario `services` l'exige
  (ligne vue rouge avant le changement de `pong`).
- **Remise en lecture seule des relocalisations d'un service.** `pong`
  ne plante plus en écrivant à l'adresse 8 mais dans un pointeur relogé
  de ses propres données, que l'éditeur de liens range sous
  `PT_GNU_RELRO` et qu'`init` reprotège après les relocalisations. Un
  `init` qui oublie de reprotéger laisse passer l'écriture : `pong` dit
  `pong: FAILED (wrote into its read-only relocations)` et le scénario
  échoue. Le mutant « RELRO oublié », qui survivait depuis la tâche 3,
  est tué. `restart-limit` plante de la même façon.
- **Table ACPI gardée dans la mémoire distribuable.** Scénario
  `acpi-usable` (65 scénarios) : noyau de test qui tient la MADT pour de
  la mémoire `Usable` dans le contrôle des tables gardées
  (`selftest-acpi-usable`) ; panique `acpi: table at <adresse> lies in
  usable memory` exigée, avant toute ligne `apic:`. Vu rouge avec la
  fonctionnalité sans effet. Le cas voisin d'une table *énumérée* en
  mémoire distribuable, sautée sans panique, restait couvert par
  `acpi-skip`. Dans les deux cas la carte mémoire fautive est simulée
  dans le noyau de test : QEMU et OVMF n'en produisent pas.
- Plan du jalon 1.7 et manuel du développeur à jour.

## 0.6.30 — 2026-12-12 · « plus d'attente sans borne »

Sur matériel réel le noyau se fige encore sans dire où. Chaque attente
sans borne du démarrage est un suspect ; il en restait une.

- `timer::check` attendait les dix battements du contrôle de démarrage
  dans `hlt`, sans limite : une minuterie d'APIC local muette
  (interruption jamais livrée) figeait le noyau après `apic: …, timer
  100 Hz`. L'attente est maintenant active (`sti; nop; cli` à chaque
  tour, plus de `hlt` : rien ne réveille un processeur arrêté pour lui
  faire constater que le délai est passé) et bornée par le TSC à une
  seconde (`basalte_apic::TICK_DEADLINE_US`, soixante fois la plus
  longue fenêtre tolérée). Passé le délai : verdict
  `TickVerdict::NoTick` dès la première fenêtre et panique `timer: no
  tick after 1000000 us (<n> of 10 served at 1000 Hz)`, qui dit combien
  de battements sont arrivés.
- La règle vit dans `basalte_apic::check_ticks` (trait `TickTimer` :
  `poll` remplace `last_tick_tsc`), avec trois tests de l'hôte :
  minuterie muette, minuterie qui s'arrête en route, hôte lent de 900 ms
  qui ne déclenche pas la borne. Sans la borne, ces tests ne finissent
  pas.
- Scénario `no-tick` (64 scénarios) : noyau de test dont l'entrée de la
  minuterie est masquée pendant le contrôle (`selftest-no-tick`) ;
  panique attendue, code 35. Vu rouge d'abord : sans la borne, il échoue
  sur son délai.
- Autres attentes du démarrage relues, aucune sans borne trouvée :
  étalonnage (fenêtres comptées au TSC, compte qui ne décroît pas
  refusé), battement attendu sous verrou (une seconde au TSC), port
  série (nombre de tours), tables ACPI (MADT : chaque structure avance
  d'au moins deux octets ; MCFG : pas fixe ; sommes : longueur bornée),
  copie des tables. Les `hlt` restants (repos, scénarios `tick-wall` et
  mesure des coûts) viennent après le contrôle, donc après la preuve que
  la minuterie bat.
- Relecture de 0.6.29 (écrite par un autre que l'écrivain habituel) :
  rien à corriger trouvé à la lecture du noyau. Sa porte était restée
  incomplète (Miri non lancé, banc `bench-trace-kpti` rouge) ; rejouée
  en profil d'énergie « performance », son étape QEMU est verte, banc
  compris : le rouge venait de l'hôte, retombé en profil « balanced »
  après un redémarrage, pas du dépôt. Seuil inchangé.
- Non prouvé : rien de tout cela sur une machine réelle ; la cause du
  gel reste inconnue.

## 0.6.29 — 2026-12-12 · « bavard dès l'entrée »

Premier essai sur une machine réelle sans port série : écran figé sur la
dernière ligne du chargeur, aucune ligne du noyau, cause inconnue. Rien
de ce qui précédait l'ouverture de l'écran ne se voyait, et si l'écran
ne s'ouvrait pas, plus rien du tout. Le gel n'est pas reproduit sous
QEMU ; cette version ne le corrige pas, elle fait dire au noyau où il
s'arrête.

- `_start` commence par les tables du noyau (`trap::load` : GDT, TSS,
  IDT), pour qu'une faute, même pendant l'ouverture de l'écran, soit
  décrite par une panique au lieu de tomber dans les gestionnaires du
  micrologiciel ; puis la bannière, l'écran et la région du journal
  préservé, ouverts par lecture brute du contrat de démarrage
  (`console::open_screen_early`, `console::preserve_early`, jamais de
  panique), avant le retrait de la moitié basse, le réglage du
  processeur et la validation du contrat.
- Trois traces écrites **avant** l'étape qu'elles nomment : `start:
  dropping the firmware's lower half`, `start: checking the processor`,
  `start: reading the boot contract`. La dernière ligne visible dit
  l'étape qui n'a pas fini.
- La ligne `screen:` porte l'adresse physique du tampon (`(buffer at
  0x…)`) ; un écran refusé dit la raison et ce que le chargeur avait
  décrit (`screen: none (<raison>), buffer at …, <l>x<h>, stride <pas>,
  format <code>`), gardés au journal et dans sa région préservée ; un
  contrat illisible le dit (`screen: none (boot contract unreadable)`,
  `dmesg: not preserved (boot contract unreadable)`).
- Panique : le message entre dans le journal, sa région préservée et le
  port série **avant** que l'écran soit projeté ou repeint (sauf si le
  noyau y dessinait déjà) ; un écran refusé à l'ouverture précoce est
  retenté par la panique (format supposé). Une panique pendant
  l'écriture d'une panique renonce à l'écran (`panic: nested, screen
  given up`) et s'écrit quand même ; une troisième n'écrit plus rien et
  arrête ou redémarre la machine : la panique finit toujours.
- `takeover::take_over` disparaît : `trap::load` puis
  `takeover::unmap_lower_half`, appelés par `_start`.
- Scénarios : `early-trace` (ordre des premières lignes) et
  `screen-fault` (tampon dont la première écriture faute, noyau de test
  `selftest-screen-fault`), 63 scénarios ; `screen-panic` et
  `bad-pixel-format` attendent l'écran ouvert ou refusé dès l'entrée.
- Aucun changement du contrat de démarrage ni de l'interface des
  appels : le chargeur n'a pas à changer.
- README, conception et manuel (utilisateur, référence, développeur).

## 0.6.28 — 2026-12-12 · « init surveille et relance »

Jalon 1.7, tâches 4 et 5.

- **Surveillance** (`user/init`) : un service qui meurt d'une faute, tué,
  ou qui sort avec un code non nul est relancé selon sa politique
  `restart = n/durée` (fenêtre glissante de `basalte-manifest`, horloge
  monotone) : `init: <service> crashed, restarting` ou
  `init: <service> exited (<code>), restarting`. **Relance sans
  recâblage** : nouveau processus, même `Endpoint` gardé par `init`, les
  poignées `SEND` des clients ne changent pas, et un appel fait pendant
  la relance attend le nouveau serveur. Le mot de départ porte le nombre
  de relances.
- **Abandon** : au-delà de la politique, `init: <service> failed, giving
  up`, et `init` ferme sa poignée de l'`Endpoint` — les appelants en file
  et à venir reçoivent `PeerClosed`. Une sortie à 0, ou un service
  `restart = never` qui finit, donne `init: <service> ended`, `Endpoint`
  fermé de même.
- **`ping` et `pong`** (`user/pingpong`) et deux manifestes
  (`services.silex`, `restart-limit.silex`) ; une image de démarrage par
  manifeste dans `xtask`.
- **Scénarios** `services` (la suite de démarrage de la conception :
  appel, réponse, faute de `pong`, relance, second appel de `ping` par la
  même poignée) et `restart-limit` (trois relances, abandon, `ping` reçoit
  `PeerClosed`) : 61 scénarios. Le scénario `boot` garde les sondes, sans
  changement ; aucun scénario existant n'est modifié.
- Mutations : 6 tuées sur 6 (abandon qui garde l'`Endpoint`, relances
  sans borne, jamais de relance, relances non comptées, relance avec un
  `Endpoint` neuf, fenêtre d'une relance de trop).
- Non prouvé, dit : la ligne `exited (<code>), restarting` (aucun
  scénario) ; la remise en lecture seule du RELRO d'un service.

## 0.6.27 — 2026-12-12 · « Plan du jalon 1.9 : pilotes »

- **Plan seulement, aucun code** : `docs/plans/2026-12-12-basalte-jalon-1.9-pilotes.md`
  range les exigences de Quartz (QB-1 à QB-12) : ce qui est déjà offert
  (géométrie de l'écran, cession de l'écran, interface consommable), ce
  qui est à faire dans ce jalon (interruptions héritées livrées par
  notification, objet de ports d'entrée-sortie borné, attente courte),
  ce qui attend le jalon 1.8 ou l'étape 2. Ordre retenu : finir 1.7,
  puis 1.9, avant 1.8 — le pilote d'écran n'attend que la fin de 1.7, le
  clavier attend les interruptions héritées puis les ports.
- Table des jalons du README complétée.

## 0.6.26 — 2026-12-12 · « Interface consommable par un autre dépôt »

Exigence QB-12 de Quartz : les pilotes, Ardoise et Jaspe se construisent
contre le noyau sans vivre dans son dépôt.

- **`ABI_REVISION`** (`basalte-abi`, réexportée par `basalte-sys`),
  aujourd'hui 1 : elle n'augmente que par une rupture de l'interface
  binaire ; un ajout la laisse. Figée par un test, comme les autres
  tables.
- **Règle de compatibilité écrite** (manuel du développeur, « Consommer
  l'interface depuis un autre dépôt ») : dépendance git épinglée par
  révision, `basalte-abi` et `basalte-sys` à la même révision, options de
  construction d'un programme, ce qui est compatible (ajouts), ce qui est
  une rupture (annoncée « Rupture d'ABI », jamais dans un correctif), ce
  qui n'est pas promis (signatures Rust de `basalte-sys` avant la 1.0).
- **Table figée complétée** : l'indice de départ 8 (`INIT_KERNEL_LOG`,
  0.6.21) manquait au test des indices de `basalte-abi`.
- Non fait, dit : le noyau n'expose pas `ABI_REVISION` à l'exécution ;
  les crates restent `publish = false` (git seulement).

## 0.6.25 — 2026-12-12 · « Le vrai `init` »

Jalon 1.7, tâche 3.

- **`init` réel** (`user/init`, moins de 600 lignes, un seul fil, aucune
  dépendance tierce) : il vérifie ce que le noyau lui doit (tampon de
  messages neuf, temps de processeur, géométrie du tampon d'écran
  cohérente avec la `Memory` de l'indice 4), projette l'image de démarrage,
  relit l'entrée `manifest` (`Manifest::read`, jamais une panique), crée
  l'`Endpoint` des services qui reçoivent, puis charge chaque service en
  espace utilisateur : segments, pile, tampon de messages et bloc de
  départ dans des `Memory` **au compte du service**, relocations, RELRO,
  placement tiré par `rdrand`. Capacités données aux indices du
  manifeste : image, tables ACPI et journal du noyau sans `DUPLICATE`,
  `SEND` étiqueté,
  `RECEIVE` seul ; une capacité de départ absente laisse son indice mort.
- **Fin minimale** : tous les services `role = check` finis avec 0 →
  `init: all checks passed` ; sinon `init: check <service> failed` et code
  d'échec. Surveillance et relance : tâche 4.
- **L'`init` de test devient le service `probes`** (`user/probes`,
  `git mv`), lancé par le manifeste `user/init/manifests/probes.silex`
  avec les capacités de départ aux mêmes indices (2 à 8), dans la bande 0,
  avec `rest:100%`. **Aucun scénario n'est retiré ni affaibli** : 59
  avant, 59 après, liste et attentes de `xtask/src/scenario.rs`
  inchangées au caractère près (ils étaient 50 quand la tâche a été
  écrite ; les neuf ajoutés depuis par l'écran, le journal et le
  diagnostic passent aussi). Les sondes `acpi-ro` et `dmesg-ro` exigent
  maintenant exactement `READ` et `MAP` (preuve qu'`init` retire
  `DUPLICATE`), et les sondes vérifient que leur bloc de départ ne peut
  pas devenir inscriptible.
- **Capacité `kernel-log`** du manifeste (`Cap::KernelLog`, genre 10,
  indice de départ 8, refusée à la bande `app`) : le journal du noyau en
  lecture seule, donné à `probes`.
- **Bloc de départ** (`basalte_manifest::start`) : un service ne reçoit
  que `rdi` ; la géométrie du tampon d'écran passe par une page `BSLTSTRT`
  versionnée, écrite par `init`, au compte du service, projetée en lecture
  seule au-dessus de sa pile. Aucun registre de plus. `Geometry::valid`
  (dimension nulle, pas sous la largeur, format inconnu, débordement) est
  testée sur l'hôte et sous Miri.
- **`basalte-sys`** : `memory_create_for` (compte d'un autre processus),
  `hardware_random` (`rdrand` annoncé par `CPUID`), `cycle_counter`,
  `EXIT_FAILURE`, `INIT_BOOT_IMAGE`, `INIT_DEVICE_ROOT`.
- **`xtask`** : `xtask::manifest` branché sur l'image de démarrage
  (`init`, `probes`, puis l'entrée `manifest` compilée et relue) ;
  `basalte-probes` dans `clippy-kernel`, `check --changed` et
  l'intégration continue.
- **Marge d'`init`** : `min(256 pages, reste / 16)` — sur la machine de
  7 Mio du scénario `truncate`, 256 pages ne laissaient plus assez aux
  sondes, qui paient désormais leur binaire.
- Mutations : 17 sur l'hôte (bloc de départ, géométrie, marge), toutes
  tuées après un test ajouté ; 8 sous QEMU, 7 tuées — le mutant qui
  oublie le RELRO d'un service survit (aucune sonde n'écrit dans son
  RELRO) : prouvé à la tâche 5.
- Plan (écarts de la tâche 3), README, référence, guides du développeur
  et de l'utilisateur.

## 0.6.24 — 2026-12-12 · « Cible de démarrage : pas sur un hôte virtualisé »

- **Porte** : sur un hôte lui-même virtualisé (drapeau `hypervisor` de
  `/proc/cpuinfo` ; KVM y est imbriqué), la cible de 100 ms jusqu'au
  premier processus n'est plus vérifiée, comme elle ne l'est déjà pas
  sans KVM : le temps reste affiché, et la porte dit
  `hôte virtualisé (KVM imbriqué) : temps de démarrage affiché, cible de
  100 ms non vérifiée`. Relevé sur l'exécuteur de l'intégration continue
  en 0.6.23 : 95 à 117 ms pour les bancs lancés seuls, trois lancements
  de suite au-delà ; le dessin de l'écran y coûte 9 à 37 ms (2 ms sur une
  machine physique), chaque première écriture d'une page du tampon y
  étant une faute de page imbriquée. Les bornes des coûts des primitives
  (appel nul, changements de fil et de processus, aller-retour d'un
  message) restent vérifiées partout.
- **Ce que cela coûte, dit sans détour** : l'intégration continue ne
  prouve plus la cible de démarrage ; seule la porte locale, sur une
  machine physique, la vérifie (63 à 64 ms au calme). L'intégration
  continue était rouge pour cette seule raison depuis 0.6.13, et l'écran
  du noyau (0.6.19) a ajouté une dizaine de millisecondes sur cet
  exécuteur. Décision prise par l'écrivain faute de réponse : à confirmer
  ou à renverser par le contrôleur.

## 0.6.23 — 2026-12-12 · « Tests de l'écran sous Miri »

- **Défaut d'un test, vu par Miri** : `a_new_console_is_all_zeroes`
  (0.6.19) lisait la console octet par octet, bourrage compris — une
  lecture de mémoire non initialisée, comportement indéfini dans le test
  (pas dans la crate, qui n'a aucun code `unsafe`). Le test vérifie
  maintenant chaque champ.
- **Tests de dessin écartés sous Miri** : douze tests de `basalte-screen`
  dessinent un écran entier point par point, des minutes chacun sous
  Miri ; ils y sont ignorés avec leur raison (`cfg_attr(miri, ignore)`),
  et tournent tous sur l'hôte (19 tests). Miri garde les sept autres.
- **Dit sans détour** : l'étape `miri-screen` était donc rouge de 0.6.19 à
  0.6.22 ; aucune de ces versions n'avait passé la porte complète.

## 0.6.22 — 2026-12-12 · « Cible de démarrage au meilleur de trois lancements »

- **Porte** : la cible de 100 ms jusqu'au premier processus, vérifiée par
  les bancs sous KVM, est une durée réelle lue dans une machine
  virtuelle ; un hôte chargé l'allonge sans que le noyau y soit pour rien
  (63 à 64 ms au calme, 101 à 181 ms relevés pendant qu'une autre porte
  tournait, 103 ms sur l'exécuteur partagé de l'intégration continue,
  rouge pour cette seule raison depuis 0.6.13). La cible ne change pas :
  elle doit désormais être tenue au meilleur de trois lancements
  (`scenario::best_boot_of`). Seul un dépassement de cette cible relance
  le scénario, jamais un autre échec ; chaque lancement écarté est
  affiché sous le scénario, et trois dépassements échouent avec les trois
  valeurs.
- **Ce que cela ne prouve plus** : qu'un démarrage isolé tienne la cible
  à tous les coups sur un hôte chargé. Dit ici plutôt que caché.

## 0.6.21 — 2026-12-12 · « Le journal du noyau lisible par init »

- **Capacité de lecture** : `init` reçoit à l'indice 8
  (`INIT_KERNEL_LOG`) le journal du noyau, seize pages au format de la
  région préservée (`basalte_boot_info::dmesg`), en lecture seule
  (`READ`, `MAP`, `DUPLICATE` ; une `ReadOnlyRam`, jamais de projection
  inscriptible dans aucun processus). Le noyau la tient à jour ligne par
  ligne, repos et panique compris ; il dit
  `dmesg: readable by init at index 8 (64 KiB)`, ou laisse l'indice vide
  sans seize trames contiguës. Bornée : seize pages. Seule la lecture est
  prévue ; aucun outil ne l'affiche encore.
- **Deux miroirs** : `Journal::append_to` et `set_to` écrivent la région
  préservée et la copie d'`init` ; `append` et `set` restent.
- **Indices de départ** : 2 à 8 réservés dans la table de la racine
  (`basalte-cap`), un objet créé ne s'y pose jamais.
- **Sonde `dmesg-ro`** de l'`init` de test, exigée par `boot` et ses
  variantes : taille et droits exacts, projection inscriptible et
  dix-septième page refusées, bannière au début, chaque ligne écrite par
  la sonde relue comme la dernière. `dist-boot` exige la ligne du noyau.
  Neuf mutations tuées.
- **À noter** : ce qui entre dans le journal est lisible par `init` et
  par ceux à qui il le donne. Rien de secret n'y entre aujourd'hui ; une
  panique y écrit des adresses du noyau en clair, à masquer le jour où le
  noyau sera chargé à une adresse aléatoire (KASLR).

## 0.6.20 — 2026-12-12 · « Démarrage de diagnostic »

Sur une machine sans port série ni clavier, le noyau sait maintenant rendre
la main au chargeur pour qu'il sauve le journal : redémarrage à chaud,
seulement quand le chargeur le demande.

- **Redémarrage à chaud** (`kernel/src/diagnostic.rs`) : avec le bit
  `BOOT_INFO_DIAGNOSTIC` du contrat de démarrage, le noyau dit
  `diagnostic: on, warm reboot 10 s after rest, at once after a panic`,
  puis réinitialise la machine dix secondes après le repos (compte de
  battements, dans le gestionnaire de la minuterie) ou aussitôt après une
  panique écrite. Deux moyens, rien d'autre : `0x02` puis `0x06` sur le
  port `0xCF9`, puis le registre de réinitialisation de la FADT. Aucun
  appel au micrologiciel. Si rien ne prend,
  `diagnostic: the machine did not reboot` et le cœur s'arrête. Sans le
  bit, aucun redémarrage automatique : `dist-boot` interdit désormais
  toute ligne `diagnostic:`.
- **Registre de réinitialisation de la FADT** (`basalte-acpi`,
  `AcpiTables::reset`) : lu seulement s'il est annoncé (bit 10 des
  drapeaux), dans l'espace des ports, large de 8 bits, sans décalage, à
  un port de 16 bits ; tout autre cas (FADT d'ACPI 1.0, somme fausse,
  registre en mémoire ou en configuration PCI) rend « aucun », jamais une
  erreur de démarrage. Deux tests, huit mutations tuées.
- **Panique précoce** (`kernel/src/bootraw.rs`) : l'adresse du contrat est
  gardée à l'entrée ; une panique survenue avant sa validation y relit,
  en entiers bruts et après contrôle de la signature et de la version, le
  bit de diagnostic, la carte mémoire (pour la région du journal) et le
  tampon d'écran.
- **Région du journal prise plus tôt** (`kernel/src/window.rs`) : les
  seize pages sont projetées par des tables de pages statiques (4 Kio,
  exactement les pages de la région), sans allocateur ni verrou des
  tables, dès la lecture de la carte mémoire au lieu d'après le tas. La
  ligne `dmesg: preserved…` ou `dmesg: not preserved (…)` passe donc avant
  `memory:`. La fenêtre de l'écran (0.6.19) emploie le même module ;
  `LOG_MIRROR_BASE` disparaît.
- **Scénarios** `diag-panic` (panique gardée dans la région, puis
  réinitialisation), `diag-panic-early` (panique avant la lecture du
  contrat) et `diag-rest` (de 9,5 à 25 s à l'horloge de l'hôte entre le
  repos et la réinitialisation) : 59 scénarios, 41 variantes du noyau.
  QEMU, lancé avec `-no-reboot`, finit en code 0 ; comme une triple faute
  rend le même code, chaque scénario exige la ligne du noyau qui précède.
- **Limites dites.** Le bit est levé par un noyau de test
  (`selftest-diagnostic`) : le chargeur épinglé ne le pose pas encore.
  Sous QEMU q35 les deux moyens désignent le même port : chacun, seul,
  suffit (deux mutations survivantes le montrent, attendues), mais le
  repli de l'un sur l'autre n'est pas distingué. La survie de la mémoire
  vive à une réinitialisation à chaud n'est éprouvée sur aucune machine
  réelle. Le chemin « région trouvée dans la carte mémoire » n'est
  éprouvé que par les tests de l'hôte de `preserved_log_region` et par
  l'attache d'une région de test : les deux démarrages enchaînés
  attendent le chargeur.

## 0.6.19 — 2026-12-12 · « Un signe de vie à l'écran »

Le noyau écrit à l'écran pendant le démarrage et dans la panique : sur une
machine sans port série, on voit enfin où il en est.

- **Crate `basalte-screen`** (`no_std`, sans `unsafe`, aucune dépendance) :
  `Geometry::new` valide un tampon d'écran décrit par des entiers bruts
  (adresse, dimensions et pas d'au plus 8 192 points, pas au moins égal à
  la largeur, format 0 ou 1) ; police de 95 glyphes ASCII de 5 points sur
  7, dessinée dans la source ; `Console` à grille bornée (128 colonnes, 64
  rangées), retour à la ligne, défilement qui ne redessine que les cases
  qui changent ; `draw_row` pour une ligne sans grille ; `read_cell` pour
  relire une capture. Les points sont écrits, jamais relus.
- **Noyau.** L'écran est ouvert dès le contrat de démarrage validé, par un
  répertoire de pages statique (pages de 2 Mio, fenêtre
  `0xFFFF_FFFF_0000_0000`), sans allocateur ni verrou ; les lignes déjà
  dites y sont peintes, les suivantes s'y ajoutent. Lignes `screen: <l>x<h>,
  <c> columns by <r> rows, kernel lines until init starts` ou `screen: none
  (<raison>)`.
- **Un seul propriétaire.** À l'entrée d'`init` le noyau écrit `screen:
  handed to init after <n> us of drawing` et cesse de dessiner. L'`init`
  de l'archive dessine `init: checks passed, system at rest` sur la
  dernière rangée, par sa capacité sur le tampon d'écran. Un `init` fini
  en échec rend l'écran au noyau.
- **Panique à l'écran** (P1.14, texte seul) : la panique reprend l'écran,
  le repeint de tout ce qui a été dit et s'y écrit en rouge clair. Avant
  même la lecture du contrat (processeur refusé, contrat invalide), elle
  ouvre l'écran elle-même à partir de l'adresse gardée à l'entrée.
- **Format des points vérifié par le noyau** (dette du jalon 1.7) : le
  code est lu comme un entier et refusé avant qu'une référence au contrat
  n'existe (`is_valid_pixel_format`, panique `invalid boot info: bad pixel
  format`) ; le refus se lit à l'écran.
- **Scénarios** (56, 46 variantes) : `dist-boot` capture l'écran au repos
  (`screendump` du moniteur de QEMU) et `xtask` le relit case par case
  avec la police du noyau — les lignes du port série, de la bannière à la
  remise, puis la ligne d'état d'`init` ; `screen-panic` (panique avant le
  contrat), `screen-panic-late` (panique pendant qu'`init` tient l'écran),
  `bad-pixel-format`, encre d'alerte comprise ; `no-framebuffer`
  (démarrage complet sans écran). Le contrat est gâté par le noyau de
  test, faute de chargeur fautif sous QEMU. 22 mutations tuées.
- **Mesures** (QEMU/KVM, 1280x800, machine chargée) : 1,9 ms passés à
  dessiner avant `init` (la ligne le dit à chaque démarrage) ; `init`
  atteint en 65 à 74 ms avec écran, 67 à 71 ms sans : la borne de 100 ms
  tient. Noyau de l'archive : 405 472 → 410 736 octets (+5 264), `.bss`
  de 73 304 à 88 768 octets. `xtask test` affiche désormais sous chaque
  scénario réussi le temps du démarrage et celui du dessin.
- **Non prouvé** : rien de tout cela n'a été vu sur un ordinateur réel ;
  sur un tampon en mémoire non cachée le coût du dessin n'est pas mesuré.

## 0.6.18 — 2026-12-12 · « Graine de Miri des échanges aléatoires »

Correctif de test, aucun changement du noyau ; suite de 0.6.16.

- La porte complète de 0.6.16 était encore **rouge sur une étape**,
  `miri-cap-exchange` : `random_exchanges_keep_queues_reply_slots_and_the_wheel_consistent`
  exige sous Miri que chaque issue commune arrive six fois dans une
  séquence de 1 200 pas ; « livraisons à l'appel » n'en comptait plus que
  cinq. Même cause qu'en 0.6.16 : depuis 0.6.14 le mot d'acceptation ne
  vaut que pour un message. La porte de 0.6.14 s'arrêtait à la première
  étape rouge du même groupe et n'avait montré que l'autre.
- Graine rechoisie par `pick_miri_seeds` (24 000 graines essayées) : 14014,
  la seule à tenir les vingt-quatre critères (dix issues communes à six,
  quatorze rares à une). Les invariants vérifiés à chaque pas ne changent
  pas ; le test de l'hôte (96 graines de 2 000 pas) était vert.
- Les versions 0.6.14 à 0.6.17 n'ont jamais été poussées seules : la porte
  complète et l'intégration continue portent sur celle-ci.

## 0.6.17 — 2026-12-12 · « Journal du noyau »

Tout ce que dit le noyau entre dans un journal, le « dmesg » du système ;
le port série et la région préservée en sont deux sorties.

- **Journal.** `kernel/src/console.rs` tient un `Journal<TEXT_BYTES>`
  statique : tampon circulaire de 65 472 octets, taille fixe, aucune
  allocation, dans la section `.bss`. `println!` y verse chaque ligne d'un
  seul tenant.
- **Port série borné.** `basalte-uart16550` éprouve le registre de travail
  avant de programmer l'UART : s'il ne rend pas ce qu'on y écrit, le port
  est absent et n'est plus jamais touché. Une UART dont l'émetteur reste
  plein 100 000 lectures est tenue pour morte, une fois pour toutes.
  **Défaut corrigé** : jusqu'à 0.6.15 chaque octet payait ce délai puis
  partait quand même ; sur une machine sans COM1 dont le port rend zéro,
  un démarrage pouvait durer des minutes sans rien montrer. Hypothèse
  seulement pour l'essai figé sur matériel réel de décembre 2026.
- **Région préservée.** `console::preserve` prend la région `PreservedLog`
  que `preserved_log_region` accepte, la projette à `LOG_MIRROR_BASE`, y
  copie ce qui a déjà été dit, puis chaque ligne. Lignes `dmesg: preserved
  in a 64 KiB region kept by the loader` ou `dmesg: not preserved (…)`.
  Le noyau n'en lit jamais rien. Le chargeur épinglé n'en réserve pas
  encore : tous les démarrages disent `dmesg: not preserved (no region
  from the loader)`.
- **Panique et repos.** La panique prend la console de force
  (`SpinLock::force`), lève `FLAG_PANIC`, écrit message et emplacement dans
  le journal, la région et le port série ; le repos lève `FLAG_REST`.
- **Scénarios** `dmesg` et `dmesg-panic` (52 scénarios, 42 variantes) : une
  région de test, attachée par le chemin de production, est relue comme le
  chargeur la relira (`dmesg::parse`) — de la bannière à la dernière
  ligne, puis après une panique voulue. Neuf mutations tuées (UART absente
  non vue, délai payé à chaque octet, miroir sans le passé, sans les
  lignes, panique sans drapeau ou hors de la région).
- **Non prouvé** : le drapeau de repos dans la région et la relecture par
  le chargeur après un redémarrage à chaud attendent la prise en charge
  par Galet ; l'UART absente est prouvée sur un double, pas sur matériel.
- Taille du noyau de l'archive : 387 872 → 405 472 octets (+17 600) ;
  `.bss` de 7 512 à 73 304 octets.

## 0.6.16 — 2026-12-12 · « Graine de Miri du test différentiel »

Correctif de test, aucun changement du noyau.

- La porte complète de 0.6.14 était **rouge sur une étape**,
  `miri-cap-fastpath` : `the_fast_path_leaves_every_state_as_the_slow_path_does`
  exige sous Miri au moins douze passages directs dans une séquence de 200
  pas, et n'en comptait plus que quatre. Cause : depuis 0.6.14 le mot
  d'acceptation ne vaut que pour un message, les transferts de poignées de
  la séquence aléatoire sont donc plus souvent refusés. Le chemin rapide
  et le chemin lent restent identiques, état pour état ; seule la
  couverture de la graine avait baissé.
- Graine rechoisie par `pick_miri_seeds` (6 000 graines essayées) : 2655,
  dix passages directs, seuil à dix. Le seuil de l'hôte (900 passages sur
  128 graines) était tenu et ne change pas.
- 0.6.14 et 0.6.15 n'ont jamais été poussées seules : les trois versions
  partent ensemble, la porte complète et l'intégration continue portent
  sur celle-ci.

## 0.6.15 — 2026-12-12 · « Protocole du journal préservé »

Contrat de démarrage en version 11 : de quoi retrouver le journal du noyau
(« dmesg ») après un redémarrage, sans pilote de disque dans le noyau et
sans appel au micrologiciel depuis le noyau. **Le protocole seul** : le
noyau ne tient pas encore de journal (versions suivantes), Galet peut
commencer.

- **`MemoryKind::PreservedLog` (8).** Région de 16 pages (64 Kio) que le
  chargeur réserve à une adresse stable d'un démarrage à l'autre et
  transmet dans la carte des régions : hors de la projection physique,
  jamais à l'allocateur ni à la racine des périphériques. La disposition
  de `BootInfo` ne change pas (un genre de région plutôt que deux champs :
  le chargeur épinglé continue de se compiler et de démarrer le noyau).
  `preserved_log_region` : le noyau ne l'emploie que seule, de la bonne
  taille, alignée, sous la limite des allocations, sans chevauchement.
- **`BOOT_INFO_DIAGNOSTIC` (bit 3 de `flags`).** Démarrage de diagnostic :
  redémarrage à chaud dix secondes après le repos et aussitôt après une
  panique (à venir côté noyau). Sans ce bit, aucun redémarrage
  automatique.
- **Module `basalte_boot_info::dmesg`.** Format de la région (en-tête de
  64 octets : signature « SILEXLOG », version, CRC-32 de l'en-tête,
  capacité, début, longueur, CRC-32 du texte, octets écrits, drapeaux
  panique et repos ; puis 65 472 octets de texte circulaire) ;
  `Journal<N>`, le tampon du noyau, qui tient la région comme un miroir en
  écriture seule (jamais relue) ; `parse`, pour le chargeur, qui traite la
  région comme hostile ; `DMESG_PATH` (`\silex\dmesg.log`).
- **Tests.** 13 tests du format (vecteur officiel du CRC-32, bouclage,
  chaque bit d'une région valide inversé un à un et refusé, en-têtes
  forgés à somme refaite, octets quelconques sans panique, miroir jamais
  lu), 3 du contrat ; 18 mutations sur 18 tuées. `boot` et `dist-boot`
  passent avec le chargeur épinglé, compilé contre la version 11.
- **Honnêteté.** « Au mieux » : la mémoire vive ne survit ni à une coupure
  d'alimentation ni à tous les redémarrages ; les sommes disent si le
  journal retrouvé est intègre. Le journal est écrit en clair : rien de
  secret n'y entre ; les adresses du noyau qu'une panique y inscrit
  devront en sortir le jour où le noyau sera placé au hasard (KASLR).

## 0.6.14 — 2026-12-12 · « Un mot d'acceptation par message »

Relecture indépendante de 0.6.1 à 0.6.9, constats mineurs **m1**, **m2**
et **m4** : les derniers ; tous les constats de cette relecture sont
corrigés.

- **m1 — `BUFFER_ACCEPT` ne vaut que pour un message.** Le manuel,
  `basalte-abi` et l'entrée 0.6.4 disaient « dans le prochain message
  reçu », le noyau ne remettait jamais le mot à zéro : un serveur ouvert
  pour un appel le restait pour tous les suivants et pour les réponses à
  ses propres `call`. Le plus sûr est retenu : `deliver` remet le mot à 0
  à chaque message livré, avec ou sans poignée ; un message refusé et un
  réveil par la notification liée le laissent. **Changement de
  comportement** : qui attend des poignées écrit le mot avant chaque
  réception. Preuve du relecteur reprise (`m1_accept_is_for_the_next_
  message_only` : 3 messages livrés avant, 1 après), un second test pour
  les autres sens ; sous QEMU, `ping` envoie une cinquième poignée après
  les quatre acceptées par `pong` : refusée (ligne `transfer:` complétée
  de `a fifth refused, accept spent`). `init` n'accepte plus aucune
  poignée par défaut (il en acceptait quatre en permanence sans en
  recevoir).
- **m2 — `Manifest::rest_pages` ne déborde plus.** La somme des quotas
  fixes est saturée, comme dans `validate` : sur un manifeste que `read`
  accepte (réserve à 2^64 − 1, cinq quotas de 2^62 pages) elle paniquait
  en développement et bouclait en profil optimisé, les parts `rest:`
  calculées sur un total faux. Preuve du relecteur reprise
  (`lib/manifest/tests/review17.rs`) et un test de la part rendue (0).
- **m4 — deux gardes sans test.** `insert_at` refuse (`Busy`) une
  poignée visée par une révocation par étiquette en cours, case laissée
  vide ; un receveur mourant ne refuse rien quel que soit son
  `BUFFER_ACCEPT` (0, 1 ou 4), la poignée quitte l'émetteur.
- **Mutations.** 6 sur 6 tuées (mot jamais consommé, sur l'hôte et sous
  QEMU ; mot consommé avant le refus ; somme non saturée ; pose sans
  garde ; mourant qui refuse).

## 0.6.13 — 2026-12-12 · « La source masquée à la livraison »

Relecture indépendante de 0.6.1 à 0.6.9, constats **m5** (tempête
d'interruptions : aucun fil n'avançait) et **s1** (vecteur étranger levé
par un périphérique), et fermeture de l'écart assumé « source non masquée
par le noyau » du jalon 1.6.

- **Défaut m5.** Une ligne qui se relève sans acquittement (pilote fautif
  ou compromis) était comptée et close, mais se relevait à chaque fin
  d'interruption : chaque retour vers l'anneau 3 était aussitôt
  interrompu. Les battements étaient servis (minuterie au vecteur 254
  depuis 0.6.6), mais aucun fil n'exécutait une instruction ; personne ne
  pouvait tuer le pilote, contrairement à ce que disait le plan 1.6.
- **Correction : la source est masquée à la livraison.** Un vecteur relevé
  sans acquittement (porte « en attente »), reçu sans objet lié, ou
  étranger, est étranglé (`basalte_msg::Throttle`) : la priorité de tâche
  de l'APIC local (TPR) monte à sa classe et retient à l'APIC ce vecteur,
  sa classe et les classes inférieures. `interrupt_ack` et
  `interrupt_bind` le relâchent aussitôt ; à défaut le battement suivant
  relâche tout. Débit d'une ligne coincée : deux interruptions par
  battement au plus. La réserve des périphériques s'arrête à 239 (249
  avant) : aucun vecteur attribué n'est dans la classe de la minuterie.
- **Défaut s1.** Une interruption en service sur 16 à 31 était une panique
  (`unexpected interrupt … on an exception vector`), sur 32 ou 255 une
  « interruption inattendue », panique aussi : un pilote, qui écrit
  lui-même la donnée MSI de son périphérique, pouvait arrêter la machine.
- **Correction.** `VectorKind::Foreign` : le vecteur étranger est compté
  (parasite et étranger), étranglé, clos, et le fil interrompu reprend. Le
  point d'entrée de 17, 21, 29 et 30 empile un code d'erreur nul quand
  l'interruption n'en apporte pas (test de l'alignement de la pile), le
  cadre garde sa forme. `install_interrupt_root` refuse une réserve qui
  sort de 33 à 239 (`InvalidArgument`), `interrupt_bind` un vecteur hors
  de la réserve attribuée (`BadState`).
- **Preuves sous QEMU.** `irq-storm` : un pilote, dans un processus
  enfant, lie un vecteur, coince sa ligne pendant 100 battements,
  n'acquitte jamais et calcule sans fin ; `init` avance à côté (10
  interruptions en 10 battements, 350 000 tours mesurés sous KVM), tue le
  pilote pendant la tempête, rend le vecteur, et la ligne devenue parasite
  reste bornée ; l'acquittement relâche aussitôt le vecteur étranglé ;
  quatre vecteurs étrangers (255, 32, 17, 21) levés depuis l'anneau 3 sont
  comptés et clos. `interrupt-17` : n'attend plus la panique, mais cinq
  vecteurs étrangers levés dans le noyau, comptés et clos, puis le
  démarrage jusqu'au bout. Toujours 50 scénarios.
- **Tests de l'hôte.** `basalte-msg` : quatre tests de l'étranglement ;
  `basalte-trap` : rôle `Foreign`, réserve hors de la classe de la
  minuterie ; `basalte-cap` : réserve refusée hors de 33 à 239, liaison
  refusée hors de la réserve (enregistrement forgé) ; `xtask` : les deux
  scénarios refusent l'ancienne sortie.
- **Mutations.** 14 sur 14 tuées (relevé, parasite ou étranger non
  étranglé ; acquittement, liaison ou battement qui ne relâche pas ;
  vecteur étranger inattendu, ou sans fin d'interruption ; point d'entrée
  sans le code manquant ; réserve jusqu'à la minuterie ou depuis les
  exceptions ; liaison hors réserve ; classe de la minuterie retenue).
  Sans l'étranglement, `init` n'exécute rien pendant la tempête
  (`irq-storm: stuck line (no throttled storm seen) FAILED`).
- **Interface.** `system_stats` page 1 : `r10` parasites, `r8` vecteurs
  étrangers, `r9` mises en étranglement. `interrupt_trigger` (noyau de
  développement) : mode 3, le périphérique simulé lève un vecteur choisi.
  La ligne `irq-storm: stuck line held …` est remplacée par quatre lignes
  (manuel de référence).
- **Limites écrites.** Pendant un battement au plus, les vecteurs des
  classes inférieures ou égales à celle du fautif attendent aussi (rien
  n'est perdu). La classe 15 (240 à 255) ne se retient pas par la priorité
  de tâche : un périphérique qui vise 240 à 255, dont 254 (battements
  forgés), n'est borné que par son propre débit ; il y faudra le remappage
  des interruptions (IOMMU) de l'étape 2. Le masquage broche par broche
  viendra avec les IOAPIC. Un seul cœur (par cœur au jalon 1.8).

## 0.6.12 — 2026-12-12 · « Un pas du démontage par battement »

Relecture indépendante de 0.6.1 à 0.6.9, constats **I-1 (important)** et
**m3**.

- **I-1, le défaut.** Depuis 0.6.3, une liste de travail non vide
  (démontage, révocation d'objet, congé) coupait le chemin rapide pour
  tous les fils du cœur, « au plus le temps de servir cette liste ».
  Cette borne n'existait pas : un processus sans privilège qui nourrit la
  liste plus vite qu'elle n'est servie (une notification, 131 poignées,
  `object_destroy`, à chaque battement) tenait le chemin rapide coupé
  sans fin — 0 bascule directe sur 400 dans la preuve du relecteur.
- **La borne, réelle.** Le pas du démontage (64 unités) est dû **une fois
  par battement** (`Kernel::serve_tick`, qui note le battement servi),
  plus à chaque élection. Une élection dont le battement est servi ne
  sert rien : le passage direct reste l'élection même de `run_next`
  (`tick_quiet` : roues et pas du battement servis), que la liste soit
  vide ou non. Ce qu'un processus met dans la liste ne prend donc aux
  fils qui tournent qu'un pas par battement, quoi qu'il fasse.
- **Coupure du seul processus concerné.** Un fil d'un processus mourant
  n'est jamais désigné : c'est le contrôle de l'état de son processus
  dans `wake_direct` qui le refuse (il n'était qu'une assertion de
  développement depuis 0.6.3, la liste non vide faisant le refus).
- **Qui donne son temps au démontage.** Le cœur sans fil à élire
  (`Kernel::serve_idle`, un pas par tour, sans attendre de battement) et
  le fil qui cède (`thread_yield`, un pas) : une boucle qui attend en
  cédant la fin d'un processus n'attend pas les battements. Changement de
  comportement : une élection après un appel bloquant ne sert plus de
  pas quand d'autres fils sont prêts.
- **Preuves.** Test du relecteur repris
  (`e2_an_unprivileged_feeder_…`, rouge : 0 sur 400 ; vert : 400 sur
  400 ; une ligne retouchée et dite : le battement servi par
  `serve_tick`). Tests réécrits : `a_teardown_never_turns_the_fast_path_
  off_for_the_other_threads` (un pas par battement exactement, tous les
  allers-retours directs, un battement dont le pas reste dû refuse le
  passage direct), `a_dying_receiver_is_refused_by_the_state_of_its_
  process_alone`, `an_idle_core_serves_the_work_list_without_waiting_
  for_ticks`. Huit mutations, huit tuées. L'équivalence des chemins
  rapide et lent (96 graines) tient sans retouche. **Sous QEMU** :
  seconde ligne `fast:` du scénario `boot`, 400 bascules directes sur 400
  pendant que la liste révoque 2 000 poignées (39 pas restaient après la
  série).
- **m3.** La ligne `fast: 200 round trips switched directly` annonçait
  200 allers-retours directs alors que le contrôle n'en exigeait que 300
  bascules sur 400 : elle dit maintenant le compte mesuré
  (`fast: <d> of 400 switches direct`).
- Manuel : la sonde `uaf:` de 0.6.11 est décrite dans la référence.

## 0.6.11 — 2026-12-12 · « L'appelant tient son `Endpoint` »

Relecture indépendante de 0.6.1 à 0.6.9, constat **C1 (critique)** :
usage après libération de l'`Endpoint`, introduit en 0.6.2 et présent
dans la version 0.6.6 publiée. **Les versions 0.6.2 à 0.6.10 portent ce
défaut.**

- **Le défaut.** `call` livrait à un receveur d'un processus mourant un
  message qui déplaçait la dernière poignée de l'`Endpoint` : la poignée,
  reçue par un mourant, était fermée ; le receveur quittait la file et
  relâchait la dernière référence ; le répartiteur rendait la référence
  du processus appelant, ce qui vidait la liste des objets à finir et
  rendait l'enregistrement au slab ; puis l'attente de l'appelant y
  inscrivait sa référence et sa place dans la liste des réponses —
  écriture dans un enregistrement libéré, rendu une seconde fois à la
  sortie de l'appelant. À la portée d'un processus sans privilège.
- **La cause, corrigée.** L'appelant prend sa référence à l'`Endpoint`
  dans `sys_call`, **avant la livraison**, tant que sa poignée garantit
  l'objet ; l'attente rendue (`Blocker::reply`) la porte et la cède à la
  liste des réponses en attente. Règle écrite dans le code : aucune
  adresse d'objet ne traverse un `drain` sans poignée de l'appelant que
  l'appel n'a pas pu fermer, ni référence portée par l'attente.
- **Le point aveugle des tests, fermé.** Les tests de l'hôte
  enchaînaient `sys_call` puis `thread_block` sans le `put` que le
  répartiteur fait entre les deux : aucun ne pouvait voir ce défaut.
  `Kernel::thread_block` n'est plus public ; la seule entrée est
  `Kernel::block_current(cpu, caller, t, b)`, qui rend la référence de
  l'appelant **puis** met le fil en attente. Le répartiteur
  (`kernel/src/dispatch.rs`) et les 37 attentes des tests de l'hôte
  (échanges aléatoires et explorateur compris) passent par elle.
- **Preuves.** Les deux tests du relecteur repris tels quels
  (`lib/cap/src/tests/review17.rs`), rouges avant, verts après ; l'issue
  de l'appelant (`PeerClosed` quand le démontage atteint le receveur) ;
  les 32 combinaisons de ce qui tient encore l'`Endpoint` quand
  l'appelant bloque. **Sous QEMU**, sonde `uaf:` du scénario `boot` : un
  vrai processus tente l'attaque (enfant tué avec un receveur en file,
  dernière poignée déplacée dans l'appel) ; sur le noyau d'avant, panique
  `cap: slot index and generation in range` ; après, `PeerClosed` et
  seize notifications neuves distinctes.
- **Revue des autres sites** du même motif (une référence rendue ou un
  `drain`, puis un accès à l'objet) : les 38 sites du noyau et de
  `basalte-cap` relus un par un, aucun autre défaut ; détail dans le
  rapport du jalon.
- README : section « Sécurité ».

## 0.6.10 — 2026-12-12 · « L'écran d'`init` »

Jalon 1.7, exigence E4 (tâche ajoutée avant l'`init` réel).

- **Noyau** : `objects::init` reçoit la description du tampon GOP du chargeur ; le tampon est dérivé de la racine des périphériques (`Memory` de genre `Device`, jamais de la mémoire vive ni d'une plage exclue), en écriture combinée, et `Kernel::install_framebuffer` le pose à l'indice 4 d'`init` avec `READ`, `WRITE`, `MAP` et `DUPLICATE`, puis ferme la poignée du noyau. Ligne `framebuffer: 1280x800, stride 1280, bgr at index 4` sur `q35`, ou `framebuffer: none (<raison>)` (adresse, largeur ou hauteur nulle, pas inférieur à la largeur, adresse non alignée, dérivation refusée), l'indice restant vide.
- **Registres de départ d'`init`** : `rdx` = largeur | hauteur << 32, `r8` = pas | format << 32 (0 : RGB, 1 : BGR), 0 et 0 sans tampon.
- **`basalte-cap`** : `install_framebuffer` (seul un `Memory` de genre `Device` est accepté : ni mémoire vive, ni image, ni racine des périphériques, ni objet d'un autre type ; `Busy` une seconde fois) ; la pose à un indice d'`init` est partagée avec la copie ACPI (`move_to_init_index`).
- **Sonde `framebuffer-rw`** dans l'`init` de test : géométrie cohérente avec la `Memory` de l'indice 4 et ses droits, projection par 512 pages au plus, premier et dernier pixels écrits et relus puis remis. `boot` attend la ligne du noyau et la sonde et interdit `framebuffer: none`.
- **Mutations** : sept (genre, type, `Busy`, droits, fermeture de la poignée sur l'hôte ; pose et géométrie sous QEMU), toutes tuées ; un test donne à une `Notification` l'octet de genre `Device` pour que le contrôle du type compte.
- **Plan** : tâche E4 ajoutée, tâches suivantes renumérotées (0.6.11 à 0.6.14). Référence, guide de l'utilisateur, README.

## 0.6.9 — 2026-12-11 · « Le manifeste d'`init` »

Jalon 1.7, tâche 2.

- **`basalte-manifest`** (`lib/manifest`, `no_std`, sans `unsafe`, aucune dépendance) : lecture du sous-ensemble texte (`text::parse`, à la construction seulement), `Manifest::validate` à erreurs nommées (clé ou genre inconnu, source absente de l'image, cycle d'`after`, relance absente ou hors bornes, quota sous le minimum du noyau, réserve dépassée, somme des `rest:` au-delà de 100 %, plus de 63 services, genre privilégié pour la bande `app`, cible qui ne reçoit pas) ; format binaire `BSLTMNFT` écrit par `write` et relu par `read`, qui revalide toute la table (jamais une panique) ; `RestartWindow` (fenêtre glissante) ; `StartWord` (mot de départ dans `rdi`) ; `rest_pages` (K7) ; `start_caps_needed` (V2 : capacités de départ qu'`init` garde pour relancer).
- **xtask** : `manifest::compile` (texte → binaire, relu comme `init` le fera) et `image_with` ; tests `manifest-errors`, une erreur nommée par cas. Compilé pour les tests seulement jusqu'à la tâche 3.
- **Tests** : 18 sur l'hôte et sous Miri (étape `miri-manifest` ajoutée d'elle-même à la porte, et à l'intégration continue), dont binaires corrompus et textes mutés par un générateur déterministe ; 9 dans xtask.
- **Mutations** : vingt-deux sur la validation, la lecture du binaire, la fenêtre de relance et le calcul V2, toutes tuées (le premier tour en laissait huit : tests ajoutés pour les contrôles que ni le texte ni un binaire simple n'atteignaient).
- **Plan** : écarts de la tâche 2 (mot de départ, quota minimal, compilation branchée à la tâche 3). README, guide du développeur.

## 0.6.8 — 2026-12-11 · « Les tables ACPI d'`init` »

Tâche 1 du jalon 1.7 : `init` reçoit une copie scellée de toutes les tables ACPI (exigence N10).

- **`basalte_acpi::enumerate`** : énumère la XSDT et la DSDT que désigne la FADT (`X_DSDT` d'abord, `DSDT` 32 bits sinon) ; chaque table est vérifiée (en-tête, longueur de 36 octets à 1 Mio, somme de contrôle, plage acceptée par le filtre de l'appelant) ; une table malformée, en double, au-delà de 64 tables ou de 4 Mio, ou refusée est sautée et nommée (`SkipReason`), jamais une erreur ni une panique ; seize sautées décrites, les suivantes comptées. RSDP et XSDT restent exigées comme pour `walk`.
- **Format de la copie** : en-tête `BSLTACPI` (version 1, nombre d'entrées), index de 32 octets par table (signature, adresse physique d'origine, décalage, longueur), puis les tables alignées sur 8. `CopyView::parse` la valide (en-tête, au plus 66 entrées, chaque table dans la copie après l'index) et la lit comme une `PhysicalMemory` : `walk` s'y applique tel quel, sommes de contrôle revérifiées. Onze tests sur l'hôte, dont des copies mutées qui ne paniquent jamais.
- **Noyau** : `apic::enumerate_tables` après `check_tables_kept`, filtre « pas dans une région `Usable` » (`acpi: table at <adresse> skipped (<raison>)`, `acpi: <n> more tables skipped`) ; `objects::init` écrit la copie dans une `Memory` anonyme de la racine par la projection physique (`apic::copy_tables`, tables relues par la fenêtre), puis `Kernel::install_acpi_tables` la scelle en entier, la pose à l'indice 7 et ferme la poignée du noyau : `acpi: 9 tables copied for init (9464 bytes)` sur `q35`. Toutes les tables copiées sont exclues de la racine des périphériques, et l'autotest essaie leur première et leur dernière page.
- **`DUPLICATE`** sur la copie et sur l'image de démarrage (indice 6) : `process_grant` l'exige, et `init` doit pouvoir les donner aux services qui les déclarent ; données, elles restent en lecture seule (test sur l'hôte).
- **Sonde `acpi-ro`** dans l'`init` de test : droits de l'indice 7, projection inscriptible refusée, copie validée et relue (APIC local à `0xfee00000`, DSDT présente).
- **Scénarios** : `boot` attend la ligne de copie et la sonde et interdit toute table sautée ; `acpi-reserved` attend aussi la copie, lue par la fenêtre ; nouveau `acpi-skip` (noyau `selftest-acpi-skip`, la MCFG tenue pour distribuable) : la table sautée est dite une fois, absente de la copie, démarrage complet. 50 scénarios, 40 variantes.
- **Mutations** : dix-huit sur l'hôte (sept dans `install_acpi_tables`, onze dans l'énumération et `CopyView`) et quatre sous QEMU (exclusion de la racine des périphériques, pose de la copie, ligne de table sautée, filtre), toutes tuées.
- **Porte de qualité complète ou en échec** (constat de Géode : un disque plein y rendait « vert » avec 94 résultats Miri sur 246) : `xtask/src/results.rs` vérifie la sortie de toute étape réussie — `test-host` et chaque étape Miri doivent conclure chacun des bancs annoncés (`running n tests` puis `test result: ok.` qui en compte `n`, aucun échec), une étape filtrée doit exécuter chacun des tests qu'elle nomme, `qemu-test` autant de scénarios qu'il en annonce ; sinon `étape <nom> : résultats incomplets (…)`. La voie affichée au fil de l'eau copie la sortie elle-même et garde ce qu'elle a lu : une écriture refusée (tuyau fermé, disque plein) tue l'étape et l'échoue en le disant. Toute panique de xtask (`println!` sur une sortie fermée, avec `panic = "abort"`) tue d'abord ses descendants : plus de cargo, Miri ni QEMU orphelins. Essai réel : sortie de `cargo xtask check` coupée à la fin de la première étape Miri, code 134 (abandon) et aucun processus restant. Un premier essai a fait échouer la porte sur `test-host` (« banc de tests annoncé sans bilan ») : les tests de xtask écrivaient la sortie de leurs étapes factices sur la vraie sortie standard, hors capture ; elle va désormais nulle part sous `cargo test`. Douze mutations de la garde, toutes tuées.
- **Plan** : écarts de la tâche 1 écrits (`DUPLICATE`, tables en mémoire distribuable sautées, exclusion de toutes les tables, scénario `acpi-skip`). Référence, guide du développeur et de l'administrateur, README.

## 0.6.7 — 2026-12-11 · « Deux dettes soldées avant `init` »

Ouverture du jalon 1.7 (`init`) : les deux dettes héritées du jalon 1.6, et le plan réaligné sur l'état réel du noyau.

- **Refus d'une poignée dans une réponse, prouvé sous QEMU.** Seul le sens de l'appel l'était (le sens de la réponse ne l'était que sur l'hôte). Dans le scénario `boot`, `pong` essaie de rendre une poignée à `ping`, dont le tampon neuf n'en accepte aucune : `reply` rend `AccessDenied`, la poignée reste chez `pong`, `ping` n'est pas réveillé ; `pong` répond sans poignée, puis `ping` en accepte une et la reçoit par la réponse suivante, droits intacts. Ligne `transfer: 4 handles refused, then moved, rights reduced; reply handle refused, then moved`. Mutation tuée : une réponse qui ignore ce qu'accepte le client fait échouer `boot` (`transfer: FAILED (reply not refused)`).
- **Contrôle « aucun C ».** Nouvelle commande `cargo xtask no-c`, étape `no-c` de `cargo xtask check` (après `fmt`, aussi dans `check --changed`) et de l'intégration continue (travail des lints) : `cargo tree --locked --workspace --edges normal,build,dev` pour l'hôte puis pour `x86_64-unknown-none` ne doit contenir ni `cc`, ni `cmake`, ni `bindgen`, ni `pkg-config`, ni crate `*-sys` venue du registre ou de git ; aucun fichier suivi en `.c`, `.h`, `.cc`, `.cpp`, `.cxx`, `.hpp`. Une crate du dépôt n'est pas refusée pour son seul nom (`basalte-sys`, l'enveloppe des appels système, en Rust). Hors du contrôle : la chaîne d'outils de l'hôte, QEMU, OVMF ; Galet a le sien. Quatre tests de `xtask`, six mutations tuées.
- **Plan du jalon 1.7 réaligné** (section « Réalignement sur l'état réel ») : versions (0.6.7 à 0.7.0), noms `basalte-*`, registres de départ (`rsi` déjà pris par le tampon de messages), exigences des autres projets à ce jalon (E4 géométrie du tampon GOP, E6 genres `boot-image` et `registry:`, E7 sortie définitive, K4 `rip` de la faute, K7 `quota = rest:<pourcentage>`, V2 `init` qui abandonne ce qu'il a donné), service `probes` pour les sondes des jalons 1.5 et 1.6.
- Documentation : référence (`cargo xtask no-c`, ligne `transfer:`), guide de l'administrateur (étape `no-c`, travail des lints), README (état, commande, versions publiées sous tag corrigées : 0.1.0 et 0.6.6), accueil du manuel, plan du jalon 1.6 (M3 éprouvé sous QEMU).

## 0.6.6 — 2026-12-11 · « La minuterie passe avant la tempête »

Relecture finale indépendante du jalon 1.6 : soupçons S1 et S2 instruits et corrigés ; version qui clôt la relecture du jalon 1.6, premier tag publié depuis 0.1.0.

- **S1 — tempête matérielle.** Instruite sous QEMU : `interrupt_trigger` (noyau de développement) prend un mode 2, ligne coincée qui se relève à chaque fin d'interruption pendant N battements (`basalte_sys::interrupt_trigger_stuck`) ; nouvelle ligne `irq-storm: stuck line held <n> interrupts, <t> ticks served, one signal` (au moins 100 interruptions, 123 664 sous KVM ; 20 battements servis pendant la tempête ; un seul signal jusqu'à l'acquittement). Avec la minuterie sur le vecteur 32, la tempête d'un vecteur plus haut ne finissait jamais (délai dépassé : mutation vérifiée). Défense : la minuterie passe au **vecteur 254**, au-dessus de toute la réserve des périphériques (33 à 249) et des interruptions entre processeurs (250 à 253, `LAST_FREE_VECTOR` = 253) ; test de l'hôte `the_timer_outranks_every_device_vector`. La porte limite déjà les réveils à un par acquittement. Écart assumé et écrit au plan : pas de masquage de la source par le noyau (configuration PCI et MSI-X au gestionnaire de périphériques de l'étape 2). `system_stats` page 1 rend aussi les interruptions de périphérique et les battements reçus (`basalte_sys::system_interrupt_counts`).
- **S2 — reprise d'un appel.** `basalte_trap::syscall_restart` (et `SYSCALL_VECTOR`, déplacé dans `basalte-trap`) : la réception à refaire ne recule `rip` de deux octets que depuis un cadre de `syscall` intact (vecteur, `rip` égal au `rcx` rangé, au moins 2) ; le répartiteur panique sinon ; test de l'hôte.
- Lignes de mesure de `cargo xtask test` : la ligne de la ligne coincée s'affiche sous le scénario.
- Documentation : guide du développeur (minuterie, reprise, état du jalon 1.6), référence (vecteurs, `interrupt_trigger`, `system_stats`, `irq-storm`), conception, plan (amendements S1, S2), README et accueil du manuel (relecture finale faite).

## 0.6.5 — 2026-12-11 · « Des preuves qui comptent juste »

Relecture finale indépendante du jalon 1.6 : constats M4, M5 et M6.

- **M4 — tests aléatoires étendus.** Les échanges aléatoires (`random_exchanges_…`) et le test différentiel du chemin rapide mêlent désormais des révocations par étiquette d'un pas (poignées de client étiquetées des enfants, appels faits par elles), une notification liée à chaque `Endpoint` (l'une signalée par la racine, l'autre par un vecteur dont la porte est jouée comme par le gestionnaire et `interrupt_ack`, via `gate_fire`, `gate_ack` et `interrupt_fired`) et des poignées d'`Endpoint` transférées ; cinq issues nouvelles exigées. Ils vérifient la propriété de la révocation à chaque pas (registre `Ledger`) : aucun appel fait par une poignée née avant le début d'une révocation qui la vise n'est livré après ce début ni répondu après sa fin ; à chaque fin, plus aucune poignée visée ne vit ; jamais `Busy` ; un appel congédié a perdu sa poignée ; toute poignée annoncée est installée. Bourrage de 72 poignées par `Endpoint` (révocations sur plusieurs tirages), filtre nul une fois sur quatre, poignée `RECEIVE` transférée réduite à `SEND`, poignées de client refaites et transférées : les quatorze mutations de la campagne de la révocation sont tuées par ces deux tests seuls (une seule avant le registre). Sur l'hôte : 96 graines (48 avant), test différentiel sur 128 graines (64 avant), 900 passages directs au moins (les notifications réveillent des receveurs qui auraient attendu un appel). Graines de Miri rechoisies par `pick_miri_seeds` (1064 et 4746, parmi 24 000 et 6 000 ; les poignées déplacées passent parmi les issues rares sous Miri).
- **M5 — explorateur.** Les tests des modèles exigent le nombre exact d'états et d'états de fin (84 et 3 ; 538 et 3 en SC, 783 et 3 en TSO ; sous Miri 31 et 2, 197 et 2, 290 et 2) au lieu d'« au moins une fin ». L'exploration x86-TSO du premier modèle est gardée et justifiée : le test vérifie qu'elle atteint exactement les états de SC (que des compare-échanges).
- **M6 — documentation.** Les deux points « À vérifier » du plan fermés (raccourci « soi » de l'ICR éprouvé par `irq-storm` ; coût d'IBPB répondu, cible de 1 µs manquée). Les points (a) et (b) l'ont été en 0.6.2, (d) était juste.
- Manuel (guide du développeur) et plan mis à jour.

## 0.6.4 — 2026-12-11 · « Le receveur choisit ce qu'il prend »

Relecture finale indépendante du jalon 1.6 : constat M3.

- **M3 — poignées imposées au serveur.** Chaque fil déclare dans son tampon (`BUFFER_ACCEPT`, octets 288 à 295, `basalte_abi`) combien de poignées il accepte dans le prochain message reçu, appel ou réponse, de 0 à 4 ; **0 dans un tampon neuf**. Un message qui en porte plus échoue chez son émetteur avec `AccessDenied`, avant tout effet (tables et comptes intacts) : refusé à `call` si le serveur attend, appelant en file réveillé avec l'erreur sinon (réception refaite), réponse refusée au serveur sans réveiller le client. `BUFFER_RUNTIME` passe à 296. Logique pure `basalte_msg::accepts`.
- Décision et coût écrits dans le plan (amendement 0.6.4 de « Transfert de poignées ») : la décision reste chez qui reçoit l'autorité, pas de quota par client ; une lecture d'un mot par livraison.
- Preuves : deux tests de l'hôte (refus à l'appel, en file, ouverture partielle à deux ; refus dans la réponse), test pur d'`accepts`, test aléatoire des échanges où un fil sur quatre refuse les poignées (nouvelle issue comptée, graines de Miri rechoisies : 19 et 112, test ignoré `pick_miri_seeds` qui les choisit) ; mutation « contrôle retiré » tuée. Ligne `boot` : `transfer: 4 handles refused, then moved, rights reduced` (`pong` refuse d'abord, puis accepte quatre) ; `init` déclare quatre poignées dans son tampon, le serveur de `peer:` une.
- Manuel (guide du développeur, référence : tampon de messages), conception, README et plan mis à jour.

## 0.6.3 — 2026-12-11 · « Le chemin rapide se compte »

Relecture finale indépendante du jalon 1.6 : constats I3 et M1.

- **I3 — chemin rapide prouvé pris.** Le noyau compte ses passages directs par cœur (`Kernel::thread_direct_switches`), lus par `system_stats` page 1 (`SYSTEM_STATS_SCHED`, nouvel argument `rdx` ; `basalte_sys::system_direct_switches`). Nouvelle ligne `boot` `fast: 200 round trips switched directly` (au moins 300 bascules directes sur 400 entre `init` et un serveur de même bande), ligne `ipc: direct switches <d> of 200000` d'`ipc-bench` (au moins 99 %), et `bench-trace` borne ses passages lents (au plus 100 sur 10 000 pour `call` et `reply_receive`). Des comptes, pas des durées : valables sans KVM. Mutation `set_fast_path(false)` : `boot`, `ipc-bench` et `bench-trace` échouent (avant : aucun scénario).
- **M1 — garde redondante de `wake_direct`.** Le contrôle « processus qui tourne » est retiré : la liste de travail non vide (un processus mourant y reste jusqu'à la fin de son dernier fil) refuse déjà le passage direct ; une assertion de développement le garde. Preuve R3 du relecteur rendue porteuse (`a_dying_receiver_is_refused_by_the_work_list_alone` : file vide, seule la liste refuse ; retirer `tick_quiet` le fait échouer). Effet de bord mesuré et borné par un test : un démontage coupe le chemin rapide de tout le cœur le temps de son service (22 battements pour 600 poignées), pas au-delà ; le limiter au fil concerné casserait l'équivalence avec le chemin lent (documenté).
- Manuel (guide du développeur, référence), conception et plan (amendement 0.6.3) mis à jour.

## 0.6.2 — 2026-12-11 · « La révocation coupe aussi les appels, et ne laisse rien filer »

Relecture finale indépendante du jalon 1.6 : constats I1, I2 et M2.

- **I1 — appels d'une poignée révoquée.** `endpoint_revoke` annule désormais les appels faits par une poignée visée : en file comme livrés et en attente de leur réponse, l'appelant est réveillé avec `InvalidHandle` ; la réponse d'un serveur à un appel annulé rend `BadState`. Avant, un appel en file d'un client révoqué était livré ensuite avec l'étiquette révoquée (confusion d'identité possible si l'étiquette était réattribuée). Droits et étiquette de la poignée de l'appel notés dans le fil (`T_CALL_RIGHTS`, `T_LABEL`) ; appelants en attente de réponse chaînés dans une liste de l'`Endpoint` (`E_REPLY_WAIT`, chacun la tenant ; `E_SIZE` 128, `T_SIZE` + 16) ; trois phases bornées (poignées, file, réponses), un curseur, 64 entrées par appel ; un appel visé en tête de file n'est plus livré pendant la révocation (réception refaite).
- **I2 — poignée visée créée pendant la révocation.** Refusée (`Busy`) : duplication, `process_grant`, transfert par message, réduction par masque comprise (vérifié pour tout le plan avant tout effet). Avant, une telle poignée, posée « devant le curseur », échappait à la révocation quand le curseur était retombé à 0 par une fermeture extérieure, et la révocation se déclarait finie. L'insertion sous le curseur est retirée de `fill` : la tête suffit, rien de visé n'y entre.
- **M2 — révocation abandonnée.** Elle appartient à l'`Endpoint` : un autre filtre la fait avancer d'un pas et rend `rsi` = 1, puis commence la sienne ; `endpoint_revoke` ne rend plus jamais `Busy`, et tout détenteur de `MANAGE` achève la révocation d'un révocateur mort.
- Preuves : tests rouges du relecteur R1 et R2 versés dans `lib/cap/src/tests/revoke.rs` (verts désormais), six tests nouveaux, dont une propriété aléatoire (40 graines de 1 500 pas sur l'hôte, une de 300 sous Miri) : « fini » veut dire plus rien de visé (poignée, appel en file, réponse en attente) ; aucun appel visé livré après le début, aucune réponse après la fin. Invariants des échanges aléatoires étendus à la liste des réponses (références de l'`Endpoint`, liens). Quinze mutations ciblées : quatorze tuées, une équivalente (curseur comparé à une case dans une phase où il désigne un fil), retirée.
- Ligne `boot` : `revoke: 4 handles closed (1 queued), 1 queued call cancelled` (un appel en file annulé sans rien livrer, une création visée refusée entre deux reprises d'une révocation longue).
- Manuel (guide du développeur, référence), conception (Précisions du jalon 1.6), README et plan (« Révocation par étiquette », amendé) mis à jour.

## 0.6.1 — 2026-12-11 · « Galet 0.1.3, qui lit Basalte 0.6.0 »

- `galet.rev` recalé sur Galet 0.1.3 (`16c979a`) : ses cinq dépendances `basalte-*` sont épinglées sur Basalte 0.6.0 (`d09f6c3`) au lieu de 0.5.16 ; aucun changement du chargeur ni du protocole de démarrage (les cinq crates sont identiques entre les deux révisions). Porte de Galet verte avec le vrai noyau 0.6.0 (21 scénarios), intégration continue de Galet verte.
- Pendant cette intégration continue de Galet, un premier passage a échoué hors du code : `apt-get update` du runner Ubuntu refusé par une source tierce préinstallée (`packages.microsoft.com`, 403) ; relancé, il est passé.

## 0.6.0 — 2026-12-11 · « Jalon 1.6 clos : les processus se parlent »

- Jalon 1.6, tâche 8 : clôture. Tâches 1 à 7 livrées de 0.5.6 à 0.5.27 (messages, transfert de poignées, chemin rapide, `PeerClosed`, notifications liées et interruptions livrées, révocation par étiquette, banc `ipc-bench`) ; tâches 1 à 4 relues ; relecture finale indépendante à venir, le tag viendra après elle.
- Guide du développeur : « Ce que le jalon 1.6 ajoute », nouvelle section « Messages et interruptions » avec la figure 8 (un appel et sa réponse par le chemin rapide), inventaire de ce qui reste dans le noyau (console COM1, son journal ; `debug_write` et `isa-debug-exit` en développement seulement ; IOAPIC masqué ; MADT et MCFG seules lues ; `init` seul chargé ; aucun pilote PCI) ; jalon 1.6 marqué fait.
- Référence : section « Messages : mot `info`, tampon, erreurs » (bits du mot `info`, zones du tampon, erreurs par étape) ; `PeerClosed`, `TimedOut` et `NotSupported` décrits tels qu'ils sont servis (ils disaient « prévu »).
- Conception (copie de Basalte) : précisions du jalon 1.6 en 4.2, chiffre mesuré en 4.3, appels 41 et 73 en 4.4, sortie de `boot` en 6.1, jalon fait en 6.2, obligations tenues en 6.3.
- Accueil et guide de l'utilisateur : jalons 1.1 à 1.6 faits, ce que les messages permettent aujourd'hui.
- README refait : état honnête (jalon clos, relecture finale à venir, cible manquée), ce qui rend le projet intéressant, messages et interruptions parmi ce qui fonctionne.
- `basalte_msg::buffer_deadline` retiré : sans appelant (le noyau lit l'échéance de `reply_receive` dans la trame du tampon), comme le demandait la relecture du jalon (M7) ; le test des zones du tampon vérifie toujours que `write_installed` ne touche pas l'échéance.
- Guide du développeur : mesure d'`ipc-bench` sur l'intégration continue de 0.5.27 (Intel Xeon 6975P-C, KVM) : 1 521 ns, 1 786 ns isolé, sous la borne de 5 000 ns.
- Plan amendé : tâches 5 à 8 faites, taille relevée (`kernel/` + 659 lignes nettes depuis 0.5.4, borne de 1 000 tenue).

## 0.5.27 — 2026-12-11 · « Banc de l'aller-retour, cible manquée et bornée »

- Jalon 1.6, tâche 7. Fonctionnalité `ipc-bench` du noyau : `init` reçoit `rdi` = 5 et les protections actives aux bits 8 à 10 (isolation, PCID, IBPB) ; client `init`, serveur enfant de même bande en `reply_receive` ; 1 000 appels de chauffe, puis 100 000 appels de 8 octets sans poignée, chacun encadré par `lfence; rdtsc` dans l'anneau 3, convertis en ns par `clock_now` lu avant et après ; médiane ; chaque réponse contrôlée ; puis 1 000 poignées étiquetées vidées par `endpoint_revoke`, coût par poignée.
- Scénarios `ipc-bench` (`test-kpti-off`) et `ipc-bench-kpti` (`test-kpti-on`), seuls sur le banc ; la ligne `ipc:` doit écrire le mode forcé, `spec: cost …` le prix de chaque primitive.
- Mesure (KVM, Intel Core Ultra 9 285H, profil d'énergie « performance », charge 5 à 6, neuf passages par mode) : **1 502 ns** sans isolement (1 438 à 1 518), 1 839 ns isolé (1 743 à 1 951) ; `endpoint_revoke` 6 ns par poignée (9 isolé). **Cible de moins de 1 µs déclarée manquée** (IBPB gardé, décision de 0.5.23 ; la piste de l'horloge sans division sur 128 bits a été tentée et livrée en 0.5.23, 1 473 → 1 392 ns sur `bench`).
- Le banc vérifie à la place, sous KVM, une borne réaliste avec marge, et l'écrit quand elle est franchie : `IPC_BENCH_BOUNDS_KVM`, aller-retour sous 5 000 ns, révocation sous 100 ns par poignée, démarrage sous 100 ms (`check_ipc_bench`, testé).
- Mutations sous QEMU, toutes tuées : mode d'isolation mal écrit (mot, bit), mesure nulle, nombre d'appels, révocation non divisée par le nombre de poignées, et la borne `IPC_BENCH_BOUNDS_KVM` abaissée à 1 000 ns.
- Suite : 49 scénarios, 39 variantes compilées. Guide du développeur (tableau des coûts, chiffre de référence), référence (lignes `ipc:`), plan amendé.

## 0.5.26 — 2026-12-11 · « Révocation par étiquette, bornée et reprise »

- Jalon 1.6, tâche 6 (N15). `endpoint_revoke(ep, masque, valeur)` (41, `MANAGE`) vide toute poignée de l'`Endpoint`, dans toutes les tables, qui porte `SEND` sans `RECEIVE` ni `MANAGE` et dont `étiquette & masque == valeur` (`basalte_msg::revoked`) ; les poignées de serveur ne sont jamais visées.
- Écart au plan, écrit dans le plan : travail **borné et repris** au lieu d'un parcours en un appel. Dès le premier appel, le filtre est posé sur l'`Endpoint` (`FLAG_REVOKE_TAG`, `E_REVOKE_MASK`, `E_REVOKE_VALUE`) et `find` ne trouve plus aucune poignée visée ; chaque appel examine au plus `DESTROY_STEP` (64) cases depuis un curseur (`E_REVOKE_CURSOR`) et rend `rsi` = 1 s'il reste à faire ; `basalte_sys::endpoint_revoke` recommence jusqu'à la fin. Un autre filtre pendant ce temps : `Busy`. Une case retirée par un autre chemin fait avancer le curseur ; une poignée créée pendant la révocation est posée devant lui et examinée.
- Une poignée qu'un appel en file transporte est vidée comme les autres : la livraison de l'appel échoue ensuite (`InvalidHandle` pour l'appelant, réception refaite).
- Cinq tests de `basalte-cap` (`tests/revoke.rs` : droits et filtre, toutes les tables et l'appel en file, révocation longue bornée et reprise, `Endpoint` détruite ou détenteur tué en route) ; ligne `revoke: 3 handles closed (1 queued)` dans `boot` et les modes KPTI (deux processus, une poignée transportée par un appel en file, voisine d'une autre étiquette et poignée du serveur gardées).
- Mutations de `basalte-cap` : 10 tuées sur 11 au premier passage (filtre caché de `find`, curseur, insertion devant le curseur, `Busy`, drapeau effacé, pas borné, `MANAGE`, compte, serveur épargné) ; celle du filtre d'étiquette survivait (son script est perdu), récrite et tuée, puis 5 de plus sur le filtre (`revoke_targets` : étiquette, masque des droits, masque et valeur inversés ; `Busy` sur le seul masque ; pas de 65 cases), toutes tuées ; 2 sous QEMU (reprise oubliée, total de l'enveloppe), tuées.
- Guide du développeur et référence (appel 41, ligne `revoke:`), plan amendé.

## 0.5.25 — 2026-12-11 · « Interruptions livrées, notifications liées »

- Jalon 1.6, tâche 5. `notification_bind` (51) lie une notification à une `Endpoint` : `receive` rend ses bits avant tout appel en file (`info` = `NOTIFICATION`, bits dans l'étiquette), `wait` sur une notification liée rend `BadState`, `notify` réveille d'abord un receveur de l'`Endpoint` liée, la fin de l'une délie l'autre.
- `interrupt_bind` (61), `interrupt_ack` (62) : chaque interruption d'un vecteur lié signale ses bits, puis plus rien jusqu'à l'acquittement ; une interruption reçue entre-temps est signalée dès l'acquittement. Porte d'un vecteur en un seul mot changé par compare-échange (`basalte_msg::Gates` : libre, armée, signalée, en attente) au lieu des deux atomiques du plan, que l'explorateur prend en défaut même en cohérence séquentielle (écart écrit dans le plan).
- Réveil différé : le gestionnaire (ni verrou, ni allocation) marque le vecteur servi ; le noyau livre sous son verrou à la sortie d'une interruption de périphérique venue de l'anneau 3 et à chaque tour de l'élection.
- Obligation du jalon 1.6 (conception 6.3) : un vecteur sans objet lié, jamais lié ou rendu à la réserve (`Machine::free_vector`), a sa porte libre ; ses interruptions sont comptées parasites, jamais signalées. Le contrôle du démarrage envoie trois interruptions au premier vecteur : libre, armé, rendu.
- `interrupt_trigger` (73, noyau de développement) : auto-IPI par l'ICR, aussitôt (0) ou au prochain repos du cœur (1).
- Nouvelle crate `basalte-interleave` (sans dépendance, sans `unsafe`) : explorateur exhaustif d'entrelacements en cohérence séquentielle et en x86-TSO (tampons d'écritures, lecture de ses propres écritures, opérations verrouillées et `mfence`), invariant, interblocage, condition de fin. Modèles de `basalte-msg` : porte contre acquittement, réveil différé contre attente, et leurs variantes fausses, rejetées. Étape `miri-interleave` dans `check` et la CI.
- Ligne `notify: interrupt woke server` dans `boot` et les modes KPTI (serveur réveillé dans `reply_receive`, signal retenu jusqu'à l'acquittement, livraison à la sortie de l'appel, vecteur repris sans rien de l'ancien, interruption reçue au repos livrée par l'élection) ; scénario `irq-storm` (10 001 déclenchements, un signal au plus par acquittement, aucun perdu) ; 47 scénarios.
- Mutations : 16 sur `basalte-cap`, 12 sur l'explorateur, 9 sous QEMU, 7 sur le vecteur libre, toutes tuées.
- Dépôts transférés vers l'organisation `silex-forge` : adresses `yrbane/basalte`, `yrbane/galet`, `yrbane/silex` remplacées par `silex-forge/…` (manifeste `repository`, workflow, xtask, README, manuel, conception ; entrées passées de ce journal et citations d'erreurs laissées telles quelles). Galet est cloné par défaut depuis `https://github.com/silex-forge/galet.git` (public) au lieu de SSH.
- `galet.rev` recalé sur Galet 0.1.2 (`e627090`), qui lit Basalte par HTTPS ; `xtask` reconnaît une crate `basalte-*` encore prise d'un dépôt git quelle que soit son adresse (SSH jusqu'à Galet 0.1.1, HTTPS depuis), testé avec les deux.

## 0.5.24 — 2026-12-11 · « Galet construit sans la source git de Basalte »

- Première intégration continue avec les scénarios QEMU et `cargo xtask dist` (dépôts publics depuis 0.5.23) : échec avant tout démarrage, `cargo update --offline` du clone de Galet ne pouvait pas charger `ssh://git@github.com/yrbane/basalte.git` (« you are in the offline mode ») : cargo charge la source qu'un `[patch]` remplace, et la machine neuve n'avait ni son cache ni clé SSH. Reproduit en local avec un `CARGO_HOME` vide et le cache de Galet retiré.
- Correction à la racine : `xtask` récrit le `Cargo.toml` du clone (`galet::local_manifest`) ; chaque dépendance `basalte-<dossier>` y devient un chemin vers `lib/<dossier>` de cet arbre, plus aucun `--config patch…` (`patch_args` retiré). Le verrou est mis à jour sans `--offline` (les crates de crates.io de Galet, comme `uefi`, doivent être résolues sur une machine neuve ; la construction les télécharge de toute façon). Test écrit d'abord : `every_basalte_crate_of_galet_becomes_a_path_to_this_tree` (récriture, idempotence, autre racine). Vérifié : `cargo xtask build` puis le scénario `boot` depuis un `CARGO_HOME` vide.
- README et guide du développeur (construction de Galet).

## 0.5.23 — 2026-12-11 · « Horloge sans division, cible de l'aller-retour déclarée manquée »

- Jalon 1.6, partie C, clôture. Décision : IBPB est gardé (la sécurité passe avant la performance) ; une seule piste de plus, bornée, qui ne touche à aucune protection.
- Lecture de l'horloge sans division sur 128 bits : `basalte_sched::TscScale` précalcule la réciproque de la fréquence du TSC (division d'un mot double par un mot à diviseur fixe, Möller et Granlund 2011, algorithme 4) ; la conversion se fait ensuite par deux multiplications et au plus deux corrections, avec exactement le résultat de `elapsed_ns` (arrondi à l'inférieur, saturation, 0 pour une fréquence nulle). Le noyau la range à `wallclock::set_base` et s'en sert à l'entrée de chaque appel (temps compté du fil) et pour l'horloge monotone (battement présent noté par `call` et `reply_receive`, `clock_now`).
- Test écrit d'abord : `the_reciprocal_conversion_equals_the_division_on_the_whole_range` compare à la division sur 128 bits les fréquences 0, 1, puissances de deux et voisines, extrêmes, avec les cycles extrêmes et ceux qui encadrent le seuil de saturation, puis 2 000 000 tirages (2 000 sous Miri) sur toute la plage et juste autour des multiples où l'arrondi change. Mutations, toutes tuées (`mut/c-recip.log`) : chacune des deux corrections retirée, contrôle de débordement du décalage retiré, contrôle du mot haut retiré, réciproque décalée de un, fréquence nulle qui rend 1.
- Mesuré (KVM, Intel Core Ultra 9 285H, QEMU fixé sur le cœur 2, médianes de `bench` et `bench-trace` ; profil d'énergie relevé par `powerprofilesctl get` à chaque mesure, jamais changé par la mesure ; il est passé de « power-saver » à « performance » pendant la clôture, la référence a été refaite) : en power-saver (cinq passages, charge 5 à 6), aller-retour 2 620 ns (2 617 à 2 636) avant, 2 519 ns (2 502 à 2 526) après, −101 ns, `lock` 155 → 130 ns et `service` 325 → 299 ns par passage de `call` ; en « performance » (neuf passages, charge 12 à 13), 1 473 ns (1 271 à 1 515) avant, 1 392 ns (1 352 à 1 494) après, −81 ns, `lock` 89 → 77 ns et `service` 188 → 171 ns.
- Cible de moins de 1 µs **déclarée manquée** selon la règle du plan (aucune protection retirée pour l'atteindre). Coûts par aller-retour en « performance » (0.5.23) : travail du noyau ≈ 463 ns, IBPB ≈ 301, `CR3` ≈ 152, état étendu ≈ 145, MSR de bases ≈ 108, cache de PCID ≈ 47, RSB ≈ 34, sélecteurs et vues ≈ 1, `verw` absent ; mode isolé + ≈ 442 ns (`bench-kpti` 1 834 ns) ; en power-saver, environ 1,8 fois plus. Sans IBPB, ≈ 1 090 ns en « performance » : la cible ne tient pas même sans lui. Tableau dans le guide du développeur et le plan du jalon.
- Dépôts `yrbane/basalte` et `yrbane/galet` rendus publics (décision de l'utilisateur) : l'intégration continue clone Galet par HTTPS et lance désormais les scénarios QEMU et `cargo xtask dist` (sautés de 0.5.16 à 0.5.22) ; commentaire du workflow, README et guide de l'administrateur mis à jour (plus de « dépôt privé »). Miri reste aux tags et à la demande.
- README, plan du jalon, guide du développeur et de l'administrateur.

## 0.5.22 — 2026-12-11 · « FS_BASE et KERNEL_GS_BASE écrites seulement si elles changent »

- Jalon 1.6, partie C, première optimisation de l'aller-retour (une à la fois, mesurée avant et après). La décomposition de 0.5.18 donnait `FS_BASE` et `KERNEL_GS_BASE` à environ 100 ns chacune par passage (`wrmsr` 96 ns, `rdmsr` 44 ns : `trace: cost`). `context::switch_to` lit désormais chaque MSR et ne l'écrit que s'il diffère de la valeur voulue (base du fil, 0) : l'état à la sortie est exactement celui de l'écriture inconditionnelle, quoi qu'ait fait le fil précédent ; aucune protection retirée.
- Test écrit d'abord : `context::self_test` au démarrage (avant `entry: ok`) pose des valeurs anciennes égales et différentes dans les deux MSR, appelle `set_bases`, vérifie la valeur voulue et panique sinon. Mutations, toutes tuées (le scénario `boot` panique) : écriture de `FS_BASE` retirée, de `KERNEL_GS_BASE` retirée, chacune des deux comparaisons inversée. Sans cet autotest, la mutation qui retire l'écriture de `KERNEL_GS_BASE` survivait : aucun fil ne peut aujourd'hui y laisser une valeur non nulle.
- Mesuré (KVM, Intel Core Ultra 9 285H, profil d'énergie « power-saver », QEMU fixé sur le cœur 2, autres agents sur les cœurs 8 à 15, charge 8 à 9 ; cinq passages de `bench` et de `bench-trace`, médianes) : aller-retour 2 805 ns (2 804 à 2 814) avant, 2 624 ns (2 602 à 2 643) après, soit −181 ns ; par passage de `call`, `fs_base` 154 → 100 ns et `gs_base` 143 → 89 ns (marque de 45,7 ns comprise). Les chiffres de ce profil d'énergie sont environ 2,2 fois ceux du profil normal (1 204 ns en 0.5.10) : ils se comparent entre eux.
- Guide du développeur.

## 0.5.21 — 2026-12-11 · « Scénarios sans délai ni horloge murale »

- Relecture indépendante du jalon 1.6, M4 : la borne haute de `timeout:` (60 ms d'horloge murale pour une échéance de 30 ms) échouait sous la charge de l'hôte sans défaut du noyau. Elle compte désormais les battements de la minuterie reçus pendant le repos du cœur (`system_stats`, `idle_timer_wakes`) : au plus 30 ms / 10 ms + 2 (fraction du battement de départ, un battement de retard), au moins 1 (le cœur s'est bien reposé). La charge de l'hôte ne peut que réduire ce compte (QEMU privé de processeur saute des battements). La borne basse (jamais avant l'échéance) reste sur l'horloge. Mutation : échéance de `receive` servie 3 battements en retard → `timeout: FAILED (late)`. Le battement exact (ni avant, ni après) reste prouvé par le test de l'hôte `a_receive_deadline_times_out_and_leaves_the_queue`.
- M5 : dans `peer:`, l'appel qui suit la mort du serveur (plus aucun détenteur de `RECEIVE`) est fait par un fil auxiliaire attendu avec échéance : un appel mis en file au lieu d'être refusé donne `peer: FAILED (call not refused)` au lieu du seul délai de 60 s du scénario. Mutation (cas (b) de `PeerClosed` retiré de `call`) : tuée par cette ligne.
- M6 : vérifié, déjà corrigé en 0.5.9 : `retry_check` ne fait que des réceptions sans attente, répétées jusqu'à l'état observable (appel en file, résultat du fil appelant), sans hypothèse sur les battements.
- M7 : `take_slot_pages` parcourt exactement les pages des cases neuves que `slot_room` a comptées et débitées (`slot_room` rend aussi leur nombre) au lieu des pages de `n` cases (sans effet observable : avec 64 cases par page et `n ≤ 4`, aucune page de plus n'était prise ; la mutation qui revient à `n` est équivalente). Hypothèses mono-cœur (cœur 0 codé en dur dans `dismiss_one`, `close_endpoint`, `thread_finished`, désignation du passage direct valable sous le verrou unique) listées dans le plan au jalon 1.8. Code de `basalte-msg` encore sans appelant (`pending`, `Pending`, `revoked`, `NOTIFICATION_INFO`) : gardé pour les tâches 5 et 6 du jalon, qui le branchent (notification liée, révocation par étiquette) ; retiré s'il ne l'est pas tel quel.
- Durée de Miri : depuis 0.5.20, l'entrelacement aléatoire des messages (`miri-cap-exchange`) photographiait l'état après chaque pas pour un récepteur qui le jetait (2 067 s au lieu de 681 s) ; la photographie n'est plus prise que pour le test différentiel (`sink` facultatif).
- Plan du jalon, manuel de référence.

## 0.5.20 — 2026-12-11 · « Le passage direct attend le battement dû »

- Relecture indépendante du jalon 1.6, M1 : le passage direct pouvait faire passer un fil moins prioritaire devant un fil plus prioritaire dont l'échéance était due au battement présent, pas encore servi (inversion de priorité d'au plus un battement) : il était équivalent à `thread_pick`, pas à `run_next`, qui sert le battement avant d'élire. Le répartiteur note désormais le battement présent à l'entrée de `call` et de `reply_receive` (`set_present`) ; `wake_direct` n'est pris que si `serve_tick` de ce battement n'aurait rien fait (`tick_quiet`) : roue des échéances et roue des recharges servies jusqu'à lui (une roue arrêtée à sa borne est restée en deçà), liste de travail vide (`reap_pending`, partagé avec `reap`). L'horloge des budgets n'est pas lue : `thread_tick` la pose avant d'avancer les roues, elle ne peut être en deçà d'elles (assertion de débogage).
- Tests de l'hôte écrits d'abord : échéance due d'un fil de la bande 0 au battement présent non servi ; échéances laissées par la borne `WAKE_STEP` (W de la bande 0 inscrit avant 64 fils de la bande 2) ; recharges laissées par la borne `REFILL_STEP` (groupe de la bande 0 épuisé avant 64 autres) : dans les trois cas, chemin lent et chemin rapide élisent le même fil. Mutations, toutes tuées : chaque condition de `tick_quiet` retirée (roue des échéances, roue des recharges, liste de travail), `tick_quiet` retiré de `wake_direct`, chaque terme de `reap_pending` retiré (processus, mémoires, révocations, congés).
- M2 et M3 : le test différentiel compare au vrai chemin lent (`serve_tick` du battement présent puis élection), pas à la seule élection ; enfants à budget serré (10 ms par 100 ms) comptés avant chaque appel ; battements parfois laissés à servir ; les deux chemins jouent en même temps dans deux fils liés par un canal d'une place : un seul état en vol au lieu de toute la trace (≈ 570 Mo). Hôte : 64 graines de 2 000 pas, 1 236 passages directs (257 avant), 4 032 appels à battement non servi. Miri : graine 392, 200 pas, 14 passages directs et 4 appels à battement non servi, 609 s seul (étape `miri-cap-fastpath`, à côté des autres ; 590 s pour l'ancien différentiel).
- Plan du jalon amendé (chemin rapide, point (3)) ; guide du développeur.

## 0.5.19 — 2026-12-11 · « Un tampon de messages reste dans sa fenêtre »

- Correctif critique (relecture indépendante du jalon 1.6, C1). Un tampon de messages déclaré sur une fenêtre n'était borné qu'à la taille de la **source** : `back_frame` ajoutait l'indice demandé au décalage de la fenêtre sans le comparer aux pages de la fenêtre. Un enfant qui ne tenait qu'une fenêtre de la page 1 d'une mémoire de 4 pages déclarait son tampon « page 2 » et obtenait la page 3 de la source : il la lisait par `call` et l'écrivait par `reply` (et la zone des poignées installées). `message_page = u64::MAX` faisait déborder l'addition : panique du noyau en profil de test, retour à la page 0 de la source en `--release`.
- `back_frame` contrôle désormais l'indice contre les pages de l'objet lui-même (fenêtre comprise), le masque (Spectre v1), rapporte la fenêtre à sa source par une addition vérifiée, puis contrôle et masque de nouveau contre la source. Tous ses appelants en profitent : déclaration du tampon (`thread_create`, `thread_set_messages`), `back_page` (autotests du noyau), faute de page d'une projection, sceau. Audit des autres calculs fenêtre/source (dérivation d'une fenêtre de fenêtre, projection, `protect`, `unmap`, futex, pages paresseuses) : chacun part d'une plage déjà bornée par `sub_range` sur l'objet désigné ; rien d'autre à corriger.
- Tests de l'hôte et de Miri écrits d'abord (`lib/cap/src/tests/window.rs`, repris des preuves de la relecture) : pages 1, 2, 3, 4, `u64::MAX` et `u64::MAX - 1` d'une fenêtre d'une page refusées sans rien prendre, échange par la page 0 sans toucher au secret de la page 3 ; aucune trame au-delà d'une fenêtre ou d'une fenêtre de fenêtre ; propriété aléatoire (300 tours, 12 sous Miri) : ni `back_frame`, ni la déclaration d'un tampon, ni une projection suivie d'une faute n'atteignent une trame hors de la fenêtre. Mutation (ancien `back_frame`) : les trois tests échouent.
- Scénario `boot` : ligne `window: buffer outside its window refused`, prouvée depuis un vrai processus enfant (qui ne tient que la fenêtre) ; avec l'ancien `back_frame`, `window: FAILED (buffer outside its window accepted)`.
- Manuels de référence et développeur.

## 0.5.18 — 2026-12-10 · « Aller-retour mesuré et décomposé »

- Jalon 1.6, partie C, étape 1 : instrumenter avant d'optimiser. `init` (fonctionnalité `bench`) mesure aussi l'aller-retour d'un message : il appelle (8 octets, sans poignée) un enfant de même bande en `reply_receive`, qui répond le mot reçu plus 1, contrôlé à chaque retour ; ligne `bench: ipc round trip <n> ns` (minimum de dix tranches de 1 000 appels, comme les autres mesures), exigée par les scénarios `bench*` (`BENCH_IPC_LINE`).
- Nouvelle fonctionnalité du noyau `bench-trace` (implique `bench`) : des marques `lfence; rdtsc` le long du chemin d'un passage (répartiteur, verrou, service, mise en attente, bascule, `CR3`, état étendu, sélecteurs, `FS_BASE`, `KERNEL_GS_BASE`, vues, IBPB, RSB) cumulent le temps de chaque segment pour l'appel nul, `call` et `reply_receive` ; après la fin d'`init`, `trace: mark …` (prix d'une marque, compris dans chaque segment), `trace: cost …` (`rdtsc` avec et sans `lfence`, `rdmsr` et `wrmsr` de `FS_BASE` et `KERNEL_GS_BASE`) et une ligne `trace: <genre> …` par genre. Rien n'est compilé sans la fonctionnalité (macro `trace_mark!`).
- Scénarios `bench-trace` et `bench-trace-kpti` (46 scénarios ; seuls sur le banc) ; tests xtask écrits d'abord. `clippy-kernel` (et l'intégration continue) compile désormais avec `bench-trace`, qui couvre aussi `bench`.
- `cargo xtask test` montre sous la ligne d'un scénario réussi ses lignes de mesure (`spec: cost`, `bench:`, `trace:`, `ipc:`), décalées de deux espaces : les chiffres se lisent sans relancer QEMU à la main.
- Relevé (KVM, Intel Core Ultra 9 285H, profil d'énergie « quiet » sur batterie, QEMU sur un cœur rapide fixé, autres agents sur les cœurs 8 à 15, charge 9) : aller-retour 2 692 à 2 710 ns sans isolation des tables (`bench`, `bench-flat`), 3 392 ns isolé ; appel nul 210 à 214 ns ; IBPB 237 ns. Ce profil d'énergie ralentit tout d'un facteur 2,2 environ par rapport aux relevés précédents (appel nul 93 ns en 0.4.54, aller-retour 1 204 ns en 0.5.10) : les chiffres d'un même jour se comparent entre eux. Décomposition d'un passage `call` (marque de 45,7 ns retirée de chaque segment) : IBPB 257 ns, verrou et temps compté 101 ns, service 204 ns, `CR3` 123 ns, état étendu 123 ns, `FS_BASE` 107 ns, `KERNEL_GS_BASE` 93 ns, préparatifs 55 ns, PCID 42 ns, RSB 30 ns, entrée 36 ns, mise en attente 22 ns.
- Manuels de référence, développeur et administrateur.

## 0.5.17 — 2026-12-10 · « Miri plus court : états comparés, projections à part »

- Jalon 1.6, partie B. Mesure d'abord (horloge virtuelle de Miri, 20 pas) : dans le test différentiel du chemin rapide, `state_digest` prenait 78 % du temps (empreinte mot à mot de la mémoire simulée ≈ 3,7 s par pas, écriture en texte des deux roues de 256 cases ≈ 1,5 s), les invariants 2 %.
- `basalte_slab::sim::SimMachine::snapshot` remplace `digest` : photographie (trames prises et leur contenu, ordre des trames libres, plages déclarées) comparée par `==`, faite de copies de blocs, primitives sous Miri ; sans collision possible. Test écrit d'abord (mot d'une trame prise, ordre des libres, plage déclarée, trame rendue).
- Test différentiel : l'état comparé après chaque pas est une structure (`State` : mémoire, files, roues, horloges, listes du démontage, compte, fil courant, événements), mêmes champs qu'avant, comparée par égalité ; `basalte_sched::Wheel` dérive `PartialEq` et `Eq`. Même graine (15) et mêmes 100 pas sous Miri. Mutation tuée : valeur d'attente faussée sur le seul passage direct → « états différents au pas 153 ».
- `miri-cap-fastpath` : environ 1 300 s virtuelles de Miri ramenées à 410 s (361 s réelles, seul, sur 8 cœurs chargés).
- `miri-cap` mesurée test par test (`--report-time`, 2 263 s en série) : `unmap_cuts_at_its_stop_not_at_the_end_of_the_range`, qui remplit la table des 4 096 projections, en prenait 585 s ; il a sa propre étape `miri-cap-unmap` (`MIRI_ALONE`, intégration continue comprise ; test xtask du workflow rouge d'abord).
- Manuels administrateur, référence et développeur.

## 0.5.16 — 2026-12-10 · « Le chargeur part dans Galet »

- `boot/` (chargeur UEFI), `lib/bootmenu` et `test/testos` quittent Basalte : ils forment Galet, dépôt à part (historique conservé, version 0.1.0, crates `galet`, `galet-bootmenu`, `galet-testos`). Le protocole de démarrage reste défini ici (`basalte-arch`, `basalte-boot-info`, `basalte-elf`, `basalte-paging`, `basalte-tsc`) ; Galet en dépend par une révision git épinglée.
- `galet.rev` (40 chiffres hexadécimaux) épingle la révision de Galet que le banc construit ; source : `BASALTE_GALET_SOURCE` si posée, sinon le dépôt frère `../galet` s'il existe, sinon l'URL git. Clone en cache dans `target/galet/<révision>/`, compilé avec un `[patch]` passé en ligne de commande qui remplace les dépendances git de Galet vers Basalte par les crates de l'arbre courant : le protocole testé est toujours celui du noyau en cours.
- Le `Cargo.lock` du clone de Galet est récrit par `cargo update --offline -p <crate>…` (et non `cargo metadata`, qui rangeait les crates de l'arbre sous `[[patch.unused]]` quand leur version, 0.5.16, différait de celle de la révision épinglée par Galet, 0.5.14 : Galet était alors construit avec l'ancien protocole sur un simple avertissement de Cargo, vu à la porte de qualité) tant qu'il nomme une crate `basalte-*` git, inutilisée ou d'une autre version que l'arbre, puis vérifié : une crate non remplacée est une erreur (`galet::unpatched`, test écrit d'abord).
- `cargo xtask check` : les étapes Miri ne partent qu'après `qemu-test` (`check::steps_before_miri`, test écrit d'abord). Sans les étapes du chargeur, les scénarios commençaient plus tôt, au milieu d'une trentaine de Miri : le démarrage des bancs passait de 55 ms à 107-141 ms (cible de 100 ms sous KVM) et `bench`, `bench-kpti`, `bench-flat` échouaient, alors qu'ils passaient seuls. Coût : quelques minutes de plus à `check`.
- Banc : étapes `clippy-boot`, `clippy-testos` et `miri-bootmenu` retirées ; les 22 scénarios propres au chargeur (menu, minuteries, chaînage, `watchdog`, images refusées) partent dans le banc de Galet ; restent 44 scénarios du noyau, mêmes preuves qu'avant pour le noyau. `galet.rev` déclenche les scénarios QEMU dans `changed`. `dist` refuse aussi un chargeur marqué `GALET-TEST-BUILD:` (test écrit d'abord).
- Intégration continue : étape « Galet joignable » ; Galet n'ayant pas de dépôt distant accessible, les scénarios QEMU et `dist` sont sautés avec un avertissement tant qu'il ne l'est pas (lints et tests de l'hôte tournent toujours) ; le travail `qemu` ne paie alors plus paquets ni chaîne (étapes sautées elles aussi). La CI de chaque dépôt ne peut pas lire l'autre tant qu'ils sont privés (clé de déploiement ou passage en public nécessaires, aucune créée).
- Correctif de `cargo xtask dist` en intégration continue (rouge depuis 0.5.13 : `archive refusée : git diff --name-only --no-renames HEAD -- : warning: Not a git repository`). Cause : le travail `qemu` tourne en root dans un conteneur sur une copie qui appartient à l'utilisateur de la machine hébergée ; `actions/checkout` ne déclare la copie sûre (`safe.directory`) que le temps de son étape, ensuite git ignore le dépôt. `dist` refusait à bon droit (une erreur de git reste un refus, jamais « arbre propre »). Correctif : étape « Dépôt lu par git » après la copie (`git config --global --add safe.directory "$GITHUB_WORKSPACE"`, puis la commande de `dist` rejouée, qui doit réussir) ; git installé avant `actions/checkout`. Test xtask écrit d'abord (`the_qemu_container_job_lets_git_read_the_checkout_before_dist`).
- README (section Galet, mise à jour de la révision épinglée), `docs/dependencies.md`, manuels utilisateur, administrateur, développeur et référence.

## 0.5.15 — 2026-12-09 · « SYSRET sur AMD : SS au niveau 3 »

- Bogue du noyau révélé par le diagnostic de 0.5.14 sur la machine AMD de l'intégration continue : l'autotest de l'anneau 3 voyait bien la faute attendue (vecteur 14, code 0x5), mais avec `ss 0x18` au lieu de `0x1b`. `STAR[63:48]` valait `0x10`, sans RPL : Intel force le RPL 3 de CS et de SS au `SYSRET`, AMD seulement celui de CS et charge `SS = STAR[63:48] + 8` tel quel. Le programme tournait donc à l'anneau 3 avec un SS de RPL 0, ce que l'autotest refusait à juste titre.
- `basalte_trap::star()` donne désormais la valeur du MSR `STAR`, base de `SYSRET` à `0x13` (RPL 3) ; le noyau l'écrit au démarrage. Test de `basalte-trap` écrit d'abord : SS et CS rendus par `SYSRET` déjà au niveau 3 d'après la seule valeur de `STAR`.
- Guide du développeur (tableau de la GDT).

## 0.5.14 — 2026-12-09 · « cargo xtask kernel, intégration continue en conteneur Arch, diagnostic de l'autotest de l'anneau 3 »

- Nouvelle commande `cargo xtask kernel <dossier>` : compile le noyau des scénarios (sans fonctionnalité d'autotest, `debug-syscalls` compris) et l'image de démarrage de l'`init` de test, et les écrit dans `<dossier>/kernel.elf` et `<dossier>/boot.img`. C'est l'interface par laquelle le banc de Galet, le chargeur de démarrage qui quitte ce dépôt, démarre le vrai noyau à une révision épinglée de Basalte sans rien savoir de sa construction.
- Test de `xtask` : les deux fichiers écrits sont exactement le noyau et l'image que construisent les scénarios.
- Première exécution de l'intégration continue (0.5.13, machine AMD sous KVM imbriqué) : 36 scénarios en échec. Les scénarios d'IBRS ne démarraient pas (QEMU 8.2 d'Ubuntu 24.04, qui ne connaît pas `bhi-ctrl`) : le travail `qemu` tourne désormais dans un conteneur `archlinux:latest`, comme la machine de développement, `/dev/kvm` donné au conteneur. Les autres paniquaient dans l'autotest de l'anneau 3 (`user read of kernel memory did not fault`), introuvable sous QEMU sans KVM avec un processeur EPYC : la panique dit désormais l'étape atteinte et la dernière entrée servie (vecteur, code d'erreur, `rip`, `cs`, `ss`), pour diagnostiquer sur la machine d'intégration.
- README (tableau des commandes, hôtes, version de QEMU), manuel : référence (commandes `cargo xtask`, panique de l'autotest de l'anneau 3), administrateur (version de QEMU, travail `qemu` en conteneur).

## 0.5.13 — 2026-12-09 · « Intégration continue économe pour un dépôt privé »

- `.github/workflows/ci.yml` : le dépôt `yrbane/basalte` est privé, ses minutes d'intégration continue sont comptées. Les travaux `lints` et `qemu` tournent à chaque poussée sur `main`, à chaque demande de fusion, aux tags `v*` et à la demande (`workflow_dispatch`) ; la matrice `miri` (une trentaine de travaux, des centaines de minutes) ne tourne plus qu'aux tags `v*` et à la demande. Miri reste exigé en local à chaque commit par `cargo xtask check`.
- `concurrency` : une poussée plus récente sur la même branche annule l'exécution en cours ; l'exécution d'un tag va toujours à son terme.
- Nouveau test de `xtask`, `the_ci_workflow_runs_miri_only_on_tags_and_on_demand` : déclencheurs, annulation, et condition posée sur le seul travail `miri` (aucune commande Miri hors de ce travail). `the_ci_workflow_runs_every_step_of_check` garantit toujours que chaque étape de `check` figure mot pour mot dans le workflow.
- README et manuel (administrateur : intégration continue et publication ; développeur : `check.rs`) : `main` est poussé sur le dépôt privé, rien n'est étiqueté ni publié ; Miri en local à chaque commit, en CI aux tags.

## 0.5.12 — 2026-12-09 · « Basalte : le noyau devient un projet à part »

- Le noyau de Silex devient Basalte, dépôt séparé du système, avec tout son historique. Règle de nommage : ce qui nomme le projet noyau devient `basalte`, ce qui nomme le système vu par l'utilisateur reste Silex.
- Crates renommées `silex-*` → `basalte-*` (noyau, chargeur, `testos`, `init`, `dist-init`, `sys` et toutes les bibliothèques de `lib/`), chemins `use basalte_…`, binaires `basalte-kernel`, `basalte-boot.efi`, `basalte-testos.efi` ; étapes Miri de `check` déduites du préfixe `basalte-` ; symboles d'assembleur du noyau `silex_*` → `basalte_*`, point d'entrée des programmes `basalte_main`.
- Variables d'environnement `SILEX_*` → `BASALTE_*` (`BASALTE_NO_KVM`, `BASALTE_TEST_TIMEOUT`, `BASALTE_TEST_JOBS`, `BASALTE_OVMF_CODE`, `BASALTE_OVMF_VARS`) ; archive de `cargo xtask dist` : `basalte-X.Y.Z-esp.tar.gz` ; préfixe de chemin des binaires (`--remap-path-prefix`) : `/basalte` ; marque des constructions de test : `BASALTE-TEST-BUILD: ` ; dépôt déclaré dans `Cargo.toml` : `https://github.com/yrbane/basalte`.
- Inchangés, parce qu'ils nomment le système ou un format : dossier `\silex\` de la partition EFI (`\silex\kernel.elf`, `\silex\boot.img`), titre et première ligne du menu de démarrage (`Silex boot menu`, `1. Silex <version>`), bannière du noyau `silex X.Y.Z` et toutes les lignes du port série, signatures `SILEX_BI` du `BootInfo` et `SILEXIMG` de l'image de démarrage.
- Retirés du dépôt (ils restent dans le dépôt Silex) : les conceptions des étapes 2 à 7 et la charte du bureau (`docs/design/desktop/`, avec ses icônes et polices tierces) ; les liens qui y menaient nomment désormais « dépôt Silex, `docs/design/…` ». Gardés : la conception d'ensemble (avec une note sur la séparation), l'index `docs/design/README.md` et les plans des jalons 1.x.
- README réécrit pour Basalte (place dans Silex, état réel : jalons 1.1 à 1.5 clos et relus à 0.5.4, jalon 1.6 en cours avec les tâches 1 à 4 faites et non relues ; construction et tests ; licences) ; manuel : Basalte pour le noyau et ses crates, Silex pour le système ; `NOTICE` et `docs/dependencies.md` sans ressources tierces.
- Intégration continue refaite pour l'état actuel du dépôt (elle n'avait pas tourné depuis 0.1.0 ; jamais exécutée sur GitHub sous cette forme) : les étapes de `check`, mot pour mot, réparties entre des travaux parallèles — `lints` (fmt, clippy, tests de l'hôte, manuel), une matrice d'un travail par étape Miri, `qemu` (scénarios seuls sur leur machine, scénario lent `watchdog`, `dist`, artefact `basalte-esp`) ; KVM cherché (`/dev/kvm` ouvert par une règle udev), `BASALTE_NO_KVM=1` posé sinon. Raison, mesurée sur 4 cœurs : `check` d'un bloc y fait échouer les scénarios qui mesurent le temps (Miri occupe les cœurs) — sans KVM l'autotest de la minuterie du noyau, même un scénario à la fois ; avec KVM `tick-wall` et la cible de démarrage des bancs.
- Nouveau test de `xtask`, `the_ci_workflow_runs_every_step_of_check` : chaque étape de `check` (commande exacte, dossier cible `target`) doit figurer dans le workflow.

## 0.5.11 — 2026-12-09 · « Plus personne pour répondre »

- Jalon 1.6, tâche 4 : `PeerClosed` cas (b). Quand la dernière poignée `RECEIVE` d'une `Endpoint` est fermée (fermeture, déplacement qui retire le droit, livraison à un mourant, démontage, révocation), ses appelants en file reçoivent `PeerClosed`, un par unité de la liste de travail du démontage : nouvelle liste de congé du cœur (`closing`, lien `E_CLOSE_NEXT`, `E_SIZE` passe à 88), quatrième genre servi tour à tour par `reap`, qui tient l'`Endpoint` jusqu'au dernier appelant. L'appel qui ferme ne congédie personne (travail borné).
- Un `call` sur une `Endpoint` sans détenteur de `RECEIVE` et sans receveur en file échoue aussitôt avec `PeerClosed` (le compte ne remonte jamais) ; un receveur déjà en file dont la poignée a été fermée depuis attend toujours et reçoit l'appel.
- Lignes `timeout: ok` (réception d'échéance 30 ms : `TimedOut` entre 30 et 60 ms, sinon `timeout: FAILED (early|late|result)`) et `peer: closed ok` (serveur enfant de la bande 1, seul détenteur de `RECEIVE`, tué par `process_kill` entre `receive` et `reply` : l'appelant servi et l'appelant en file reçoivent `PeerClosed`, un appel suivant échoue aussitôt, la réponse d'`init` au serveur mort rend `BadState`) dans `boot` et les trois modes `kpti-*`.
- Tests de l'hôte et de Miri : congé par pas (`DESTROY_STEP` + 10 appelants, aucun dans la fermeture, `DESTROY_STEP` par `reap(0, DESTROY_STEP)`), appel refusé ensuite ; receveur en file qui survit à sa poignée ; destruction pendant le congé. Entrelacement aléatoire des messages : la racine cède parfois `RECEIVE`, invariant « appelants sans détenteur de `RECEIVE` ⇒ dans la liste de congé », références de la liste comptées, listes de congé dans l'empreinte du test différentiel ; issues comptées (sur 48 graines : 134 files congédiées, 1 814 appels refusés). Graine de Miri refaite (1566, les trois issues les plus rares au moins une fois).
- Mutations (chacune restaurée), toutes tuées : liste de congé jamais remplie, pas du congé sans réveil, appel non refusé, `reap` qui ignore la liste, mauvais code, liste sans référence (hôte) ; échéance avancée de 20 ms (`timeout: FAILED (early)`), fin d'un fil tué sans libérer son appelant (`peer: FAILED`), congé désactivé (`peer: FAILED`), appel non refusé (`boot` bloqué, délai dépassé) (QEMU).
- Plan du jalon 1.6 amendé (précisions de la tâche 4) ; manuel : guide du développeur (messages, liste de travail), référence (lignes `timeout:`, `peer:`).

## 0.5.10 — 2026-12-09 · « Chemin rapide »

- Jalon 1.6, tâche 3 : chemin rapide des messages (4.3, 6.3). Quand `call` livre à un receveur en attente, ou quand `reply_receive` répond puis va attendre (aucun appel en file, échéance non nulle), le fil réveillé est désigné (`Kernel::wake_direct`) au lieu d'entrer dans la file d'exécution, si l'élection qui suivrait l'élirait de toute façon : processus `Running` (ni pas démarré, ni mourant), groupe de budget non épuisé, bande strictement plus prioritaire que tout fil prêt. Le répartiteur met l'appelant en attente puis bascule vers lui (`Kernel::thread_direct`, `dispatch::switch_thread`), sans file ni élection.
- `switch_thread` est désormais le seul chemin vers un autre fil (élu ou désigné) : résultat d'attente dans le cadre, `CR3` de son espace (PCID, `NOFLUSH`), état étendu (XSAVE), base de `FS`, sélecteurs de données remis à zéro, temps compté à partir de la bascule ; la sortie (`exit_to_user`) fait IBPB et le remplissage du RSB si l'espace change, `verw` et la vue utilisateur de `CR3` selon le mode. Tous les contrôles de l'appel sont faits avant, par le même code que le chemin lent (droits, `info`, tampon déclaré, transfert tout ou rien, bornes Spectre par `IndexClamp`, sceau refusé sur un tampon).
- `reply` seul ne bascule pas (le serveur continue) ; `reply_receive` réveille l'appelant servi juste avant la réception (même ordre de la file qu'avant : `answer` livre, le réveil suit). Le passage direct ne sert ni la roue ni le démontage : le battement suivant les sert.
- Temps de processeur : l'appelant est compté jusqu'à son entrée dans le noyau, le fil désigné à partir de la bascule, à son processus et à son groupe (jamais à l'appelant) ; le noyau entre les deux n'est compté à personne, comme avant une élection.
- Tests de l'hôte (`lib/cap/src/tests/fastpath.rs`, 6 tests) : bascule de `call` puis de `reply_receive` (étiquette, mots), jamais devant un fil prêt de même bande, devant un fil d'une bande moins prioritaire, jamais vers un groupe épuisé ni un processus mourant, `reply_receive` qui trouve un appel en file et `reply` passent par la file, rien sans chemin rapide. Test différentiel `the_fast_path_leaves_every_state_as_the_slow_path_does` : l'entrelacement aléatoire des messages, le fil qui attend remplacé aussitôt comme par le répartiteur, joué sans puis avec passage direct (16 graines de 1 500 pas, 385 passages directs) : empreinte identique après chaque pas (mémoire simulée entière, files, roues, horloges, listes du démontage, fil courant) et mêmes issues ; sous Miri, graine 15, 100 pas, nouvelle étape `miri-cap-fastpath`. `SimMachine::digest` (`silex-slab`, simulation).
- Ligne `multi: 3 receivers served 30 calls` (`boot`, `kpti-*`) : trois fils receveurs d'un enfant, tous en attente avant le premier appel (sentinelle de la bande 1) ; six appels d'`init` seul tournent entre les trois receveurs (période trois, ordre d'arrivée, N19) ; puis trois fils d'`init`, huit appels chacun, chaque réponse renvoie le mot de son appelant ; trois appels d'arrêt rendent le compte de chaque receveur (somme 30, chacun au moins un). `message_child` crée plusieurs fils (pile et tampon par fil).
- Mesure provisoire (KVM, `bench_min` : minimum de 10 séries de 1 000 appels de 8 octets, `init` et un enfant en `reply_receive`, scénarios `bench-*` modifiés localement, non gardés ; la tâche 7 fait la mesure officielle) : chemin rapide 1 204 à 1 225 ns sans tables isolées, 1 519 à 1 578 ns avec ; chemin lent 1 519 et 1 851 ns.
- Mutations (chacune restaurée) : bande égale admise, groupe épuisé ou processus mourant ignorés, réception de `reply_receive` mal prédite, résultat ou étiquette du fil désigné non écrits → tests de l'hôte en échec ; désigné ignoré par le répartiteur → `boot` échoue (`ping: FAILED (never ended)`) ; receveurs servis du plus récent → `multi: FAILED (receivers not served in arrival order)`. Équivalente : retrait de la roue dans `wake_direct` (déjà fait par `leave_endpoint` ; un appelant en attente de réponse n'a pas d'échéance).
- Plan du jalon 1.6 amendé : condition de bande stricte, `reply` seul sans bascule, roue et démontage au battement, comptabilité du temps, forme de `multi:`. Manuel : guide du développeur (chemin rapide), référence (`multi:`).

## 0.5.9 — 2026-12-09 · « Preuves des sorties d'attente »

- Relecture de la tâche 2 du jalon 1.6, trois points.
- Contrôle de la réception refaite (`retry_check` d'`init`) rendu déterministe : `init` ne fait plus que des réceptions sans attente (`receive(ep, 0)`) répétées jusqu'à l'appel, bornées par une échéance de 2 s ; tout message reçu l'est donc d'un appel en file (livré au fil courant), quel que soit le moment où un battement interrompt l'appelant. Le second appel porte une poignée fermée d'avance ; chaque réception d'`init` doit rendre `WouldBlock` jusqu'à ce que l'appelant note `InvalidHandle`. Plus aucune hypothèse « aucun battement entre le signal et `syscall` » (le drapeau `RETRY_CALLING` est retiré).
- Entrelacement aléatoire des messages : la mutation « un receveur à échéance tué reste dans la roue » survivait parce que l'événement n'était jamais produit, l'invariant était juste. Le démontage par battements (64 unités par battement, morts nombreuses en file) atteignait les fils d'un processus tué bien après leurs échéances courtes (1 à 4 battements) : ils sortaient toujours de la roue par l'échéance, ou par une livraison ou une destruction (chemins qui passent par `wake_with`, qui retire aussi de la roue). Désormais un `process_kill` sur deux est démonté aussitôt, sans battement, et l'issue « receveur à échéance sorti de la roue par sa mort » est comptée et exigée (48 fois sur l'hôte, une fois sous Miri, graine 54 toujours la seule des graines 1 à 80) ; la mutation fait échouer le test.
- Deux lignes de plus dans `boot` et les trois modes `kpti-*` : `death: server died holding 1 call (peer closed), 2 queued calls kept` (un serveur enfant de la bande 1 reçoit l'appel le plus ancien de trois fils d'`init` puis sort sans répondre : `PeerClosed` pour lui, les deux autres restent en file et `init` les sert) et `destroy: 2 queued callers closed, 2 queued receivers refused` (deux `Endpoint` détruites avec deux appelants en file, `PeerClosed`, et deux receveurs en file, `InvalidHandle`). Ordre garanti sans hypothèse sur les battements : un enfant de la bande 1 n'est élu que quand aucun fil d'`init` (bande 0) n'est prêt.
- `init` de test : `message_child` prend la bande de l'enfant (`ChildRun`) ; fils de travail d'`init` (`worker`, `worker_end`, tampon et pile par place).
- `xtask` : un texte interdit cite la ligne qui le porte (`texte interdit présent : « FAILED » (ligne « death: FAILED »)`), pour savoir quelle vérification a échoué ; manuel (référence, administrateur) à jour.
- Mutations (chacune restaurée) : registres du message reçu par le fil courant non écrits → `boot` échoue (`ping: retried receive (queued call) FAILED` sans `death:`, `death: FAILED` avec) ; reprise sur `syscall` retirée → `ping: retried receive (receive) FAILED` ; fin d'un fil serveur sans `PeerClosed` → `death: FAILED` ; congé d'un appelant par la destruction avec `InvalidHandle` → `destroy: FAILED` ; `leave_endpoint` qui laisse le fil dans la roue → entrelacement aléatoire en échec (hôte et graine de Miri).
- Hypothèse mono-cœur nouvelle (jalon 1.8) : `death:` et `destroy:` ordonnent par les bandes (un enfant de la bande 1 ne tourne pas tant qu'un fil d'`init` est prêt).
- Plan du jalon 1.6 : lignes `death:` et `destroy:` ajoutées à la sortie attendue.

## 0.5.8 — 2026-12-09 · « Appel, réception, réponse »

- Jalon 1.6, tâche 2 : `call` (42), `receive` (43), `reply` (44), `reply_receive` (45) servis par le noyau (`silex_cap::message`, logique de `silex-msg`) ; `endpoint_revoke` reste `NotSupported` (tâche 6).
- Files d'une `Endpoint` (`E_CALLERS`, `E_RECEIVING`) : appelants et receveurs dans l'ordre d'arrivée, jamais les deux non vides ; chaque fil en file tient l'`Endpoint`. Un appelant en file garde son message dans les registres de son cadre et dans son tampon ; la livraison copie les octets de tampon à tampon par la projection physique (le dernier mot partiel garde les octets du receveur), écrit le mot `info` livré et les quatre mots, rend l'étiquette de la poignée `SEND` en `rdi`.
- Emplacement de réponse par fil (`T_REPLY`, `T_SERVER`, N19) : `reply` vise le dernier appel reçu (`BadState` sinon) ; une nouvelle réception libère l'appel tenu avec `PeerClosed` ; `reply_receive` saute la réponse s'il ne tient aucun appel et lit son échéance à l'octet 280 du tampon si `info` porte `DEADLINE` ; `call` et `reply` refusent `DEADLINE`.
- Transfert de poignées tout ou rien : poignées de l'émetteur (introuvable, deux fois, sans `TRANSFER`, masque invalide ou qui ajoute un droit, processus jamais démarré → `BadState` comme `process_grant`, objet au plus grand nombre de poignées → `TableFull`), puis place et quota du receveur (page de cases prise à son compte avant tout changement) ; les poignées quittent l'émetteur, arrivent réduites avec leur étiquette, inscrites aux octets 256 à 271 du tampon. Nombre de poignées et longueur masqués (`IndexClamp`). Un appel en file qui ne peut plus être livré est réveillé seul avec l'erreur et la réception refaite (le fil reprend sur son `syscall` : une tentative par entrée).
- Sorties d'attente, par un seul chemin (`unwait`) : échéance de `receive` (roue de `wait`), mort ou fin d'un fil en file, mort d'un appelant qui attend sa réponse (emplacement du serveur vidé), fin du fil serveur (`PeerClosed` à l'appelant), `object_destroy` d'une `Endpoint` (fils en file congédiés par la révocation bornée, une unité de `DESTROY_STEP` chacun : appelants `PeerClosed`, receveurs `InvalidHandle`). Un receveur mourant ne reçoit rien (poignées consommées, aucun octet). Un appelant réveillé dans un groupe épuisé est mis de côté avec sa réponse.
- Une `Memory` qui sert de tampon de messages à un fil ne peut plus être scellée (`Busy`, compteur `M_BUFFERS`) : le noyau écrit ce tampon par la projection physique, que le sceau rend en lecture seule.
- `silex-sys` : `call`, `receive`, `reply`, `reply_receive`, `Message`. `init` de test : `ping` et `pong`, deux points d'entrée de son image lancés dans deux enfants où ses segments sont projetés aux mêmes adresses (lecture seule et texte partagés, scellés ; données copiées pour chacun) : lignes `ping: sending 1`, `pong: received 1, replying 2`, `ping: received 2`, `transfer: 4 handles moved, rights reduced`, exigées par `boot` et `kpti-*` ; puis un fil d'`init` appelle en file (son message rendu par `receive` au fil courant, réponse reçue), rappelle avec une poignée qu'`init` ferme : `receive(ep, 0)` le réveille avec `InvalidHandle`, est refait et rend `WouldBlock`.
- Tests de l'hôte et de Miri (`lib/cap/src/tests/messages.rs`, 21 tests) dont un entrelacement aléatoire (48 graines de 2 000 pas ; sous Miri une séquence de 1 200 pas, étape `miri-cap-exchange`) : appels avec ou sans poignée, réceptions sans attente, sans ou avec échéance, réponses, `reply_receive`, battements, fins de fil ou de processus, `process_kill`, poignées fermées pendant qu'un appel attend, destructions d'`Endpoint`, nouveaux fils et enfants ; invariants des files, des emplacements de réponse, de la roue et des références après chaque pas ; chaque issue au moins six fois.
- Mutations (chacune restaurée) : 27 de `silex-cap` tuées par les tests de l'hôte — `call` qui accepte `DEADLINE`, longueur ou nombre de poignées sans masque, poignée d'un processus jamais démarré acceptée, fin du serveur sans `PeerClosed`, `unwait` qui ignore la file ou l'attente de réponse, destruction sans congé des fils en file (le démontage ne finit jamais), congé non borné, sceau malgré un tampon, tampon jamais décompté, dernier mot partiel écrasé, échec de livraison rendu au receveur au lieu de la réception refaite, `Endpoint` non relâchée, page de cases gratuite, octets copiés à un mourant, poignées gardées chez l'émetteur, droits non réduits, étiquette perdue, réponse qui ne vide pas `T_SERVER`, appelant précédent jamais libéré, échéance du tampon ignorée, réception sans tampon, `reply` sans appel tenu acceptée, receveur servi du dernier arrivé, étiquette de l'appel perdue, receveur livré laissé dans la roue (survivante d'abord : tuée par le test ajouté `a_receiver_killed_before_its_deadline_leaves_the_wheel`). Une survivante équivalente retirée du code : la libération de l'appel tenu avant une livraison, que `hold_call` fait déjà. 6 mutations du noyau et de `silex-cap` tuées par `boot` : réception refaite sans reprise sur `syscall`, registres d'un message reçu par le fil courant non écrits (survivante d'abord : `init` exerce désormais un appel en file rendu par `receive`), mots de `reply` décalés, poignées gardées chez l'émetteur, octets non copiés, droits non réduits.
- Hypothèses mono-cœur nouvelles (jalon 1.8) : fils congédiés par la révocation et appelant libéré par la fin d'un fil mis en file du cœur 0. Fait écrit de mémoire : l'instruction `syscall` fait deux octets (`0F 05`).
- Plan du jalon 1.6 : précisions de la tâche 2 ; échéances et `PeerClosed` (a) et (c) faits ici, la tâche 4 garde (b) et ses lignes. Guide du développeur (messages, appels servis), référence (lignes).

## 0.5.7 — 2026-12-09 · « Copie vers l'utilisateur retirée, ping et pong décidés »

- Jalon 1.6, deux décisions consignées dans le plan avant la tâche 2.
- `usercopy::copy_to_user` retirée (YAGNI) : aucun appel n'écrit dans la mémoire d'un processus par ses adresses virtuelles (les résultats partent en registres ; `receive` et `reply` écriront le tampon de messages par la projection physique de sa page, prise à la déclaration). Son seul appelant était l'autotest de l'anneau 3 : ses deux contrôles (écriture de la pile, écriture refusée de la page de code) disparaissent, le second appel vérifie désormais le mot poussé puis dépilé ; `copy` se réduit à `copy_from_user`. Mention « à prouver au jalon 1.6 » retirée du plan 1.5, du plan 1.6 et de la conception ; manuel à jour.
- `ping` et `pong` ne sont pas des programmes ELF séparés à ce jalon : deux points d'entrée de l'image d'`init`, lancés dans des processus enfants distincts où le texte d'`init` est projeté, scellé (même mécanisme que les sondes du jalon 1.5) ; les programmes séparés viennent au jalon 1.7 avec le chargeur en espace utilisateur.
- Mutation : second appel de l'autotest qui attend un autre mot → `boot` échoue (`entry: ring-3 self-test failed: second syscall frame`).

## 0.5.6 — 2026-12-09 · « Logique des messages »

- Jalon 1.6, tâche 1 : nouvelle crate `silex-msg` (`lib/msg`, `no_std`, sans `unsafe`), logique des messages sans matériel, pas encore employée par le noyau.
- `Info::parse` : mot `info` validé (longueur ≤ 256, poignées ≤ 4, `DEADLINE`, étiquette en bits 16 à 47) ; tout autre bit, `NOTIFICATION` compris (sortie seulement) → `InvalidArgument` ; `Info::delivered`, `NOTIFICATION_INFO`.
- Tampon de messages : `Outgoing::read` (poignées et masques, copiés une fois), `buffer_deadline`, `write_installed` (poignées installées, cases restantes à 0).
- `Queue`, `Queues` : appelants et receveurs d'une `Endpoint`, dans l'ordre d'arrivée (N19), doublement chaînés par `QueueLinks` (un fil sort en O(1) à sa mort ou à son échéance) ; jamais les deux files non vides.
- `ReplySlot` : un emplacement de réponse par fil ; une seconde réception rend l'appelant précédent (à réveiller avec `PeerClosed`) ; `reply` sur un emplacement vide → `BadState`.
- `plan_transfer` : transfert tout ou rien, vérifié avant tout changement ; poignée introuvable (ou processus jamais démarré, rendu par la recherche du noyau), poignée deux fois (`InvalidArgument`), sans `TRANSFER` ou masque qui ajoute un droit (`AccessDenied`), puis place et quota du receveur (`TableFull`, `QuotaExceeded`) ; `reduced`.
- `revoked` (filtre de `endpoint_revoke` : `SEND` sans `RECEIVE` ni `MANAGE`, étiquette filtrée) ; `pending` (notification liée avant les appels).
- Tests de l'hôte et de Miri (11, dont un test aléatoire des files contre deux files de référence ; chaque cause d'échec d'un transfert laisse les deux tables identiques). 20 mutations, toutes tuées.
- Plan du jalon 1.6 : précisions de la tâche 1 (poignée deux fois, masque invalide, ordre des contrôles, contrôle « jamais démarré » fourni par le noyau). README, guide du développeur (crate).

## 0.5.5 — 2026-12-09 · « Deux tests renforcés »

- Nouveau scénario `dist-checks` : noyau de `dist`, `init` de `dist` compilé avec la fonctionnalité `exit-after-checks` (fin en code 0 juste après ses vérifications ; il porte alors la marque de test et n'entre jamais dans l'archive). Il interdit `kernel: idle, every thread waiting without deadline` : la ligne écrite pendant l'attente de 20 ms des vérifications (une échéance inscrite) le fait échouer, ce que `dist-boot` ne voyait pas (la ligne ne vient qu'une fois). `xtask` : `KernelImage::DistChecks`, `build_dist_checks_image`, `build_image` avec des fonctionnalités.
- Test aléatoire d'entrelacement des notifications, mode « foule » (`random_interleavings_with_a_crowd_keep_held_bits_moving_to_live_waiters`) : le premier enfant reçoit des lots de 16 fils qui attendent aussitôt la même notification (un sur deux à échéance), jusqu'à `SIGNAL_SKIP` + 16 ; tué seulement au-delà de `SIGNAL_SKIP` fils, un fil vivant de la racine attendant derrière lui, puis un signal avant son démontage et, une fois sur deux, le démontage servi au même battement jusqu'à sa fin. Les invariants admettent des bits gardés devant un vivant tant que le fil en tête est d'un mourant ; le test exige au moins six signaux bornés et six pas avec des bits gardés (une séquence sous Miri, étape `miri-cap-crowd`). Le test sans foule vérifie qu'il n'atteint jamais la borne.
- Mutations : ligne de repos écrite malgré une échéance → `dist-checks` échoue (« texte interdit présent ») ; échu réveillé deux fois (contrôle `TS_WAITING` ôté de `thread_tick`) → accès hors trame ; bits gardés non repassés par `unwait` → « bits … en attente alors qu'un fil vivant attend ». Toutes tuées par les nouveaux tests ; aucune ne l'était par les anciens.
- Plan du jalon 1.6 : numérotation des versions amendée (un patch par commit, 0.6.0 à la tâche 8). Documentation : guide du développeur (scénario, test), guide de l'administrateur (nombre de scénarios), README, conception.

## 0.5.4 — 2026-12-09 · « Entrelacements des notifications »

- Test aléatoire d'entrelacement des notifications (`random_interleavings_keep_notifications_waits_and_the_wheel_consistent`) : racine et trois enfants (un enfant mort remplacé), jusqu'à trois fils chacun, deux notifications ; élections, `wait` sans attendre, sans ou avec échéance, `notify`, battements (échéances et démontage), cession, fins de fils et de processus, `process_kill`, fermetures de poignées, nouveaux fils. Invariants après chaque pas : aucun fil dans deux listes, liens et queues cohérents, roue égale aux attentes à échéance, aucun bit en attente tant qu'un fil vivant attend, aucun fil d'un mourant réveillé avec des bits, aucun fil fini deux fois.
- Couverture vérifiée par le test : 64 graines de 2 000 pas sur l'hôte (4 386 attentes, 2 836 réveils, 872 échéances servies, 1 058 fins avec des fils en attente, un pas sur trois avec une attente) ; sous Miri, deux séquences de 300 pas (étape dédiée `miri-cap-interleave`) choisies pour exercer chaque issue au moins six fois. Aucun défaut trouvé.
- Mutations : bits donnés à un fil d'un mourant, roue non quittée, bits présents ignorés par `wait`, queue de l'attente non réparée : tuées par le test. Échu réveillé deux fois et bits gardés non repassés : hors de sa portée (plus de `SIGNAL_SKIP` fils de mourants devant un vivant), tuées par les tests ciblés de 0.4.72.
- `silex_sched::Wheel::head` : premier fil d'une case, pour parcourir la roue.
- Documentation : guide du développeur (propriétés aléatoires), conception (écart corrigé).

## 0.5.3 — 2026-12-09 · « object_destroy borné »

- `object_destroy` ne vide plus toutes les poignées de l'objet en un appel : au plus `DESTROY_STEP` (64). L'objet est marqué `FLAG_REVOKING` : aucune de ses poignées n'est plus trouvée (`InvalidHandle` dans toutes les tables) dès le retour de l'appel, et il n'entre pas dans la liste d'attente. Le reste passe par une nouvelle liste de la liste de travail du démontage (`revoking`, chaînée par `PENDING`), une poignée par unité, servie tour à tour avec les mémoires mortes et les processus mourants (`reap_turn` remplace `reap_memory_turn`). La dernière poignée vidée, la fin de l'objet entre dans la liste d'attente (elle tient lieu des fins sautées pendant la révocation). Un processus détruit est tué aussitôt, comme avant.
- Mesure des coûts (`quota-exhaust`) : la destruction compte l'appel et la liste de travail qui vide le reste (sans elle, les 937 cases encore prises manquaient au tour suivant : `panic: caps: cost: lookup failed`) ; toujours 3 ns par poignée sous KVM.
- Le démontage d'un fil garde `close_all` : une poignée de fil ne porte que `READ` et n'est jamais copiée, une seule au plus.
- Tests de l'hôte et Miri (étapes dédiées `miri-cap-destroy` et `miri-cap-revoke`) : objet tenu par 2 × 64 + 11 poignées dans deux tables, détenteur tué à mi-révocation ; processus détruit parmi 1024 poignées dont le démontage finit avant la révocation, tenu par une référence du noyau. Mutations : appel non borné, poignées en révocation encore trouvées, fin non remise en attente après la révocation (`maybe_dead` au lieu de `schedule`) : tuées ; liste d'attente ouverte aux objets en révocation : tuée par deux tests existants.
- Documentation : référence (`object_destroy`), guide du développeur (figure 7), conception (coûts, écart corrigé), plans des jalons 1.5 et 1.6 (le point n'est plus renvoyé).

## 0.5.2 — 2026-12-09 · « Démarrage sous 100 ms »

- Contrôle de démarrage de la minuterie à 1 kHz (`silex_apic::CHECK_HZ`) : dix battements au compte tiré du même étalonnage que celui du battement (dix fois plus petit), 10 ms attendues, jugés en µs entre 8 000 et 15 000 (mêmes tolérances relatives que les 80 à 150 ms d'avant), jusqu'à 20 fenêtres (5 avant) ; puis `timer::arm` réarme la minuterie à 100 Hz. Ligne `timer: 10 ticks at 1000 Hz in <n> us`. Étalonnage inchangé.
- Mesures (5 lancements sous KVM, 3 sans) : `user: init entered at` 144–145 ms → 55–56 ms sous KVM, 173–174 ms → 83–84 ms sans KVM. Précision de l'étalonnage inchangée : 62,514–62,523 MHz avant, 62,515–62,522 MHz après, pour 62,5 MHz attendus (KVM) ; fenêtre de contrôle 10 003–10 272 µs.
- Bancs (`bench`, `bench-kpti`, `bench-flat`, exécutés seuls) : sous KVM, `user: init entered at <n> ms` doit être sous 100 ms (`BOOT_BOUND_KVM_MS`). Mutation : contrôle remis à 100 Hz, `bench` échoue (`démarrage : 145 ms jusqu'au premier processus, au-delà de la cible de 100 ms sous KVM`).
- Tests de l'hôte : bornes en µs, compte du contrôle dixième de celui du battement, fenêtres courtes gâchées par un hôte chargé.
- Documentation : README, guides de l'utilisateur et du développeur, référence (ligne, panique, constantes), conception et plan du jalon 1.5 (le démarrage n'est plus renvoyé au jalon 1.7).

## 0.5.1 — 2026-12-09 · « L'archive dist démarre sans échec »

- `init` de distribution (`user/dist-init`, paquet `silex-dist-init`) : sans appel de développement, il vérifie sans rien écrire l'horloge monotone et les notifications (bits rendus puis effacés, `WouldBlock`, échéance de 20 ms jamais en avance), sort avec un code `0xD157_000n` à la première vérification qui échoue, puis attend sans fin une notification que personne ne signale. `cargo xtask dist` l'embarque sous le nom `init` (`build::build_dist_boot_image`) à la place de l'`init` de test, qui s'arrêtait à sa première ligne (`kernel: init exited (code 0xffffff01)`).
- Noyau : ligne `kernel: idle, every thread waiting without deadline`, une fois par démarrage, au premier repos du cœur sans fil prêt ni échéance inscrite (`Kernel::deadlines_armed`, `Wheel::is_empty`) : état final sain et explicite de l'archive.
- L'`init` de test porte la marque `SILEX-TEST-BUILD` ; `dist` refuse désormais aussi une image de démarrage qui la porte.
- Scénario `dist-boot` : l'ESP de `dist` (noyau sans fonctionnalité, `KernelImage::Dist`, variante `Package::DistKernel`, image de `dist`) démarre ; attend la ligne de repos, interdit `boot: test kernel`, `kernel: init exited`, `panic:`, `FAILED` et toute ligne `init:`. Mutation : avec l'`init` de test dans l'image, il échoue (`texte interdit présent : « kernel: init exited »`) ; sans la ligne de repos, délai dépassé.
- Tests de l'hôte : `deadlines_armed` (attente sans échéance, avec échéance, servie ; recharge d'un groupe épuisé), `Wheel::is_empty` ; verdicts de `dist-boot`. 64 scénarios (65 avec le lent), 50 variantes.
- Documentation : README, guides de l'utilisateur (« Depuis l'archive »), de l'administrateur et du développeur, référence (ligne du noyau, `dist`), conception (l'archive n'est plus renvoyée au jalon 1.7).

## 0.5.0 — 2026-12-09 · « Jalon 1.5 : processus et ordonnanceur »

Fin du jalon 1.5 (versions 0.4.15 à 0.4.73) : le noyau exécute des processus en mode utilisateur.

- Entrée et sortie de l'anneau 3 (`syscall`/`sysretq`, `iretq` assaini, zone d'entrée à part), SMEP, SMAP, UMIP, état x87/SSE/AVX par fil, copies utilisateur validées par un seul module ; 31 appels système servis, plus `debug_write` en développement, chacun à travail borné ; ceux des jalons 1.6 et 1.8 rendent `NotSupported`.
- Image de démarrage (`boot.img`) et chargement d'`init` (ELF indépendant de la position) à une adresse tirée au hasard ; fils, stockage local, ordonnanceur préemptif à quatre bandes, budgets de processeur par groupe, notifications à échéance, attente par adresse ; pages prises à la demande, mémoires exécutables scellées (alias de la projection physique en lecture seule) ; mort d'un processus et de ses descendants démontée par pas bornés.
- Isolation des tables du noyau (deux vues, PCID) sauf processeur immunisé, protections contre l'exécution spéculative (IBRS, IBPB, RSB, BHI, `verw`), lignes `cpu: kpti` et `spec:`, expositions acceptées et nommées.
- Documentation de clôture : référence des appels système (numéros, registres, erreurs, borne de travail de chacun), cycle de vie des processus, budgets, attente par adresse, pages à la demande, sceau, codes de sortie des processus ; lignes `cpu: kpti` et `spec:` expliquées dans le guide de l'administrateur ; guide du développeur (jalons 1.4 et 1.5, figure de l'entrée dans le noyau) ; guide de l'utilisateur et README alignés sur la sortie réelle ; conception (4.4, 4.6, 6.1, 6.2, 6.3) et plan alignés sur le code, écarts consignés avec le jalon qui les reprend (vecteurs 16 à 31 → étape 2 ; `copy_to_user` avec faute, contrôle de `process_grant` pour les messages et `object_destroy` par pas → 1.6 ; démarrage en 144 ms au lieu de 100 et `init` de l'archive arrêté à sa première ligne → 1.7) ; hypothèses mono-cœur regroupées dans le plan du jalon 1.8.
- Mesures (KVM, Intel Core Ultra 9 285H, `kpti off (rdcl_no)`) : appel nul 90 ns, changement de fil 348 ns, de processus 600 ns (isolé forcé avec PCID : 210, 477, 743 ns) ; IBPB 107 ns, recharge de `CR3` 65 ns, IBRS lever-rendre 99 ns ; `user: init entered at 144 ms`. Noyau : 8 848 lignes (5 945 hors commentaires et vides ; 3 247 à la 0.4.0), sous la cible de 10 000. Archive de 0.4.73 : `kernel.elf` 343 824 octets, `BOOTX64.EFI` 85 504, `boot.img` 57 344.

## 0.4.73 — 2026-12-09 · « Plus de repos avec du travail échu, registres nuls après SPEC_CTRL »

Re-relecture du jalon 1.5, mineurs et durcissements :

- `lib/` N2 : `thread_tick` et `refill_groups` rendent l'arrêt de leur roue à sa borne, `serve_tick` le joint à l'état du démontage : le répartiteur ne se repose plus avec des échus en attente. Les budgets lisent le dernier battement servi (`Kernel::ticks`), plus l'horloge de la roue, en retard quand elle s'arrête. Tests de l'hôte (`serve_tick` vrai avec un échu restant ; période finie vue malgré l'arrêt de la roue), échec sans la correction.
- Processus M7 : une double fin de fil est refusée dans tous les profils (rien décompté, rien rendu, refus compté par `finish_refusals`, contrôlé nul par chaque test) au lieu d'un `debug_assert`. Test de l'hôte, échec sous mutation.
- Noyau N1 : `eax`, `ecx`, `edx` remis à zéro après le label commun qui suit IBRS et IBPB : un noyau de développement ne panique plus en IBRS classique sans IBPB d'entrée ni boucle de purge. Scénario `spec-ibrs-hw` (`arch-capabilities=off,bhi-ctrl=on`), qui paniquait sans la correction sous KVM (`entry: register not cleared before the handler`).
- Noyau N2 : boucle de purge de l'historique des branches factorisée (`silex_clear_bhb`) et appelée aussi sur le chemin des piles de secours venu de l'anneau 3, après IBPB. Test de `xtask` sur le noyau construit (deux boucles), échec sans la correction.
- Durcissements : alias de la page des paramètres d'entrée en lecture seule dans la projection physique une fois écrite (`panic: entry: parameters alias still writable` sinon, vu sous mutation) ; chargeur marqué `SILEX-TEST-BUILD` par chacune de ses fonctionnalités de test, marque refusée par `dist` dans le chargeur comme dans le noyau ; le chargeur annonce un noyau de test (`boot: test kernel`, attendu par `boot`).
- Scénarios `nmi-user*` sans KVM : ils échouaient toujours (NMI tombée dans l'anneau 0, la ligne atteignant l'hôte pendant l'appel qui l'écrit). Le noyau `selftest-nmi` ignore une NMI de l'anneau 0, l'hôte en envoie six (300 ms après la ligne, puis toutes les 500 ms) ; un envoi qui trouve QEMU arrêté est abandonné (test du lanceur, échec sous mutation).
- Manuel (développeur, référence, administrateur), README et conception à jour.

## 0.4.72 — 2026-12-09 · « Aucune sortie d'attente ne perd les bits »

Re-relecture du jalon 1.5, `lib/`, constat N1 (important) :

- Les bits gardés dans une notification au-delà de `SIGNAL_SKIP` n'étaient repassés au fil suivant que si le fil mourant en tête sortait par le démontage ; sorti par son échéance (`thread_tick`), il laissait le fil vivant derrière lui bloqué jusqu'au signal suivant.
- Correction à la racine : `unwait`, seul chemin de sortie d'une attente de notification (signal, échéance, démontage, fin), repasse les bits gardés au premier fil restant. `signal` tient les bits hors de la notification pendant ses sauts (pas de récursion, un signal borné par sortie) ; `unwait_dying` disparaît.
- `thread_tick` efface l'échéance d'un échu dès sa sortie de la roue et ne réveille plus un échu déjà réveillé par les bits qu'un échu précédent a repassés.
- Tests de l'hôte : fil mourant en tête qui expire avant le démontage (le fil vivant reçoit les bits ; échec sans la correction) ; deux mourants qui expirent au même battement (échec sous mutation du contrôle d'état).
- Conception et manuel du développeur à jour.

## 0.4.71 — 2026-12-09 · « Coupes payées par qui les autorise »

Relecture du jalon 1.5, partie 2 (mémoire), mineurs M1, M2, M3, M6 et M7 :

- M1 : `memory_unmap` et `memory_protect` sur un autre processus exigent `MANAGE` dès qu'une projection doit être coupée (enregistrement débité à la cible), comme `memory_map` ; `MAP` suffit sans coupe.
- M2 : `memory_unmap` ne coupe plus à `end` : seule la coupe à `va` prend un enregistrement, la dernière projection touchée garde ses pages d'après l'arrêt par `trim_front`. Sur table pleine, un appel dont le parcours s'arrête avant `end` n'échoue plus en `Exhausted`.
- M3 : coût réel d'un appel (lectures de tables, passages sur les projections) documenté dans `walk` et le plan.
- M6 : la règle « aucune invalidation après une faute » cite le SDM (vol. 3A, 4.10.2.3 et 4.10.3.1).
- M7 : tests de l'hôte (coupe sans `MANAGE` refusée sans rien débiter ; table pleine ; mémoire de 700 pages scellée sur 512 qui meurt en ne descellant que ses trames scellées, mutation vue en échec).
- Plan, conception et manuel de référence à jour.

## 0.4.70 — 2026-12-09 · « Démontage dans l'ordre des morts, recharges tournantes »

Relecture du jalon 1.5, partie 2 (processus), mineurs M1, M2, M5 et M8 :

- M2 : les listes de travail du démontage (processus mourants, mémoires mortes) sont servies dans l'ordre d'arrivée (ajout en queue), une unité à la fois, en alternant mémoires et processus ; une construction d'enfant ratée est démontée hors de la liste (`mark_dying` puis `reap_now`). Test de l'hôte (ordre 0, 2, 1 avant ; processus retenu par la mémoire sous mutation).
- M5 : les groupes rechargés au même battement qui n'ont rien reçu passent en tête au battement suivant. Test de l'hôte (58 fils au lieu de 64 avant).
- M1 : `PICK_STEP` borne un appel de `thread_pick`, pas une décision ; commentaire corrigé, et `run_next` rend le verrou avec une fenêtre d'interruption entre deux tours.
- M8 : `RunQueues::append`, sans appelant, retiré ; son test garde la relecture d'une file rangée en mots.
- Plan, conception et manuel du développeur à jour.

## 0.4.69 — 2026-12-09 · « Échecs qui ne tuent pas, groupes étanches, pas de cycle de Created »

Relecture du jalon 1.5, partie 2 (processus), mineurs M3, M4, M6, M7 et M9 :

- M3 : un `thread_create` refusé faute de place dans la table de l'appelant tuait la cible démarrée sans fil (`thread_finished` et sa règle de fin) ; `thread_unmade` défait le fil sans cette règle.
- M4 : `process_set_budget` refuse (`AccessDenied`) un membre d'un groupe limité qu'il ne porte pas, même par une poignée passée au groupe racine.
- M6 : `process_grant` refuse (`BadState`) une poignée vers un autre processus encore `Created` : deux processus non démarrés ne peuvent plus se tenir l'un l'autre et perdre la réserve de leur créateur.
- M7 : `thread_finished` vérifie (assertion de mise au point) qu'un fil ne finit qu'une fois.
- M9 : doc-commentaire d'`end_process` reformaté ; les tests manquants (I1, I2, I3, M3) existent.
- Tests de l'hôte, chacun vu en échec sans sa correction.
- Conception et manuel de référence à jour.

## 0.4.68 — 2026-12-09 · « Sélecteurs remis à zéro, barrière des copies, marque de test partout »

Relecture du jalon 1.5, partie 2 (noyau), mineurs M1, M2, M4, M7 et M8 :

- M4 : `DS`, `ES`, `FS` et `GS` chargés par un fil passaient au fil suivant, d'un autre processus. `switch_to` les remet au sélecteur nul (base de `GS` préservée) ; `init` le vérifie (mutation : `selectors: FAILED (data selectors of another thread kept)`).
- M2 : `lfence` après `stac` dans `silex_copy_user`, barrière spéculative après le contrôle de plage ; test de `xtask` sur le noyau construit (mutation : `stac … sans lfence`).
- M7 : nouvelle fonctionnalité `test-build`, impliquée par toutes les autres (`bench` et `selftest-*` compris), qui pose la marque `SILEX-TEST-BUILD` refusée par `dist` ; test de `xtask` sur `kernel/Cargo.toml` (mutation : `bench sans test-build`). Décision consignée sur l'`init` de test embarqué par `dist`.
- M1 et M8 vérifiés : déjà traités par 0.4.55, 0.4.56 et 0.4.60 (registres effacés à l'entrée, `clac` et `SPEC_CTRL` sur le chemin IST, relocations refusées) ; BHB des interruptions et page d'entrée consignés dans la conception.
- Conception et manuel de référence à jour.

## 0.4.67 — 2026-12-09 · « Découpe de la projection en deux temps, une éviction par pas de sceau »

Relecture du jalon 1.5, partie 2 : noyau M3, mémoire M4 et M5.

- M3 : la découpe d'une page de 2 Mio de la projection physique et le changement de droit se faisaient dans la même écriture, avant `invlpg`. `split_large_page` (mêmes droits) est invalidée avant que `set_page_writable` (qui refuse désormais une grande page : `ProtectError::Large`) ne change le droit.
- M4 : les tables de découpe sont payées par la réserve du noyau (`kernel_reserve`) ; leur nombre est affiché à la fin d'`init` (`physmap: <n> large pages split by seals, <n> kernel frames`), attendu par le scénario `boot`.
- M5 : `Machine::seal_frames_done` évince les PCID une fois par mémoire et par pas de sceau, au lieu d'une fois par trame.
- Tests de l'hôte : découpe sans changement de droit et refus `Large` (mutation : découpe qui retire l'écriture) ; une à deux fins de pas par appel de `memory_protect` sur deux mémoires (mutation : appel retiré, « 512 trames, 0 fins de pas »).
- Conception et manuel de référence à jour.

## 0.4.66 — 2026-12-09 · « Interruptions de périphérique servies, temps du premier fil »

Relecture du jalon 1.5, partie 2 (noyau), mineurs M5 et M6 :

- M6 : un vecteur de 33 à 254 en service à l'APIC (MSI ou broche d'IOAPIC programmés par le détenteur d'un périphérique) faisait paniquer le noyau ; il est désormais `VectorKind::Device`, compté et acquitté, depuis l'anneau 0 comme depuis l'anneau 3. Contrôle du démarrage (interruption envoyée à soi sur le vecteur 33), panique `traps: device interrupt not counted and acknowledged` sinon. Vecteurs 16 à 31 programmés par ce détenteur : écart consigné dans la conception (remappage de l'IOMMU, étape 2).
- M5 : le temps de processeur du fil lancé par `run_user` partait de la mise sous tension (sonde) ou de la fin du fil précédent ; `dispatch::start_clock` le fait partir du lancement. `init` vérifie que son temps ne dépasse pas le temps écoulé depuis l'entrée du noyau.
- Tests : `classify` sur l'hôte ; scénario `boot` (mutations : arme `Device` retirée, panique `unexpected interrupt (vector 33)` ; horloge non posée, `init: cpu time FAILED`).
- Conception et manuel de référence à jour.

## 0.4.65 — 2026-12-09 · « Budget de sceau commun à l'appel »

Relecture du jalon 1.5, partie 2 (mémoire), constat important I1 :

- `memory_protect` vers X scellait chaque mémoire de la plage avec sa propre borne de 512 pages : jusqu'à 4 096 × 512 scellements en un seul appel.
- `seal(mem, &mut budget)` : un budget commun à tout l'appel (`SEAL_STEP` = 512 pages) ; épuisé, `WouldBlock` avant toute écriture d'entrée, l'appel suivant reprend ; une mémoire pas encore commencée n'est pas marquée en cours de scellement.
- Test de l'hôte : deux mémoires de 300 pages protégées X dans une plage, au plus 512 scellements par appel (mutation : budget par mémoire, test en échec).
- Conception et manuel développeur à jour.

## 0.4.64 — 2026-12-09 · « Échéances bornées par battement »

Relecture du jalon 1.5, partie 2 (processus), constat important I3 :

- `Wheel::advance` servait d'un coup tous les fils échus d'un battement : N fils sur la même échéance faisaient N réveils sous le verrou du noyau.
- `advance` prend une borne : au plus `WAKE_STEP` = 64 fils réveillés par battement servi (`thread_tick`), au plus `REFILL_STEP` = 64 groupes rechargés (`refill_groups`) ; borne atteinte, la roue s'arrête juste avant le battement en cours et l'appel suivant reprend sa case (aucun échu perdu, retard d'au plus `n / 64` battements).
- Écart consigné (plan, conception) : une case est lue en entier, un mot par fil non échu.
- Tests de l'hôte : 201 échus servis par tranches de 64 ; 100 fils sur la même échéance réveillés en 64 puis 36 (mutation : borne ignorée, tests en échec).
- Plan, conception et manuel développeur à jour.

## 0.4.63 — 2026-12-09 · « Aucun réveil donné à un fil mourant »

Relecture du jalon 1.5, partie 2 (processus), constat important I2 :

- Le fil en tête d'une notification pouvait appartenir à un processus tué que son démontage n'avait pas encore atteint : `notify` (et les notifications de fin) lui donnaient tous les bits, il était fini sans avoir tourné, et le fil vivant suivant n'était jamais réveillé.
- `signal` sort sans bits les fils de tête d'un mourant (au plus `SIGNAL_SKIP` = 64 par signal) et réveille le premier fil vivant ; borne atteinte, les bits restent dans la notification.
- `reap_thread` sort un fil en attente d'un mourant par `unwait_dying`, qui repasse les bits restants au premier fil qui attend encore : aucun bit ni réveil perdu, travail borné.
- Futex : examiné, pas concerné (réveilleur et fils d'une clé du même processus).
- Tests de l'hôte : saut d'un fil mourant ; 65 fils mourants en tête puis bits repassés par le démontage (mutations : saut retiré, repasse retirée, tests en échec).
- Conception et manuel développeur à jour.

## 0.4.62 — 2026-12-09 · « Démontage servi à chaque battement »

Relecture du jalon 1.5, partie 2 (processus), constat important I1 :

- `reap` n'était servi qu'aux décisions de l'ordonnanceur : un fil seul prêt qui calcule sans appel reprenait à chaque battement, et un processus tué restait `Dying` sans limite (réserve jamais rendue, fin jamais signalée).
- `Kernel::serve_tick` : échéances, recharges, puis un pas borné du démontage (`REAP_STEP`) ; appelé par le battement venu de l'anneau 3 (même quand le fil reprend) et par `run_next`.
- Le fil courant d'un processus mourant cède au battement (`thread_preempt_at_tick`), même seul prêt : l'élection le finit.
- Tests de l'hôte : processus tué mort par les seuls battements, fil courant d'un mourant qui cède (mutations : pas retiré, règle retirée, tests en échec) ; scénario `boot`, ligne `reap:` (mutation : battement sans pas de démontage, `reap: FAILED`).
- Plan, conception et manuel (développeur, référence) à jour.

## 0.4.61 — 2026-12-08 · « Zone XSAVE oubliée avant d'être rendue »

Relecture du jalon 1.5, partie 2, constat critique C1 :

- Un fil sorti sans finir garde son état étendu chargé ; si le démontage d'un ancêtre tué (`reap`) ou l'élection (`thread_pick`, fil d'un mourant) le finissait avant le rangement, sa zone XSAVE revenait au slab et le `XSAVEOPT` suivant (`switch_to` ou repos du cœur) écrivait dans la case rendue.
- Nouvelle obligation de la machine `Machine::forget_thread_state(zone)`, appelée par `end_thread` avant de rendre la zone, quel que soit le chemin qui finit le fil ; le noyau oublie l'état chargé s'il est le sien (`context::forget_area`).
- Garde : `free_frame` panique (`context: extended state of a finished thread at …, frame returned`) si la trame rendue porte l'état chargé.
- Autres pointeurs du noyau vers un objet que `reap` peut rendre, examinés et consignés dans la conception (racine active, `LAST_SPACE`, case PCID, fil courant, `B_FRAME_END`, base de `FS`, pile du cœur, tampon de messages).
- Tests : deux tests de l'hôte (oubli avant le retour de la trame, par le démontage et par l'élection ; mutation : appel retiré, tests en échec) ; scénario `boot`, ligne `orphan:` : le fil d'un petit-enfant charge `xmm0` à `xmm7`, tue son parent et calcule seul (mutation : oubli retiré côté noyau, panique de la garde).
- Manuel (développeur, référence) et conception à jour.

## 0.4.60 — 2026-12-08 · « Mineurs de la relecture du jalon 1.5 »

Relecture du jalon 1.5, mineurs 1, 2, 3, 5, 9 à 15 :

- 1 : sonde de l'init de test qui charge un `rsp` non canonique puis appelle le noyau en boucle 30 ms : retours par `sysretq` et `iretq` sans faute du noyau, sous KVM (Intel) et en émulation (modèles `max` et `EPYC`) ; la ligne devient `… ac and non-canonical rsp spins interrupted`.
- 2 : bloc d'entrée (base de `GS`) à la fin de la page d'entrée, pile d'entrée en dessous : un débordement faute sur la page en lecture seule de la GDT au lieu d'écraser le bloc.
- 3 : `P_KPTI` écrit après le chargement de la paire de racines (une NMI prise avant aurait déduit une mauvaise vue du noyau) ; panique `kpti: P_KPTI set before the pair is loaded` sinon.
- 5 : la raison de la ligne `cpu: kpti on (…)` suit `CR4.PCIDE` effectivement levé, plus `CPUID`.
- 9 : `slot_of` sur une table vide : lecture spéculative de `dir[0]`, dans la page du répertoire ; écrit en commentaire.
- 10 : exécutables indépendants de la position : segments `PT_LOAD` croissants sans page commune, image d'au plus 1 Gio, `PT_GNU_RELRO` dans un segment inscriptible.
- 11 : fin de la dernière page de l'image de démarrage contrôlée nulle (`padding_is_zero`), panique sinon.
- 12, 13, 14 : conception : erratum `SYSRET` d'AMD sans effet en mode 64 bits seul, `#DB` sur une pile de secours avant toute interface de débogage, données lisibles par Meltdown dans la vue utilisateur acceptées et nommées.
- 15 : ancienne racine (page du chargeur, hors de l'allocateur) non rendue, écrit en commentaire.
- Vecteur 256 : ce qu'un cadre d'appel peut voir réécrit, documenté.
- Tests : vecteurs de l'hôte (ELF, image, raison kpti), mutations tuées ; manuel de référence à jour.

## 0.4.59 — 2026-12-08 · « Vue utilisateur contrôlée à chaque création »

Relecture du jalon 1.5, remarque I8 :

- `process_create` contrôle la vue utilisateur du nouvel espace (`user_view_ok` : moitié basse égale à la vue du noyau, entrées 256 à 510 vides, 511 sur l'arbre commun) avant de le rendre ; une entrée du noyau visible serait un bogue du noyau, pas une valeur d'appelant : le noyau s'arrête (`kpti: kernel page visible in the user view`) plutôt que de l'exposer. La conception le promettait (n° 26) ; seul le démarrage et l'oracle du test aléatoire le vérifiaient.
- Test de l'hôte : une paire salie par la machine de test fait paniquer la création (mutation : contrôle retiré, test en échec).
- Manuel de référence : la panique.

## 0.4.58 — 2026-12-08 · « Indice de page masqué »

Relecture du jalon 1.5, remarque I6 :

- `back_frame` (descente de l'arbre des trames d'une mémoire anonyme ou d'une fenêtre, appelée par `memory_map` à la faute, `back_page`, le scellement et l'attente sur un mot) masque l'indice de page contre la longueur de la source par `IndexClamp` après son contrôle (Spectre v1), comme les indices de poignées.
- `frame_at` : pour les autres genres (périphérique, arène, mémoire vive en lecture seule), l'indice ne sert qu'à calculer une adresse physique écrite dans une table, aucun chargement n'en dépend ; écrit en commentaire.
- Test de l'hôte : la machine de test consigne les appels de `clamp` ; une page de mémoire et une page de fenêtre sont masquées contre la longueur de leur source (mutation : contrôle sans masque, test en échec).

## 0.4.57 — 2026-12-08 · « Verdict spéculatif aux règles de Linux »

Relecture du jalon 1.5, remarques I4, I5 et mineurs 6, 7, 8 (règles relues dans les sources de Linux, `common.c`, `bugs.c`, `amd.c`, `cpufeatures.h`, `scattered.c`, `msr-index.h`, `intel-family.h`, `entry_64.S`) :

- `silex-cpufeat` : `Mds` remplacé par `Stale`, familles touchées effacées par `verw` ou exposées : MDS, TAA (avec TSX seulement : `RTM` ou `TSX_CTRL_MSR`), données périmées des E/S projetées (modèles de la liste de Linux sans `FBSDP_NO`, `PSDP_NO`, `SBDR_SSDP_NO` ; effacées avec `FB_CLEAR` ou `MD_CLEAR` et `L1D_FLUSH`), RFDS (`RFDS_CLEAR` ou modèles Atom, sauf `RFDS_NO`), TSA d'AMD 0x19 et 0x1A (sans les trois `TSA_*_NO` ; effacée avec `VERW_CLEAR`). Ligne `spec:` : `stale immune`, ou `stale verw[…] exposed[…]`.
- SRSO : AMD 0x17, 0x19, 0x1A et Hygon 0x18 (Dhyana manquait, 0x1A aussi) ; `ret ibpb-entry` exige `IBPB_BRTYPE` (8000_0021H `EAX` 28, implicite sur AMD 0x17), sinon `ret exposed`.
- ITS (Intel) nommé : `its exposed` sans `ITS_NO` ni `BHI_CTRL`, sous un hyperviseur ou d'un modèle touché ; aucune atténuation possible sans trampolines.
- `Cpuid` lit le modèle affiché (`display_model`) et 8000_0021H `ECX`.
- Entrée : IBRS, IBPB puis la boucle de purge de l'historique (ordre de Linux), à chaque entrée depuis l'anneau 3 ; la boucle reste 5 × 5, comme `clear_bhb_loop` de Linux aujourd'hui (le 12 × 7 rapporté par la relecture n'y est pas).
- Scénarios `spec-ibrs` (`boot`) et `nmi-user-ibrs`, processeur privé d'`ARCH_CAPABILITIES` et de `BHI_CTRL` : sous KVM sur l'hôte Intel, IBRS classique, boucle de purge et `verw` exécutés à chaque passage, `SPEC_CTRL` lu et rétabli par le chemin des piles de secours ; aucun ne faute.
- Tests de l'hôte : un vecteur par règle ; neuf mutations du verdict, chacune tuée.
- Manuel (référence des lignes, guide du développeur, nombres de scénarios), README et conception à jour.

## 0.4.56 — 2026-12-08 · « clac partout, NMI de l'anneau 3 éprouvée »

Relecture du jalon 1.5, remarques I3 et I7 :

- Chemin des piles de secours (NMI, double faute, erreur machine) : `clac` en première instruction ; en IBRS classique, `SPEC_CTRL` lu et gardé dans le mot libre du cadre, valeur d'entrée écrite, valeur lue rétablie au retour (une NMI peut tomber dans la fenêtre de sortie) ; IBPB si la trappe vient de l'anneau 3 et que le verdict le demande à chaque entrée.
- Noyau de développement (`debug-syscalls`) : à l'appel de chaque gestionnaire, `AC` doit être effacé, sinon panique `entry: AC set in the handler (SMAP off)`.
- `init` de test : sonde qui lève `AC`, le relit, puis `ud2` (tuée par le vecteur 6), et sonde qui tourne 30 ms avec `AC` sous les interruptions de la minuterie ; ligne `fault: probe killed (invalid opcode with ac set), ac spin interrupted`. Mutation : sans `clac` au chemin commun, `boot` panique.
- Fonctionnalité `selftest-nmi` et scénarios `nmi-user`, `nmi-user-kpti` : `LINT1` en mode NMI, `init` (`rdi` = 3) fait tourner une sonde avec `AC` levé ; l'hôte envoie `nmi` par le moniteur de QEMU (`-serial mon:stdio`, choisi quand une entrée du scénario contient `Ctrl-A c`) ; le noyau décrit la NMI venue de l'anneau 3 pendant la sonde et arrête QEMU en succès (sans NMI en 10 s, échec). Mutation : sans `clac` au chemin des piles de secours, `nmi-user` panique.
- Manuel (guide du développeur, référence des lignes, nombres de scénarios et de variantes) et README à jour.

## 0.4.55 — 2026-12-08 · « Registres effacés à l'entrée »

Relecture du jalon 1.5, remarque I2 :

- Entrée du noyau : après la sauvegarde du cadre, tous les registres généraux sauf `rdi` (le cadre) et `rsp` sont mis à zéro (`silex_scrub`), sur les chemins de `syscall`, des interruptions et exceptions venues de l'anneau 3, de l'anneau 0 et des piles de secours ; `eax`, `ecx`, `edx` effacés de nouveau après les `wrmsr` d'IBRS et d'IBPB. Aucune valeur de l'utilisateur ne reste vivante pendant le gestionnaire (Linux, `PUSH_AND_CLEAR_REGS`).
- Noyau de développement (`debug-syscalls`, tous les scénarios) : `silex_scrub_check` vérifie ces registres nuls juste avant l'appel du gestionnaire, sinon panique `entry: register not cleared before the handler`. Mutations : sans l'effacement du chemin des interruptions de l'anneau 3, de `syscall`, de l'anneau 0 ou des piles de secours, `kpti-on`, `boot` ou `stack-overflow` échouent sur cette panique.
- Manuel (guide du développeur, entrée du noyau) à jour.

## 0.4.54 — 2026-12-08 · « Cible de performance vérifiée sous KVM »

Passe de corrections de la première relecture du jalon 1.5 :

- `bench` : chaque mesure de l'`init` de test est le minimum de dix tranches de 1 000 tours étalées sur 250 ms par une attente active (une tranche ralentie par l'hôte ne compte plus ; avant, une moyenne de 10 000 tours d'un seul tenant pouvait doubler).
- `xtask` : sous KVM seulement, `bench`, `bench-kpti` et `bench-flat` exigent la cible de la conception, appel nul < 1 000 ns, changement de fil < 2 000 ns, de processus < 3 000 ns (`BENCH_BOUNDS_KVM`, `check_bench`) ; sans KVM, bornes larges inchangées. Contrôle des bornes partagé avec les coûts de `quota-exhaust` (`check_bounds`).
- Relevé sous KVM, cinq lancements par mode : appel nul 93 à 94 ns, fil 351 à 366 ns, processus 604 à 633 ns sans isolation ; 218 à 222, 489 à 500, 757 à 784 ns isolé.
- Manuel (guide du développeur, référence des lignes) à jour.

## 0.4.53 — 2026-12-08 · « Mesures »

Jalon 1.5, tâche 10 (troisième morceau) :

- Fonctionnalité `bench` du noyau : `spec: cost ibpb <n> ns, verw <n> ns, cr3 <n> ns, ibrs <n> ns` (1 000 fois chaque primitive, `absent` si non offerte ou non employée) ; `init` reçoit `rdi` = 2 et écrit `bench: null call <n> ns, thread switch <n> ns, process switch <n> ns` (appel sans service, deux fils puis deux processus qui se cèdent la main, 10 000 fois chacun).
- Scénarios `bench`, `bench-kpti`, `bench-flat` (mode naturel, isolé forcé, immunisé forcé), seuls sur le banc, bornes larges valables sans KVM.
- Sous KVM (machine de développement) : appel nul 93 ns sans isolation, 220 ns avec ; changement de fil 350 / 490 ns ; de processus 615 / 780 ns ; IBPB 101 ns, `verw` 5 ns, `CR3` 61 / 85 ns, IBRS 94 ns.
- `cargo xtask check` : `clippy-kernel` compile le noyau avec `bench` (le module des mesures n'existe qu'avec elle).
- Manuel (guide du développeur, référence des lignes) et plan amendés.

## 0.4.52 — 2026-12-08 · « Sondes, projection géante, fin d'init »

Jalon 1.5, tâche 10 (second morceau) :

- `init` de test : `init: started` (au lieu de `init: hello`) ; trois sondes, chacune un processus enfant tué par sa faute et décrite par `process_status` : déréférence de 0 (`fault: probe killed (page fault at 0x0)`), pile qui déborde (`… (stack overflow at 0x<adresse>)`), lecture de `KERNEL_BASE` (`… (kernel read at 0xffffffff80000000, not present|protection)`) ; `vm: <n> MiB mapped, first and last page touched` (min(4 Gio, trois quarts des trames libres), 4096 Mio avec 8 Gio) ; `abi: hostile arguments refused` ; enfin `init: all checks passed` et `process_exit(0)`.
- Le noyau n'écrit plus `boot: ok` : la fin d'`init` en code 0 arrête QEMU en succès ; tous les scénarios attendent ou interdisent `init: all checks passed`.
- `process_status` rend l'octet bas du code d'erreur de l'exception (bits 24–31 de `rdi`) ; `silex_cap::End::Fault` porte ce code.
- Texte d'entrée du noyau placé à la fin du texte : la première page du noyau n'est plus dans la vue utilisateur en mode isolé (la sonde y voyait `protection`).
- `xtask` : le mot de la sonde du noyau doit correspondre à la ligne `cpu: kpti` qui la précède (`kernel_probe_mismatch`), dans tout scénario ; `big-memory` attend `vm: 4096 MiB…` ; nouveaux scénarios `budget-kpti` et `budget-flat` (budgets dans les deux modes forcés des tables du noyau).
- Conception (`process_status`), manuel (guides, référence des lignes, scénarios) et plan amendés (écarts listés dans la section « Sortie série attendue »).

## 0.4.51 — 2026-12-08 · « Appels du jalon 1.4 servis depuis l'anneau 3 »

Jalon 1.5, tâche 10 (premier morceau) :

- Le répartiteur sert depuis l'anneau 3 `handle_duplicate` (2), `handle_info` (3, trois résultats), `object_destroy` (4), `memory_derive` (11), `memory_physical` (15), `endpoint_create` (40), `interrupt_create` (60) et `interrupt_msi_message` (63, deux résultats), qui rendaient `NotSupported`.
- Les appels des jalons suivants sont nommés un à un dans le répartiteur (`process_set_cpus`, `endpoint_revoke` à `reply_receive`, `notification_bind`, `interrupt_bind`, `interrupt_ack` : `NotSupported`) : un appel ajouté à `silex-abi` ne compile plus sans être servi ou rangé ; `interrupt_trigger` (73) rend `UnknownSyscall` sans `debug-syscalls`, comme `debug_write`.
- Tampon de messages du fil initial d'`init` (prévu par le plan) : une page projetée sous la page de garde de la pile (`InitLayout::messages`, plage de la pile décalée d'une page), tenue par le fil (`Kernel::thread_set_messages`, mêmes règles que `thread_create`, `BadState` au second), adresse passée dans `rsi`.
- `silex-sys` : `handle_duplicate`, `handle_info` (`Info`), `object_destroy`, `memory_derive`, `memory_physical`, `endpoint_create`, `interrupt_create`, `interrupt_msi_message` ; `silex_main(arg, messages)`.
- `init` de test : écrit et relit son tampon de messages ; ligne `calls: …`, chaque appel servi réussi puis refusé au moins une fois (scénarios `boot`, `big-memory`, `kpti-*`).
- Tests sur l'hôte (tampon du fil initial, place du tampon sous la garde) ; manuel (guide du développeur, référence des lignes et des erreurs) et plan amendés.

## 0.4.50 — 2026-12-08 · « Attente par adresse »

Jalon 1.5, tâche 9 :

- `futex_wait(adresse, valeur, échéance)` (55) et `futex_wake(adresse, n)` (56) servis : adresse alignée sur 4 et valeur sur 32 bits (`InvalidArgument`), mot dans l'espace utilisateur et lu par la copie gardée (`BadAddress` en cas de faute, jamais de panique), `WouldBlock` si le mot diffère ou si l'échéance est 0, attente sur la clé exacte (espace, adresse) avec échéance servie par la roue (`TimedOut`) ; lecture et mise en attente dans le même appel, sous le verrou du noyau : aucun réveil perdu.
- `futex_wake` réveille au plus `min(n, 64)` fils dans l'ordre d'arrivée et rend leur nombre.
- Rangement : une page de 512 seaux par processus, prise au premier `futex_wait` qui attend, débitée à son compte, rendue à son démontage ; chaque seau est un anneau de clés triées par adresse, une clé étant son premier fil en attente (aucune mémoire prise par attente). Parcours borné à 64 clés par appel, avec reprise sans état : `futex_wait` rend `FUTEX_AGAIN` (1), `futex_wake` 0 avec `rsi` = 1 ; `silex_sys::futex_wait` et `futex_wake` recommencent.
- Un fil d'un processus qui meurt sort de sa clé ; `usercopy::read_user_u32`.
- Tests sur l'hôte et sous Miri (refus, clé exacte et ordre d'arrivée, borne des réveils, parcours repris, échéances, clés par processus et mort, test aléatoire de parcours entrelacés) ; `init` de test : ligne `futex: 2 woken by one wake, refusals and deadline checked`.
- `cargo xtask check` : le test aléatoire de l'attente par adresse a sa propre étape Miri (`miri-cap-futex`).
- Manuel (guide du développeur, référence des lignes et des erreurs) et plan amendés.

## 0.4.49 — 2026-12-08 · « Porteur de budget éprouvé, élection bornée »

Jalon 1.5, deux points laissés en suspens par la tâche 8 :

- Test aléatoire (hôte et Miri) : arbres de processus, budgets réglés à divers niveaux, fils qui tournent, cèdent ou finissent, morts, kills et fermetures dans tous les ordres ; à chaque pas, tout membre d'un groupe désigne un porteur vivant qui se désigne lui-même. Il a trouvé une fuite : un processus `Created` dont la dernière poignée était fermée restait tenu par ses fils garés, que personne ne pouvait plus démarrer. Il meurt désormais tué, ses fils avec lui (test dédié).
- Une élection (`thread_pick`) saute au plus 64 fils (`PICK_STEP` : fils de processus mourants finis, fils de groupes épuisés mis de côté), puis rend la main ; le répartiteur recommence sans se reposer tant qu'une file n'est pas vide (`thread_queued`).
- Les mises de côté à l'élection, borne haute des préemptions sans effet, sont comptées par cœur (`thread_late_set_asides`).
- Conception (mort d'un processus), manuel (guide du développeur) et plan amendés.

## 0.4.48 — 2026-12-08 · « Budgets de processeur par groupe »

Jalon 1.5, tâche 8 :

- `process_set_budget(proc, temps_ns, période_ns)` (26) : `proc`, pas encore démarré (`BadState` sinon, `MANAGE` exigé), porte un groupe de budget neuf pour lui et ses futurs descendants ; période de 100 ms à 10 s, temps de 10 ms à 64 périodes (`InvalidArgument`) ; refusé (`AccessDenied`) à un appelant qui est lui-même dans un groupe limité. Un enfant rejoint le groupe de son créateur ; le groupe racine est illimité.
- Temps de processeur compté au groupe à chaque entrée depuis l'anneau 3 et à l'élection (TSC converti en ns). Un fil d'un groupe épuisé est mis de côté quand il cède (battement, retour d'appel, réveil) ou à son élection, jusqu'à la période suivante, servie au battement par une roue des groupes (au plus 64 fils rendus par battement) ; chaque mise de côté est comptée, `process_status` la rend dans `r9`. Un dépassement est dû à la période suivante, au plus une période entière. Précision : 10 ms.
- `silex-sched` : `Budget` (bornes, périodes, dette), `WheelLinks` séparé de `Links` (la roue sert aussi aux groupes), `RunQueues::append`, `parts`, `from_parts`.
- Scénario `budget` (nouveau, seul sur le banc ; noyau `selftest-budget`, `init` reçoit `rdi` = 1) : une sonde à 20 ms par 100 ms tourne 1 s d'horloge ; `budget: <n> ms of cpu in 1000 ms, throttled <k> times` avec `n` de 150 à 260 et `k` ≥ 8 (mesuré : 225 ms, 11 fois). `silex_sys::process_set_budget`.
- Manuel (guide du développeur, référence des lignes et des erreurs) et plan amendés.

## 0.4.47 — 2026-12-08 · « Un fil qui se tue ne reprend jamais, prouvé »

Jalon 1.5, preuve laissée en suspens en 0.4.44 :

- L'issue du retour d'un appel système est décidée dans `silex-cap` (`Kernel::thread_after_call` → `AfterCall::End`, `Yield` ou `Resume`) : la fin du processus de l'appelant passe avant tout `need_resched`. Test de l'hôte ; le répartiteur la traite par un `match` exhaustif.
- Toute entrée depuis l'anneau 3 (appel, exception) d'un fil dont le processus meurt panique (`entry: a thread of a dying process ran in ring 3`). Retirer la fin du fil au retour d'un appel qui tue son propre processus ne passait inaperçu d'aucun test (le fil repris fautait aussitôt sur son espace retiré) : la ligne `tree:` de `boot` et `kpti-*` le voit désormais.
- Manuel (référence des messages, guide du développeur).

## 0.4.46 — 2026-12-08 · « Miri de silex-cap ramené sous quatre minutes »

Jalon 1.5, tâche 7 (fin) :

- `memory_map` d'une mémoire anonyme ou d'une fenêtre ne fait plus un tour vide par page (un million de tours pour 4 Gio) : la boucle qui écrit les entrées ne tourne que pour les genres présents dès l'appel. Sous Miri, les tests des projections paresseuses de 4 Gio passent de 200 s à 7 s et de 250 s à 56 s.
- Test aléatoire des poignées : sous Miri seulement, les invariants sont vérifiés tous les dix pas et au dernier (sur l'hôte, à chaque pas) ; mêmes opérations, mêmes chemins : 387 s ramenées à 73 s.
- `cargo xtask check` : les quatre tests les plus longs de `silex-cap` sous Miri (`protect_and_unmap…`, `a_deep_chain…`, `random_handle…`, `a_long_sparse_range…`) ont chacun leur étape (`miri-cap-protect`, `-chain`, `-random`, `-sparse`), en parallèle du reste du paquet (Miri exécute les tests d'un paquet sur un seul cœur) ; le contrôle d'existence accepte un module `tests` à la racine du paquet.
- Miri de `silex-cap` dans `cargo xtask check` : mesures avant et après dans le rapport du jalon.
- Manuel (référence, `InvalidArgument`) : la projection coupée par `memory_unmap` n'est plus refusée depuis 0.4.45, et la borne de 512 pages ne vaut plus que pour `memory_map` d'un genre sans arbre de trames (depuis 0.4.41).

## 0.4.45 — 2026-12-08 · « Projections voisines refusionnées »

Jalon 1.5, tâche 7 (suite) :

- Les projections voisines identiques (contiguës, même `Memory`, décalage continu, mêmes droits permis, même accès) sont refusionnées après `memory_protect` (avec la voisine d'avant, entre elles, avec celle d'après l'arrêt) et après `memory_map` (avec ses deux voisines) : une passe, un seul glissement de la table, travail borné par les projections touchées. Des `memory_protect` répétés n'épuisent plus la limite de 4 096 projections.
- `memory_unmap` coupe en deux une projection coupée par une borne de la plage au lieu de rendre `InvalidArgument` (`Exhausted` au-delà de 4 096 projections, rien retiré) : une plage projetée en deux appels peut ne plus faire qu'une projection.
- Tests de l'hôte (et Miri) ; manuel (guide du développeur) et plan amendés.

## 0.4.44 — 2026-12-08 · « Scénarios des processus sous QEMU »

Jalon 1.5, tâche 7 (suite) : l'`init` de test éprouve sous QEMU ce qui ne l'était que sur l'hôte.

- `idle: timer interrupts taken while the core rested` : `system_stats` compte les repos du cœur finis par un battement de la minuterie reçu dans l'anneau 0 (`r8`).
- `big: 600-page seal resumed on WouldBlock, its death served in bounded steps` : 600 pages scellées par une projection exécutable reprise sur `WouldBlock`, puis la mémoire relâchée meurt en au moins 600 / 64 pas, comptés par `system_stats` (`r9`, `Kernel::reap_steps`).
- `resched: a lower band woke init, which ran before the caller resumed` : `need_resched` entre deux bandes, la notification reçue par `process_grant`.
- `tree: kill took the subtree, granted handles used, a self-kill never resumed` : `process_kill` d'un enfant emporte son petit-enfant ; un enfant qui se tue pendant l'appel ne reprend pas.
- `handle_close` branché au répartiteur ; `silex_sys::system_stats` rend une structure `Stats`, `silex_sys::handle_close` ajouté ; l'`init` de test ferme la mémoire de `lazy:`.
- Banc : quatre lignes exigées par `boot` et `kpti-*` ; manuel (référence des lignes, guide du développeur) et plan amendés.

## 0.4.43 — 2026-12-08 · « process_kill et process_start bornés par appel »

Jalon 1.5, tâche 7 (suite) :

- `process_kill` ne marque plus que le processus visé (`P_KILL_TREE`) : son démontage tue ses enfants, une unité par enfant, et chacun tue les siens à son tour. Un descendant déjà mourant mais pas encore démonté tue encore les siens.
- Le démontage commence par les enfants (rattachés au parent du mourant, tués s'il a été tué) au lieu de finir par eux.
- Un mourant entre dans la liste de travail juste derrière sa tête : un démontage qui tue ou relâche un processus pendant son pas reste en tête, et l'entrée ajoutée n'est plus perdue quand ce démontage finit dans le même pas (défaut latent corrigé).
- `process_start` rend prêts au plus 64 fils garés par appel (`START_STEP`) et rend `WouldBlock` tant qu'il en reste ; le processus est `Running` dès le premier appel. `silex_sys::process_start` recommence de lui-même.
- La fin d'un fil ne déplace le curseur du démontage que dans l'étape des fils (ailleurs le curseur est un indice).
- Plan, manuel (guide du développeur, codes d'erreur : `WouldBlock`, `BadState`) amendés.

## 0.4.42 — 2026-12-08 · « Sceau borné, mort d'une mémoire par pas »

Jalon 1.5, tâche 7 (suite) : plus aucun travail proportionnel à la taille
d'une mémoire dans un appel ni dans un pas du démontage.

- **`silex-memobj`** : `free_step`, un pas de la libération d'un arbre de
  pages (une page passée par un rappel puis rendue, ou le plus grand
  sous-arbre vide sauté ; nœuds vidés rendus), au plus `hauteur + 1`
  trames par pas.
- **`silex-cap`** : le sceau scelle au plus 512 pages par appel ; dès le
  premier pas la source est en cours de scellement (`FLAG_SEALING`, plus
  jamais inscriptible) ; `memory_map` et `memory_protect` exécutables
  rendent `WouldBlock` sans rien projeter tant qu'il n'est pas fini. Un
  sceau qui manque de trame (`OutOfMemory`) garde son travail et reprend
  au prochain appel (il ne rend plus les alias déjà scellés).
- La mort d'une mémoire anonyme entre dans la liste de travail du cœur
  (`dying`), servie par `reap` avant les processus, une unité par pas de
  `free_step` ; une page scellée retrouve son alias inscriptible, est
  mise à zéro, puis rendue ; le compte est remboursé à la fin.
- Noyau : les autotests servent la liste de travail (`settle`) avant de
  compter les trames rendues ou les alias rendus.
- Tests de l'hôte : sceau de 1 300 pages en trois appels sans rien
  projeter, source non inscriptible dès le premier pas ; sceau repris
  après un manque de trame ; mort d'une mémoire de 1 300 pages en plus de
  20 services de 64 unités, remboursée à la fin ; libération par pas d'un
  arbre de hauteur 3 creux.

## 0.4.41 — 2026-12-08 · « Pages prises à la demande, travail borné par appel »

Jalon 1.5, tâche 7 (suite) : pages paresseuses, `memory_unmap` et
`memory_protect` bornés par appel.

- **`silex-cap`** (`aspace.rs`) : une projection d'une mémoire anonyme ou
  d'une fenêtre n'écrit aucune entrée, quelle que soit sa longueur ;
  `Kernel::user_fault(p, adresse, accès)` prend la page (trame de la
  `Memory`, tables débitées au processus) si la projection le permet
  (`BadAddress` hors projection, `AccessDenied` sinon). Les autres genres
  restent présents dès l'appel, au plus 512 pages. Chaque projection garde
  son accès (`MAP_ACCESS`) et son décalage (`MAP_OFFSET`).
- `memory_unmap` et `memory_protect` parcourent les tables par un
  parcours borné (`walk` : 512 entrées présentes, 512 tables ou entrées
  absentes sautées) et rendent le nombre de pages traitées ;
  `memory_protect` coupe les projections à ses bornes, `memory_unmap`
  raccourcit celle que l'arrêt coupe et rend les tables vidées à chaque
  table parcourue.
- **`silex-memobj`** : `user_range` ne borne plus la longueur.
- **Noyau** : faute de page de l'anneau 3 servie (`dispatch::page_taken`)
  avant la mort du processus ; copies d'`usercopy` reprises après la prise
  de la page manquante par le pager de l'appel (le point de reprise rend
  les octets restants) ; `memory_protect` (14) branché ; autotests adaptés
  (pages prises par `user_fault`).
- **`silex-sys`** : `memory_unmap` rend les pages traitées,
  `memory_protect` ajouté. `init` de test : ligne `lazy: 640 pages mapped
  in one call, taken on demand, protected and unmapped in pieces`.
- Tests de l'hôte : projection de 4 Gio sans entrée écrite, fautes servies
  ou refusées, au plus 512 entrées par appel et projections coupées ou
  raccourcies, au plus 512 tables lues par appel sur une plage creuse ;
  l'oracle vérifie l'accès et la trame de chaque page présente ; fautes de
  page dans le test aléatoire.

## 0.4.40 — 2026-12-08 · « Cycle de vie des processus, démontage incrémental »

Jalon 1.5, tâche 7 (suite) : états des processus, arbre, démontage par
pas, notification de fin, `process_status` complet.

- **`silex-cap`** (`process.rs`) : états `Created` → `Running`
  (`process_start`, `MANAGE`) → `Dying` → `Dead`, qui remplacent
  `FLAG_DYING` et `FLAG_DEAD` ; un fil créé dans un processus `Created`
  attend `process_start` (`TS_PARKED`) ; `process_grant` (`MANAGE` sur un
  enfant `Created`, `DUPLICATE` sur la poignée, droits inclus, étiquette
  gardée) ; liste des fils de chaque processus et arbre des processus
  (parent, premier enfant, frères) ; `process_kill` tue le sous-arbre par
  un parcours itératif ; `process_create(quota, bande, notification,
  bits)` lie une notification de fin (`SEND`), signalée à `Dead`, après
  le retour de la limite au compte qui l'avait réservée ; `process_status`
  rend état, cause (`Exited`, `Killed`, `Fault`) et vecteur, code ou
  adresse de la faute, compte et temps de processeur.
- **Démontage incrémental** : un processus mourant entre dans la liste
  de travail de son cœur (`Kernel::reap`, pas de `REAP_STEP` = 64
  unités) : fils sortis de leur file, de leur attente et de la roue puis
  finis (leurs poignées fermées partout), cases et pages de la table,
  projections, entrées des tables de pages, enfants rattachés à son
  parent. La fin du dernier fil d'un processus démarré le termine
  (`Exited(0)`).
- **`silex-sched`** : files d'exécution doublement chaînées
  (`Links::prev`, `RunQueues::remove`) pour sortir un fil en temps
  constant.
- **Noyau** : un pas de démontage à chaque décision de l'ordonnanceur,
  le démontage fini au repos avant `hlt` ; appels 21, 22, 24 et 25
  branchés ; temps de processeur compté au TSC à chaque entrée depuis
  l'anneau 3 ; un appelant dont le processus meurt pendant l'appel ne
  reprend pas.
- **`silex-sys`** : `process_create` avec notification, `process_grant`,
  `process_start`, `process_kill`, `process_status`.
- **`init` de test** : l'enfant est démarré par `process_start` ; après
  sa faute, `init` attend sa notification de fin et lit `process_status`
  : ligne `fault: faulty child killed alone, dead with vector 14 at its
  address` exigée par `boot`, `big-memory` et `kpti-*`.
- Décisions : un mort garde dans son compte l'enregistrement de ses
  enfants vivants (il n'est `Dead` qu'après eux) ; la mort d'une `Memory`
  relâchée par le démontage reste d'un tenant (proportionnelle à sa
  taille).
- Manuel, plan.

## 0.4.39 — 2026-12-08 · « Notification de fin d'un fil »

Jalon 1.5, tâche 7 (suite) : l'écart « notification de fin refusée »
de la tâche 6 est levé.

- **`silex-cap`** : la `ThreadSpec` désigne une notification de fin
  (bits 32 à 63 de `handles`, `SEND` exigé, `end_bits` non nuls ; 0 et 0
  sinon, `InvalidArgument` pour l'un sans l'autre) ; le fil la tient
  (`T_END_NOTIF`, `T_END_BITS`) et `thread_finished` la signale, puis la
  relâche.
- **`init` de test** : la fin des deux fils en attente est attendue par
  leur notification de fin (au lieu d'une boucle de `thread_yield`) ;
  ligne `wait: … , thread ends notified`.
- Mutation : signal retiré de `thread_finished` → le test de l'hôte
  échoue, `boot` dépasse son délai.
- Manuel, plan.

## 0.4.38 — 2026-12-08 · « Notifications, attente avec échéance, repos du cœur »

Jalon 1.5, tâche 7 (première partie).

- **`silex-cap`** : objet `Notification` (`notification_create`,
  `notify` avec `SEND`, `wait` avec `RECEIVE`) : bits rendus et effacés,
  `WouldBlock` pour une échéance 0, sinon attente (`Waited::Block`,
  `thread_block`) : la référence du fil passe à la liste d'attente (ordre
  d'arrivée), qui tient la notification ; échéance inscrite dans la roue
  du cœur (`Kernel.wheels`), servie par `thread_tick` (`TimedOut`) ;
  chaque `notify` réveille le premier arrivé avec tous les bits présents.
  Résultat rangé dans le fil (`thread_take_result`). `thread_should_yield`
  (`need_resched`). `sys_system_stats` (contrôle : `READ` sur la racine
  des interruptions, cœur servi).
- **`silex-sched`** : `Wheel::advance` passe les liens à son rappel (le
  rappel chaîne les fils échus par leur lien de roue).
- **Noyau** : roue servie au battement venu de l'anneau 3 et au repos
  (battement = instant monotone ÷ 10 ms : jamais en avance) ; sans fil
  prêt, le cœur se repose (`dispatch::idle` : état étendu rangé par
  `context::park`, `sti; hlt; cli`, temps de repos compté) — la panique
  `sched: no thread to run` disparaît ; résultat d'une attente posé dans
  le cadre à la reprise ; un réveil plus prioritaire fait céder le fil
  courant au retour de l'appel ; `system_stats` (trames libres et
  totales, ns de repos, un cœur).
- **`silex-sys`** : `notification_create`, `notify`, `wait`,
  `system_stats` ; `Raw` rend tous les registres de résultat.
- **`init` de test** : bits, `WouldBlock`, échéance de 30 ms servie
  pendant le repos et jamais avant, deux fils en attente réveillés dans
  l'ordre d'arrivée ; `system_stats` et ses refus. Ligne `wait: deadline
  never early, waiters woken in order` exigée par `boot`, `big-memory`,
  `kpti-*`.
- Mutations : réveil du dernier arrivé, arrondi inférieur de l'échéance,
  fil réveillé laissé dans la roue, bits non effacés, `need_resched`
  jamais levé (tests de l'hôte) ; repos remplacé par la panique, résultat
  non posé dans le cadre, réveil du dernier, repos non compté (QEMU).
- Manuel, plan (tâche 7 : état).

## 0.4.37 — 2026-12-08 · « Sceau de l'alias : aucun autre PCID ne garde l'ancien droit »

Jalon 1.5 : preuves laissées ouvertes par la tâche 6, aucun défaut trouvé.

- **Contrôle du démarrage** (`userinit::alias_change_proof`) : l'espace
  de la racine, en case, écrit l'alias d'une trame dans la projection
  physique ; inactif, il voit cet alias scellé puis rendu inscriptible.
  À chaque fois sa case de PCID doit avoir disparu, son rechargement doit
  émettre exactement une écriture de `CR3` sans `NOFLUSH` (compteur tenu
  sur la valeur écrite) et ses tables doivent montrer le nouveau droit.
  La ligne `pcid: reused slot kept, …` le dit (`alias seal and unseal
  flushed the other spaces`).
- **Contrôle permanent, indépendant du cache** (`pcid::note_kernel_pcid`) :
  à tout changement de la moitié haute, tout PCID autre que celui de
  `CR3` est noté ; le recharger avec `NOFLUSH` avant de l'avoir vidé
  panique (`pcid: a kernel mapping changed and a PCID that held it was
  reloaded without a flush`). Tenu dans `takeover::load_space` et
  `takeover::load_root`.
- Mutations : `set_alias_writable` sans éviction → `boot`, `kpti-on`,
  `kpti-off` paniquent (`an alias change kept another space's slot`) ;
  éviction du cache retirée et contrôles du démarrage neutralisés → le
  contrôle indépendant panique dans les trois.
- Manuel : guide du développeur, référence.

## 0.4.36 — 2026-12-08 · « Deux processus alternent ; PCID repris prouvé »

Jalon 1.5, tâche 6 et fin du report B : isolation des registres entre
processus, et une case de PCID reprise ne lit plus une page retirée
pendant que son espace était inactif.

- **`init` de test** : crée un enfant (`process_create`), écrit son code
  par une projection RW retirée puis le projette RX chez l'enfant (sceau,
  alias en lecture seule ; une nouvelle projection RW est refusée),
  partage une page, lance un fil chez lui. Les deux, qui ne cèdent
  jamais, alternent en vérifiant `xmm0`, `ymm0`, x87, `r12`–`r15` et
  `fs:0`. Puis, pendant que l'enfant est inactif, `init` retire une page
  qu'il lisait : rechargé, il ne la lit plus (il faute et meurt ; une
  lecture servie serait notée). Ligne `pcid: page removed while inactive
  unreadable after reload`.
- **Noyau** : `pcid::lost_translation` note à part (hors du cache) chaque
  espace qui perd une traduction inactif ; son chargement suivant doit
  être sans `NOFLUSH`, sinon panique. Ligne `pcid: <n> reloads after an
  inactive unmap, all flushed` après `init`. `process_create` et
  `memory_unmap` branchés.
- Mutations : éviction retirée (contrôles du démarrage neutralisés) →
  panique au rechargement, 3 fois sur 3 dans `boot`, `kpti-on`,
  `kpti-off` ; motif de l'enfant faussé → `fpu: FAILED (registers or
  fs:0 seen across processes)`.
- Manuel : guide du développeur, référence.

## 0.4.35 — 2026-12-08 · « Fils préemptés : l'ordonnanceur tourne »

Jalon 1.5, tâche 6 : le noyau ordonnance les fils.

- **Répartiteur** (`kernel/src/dispatch.rs`) : changer de fil = élire le
  suivant (`silex-cap`), charger son espace s'il change, son état étendu
  et sa base de `FS` (`context::switch_to`, la sauvegarde XSAVE tourne
  enfin), sortir vers son cadre. Battement venu de l'anneau 3 : tourniquet
  (`thread_preempt_at_tick`). Une faute, `process_exit` ou la fin du
  dernier fil terminent le processus : la racine rend la main ; un autre
  meurt et le cœur passe au fil suivant.
- **Appels** : `thread_create` (28 ; `ThreadSpec` copiée puis validée,
  cadre `entry`/pile/`arg`), `thread_set_tls` (29), `thread_exit` (30),
  `thread_yield` (31), `clock_now` (70 ; monotone depuis l'entrée du
  noyau, UTC) ; `memory_create` et `memory_map` branchés pour l'`init` de
  test. `silex-sys` : leurs enveloppes.
- **`init` de test** : deux fils qui ne cèdent jamais alternent et
  vérifient chacun `xmm0`, la moitié haute de `ymm0` (AVX), le mot de
  contrôle x87, `r12`–`r15` et `fs:0` ; `thread_set_tls` puis des
  `thread_yield` ; `clock_now`. Lignes `sched: alternated 3 times`,
  `tls: ok`, `fpu: ok`, `clock: utc <s>`, exigées par `boot`,
  `big-memory` et `kpti-*` (texte `FAILED` interdit).
- Mutations : sans sauvegarde XSAVE, ou sans `FS_BASE` au changement de
  fil, `fpu: FAILED` ; sans préemption, délai dépassé ; résultat rendu
  dans `rdx` (preuve du correctif de 0.4.33), `init: stack map FAILED`.
- Plan amendé (écarts de la tâche 6), manuel (guide du développeur,
  référence).

## 0.4.34 — 2026-12-08 · « Fils dans silex-cap : thread_create, files d'exécution »

Jalon 1.5, tâche 6 : la logique des fils dans `silex-cap`, sur l'hôte
(le noyau les branche au commit suivant).

- **`silex-abi::ThreadSpec`** (64 octets, `#[repr(C)]`) et
  `THREAD_SPEC_VERSION` = 1 ; `ThreadSpec::from_bytes`.
- **`sys_thread_create`** : `MAP` sur le processus appelant par son
  indice 1, `MANAGE` sinon ; version, `entry`, pile (alignée sur 16, ses
  16 octets du dessous dans l'espace utilisateur), `fs_base` (moitié
  basse canonique), tampon de messages (`Memory` anonyme ou fenêtre,
  `READ`, `WRITE`, `MAP`, tenue avec la trame de sa page, prise aussitôt),
  notification de fin `NotSupported` jusqu'à la tâche 7. Fil et zone
  XSAVE au compte du processus cible ; poignée chez l'appelant ; rien
  débité par un refus.
- **`thread_set_tls`** (base dans la moitié basse canonique),
  **`thread_ready`**, **`thread_pick`** (bande puis arrivée ; un fil d'un
  processus qui meurt est fini au passage, jamais élu),
  **`thread_preempt_at_tick`**, **`thread_process_dies`** (jamais la
  racine), **`thread_finished`** (compte des fils vivants, `P_THREADS`),
  **`thread_drain`**.
- Enregistrement d'un fil : liens de file et de roue, tampon de messages
  (classe de 512 octets) ; `RunQueues` par cœur dans `Kernel`
  (`CPUS` = 1).
- Cinq tests (champs refusés un à un, droits, tampon de messages rendu
  avec le fil, élection par bande et mourant jamais élu, base de `FS`).

## 0.4.33 — 2026-12-08 · « Résultat d'un appel système dans rdi »

Correctif d'un écart trouvé en route : le noyau rendait le résultat d'un
appel dans `rdx`, alors que la conception (4.4) et le manuel le placent
dans `rdi` (les résultats dans `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9`).

- `dispatch` : résultat dans `rdi`.
- `silex-sys` : `Raw { rax, rdi }` ; l'enveloppe déclare désormais tous
  les registres d'arguments comme rendus par le noyau (ils pourront
  porter des résultats).
- Aucun appel servi n'avait encore de résultat non nul (`debug_write`
  rend 0) : la preuve vient avec `clock_now` (tâche 6).

## 0.4.32 — 2026-12-08 · « silex-sched : files, tourniquet, roue des échéances »

Jalon 1.5, tâche 6 (logique pure, sur l'hôte et sous Miri).

- Nouvelle crate **`silex-sched`** (`lib/sched/`, `no_std`, sans
  `unsafe`) : `Band` (0 à 3), `RunQueues` (une file par bande, premier
  arrivé premier servi, la bande la plus prioritaire gagne),
  `preempt_at_tick` (tourniquet d'un battement de 10 ms à bande égale,
  jamais pour une bande moins prioritaire, toujours depuis le repos),
  `preempt_on_wake` (bande strictement plus prioritaire), `Wheel` (roue
  de 256 cases d'un battement, chaînage dans les deux sens, insertion et
  retrait en O(1), au plus 256 cases parcourues par avance),
  `tick_at_or_after` (arrondi au supérieur : jamais en avance),
  `elapsed_ns` et `utc_ns` (128 bits, saturés).
- Liens des fils dans leur enregistrement (`Links`) : aucune capacité
  fixe ; une structure par cœur, que le jalon 1.8 multiplie sans
  réécriture.
- Dix tests : bandes, ordre d'arrivée, tourniquet de deux fils qui ne
  cèdent jamais, réveil, échéances au-delà d'un tour, saut de 450
  battements, retrait en tête, au milieu et en queue, échéance passée,
  temps sur 128 bits.
- README et guide du développeur : la crate.

## 0.4.31 — 2026-12-08 · « Plus aucune page exécutable avec un alias inscriptible »

Correctif d'un défaut trouvé en route : les pages de code que le noyau
remplit lui-même pour l'anneau 3 (programme de l'autotest de l'anneau 3,
sonde `wrgsbase`) étaient exécutables par un processus tout en gardant un
alias inscriptible dans la projection physique, contre la règle W^X à
travers les alias (conception 6.3).

- `vmm::seal_kernel_frame` / `vmm::unseal_kernel_frame` : alias en
  lecture seule avant la projection exécutable, rendu inscriptible après
  le retrait, avant de rendre la trame.
- `vmm::check_exec_aliases(espace)` : avant le premier passage à l'anneau 3
  de chaque espace (autotest, sonde, `init`), toute page exécutable par
  l'utilisateur doit avoir un alias en lecture seule ; panique `exec
  alias: frame … executable at … has a writable alias` sinon. L'autotest
  de l'anneau 3 exige ses deux pages exécutables vues.
- `vmm::split_tables` : tables de découpe comptées, déduites du bilan de
  trames de l'autotest de l'anneau 3.
- Manuel : guide du développeur, référence (paniques).

## 0.4.30 — 2026-12-08 · « Vidage du PCID prouvé sans compter sur la TLB »

Jalon 1.5, report de la tâche 5 : le contrôle « un retrait dans un
espace inactif est honoré au rechargement » ne dépend plus de ce que la
TLB matérielle garde (il manquait la faute une fois sur douze sous KVM).

- **Hôte** : `PcidCache` éprouvé contre un modèle de TLB (étiquettes
  PCID et `| 0x800`, génération de chaque projection) : douze espaces
  pour huit cases, chargements, accès des deux vues, retraits dans
  l'espace actif (`invlpg`, puis `INVPCID` ou vidage de la vue
  utilisateur) et inactif, morts d'espaces, pages du noyau changées ;
  huit suites de 50 000 pas, avec et sans `INVPCID`. Toute traduction
  périmée ou d'un autre espace lue fait échouer le test ; il exige aussi
  qu'une part des accès soit servie par la TLB (cases reprises exercées).
- **Noyau** : `pcid::note_kernel_load` et `pcid::note_user_load` comptent
  les écritures de `CR3` sans `NOFLUSH` sur la valeur réellement écrite
  (`takeover::load_space`, `entry::prepare_views`). Contrôle du
  démarrage : le chargement de la case reprise ne vide rien (`panic:
  pcid: a reused slot was loaded with a flush`), celui qui suit le
  retrait dans l'espace inactif vide exactement une fois (`panic: pcid:
  the reload after an inactive unmap did not flush`) ; la relecture de
  la page retirée reste en complément.
- Nouvelle ligne `pcid: reused slot kept, reload after an inactive unmap
  flushed (<k> kernel, <u> user flushes)`, ou `pcid: off` : exigée par
  `boot`, `kpti-on`, `kpti-off` ; `pcid: off` par `kpti-nopcid`.
- Manuel : guide du développeur (PCID par espace), référence (ligne et
  paniques).

## 0.4.29 — 2026-12-08 · « Alias en lecture seule des mémoires scellées »

Jalon 1.5, report de la tâche 5 : une trame qu'un processus peut
exécuter n'est plus inscriptible par aucun alias du noyau (52 scénarios).

- **`silex-paging::set_page_writable`** : pose ou retire le droit
  d'écriture d'une seule page de 4 Kio ; une page de 2 Mio qui la couvre
  est d'abord découpée en 512 pages de mêmes droits et mêmes trames (bit
  `PAT` ramené au bit 7), sans rien changer si la table manque
  (`ProtectError::OutOfFrames`). Quatre tests d'hôte.
- **`silex-cap`** : `Machine::seal_frame` et `Machine::unseal_frame`.
  Le sceau d'une source anonyme, posé désormais **avant** la projection
  (ou la protection) exécutable, prend toutes ses pages et scelle l'alias
  de chacune ; s'il ne peut finir, il rend les alias déjà scellés et rien
  n'est projeté (`OutOfMemory`). À la mort de la mémoire : alias rendu
  inscriptible, trame mise à zéro, puis rendue. La machine simulée panique
  à toute écriture, mise à zéro ou libération d'une trame scellée ; deux
  tests (toutes les pages scellées puis rendues ; échec au milieu, par
  `memory_map` et par `memory_protect`).
- **Noyau** : `vmm::set_alias_writable` (découpe, `invlpg`,
  `pcid::kernel_mapping_changed`). Autotest à chaque démarrage
  (`objects::seal_self_test`, après `caps:`) : alias en lecture seule
  exigé, puis inscriptible à nouveau à la mort de la mémoire.
- **Scénario `seal-alias`** (`selftest-seal-alias`) : le noyau écrit par
  l'alias d'une trame scellée ; faute `(protection violation, write,
  supervisor)` exigée, `seal-alias: STILL WRITABLE` interdit.
- Plan amendé (le report de 0.4.27 est levé) ; manuel : scénario, refus
  du sceau, paniques `seal:`.

## 0.4.28 — 2026-12-08 · « SMEP, SMAP et alias éprouvés »

Jalon 1.5, tâche 5 : trois scénarios de protection (51 scénarios).

- **`smep`** (`selftest-smep`) : dans l'espace de la racine, avant
  `init`, le noyau appelle un `ret` de la page exécutable de la sonde
  `wrgsbase`. Attendu : `smep: calling 0x…`, puis une faute de page
  `(protection violation, instruction fetch, supervisor)`. Interdit :
  `smep: NOT ENFORCED`.
- **`smap`** (`selftest-smap`) : le noyau lit la même page hors
  d'`usercopy`. Faute `(protection violation, read, supervisor)` ;
  interdit : `smap: NOT ENFORCED`.
- **`exec-alias`** (`selftest-exec-alias`) : au chargement d'`init`, le
  noyau écrit par la projection physique dans la première trame de son
  texte (l'octet relu puis réécrit tel quel). Faute `(protection
  violation, write, supervisor)` ; interdit : `exec-alias: STILL
  WRITABLE`.
- **`xtask`** : `supervisor_fault_scenario`, et un test des verdicts. La
  faute exigée, une échappée refusée, une page absente refusée.
  Comptes documentés : 51 scénarios, 40 variantes.

## 0.4.27 — 2026-12-08 · « Le texte d'init reste dans l'image, sans alias inscriptible »

Jalon 1.5, tâche 5 : décision sur les segments en lecture seule
d'`init`. Ils restent projetés directement depuis l'image de démarrage,
sans copie, à trois conditions tenues et testées.

- **(a) Aucune projection inscriptible de l'image** : toute `ReadOnlyRam`
  (image, mémoire du noyau, dérivée) est scellée dès sa naissance,
  `M_WRITERS` reste nul. Test
  `read_only_ram_is_sealed_from_birth_and_never_counts_a_writer`.
- **(b) Alias en lecture seule** : le chargeur passe l'image à
  `map_physical_memory` comme plage non inscriptible
  (`KernelFile::read_only_range`), et le contrôle de la projection
  physique la voit aussi. Le noyau vérifie chaque page
  (`panic: boot image: writable alias at …`).
- **(c) Mécanisme général** : sceau d'une mémoire anonyme (0.4.26).
- **Plan** : la tâche 5 et « Chargement d'`init` » décrivent ce que fait
  le code. L'alias des trames d'une mémoire anonyme scellée est reporté
  au premier chargeur qui en scelle une (`rt::dl`).

## 0.4.26 — 2026-12-08 · « Projections triées, sceau sur compte nul »

Jalon 1.5, tâche 5 : table des projections et sceau.

- **`silex-uspace`** : `MAX_MAPPINGS` = 4096, et `lower_bound` (au plus
  13 comparaisons pour 4096 clés). Le « 12 » du plan était impossible
  (4097 réponses possibles) ; le plan est corrigé.
- **`silex-cap`, table triée** (`maps.rs`) : les projections d'un
  processus sont rangées par adresse dans au plus 8 pages de 512 mots,
  débitées au processus et rendues quand la table rétrécit. Elles
  remplacent la liste chaînée (`P_MAPS`, `MAP_NEXT`). Chevauchement,
  retrait et protection passent par la dichotomie. Au-delà de 4096
  projections : `Exhausted`. Une projection de 0 page est refusée.
- **Compte des projections inscriptibles** : `MAP_WPAGES` par
  projection, `M_WRITERS` sur la source. Il est tenu par `memory_map`,
  `memory_protect` (page par page), `memory_unmap` et la mort d'un
  espace.
- **Sceau** : une projection ou une protection exécutable d'une mémoire
  anonyme (ou d'une fenêtre) est refusée (`Busy`) tant que la source a
  une projection inscriptible, la projection elle-même comprise. Une
  fois acceptée, elle scelle la source. Arène et périphériques restent
  `NotSupported`.
- **Tests** : sceau du plan (P RW sur une fenêtre, Q RX refusé puis
  accepté), comptes rendus au retrait et à la mort, 4096 projections
  puis `Exhausted`. L'oracle `check` vérifie que la table est triée, les
  pages de la table, les pages inscriptibles et `M_WRITERS`.

## 0.4.25 — 2026-12-08 · « Un PCID par espace »

Jalon 1.5, tâche 5 : le cache de PCID est branché.

- **`silex-uspace`** : `PcidCache` garde par case « vue utilisateur à
  vider » (levée quand la case est prise neuve ou par `flush_user_view`,
  baissée par `user_view`). Nouvelle méthode `invalidate_all_but`. Trois
  tests d'hôte.
- **Noyau, `pcid`** : cache du cœur 0. `takeover::load_space` charge un
  espace sous le PCID de sa case : `NOFLUSH` si la case est reprise,
  vidage si elle est neuve. La racine du noyau garde le PCID 0
  (`load_root`). `entry::prepare_views` prend le PCID de l'espace actif
  pour les deux vues (utilisateur : `| 0x800`), et `INVPCID` vise ce PCID.
  `LAST_USER_ROOT` et `FLUSH_USER` disparaissent.
- **Évictions** : un retrait de page dans un espace inactif
  (`KernelMachine::invalidate`, auparavant sans effet) et la mort d'un
  espace (`retire_space`) évincent sa case. Un retrait dans la moitié
  haute (`vmm::unmap`) évince toutes les cases sauf l'active : sous
  tables isolées, les pages du noyau ne sont pas globales.
- **Contrôle du démarrage** : la page de la sonde `wrgsbase` est lue dans
  l'espace de la racine, puis retirée pendant qu'il est inactif. Sa case
  doit avoir disparu, et l'espace rechargé ne doit plus traduire la page.
  Sinon `panic: pcid: …`.

## 0.4.24 — 2026-12-08 · « CR4 construit de rien »

Jalon 1.5, tâche 5 : mineur 4 de la relecture des tâches 1 à 4.

- **`silex-cpufeat`** : `cr4(features, pcid_allowed)` construit `CR4` de
  rien : `PAE` (obligatoire en mode 64 bits), `SMEP`, `SMAP`, `OSFXSR`,
  `OSXMMEXCPT`, `OSXSAVE`, plus `UMIP`, `MCE`, `PGE` et `PCIDE` s'ils sont
  annoncés. Jamais `FSGSBASE`, `PCE`, `TSD`, `LA57` ni aucun autre bit.
  `Cpuid` lit aussi `01H:EDX` (`MCE` bit 7, `PGE` bit 13). Deux tests
  d'hôte, dont un processeur qui annonce tout.
- **Noyau** : `features::init` écrit cette valeur, au lieu d'ajouter des
  bits à celle du micrologiciel, puis la relit (`panic: cpu: CR4 is …`).
  Un micrologiciel qui laisserait `FSGSBASE` levé ne permet plus à un fil
  de changer sa base de `GS` depuis l'anneau 3.
- **Sonde `wrgsbase`** : avant `init`, un fil de la racine exécute
  `wrgsbase` en anneau 3. Il doit fauter (`#UD`) et ce fil seul se
  termine ; `init` tourne ensuite dans le même processus. Si
  l'instruction passe, `panic: cpu: wrgsbase allowed in ring 3`.
  `userinit::run_thread` lance un fil de la racine (sonde et `init`). Le
  contrôle du changement d'espace porte désormais sur ce premier fil
  (`entry: no barrier on the switch to the root's space`).

## 0.4.23 — 2026-12-08 · « Chaque fil a son état étendu, ses bases et sa barrière »

Jalon 1.5, tâche 5, deuxième pas : contexte d'un fil hors de sa
`TrapFrame`.

- **`silex-cap`** : `thread_new(p, xsave_bytes)` prend une zone XSAVE
  (case de slab de 1 à 2048 octets, alignée sur 64, payée par le
  processus) ; `thread_xsave`, `thread_fs_base`. La zone est rendue au
  compte noté dans le fil (`free_paid`) : `XSAVE` écrit la zone entière,
  aucun mot du noyau n'y est rangé.
- **Noyau, `context`** : zone neuve remplie du gabarit avec `XSTATE_BV`
  à zéro (état initial, rien du démarrage) ; au passage à un autre fil,
  `XSAVEOPT` (à défaut `XSAVE`) range l'état chargé, `XRSTOR` charge le
  suivant ; `FS_BASE` = base du fil, `KERNEL_GS_BASE` = 0. Contrôle du
  démarrage : la valeur que l'autotest de l'anneau 3 laisse dans `xmm0`
  ne doit pas atteindre `init`.
- **Noyau, `entry`** : toute sortie vers un espace autre que le dernier
  (racine rendue comprise, `forget_space`) passe par IBPB s'il existe et
  remplit le RSB (seize tours de deux `call`, `lfence`, comme Linux) ;
  contrôle du démarrage sur la sortie vers `init`.

## 0.4.22 — 2026-12-08 · « init tourne à l'anneau 3 dans son espace »

Jalon 1.5, tâche 5, premier pas : objet `Thread`, répartiteur des appels
système, chargement d'`init` depuis l'image de démarrage.

- **`silex-cap`** : objet `Thread` (`thread_new`, `thread_frame`,
  `thread_process`, `put_thread`), payé par le compte de son processus,
  qui le tient et porte sa `TrapFrame` ; `ThreadRef`, comme `ProcessRef`,
  tient son objet et se rend. `install_boot_image` : l'image de démarrage
  est la capacité d'indice 6 de la racine (`ReadOnlyRam`, `READ` et `MAP`).
- **`silex-boot-info`** : `boot_image_frames` convertit l'adresse de
  l'image (projection physique) en adresse physique et nombre de pages.
- **`silex-uspace`** : `init_layout` place `init` (base alignée sur 2 Mio
  dans [4 Gio, 64 Gio), pile de 256 Kio sous une page de garde dans
  [64 Gio, 128 Gio), étendue bornée à 1 Gio).
- **Noyau** : `userinit` charge `init` dans l'espace de la racine (segment
  en lecture seule projeté sans copie depuis l'image, segment inscriptible
  copié, relocations `RELATIVE`, `RELRO` en lecture seule), tire le
  placement de `rdrand` (sinon TSC et ligne `aslr: no rdrand, weak
  entropy`), écrit `user: init entered at <n> ms` et le lance ; `boot: ok`
  reste écrit après `process_exit(0)`, `kernel: init exited (…)` et échec
  sinon.
- **Répartiteur** (`dispatch`) : numéro d'appel ramené dans [0, 80) par
  `Clamp` avant l'aiguillage (Spectre v1) ; `ProcessRef` du fil courant
  prise à l'entrée et rendue avant la sortie ; `process_exit` et
  `debug_write` (fonctionnalité `debug-syscalls`, 4096 octets au plus,
  ASCII imprimable seul) ; une exception venue de l'anneau 3 termine le
  fil, jamais de panique.
- **`entry::run_user` / `return_to_kernel`** : lancement d'un fil et
  retour au noyau, partagés par l'autotest de l'anneau 3 et `init`.
- **`xtask`** : `debug-syscalls` ajoutée à tout noyau de `run` et `test`,
  absente de `dist` ; marque `SILEX-TEST-BUILD: ` refusée par `dist` ;
  `boot`, `big-memory` et les scénarios `kpti-*` attendent `user: init
  entered at ` puis `init: hello`.

## 0.4.21 — 2026-12-08 · « L'image de démarrage ne peut plus couvrir la mémoire du noyau »

Correctif de sécurité (relecture des tâches 1 à 4 du jalon 1.5, I9).

- **Défaut corrigé** : le noyau vérifiait que l'image de démarrage est
  dans de la mémoire `Loader`, pas qu'elle est disjointe de sa propre
  mémoire `Loader` (tables de pages, `BootInfo`, tableau des régions).
  Une erreur du chargeur aurait fait de ces pages une `ReadOnlyRam`
  projetée dans `init` à la tâche 5 : tables du noyau lisibles depuis
  l'anneau 3. Sous carte tronquée, seule une région `Usable` transmise
  était exclue.
- **`silex-boot-info`** : `boot_image_check`, carte tronquée : chaque
  région transmise que l'image touche doit être `Loader` (ni `Usable`, ni
  `Kernel`, ni réservée).
- **Noyau** : `physmap::kernel_frame_in` cherche une trame du texte, des
  données, de la pile, de la racine ou de toute table de pages active
  dans l'image (adresses physiques : `boot_image - PHYS_OFFSET`) ; le
  `BootInfo` et le tableau des régions sont aussi exclus. Paniques
  `boot image: overlaps the kernel <partie>`, `… the boot info`, `… the
  memory map`. La mémoire vive sous carte tronquée reste attestée par la
  projection physique (elle ne couvre que la mémoire vive ; l'image doit
  y être projetée).
- **Chargeur** : fonctionnalités `selftest-bootimg-over-bootinfo` et
  `selftest-bootimg-over-tables` (image annoncée sur la page du
  `BootInfo`, sur la table racine).
- **Scénarios** `bootimg-over-bootinfo` et `bootimg-over-tables` (48
  scénarios) : l'ancien noyau acceptait ces images et ne s'arrêtait
  qu'au format (`bad boot image magic`). Les segments et la pile du noyau
  sont des régions `Kernel`, déjà refusées par le contrôle des régions.

## 0.4.20 — 2026-12-08 · « Un `syscall` sous `USER_TOP` ne fait plus paniquer le noyau »

Correctif de sécurité (relecture des tâches 1 à 4 du jalon 1.5, I1).

- **Défaut corrigé** : un `syscall` placé dans les deux derniers octets de
  la dernière page projetable rend `rip = USER_TOP` ; `exit_to_user`
  paniquait sur `rip >= USER_TOP`. Tout processus pouvait arrêter le
  système d'une instruction.
- **Noyau** : `exit_to_user` ne refuse plus qu'un `rip` non canonique
  (≥ 2^47), que le processeur ne rend jamais (seul un défaut du noyau y
  mène ; panique `entry: return to non-canonical <adresse>`). `USER_TOP`
  sort par `iretq` (la garde de `sysretq` reste `rcx < USER_TOP`) et la
  faute d'exécution arrive à l'anneau 3. Revue des autres contrôles du
  chemin de sortie : `cs`, `ss` et `rflags` sont forcés ou assainis, sans
  panique ; aucune autre valeur venue de l'utilisateur n'atteint une
  panique (le cas d'un `rsp` non canonique rendu par `iretq` reste à la
  passe de correctifs, mineur 1 de la relecture).
- **Autotest de l'anneau 3** : deux étapes de plus — `syscall` à
  `USER_TOP - 2` (cadre de vecteur 256, `rip = rcx = USER_TOP`), puis
  faute de page de l'anneau 3 sur `USER_TOP`. L'ancien garde fait échouer
  `boot` et `kpti-on` en panique.

## 0.4.19 — 2026-12-08 · « Retrait d'une table vide : l'entrée de racine quitte aussi la vue utilisateur »

Correctif de sécurité (relecture des tâches 1 à 4 du jalon 1.5, C1).

- **Défaut corrigé** : tables du noyau isolées, le retrait de la dernière
  projection d'une entrée de racine (`memory_unmap`, `prune_at`) vidait
  l'entrée dans la vue du noyau seulement ; la vue utilisateur gardait un
  pointeur vers la table de niveau 3 rendue à l'allocateur. Une trame
  reprise ensuite (par exemple une `Memory` anonyme projetée en écriture
  par le même processus) aurait été lue comme table de pages par l'anneau
  3 : toute la mémoire physique accessible.
- **`silex-cap`** : `write_table_entry` est le seul chemin des tables de
  la moitié basse vers une entrée de table ; au niveau 4 il passe par
  `write_root_entry` (les deux vues), à la création comme au retrait.
  Aucun autre écrivain d'entrée de racine sous 256 (la moitié haute est
  écrite une fois par `init_process`).
- **Tests** : l'essai d'opérations aléatoires tourne aussi avec les tables
  isolées et vérifie `user_view_ok` de chaque processus vivant à chaque
  pas ; projection puis retrait dans l'essai des racines en paire ;
  l'autotest de l'anneau 3 projette une page seule dans l'entrée 3 de la
  racine, la retire et contrôle la vue avant d'entrer à l'anneau 3
  (`entry: ring-3 self-test setup failed: user view after unmapping a lone
  mapping`). Les trois échouent sur l'ancien code (`kpti-on` et
  `kpti-nopcid` en panique, `kpti-off` inchangé).

## 0.4.18 — 2026-12-08 · « Image de démarrage, exécutables indépendants de la position, heure UTC »

Jalon 1.5, tâche 4.

- **`silex-bootimg`** (nouvelle crate, sans `unsafe`) : format de
  `\silex\boot.img` (en-tête `SILEXIMG`, 64 entrées au plus, nom ASCII,
  fichiers alignés sur 4 Kio sans chevauchement, `init` en premier) ;
  lecture entièrement validée, écriture pour `xtask`.
- **`silex-elf`**, module `pie` : exécutables statiques indépendants de
  la position (`ET_DYN`) ; segments jamais W+X, `PT_GNU_STACK` exigé et
  non exécutable, ni `PT_TLS` ni `PT_INTERP`, table dynamique réduite à
  `DT_RELA`, relocations `R_X86_64_RELATIVE` seules et chacune dans un
  segment inscriptible, plage `PT_GNU_RELRO`.
- **`BootInfo` version 10** : adresse et longueur de l'image de démarrage,
  heure UTC (`GetTime` juste avant la sortie des services de démarrage,
  `efi_time_to_unix`, fuseau non précisé pris pour UTC) et TSC du même
  instant, bit 2 de `flags` (`BOOT_INFO_UTC`) ; `boot_image_check`
  (l'image doit être dans la mémoire `Loader`, réservée ; carte tronquée :
  hors de toute région `Usable` transmise, constaté par le scénario
  `truncate`).
- **Chargeur** : lit `\silex\boot.img` et le laisse en mémoire
  `LOADER_DATA` ; erreur `boot: error: cannot read boot image`.
- **Noyau** : vérifie l'image (adresse, régions `Loader`, pages
  projetées, format) puis `init` (`Pie::parse`) ; lignes `bootimg: 1
  file, init <n> bytes` et `time: utc <secondes>` ; panique `boot image:
  …` sinon.
- **Espace utilisateur** : `user/sys` (`silex-sys` : `_start`,
  enveloppe `syscall`, `process_exit`, `debug_write`, panique vers
  `process_exit(EXIT_PANIC)`) et `user/init` (`init` de test). `xtask`
  les compile en exécutables indépendants de la position
  (`relocation-model=pie`, `-z separate-loadable-segments`, dans
  `target/user`), vérifie chacun avec `silex_elf::pie` et range l'image
  sur chaque partition et dans `dist` ; `clippy-kernel` les vérifie aussi.
- **Scénarios** `corrupt-boot-image` et `invalid-init` : 46 scénarios
  (47 avec le lent) ; `boot` et `big-memory` exigent `bootimg:` et
  `time: utc 1`.
- **Preuves** : rouge d'abord (E0425, E0422, E0560 dans
  `silex-boot-info`) ; mutations tuées : contrôle W+X et contrôle du type
  de relocation retirés (`silex-elf`), contrôles de chevauchement, d'`init`
  en premier, de la table et des noms retirés (`silex-bootimg`), drapeau
  UTC jamais posé, image jamais lue par le chargeur, image jamais
  vérifiée par le noyau, `init` jamais vérifié.
- **Constat** : `GetTime` sous OVMF rend l'heure de l'hôte, fuseau non
  précisé.

## 0.4.17 — 2026-12-08 · « Tables du noyau isolées, protections spéculatives »

Jalon 1.5, tâche 3.

- **Verdict** (`silex-cpufeat`, sans `unsafe`) : `kpti` (tables isolées
  sauf `RDCL_NO` ou AMD et Hygon ; mode imposé par `test-kpti-on` ou
  `test-kpti-off`) et `spec` (IBRS amélioré, automatique ou classique,
  IBPB, `verw` si `MD_CLEAR` et pas `MDS_NO` et `TAA_NO`, IBPB à chaque
  entrée sur AMD 0x17 et 0x19 sans `SRSO_NO`, `BHI_DIS_S` ou boucle de
  purge, SSB) ; valeurs de `SPEC_CTRL`. Lignes `cpu: kpti …` et
  `spec: …`.
- **Isolation** (`kernel/src/entry.rs`, `isolate`) : racine du noyau et
  racine de chaque espace en paire alignée sur 8 Kio (vue du noyau, vue
  utilisateur) ; arbre commun de la vue utilisateur (texte d'entrée,
  paramètres d'entrée, IDT, GDT et TSS, page d'entrée, piles de secours :
  18 pages), contrôlé feuille par feuille (`silex-uspace`,
  `entry_view_allowed`) ; pages du noyau non globales hors du texte
  d'entrée (`silex-paging`, `visit_leaves`), vérifié ; bascules de `CR3`
  à chaque entrée et sortie, et sur les piles de secours ; PCID
  utilisateur 0x800, `NOFLUSH` sauf changement d'espace, mort d'espace
  ou retrait de page sans `INVPCID`. Ligne `kpti: user view holds 18
  kernel pages, all in the entry area`.
- **`silex-cap`** : racine en paire et deux pages au compte quand les
  tables sont isolées (`Machine::user_view_top`, `alloc_pair`,
  `min_process_quota`), entrées de racine sous 256 écrites dans les deux
  vues, `user_view_ok`.
- **GDT, TSS et IDT en lecture seule** dans les deux modes (pages de la
  zone d'entrée ; `ltr` par l'alias inscriptible) ; `CR4.PCIDE` levé dès
  que PCID existe ; `SPEC_CTRL` permanent ou IBRS automatique posés une
  fois.
- **`silex-uspace`** : `PcidCache` (8 PCID par cœur, pour le changement
  de contexte de la tâche 5) et `entry_view_allowed`.
- **Scénarios** `kpti-on`, `kpti-nopcid` (`pcid=off`), `kpti-off` : 44
  scénarios (45 avec le lent) ; `boot` et `big-memory` exigent `cpu: kpti`
  et `spec:`. L'autotest de l'anneau 3 relit la page du noyau après une
  sortie par `iretq` ; le code d'erreur attendu suit le mode (absente si
  isolées). `cargo xtask dist` refuse un noyau qui porte la marque
  `SILEX-TEST-BUILD` des fonctionnalités de test.
- **Constats** : sous KVM sur l'hôte (Intel, `RDCL_NO`) : `kpti off
  (rdcl_no)`, `v2 eibrs`, `mds verw`, `bhi hw`, `ssb exposed` ; le modèle
  `max` de QEMU sans KVM s'annonce AMD et sans PCID : `kpti off (amd)`.
  Les deux modes isolés ne sont donc vus que par les scénarios imposés.
- **Preuves** : rouge d'abord (E0425, E0422 dans `silex-cpufeat`,
  `silex-uspace`, `silex-paging` ; `QuotaExceeded` dans `silex-cap`) ;
  mutations tuées : page de la pile du noyau ajoutée à la vue
  utilisateur, bascule de `CR3` retirée à l'entrée par interruption
  (double faute), vue utilisateur égale à celle du noyau, bit « globale »
  laissé, vue utilisateur non chargée par `iretq` puis par `sysretq`,
  entrée de racine non recopiée dans la vue utilisateur.

## 0.4.16 — 2026-12-08 · « Entrée et sortie de l'anneau 3 »

Jalon 1.5, tâche 2.

- **Points d'entrée et de sortie** (`kernel/src/entry.rs`, section
  `.entry.text`, bornée par `__entry_text_start` et `__entry_text_end`) :
  les 256 points d'entrée des vecteurs y passent depuis `trap.rs` ; venue
  de l'anneau 3, le chemin fait `clac`, `swapgs`, `lfence`, recopie le
  cadre de la pile d'entrée vers la `TrapFrame` du fil courant et passe sur
  la pile du cœur ; `syscall` range un cadre synthétique (vecteur 256).
  Sortie par `sysretq` (cadre de `syscall`, `rip` sous `USER_TOP`) ou par
  `iretq` (cadre recopié sur la pile d'entrée, `cs` et `ss` forcés à ceux
  de l'anneau 3) ; `rflags` assaini dans les deux cas ; `verw` en dernière
  instruction s'il est demandé. Chemin propre aux piles de secours, sans
  `GS`. `clac` aussi à toute entrée depuis l'anneau 0.
- **Zone d'entrée** (`CPU_ENTRY_BASE` = `0xFFFF_FFFF_E400_0000`) : page
  des paramètres d'entrée en lecture seule (choix de protection, tous nuls
  avant la tâche 3), page d'entrée du cœur 0 (bloc sous `GS`, pile
  d'entrée), `TSS.RSP0` fixe ; MSR `STAR`, `LSTAR`, `FMASK`, `GS_BASE`,
  `KERNEL_GS_BASE`, `EFER.SCE`.
- **`silex-uspace`** (nouvelle crate, sans `unsafe`) : bornes de l'espace
  utilisateur, `user_range`, `is_user_address`.
- **Copies** (`kernel/src/usercopy.rs`) : `stac`, `rep movsb`, `clac`,
  table des exceptions ; une faute de page de l'anneau 0 sur une adresse
  utilisateur à une instruction de copie rend `BadAddress`, toute autre
  reste une panique.
- **Spectre v1** : `IndexClamp` dans `silex-abi` (`mask`, `Arithmetic`) ;
  le noyau la fait en `cmp`, `sbb`, `and` ; `silex-cap` masque chaque
  indice de poignée après son contrôle (`Machine: IndexClamp`), et refuse
  désormais un indice au-delà des cases déjà servies.
- **Projections exécutables** : `check_access` permet `EXECUTE`, `pte`
  omet NX pour une page exécutable ; `silex-cap` n'en permet que d'une
  `Memory` qui ne peut plus être projetée en écriture (`ReadOnlyRam`,
  nouvelle fonction `read_only_memory`), `NotSupported` sinon en
  attendant le sceau (tâche 5).
- **Autotest de l'anneau 3** (`kernel/src/usertest.rs`, ligne
  `entry: ok`, exigée par `boot` et `big-memory`) : deux `syscall`
  vérifiés, copies et SMAP (lecture sans `stac` qui faute), faute de page
  sur une page du noyau et `#GP` de `hlt` reçus depuis l'anneau 3,
  battement de la minuterie reçu depuis l'anneau 3 ; tout est rendu.
- **Faits vérifiés** : `SYSRET` et `IRET` lèvent `#GP(0)` sur un `rip`
  non canonique, avant de quitter l'anneau 0 (SDM vol. 2, transcription
  felixcloutier) : la sortie refuse tout `rip` hors de l'espace
  utilisateur.
- **Venue de l'anneau 3 reconnue au sélecteur exact** (`cs` = 0x23 sur
  16 bits) : une interruption sur un vecteur d'exception à code d'erreur
  décale le cadre, et `rsp + 24` est alors `rflags` (bit 5 toujours nul) ;
  le scénario `interrupt-17` l'a montré avec le seul test des deux bits
  bas. Le chemin des piles de secours ne bascule `CR3` qu'en mode isolé :
  le scénario `stack-overflow` a fini en triple faute quand la racine du
  noyau avait le bit 12 levé.
- **Preuves** : rouge d'abord (E0425, E0599) ; mutations tuées : `stac`
  retiré de la copie, `hlt` remplacé par `nop`, `CR4.SMAP` jamais levé,
  `rbx` non rétabli par `sysretq`, `swapgs` de sortie retiré (double
  faute), comparaison du masquage inversée, contrôle d'indice retiré
  dans `slot_of`.

## 0.4.15 — 2026-12-08 · « Processeur : SMEP, SMAP, XSAVE exigés »

Jalon 1.5, tâche 1.

- **`silex-cpufeat`** (nouvelle crate, `lib/cpufeat`, sans `unsafe`,
  testée sur l'hôte et sous Miri) : `Cpuid` (feuilles 01H, 07H.0, 07H.2,
  0DH.1, 8000_0008H, 8000_0021H, MSR `IA32_ARCH_CAPABILITIES`),
  `Features`, `accept` (SMEP, SMAP, XSAVE exigés, dans cet ordre, refus
  nommé), `xcr0` (x87 et SSE, AVX s'il est annoncé, jamais AVX-512),
  `xsave_class` (zone d'un fil en classe de slab 1 024 ou 2 048),
  `Vendor`, `display_family`. Positions des bits vérifiées dans le SDM
  vol. 2A (`CPUID`) et dans Linux (`cpufeatures.h`, `scattered.c`).
- **Noyau** (`kernel/src/features.rs`) : au tout début, avant toute
  allocation et le premier espace d'adressage, refus `panic: unsupported
  CPU: no SMEP` (`no SMAP`, `no XSAVE`) ; sinon `CR4.SMEP`, `CR4.SMAP`,
  `CR4.UMIP` (s'il existe), `CR4.OSFXSR`, `CR4.OSXMMEXCPT`,
  `CR4.OSXSAVE`, `CR0.MP` = 1, `CR0.EM` = `CR0.TS` = 0, `XCR0` ; gabarit
  XSAVE d'un nouveau fil (`fninit`, `MXCSR` = 0x1F80, `xsave64`). Ligne
  `cpu: smep smap umip, xsave 832 bytes` après `caps: ok`.
- **Scénarios** `no-smap` et `no-xsave` (`-cpu …,smap=off`,
  `…,xsave=off`) : refus décrit, code 35, ni `heap: ok` ni `caps: ok` ;
  `boot` et `big-memory` exigent la ligne `cpu:`. 41 scénarios (42 avec
  le lent).
- **Fait vérifié** (« à vérifier » du plan) : QEMU 11.1 sans KVM, modèle
  `max`, offre SMEP, SMAP, UMIP, XSAVE, XSAVEOPT et AVX (même ligne
  `cpu:` qu'avec KVM).
- **Preuves** : rouge d'abord (E0422/E0425, crate vide) ; mutations
  tuées : bit de SMAP décalé, classe XSAVE dès 0 octet, AVX toujours
  levé, famille étendue mal décalée (tests de l'hôte) ; refus retiré du
  noyau → `no-smap` et `no-xsave` échouent (« attente non satisfaite »).
- **Documentation** : manuel (référence : lignes `cpu:` et refus ;
  administrateur : refus ; utilisateur ; développeur : crate et
  scénarios), README.

## 0.4.14 — 2026-12-08 · « Coûts mesurés sur des tours étalés »

- **Défaut constaté** : une suite parallèle sous KVM a échoué sur
  `quota-exhaust` (`coût de création : 64 ns, au-delà de 60 ns sous
  KVM` ; `cost: object 64 ns, lookup 16 ns, destroy 16 ns per handle`) :
  les cinq tours consécutifs ont tous été ralentis par la charge de
  l'hôte, qui dure plus qu'eux.
- **Correction, sans relâcher la borne** : le noyau prend le minimum de
  25 paires de tours, une par battement de la minuterie (étalées sur
  250 ms), le verrou du noyau rendu entre deux paires ; deux tours par
  paire, le premier après `hlt` trouvant le processeur refroidi
  (création à 13 ou 14 ns avec un seul tour par attente).
- **Documentation** : conception 6.3 (« Coûts mesurés sans contrôle »,
  révisé), référence (ligne `cost:`).
- **Mesures** (0.4.14, mêmes méthodes qu'en 0.4.0 et 0.4.8) :
  - noyau (`kernel/src`) : 3 862 lignes de Rust, dont 2 495 hors
    commentaires et lignes vides (3 456 et 2 193 à la 0.4.8) ; hors tests
    et hors commentaires, `lib/cap` 1 394 lignes (1 372), `lib/memobj`
    305 (269), `lib/acpi` 395, `lib/apic` 300 ;
  - `kernel.elf` : 171 240 octets (167 Kio, 150 552 à la 0.4.8) ;
    chargeur `BOOTX64.EFI` : 83 968 octets (82 Kio, inchangé) ;
  - scénario `boot` (`cargo xtask test boot`, artefacts déjà construits) :
    0,8 à 2,5 s avec KVM, 1,1 à 1,2 s sans ; `quota-exhaust` 1,1 à 2,8 s
    avec KVM, 1,5 s sans ;
  - `frames: 59432 free of 59432` (`boot`), 59 431 dans `quota-exhaust`,
    avec et sans KVM (59 438 et 59 436 à la 0.4.8 ; non vérifié trame à
    trame) ;
  - `quota-exhaust` : `quota: exhausted at 59217 pages`, réserve du noyau
    160 trames gardées ;
  - coûts (minimum de 25 paires de tours, TSC) : création d'une
    `Endpoint` 6 ns avec KVM, 66 ns sans ; recherche d'une poignée 1 ns,
    11 ns sans ; destruction 3 ns par poignée (objet tenu par 1 001
    poignées), 19 à 20 ns sans.

## 0.4.13 — 2026-12-08 · « Chaque exclusion de la racine des périphériques éprouvée par l'autotest »

- **Autotest** : la racine des périphériques doit refuser la première et
  la dernière page de chaque région d'un genre exclu, de chaque morceau
  de mémoire réservée par le micrologiciel hors de l'ECAM, des IOAPIC, de
  l'APIC local, des tables ACPI lues et de l'arène, et une page du code,
  des données, de la pile, du tas, de la racine des tables de pages, de
  la dalle (processus racine) et des métadonnées de l'allocateur. Toutes
  sont essayées ; chaque page donnée est écrite
  (`caps: <classe> page 0x… derived from the device root`) avant la
  panique `caps: <n> excluded pages derived from the device root`.
- **Défaut corrigé** : quand le micrologiciel range ses tables ACPI dans
  une région `Reserved` (scénario `acpi-reserved`), les tables lues
  étaient dérivables de la racine ; leurs plages sont désormais exclues.
- **Exclusion retirée** : celle de l'arène DMA, redondante avec sa région
  `Usable` (aucune mutation ne pouvait la montrer utile) ; l'arène reste
  essayée.
- **Mutations sous QEMU** (chacune vue échouer, aucune laissée) : retirer
  `Usable` (régions, métadonnées de l'allocateur, arène, tas, dalle),
  `Kernel` (régions, code, données, pile), `Loader` (régions, racine des
  tables), `AcpiReclaimable`, `AcpiNvs`, `Firmware` (régions),
  `FirmwareReserved` (morceaux à `0xFDDA000` et `0xFEFFC000`), la page de
  l'APIC local, les pages des IOAPIC (`boot`), les tables ACPI
  (`acpi-reserved`) ; adresse d'une sonde inconnue (`caps: probe address
  unknown`).
- **Outils du noyau** : `vmm::physical` (adresse physique d'une adresse
  virtuelle), `frames::metadata`, `apic::table_ranges`,
  `ProcessRef::address`.
- **Documentation** : conception 4.2 et 6.3 (« Chaque exclusion
  éprouvée »), guide du développeur et référence ; la sortie du scénario
  `boot` du README remise à sa valeur réelle (pages vérifiées, trames,
  adresse de l'arène).
- **Mesures** (0.4.13, mêmes méthodes qu'en 0.4.0 et 0.4.8) :
  - noyau (`kernel/src`) : 3 849 lignes de Rust, dont 2 488 hors
    commentaires et lignes vides (3 456 et 2 193 à la 0.4.8) ; hors tests
    et hors commentaires, `lib/cap` 1 394 lignes (1 372), `lib/memobj`
    305 (269), `lib/acpi` 395, `lib/apic` 300 ;
  - `kernel.elf` : 171 200 octets (167 Kio, 150 552 à la 0.4.8) ;
    chargeur `BOOTX64.EFI` : 83 968 octets (82 Kio, inchangé) ;
  - scénario `boot` (`cargo xtask test boot`, artefacts déjà construits) :
    0,8 à 2,5 s avec KVM, 1,1 à 1,2 s sans ;
  - `frames: 59432 free of 59432` (`boot`), 59 431 dans `quota-exhaust`,
    avec et sans KVM (59 438 et 59 436 à la 0.4.8 ; non vérifié trame à
    trame) ;
  - `quota-exhaust` : `quota: exhausted at 59217 pages`, réserve du noyau
    160 trames gardées ;
  - coûts (minimum de cinq tours, TSC) : création d'une `Endpoint` 6 à
    7 ns avec KVM, 72 ns sans ; recherche d'une poignée 1 à 2 ns, 12 ns
    sans ; destruction 3 ns par poignée (objet tenu par 1 001 poignées),
    20 ns sans.

## 0.4.12 — 2026-12-08 · « ECAM tirée de la MCFG, mémoire réservée par le micrologiciel refusée »

- **Faits relevés sous OVMF** (q35, carte UEFI brute à 256 Mio et
  8 Gio, arbre mémoire de QEMU) : `EfiReservedMemoryType` (type 0) couvre
  à la fois l'ECAM, `0xE0000000`–`0xF0000000` (attribut UC), 512 Kio de
  mémoire vive à `0x0FDDA000` (`0x7FDDA000` sous 8 Gio) et
  `0xFEFFC000`–`0xFF000000` ; la mémoire flash, `0xFFC00000`–4 Gio, est de
  type 11 ; l'IOAPIC, le HPET, le RCRB du LPC, la zone de l'APIC local et
  les BAR PCI sont des trous de la carte. La MCFG désigne une ECAM, base
  `0xE0000000`, bus 0 à 255.
- **Défaut corrigé** : depuis 0.4.1, le type 0 était `Firmware`, exclu en
  entier : l'ECAM dont l'étape 2 a besoin n'était pas dérivable.
- **`BootInfo` version 9** : genre `FirmwareReserved` (7) pour
  `EfiReservedMemoryType` ; exclu de la racine des périphériques comme
  `Firmware`, sauf l'ECAM que désigne la MCFG.
- **`silex-acpi`** : lecture de la MCFG, facultative (structures de 16
  octets, disposition de l'en-tête EDK2 ; huit au plus ; dernier bus avant
  le premier ou base non alignée sur 1 Mio : `BadMcfgEntry` ; corps qui
  n'est pas fait de structures entières : `BadLength`) ; sa plage s'ajoute
  aux tables contrôlées. `Ecam::window` ne rend une plage que si le
  premier bus est 0 (sens de la base sans ambiguïté ; la spécification
  PCI Firmware n'a pas été lue). Quatre tests.
- **`silex-memobj::without`** : morceaux d'une plage hors d'une liste de
  trous, sans allocation ; comparé point par point à un modèle sur 4 000
  cas tirés (40 sous Miri).
- **Noyau** : chaque région `FirmwareReserved` est exclue moins les
  fenêtres ECAM. L'autotest dérive la première et la dernière page de
  l'ECAM (puis les ferme) et se voit refuser celles de chaque morceau
  réservé hors de l'ECAM ; il écrit
  `devices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused`,
  exigée par `boot` et `big-memory` (au moins 2 refusées).
- **Mutations** : sept sur la lecture de la MCFG et les fenêtres, quatre
  sur `without` (deux équivalentes, le code redondant retiré) ; sous QEMU,
  `FirmwareReserved` laissé dérivable (`caps: reserved firmware memory
  page 0xfdda000 derived from the device root`), ECAM non retirée
  (`caps: ECAM page not derivable from the device root`), morceaux
  réservés non essayés (ligne à 0) : toutes vues échouer.
- **Documentation** : conception 4.2, 6.3 (« ECAM tirée de la MCFG », avec
  les faits relevés) et les décisions de 0.3.8 et 0.4.1 qu'elle révise ;
  plan 1.4 ; adresse de l'ECAM de q35 vérifiée dans la conception de
  l'étape 2 ; guides de l'utilisateur (dix-sept lignes), du développeur
  (genres, version, séquence, racine des périphériques, scénarios),
  référence et README.

## 0.4.11 — 2026-12-08 · « Broches des IOAPIC masquées, leurs pages hors de la racine des périphériques »

- **Défaut corrigé** : le jalon 1.3 annonçait que 1.4 masquerait les
  broches des IOAPIC ; rien ne le faisait, et la page de l'IOAPIC de q35
  (`0xFEC00000`) restait dérivable de la racine des périphériques : son
  détenteur pouvait démasquer une broche vers un vecteur du noyau ou en
  livraison NMI, INIT ou SMI.
- **`silex-acpi`** : la MADT rend ses IOAPIC (`Madt::ioapics`, structure
  de type 1 d'après ACPI 6.5 table 5.24 : identifiant, adresse, première
  interruption globale) ; seize au plus, les suivants signalés
  (`ioapics_dropped`) ; une structure plus courte que 12 octets ou des
  registres qui franchiraient une page sont une `BadMadtEntry`. Quatre
  tests.
- **`silex-apic::ioapic`** : indices des registres (fiche technique de
  l'Intel 82093AA, vérifiée : `IOREGSEL` à +0, `IOWIN` à +0x10, version
  au registre 01h, entrée *n* à 10h + 2*n*, masque au bit 16) et
  `mask_all` : nombre de broches lu, chaque entrée masquée sans toucher au
  reste, toutes relues (`StillUnmasked`), plus de 120 broches refusées
  sans rien écrire (`TooManyPins`). Quatre tests sur un IOAPIC simulé.
- **Noyau** : `apic::mask_ioapics`, juste après la prise en main de
  l'APIC local, projette chaque page de registres à `IOAPIC_WINDOW`
  (`0xFFFF_FFFF_F000_2000` ; inscriptible, non exécutable, non cachable,
  non globale ; refusée si elle tombe dans la mémoire vive), masque et
  relit, retire la page. Nouvelle ligne
  `ioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)`. Les pages des
  IOAPIC sont exclues de la racine des périphériques ; au-delà de seize
  IOAPIC, pas de racine (`devices: none, too many IOAPICs`).
- **Autotest** : `caps:` essaie de dériver la première et la dernière page
  de chaque plage exclue inscrite (ici les IOAPIC) et panique
  (`caps: IOAPIC page 0xfec00000 derived from the device root`) si la
  racine ne la refuse pas.
- **Scénario `ioapic-unmasked`** (fonctionnalité
  `selftest-ioapic-unmasked`) : la broche 23 est démasquée (vecteur 0x41)
  avant le masquage, comme un micrologiciel qui l'aurait laissée active ;
  la ligne doit dire `1 found unmasked`. Le scénario `boot` exige la
  ligne ordinaire. 39 scénarios (40 avec le lent), 33 variantes.
- **Mutations** : longueur minimale de la structure, fin des registres,
  signalement du débordement, écriture du masque, relecture, borne des
  broches, bits gardés (hôte) ; masquage retiré (`boot` échoue), compte
  des broches trouvées actives retiré (`ioapic-unmasked` échoue),
  exclusion des IOAPIC retirée (`boot` panique) : toutes vues échouer.
- **Documentation** : conception 4.2, 6.3 (« IOAPIC masqués ») et le
  passage du jalon 1.3 sur les broches laissées actives ; guides de
  l'utilisateur (seize lignes, vingt au plus), du développeur (séquence,
  fenêtre, scénario), référence, administrateur et README.

## 0.4.10 — 2026-12-08 · « Obligations du jalon 1.5 écrites dans son plan »

- **Plan 1.5** : `memory_map` dans un enfant exige `MAP` et `MANAGE` sur
  lui (la règle du code depuis 0.4.5 ; le plan disait que `MANAGE`
  comprenait `MAP`). Travail borné par appel une fois les pages prises à
  la demande (512 entrées écrites ou effacées, 512 pages de tables
  parcourues, `memory_unmap` et `memory_protect` reprenables), table
  triée des projections, au plus 4 096 projections par processus, avec
  leurs preuves. Compte des projections inscriptibles par source
  (`M_WRITERS`), exigé nul par le sceau, avec ses preuves. Le
  répartiteur prend et rend la référence du processus courant.
  `BootInfo` de l'image de démarrage : version 10.
- **Plans 1.5 et 1.8** : les blocs par cœur (`CpuLocal`) sont pris dans
  le tas avant son gel, un par processeur annoncé.
- **Conception** : tableau des appels (`memory_unmap`, `memory_protect`
  en 1.5), décision de ne pas tenir le compte des projections
  inscriptibles dès 1.4 (rien ne le lirait avant le sceau de 1.5, la
  protection page par page en ferait un état de plus), avec son coût.
- Commentaires de tests et intitulés de la conception reformulés.

## 0.4.9 — 2026-12-08 · « Une référence de processus tient son processus »

- **`ProcessRef` tenue** (`silex-cap`) : `Kernel::root` et
  `Kernel::process_of` prennent une référence interne sur le processus ;
  la référence n'est ni copiable ni clonable, se passe par `&ProcessRef`
  et se rend par `Kernel::put`. Gardée au-delà de la destruction de son
  processus, elle ne désigne plus jamais celui qui reprendrait son
  enregistrement : l'enregistrement ne peut pas être rendu tant qu'elle
  existe ; un appel en son nom est refusé (`BadState`).
- `Kernel::outstanding` compte les références non rendues ; l'autotest
  du noyau exige zéro (panique `caps: process reference not returned`).
- Test : processus détruit sous une référence gardée, un autre créé
  (autre case, appel périmé refusé), puis référence rendue (case
  reprise). Prise de la référence retirée, retrait oublié, compteur non
  tenu : le test échoue ; `put` oublié dans l'autotest : `boot` échoue.
- Conception (6.3), guide du développeur et référence mis à jour.

## 0.4.8 — 2026-12-08 · « Propriété sur tous les objets, nombres de scénarios tenus »

- **Propriété aléatoire étendue** (`silex-cap`) : douze opérations (tous
  les genres d'objets, `Memory` anonymes, fenêtres et plages de l'arène,
  `Interrupt`, projections chez soi et chez un autre, retraits,
  protections, copies entre tables, destructions), droits tirés parmi
  ceux de la source, processus morts appelants et destinations ; huit
  graines de 1 500 pas, chaque sorte d'opération réussie au moins une
  fois. Contrôles ajoutés à chaque pas : détenteurs de `RECEIVE` égaux à
  `E_RECEIVERS`, pages présentes sur des trames prises et en nombre égal
  aux pages projetées. L'état de 0.4.0 (aucun contrôle de vie), un
  décrément d'`E_RECEIVERS` oublié et un retrait sans effacement des
  entrées la font échouer.
- **Nombres de scénarios** : 39 scénarios avec le lent, 38 sans, 32
  variantes ; le guide de l'administrateur annonçait 38 avec le lent.
  Un test de `xtask` compare désormais les nombres du README et du guide
  à la suite elle-même.
- Conception (6.3) et guide du développeur mis à jour.
- **Mesures** (0.4.8, mêmes méthodes qu'en 0.4.0) :
  - noyau (`kernel/src`) : 3 456 lignes de Rust, dont 2 193 hors
    commentaires et lignes vides (3 247 et 2 060 à la 0.4.0) ;
    `lib/cap` 1 372 lignes hors tests et hors commentaires (1 190),
    `lib/memobj` 269 (256) ;
  - `kernel.elf` : 150 552 octets (147 Kio, 140 920 à la 0.4.0) ;
    chargeur `BOOTX64.EFI` : 83 968 octets (82 Kio, inchangé) ;
  - scénario `boot` (`cargo xtask test boot`, artefacts déjà construits) :
    0,9 à 1,5 s avec KVM, 1,2 s sans ;
  - `frames: 59438 free of 59438` (`boot`), 59 436 dans `quota-exhaust`,
    avec et sans KVM (59 439 à la 0.4.0 ; non vérifié trame à trame) ;
  - `quota-exhaust` : `quota: exhausted at 59223 pages`, réserve du noyau
    160 trames gardées ;
  - coûts (minimum de cinq tours, TSC) : création d'une `Endpoint` 6 à
    7 ns avec KVM, 71 à 108 ns sans ; recherche d'une poignée 1 à 2 ns,
    12 à 15 ns sans ; destruction 3 ns par poignée (objet tenu par 1 001
    poignées), 20 à 30 ns sans.

## 0.4.7 — 2026-12-08 · « Réserve vérifiée, coûts bornés, MADT tolérante »

- **Tas figé** au début d'`objects::init` (`heap::freeze`, vérifié par un
  bloc d'une page refusé) : il ne prend plus de trame non débitée, la
  réserve du noyau n'a plus à couvrir sa croissance.
- **Réserve du noyau vérifiée** : `quota-exhaust` calcule la réserve
  effective, panique si elle n'est pas entière à l'épuisement du quota et
  écrit `quota: kernel reserve <n> frames kept` ; `xtask` exige au moins
  98 trames, calculé sans le noyau. Une réserve mise à 0 échoue désormais
  sous QEMU.
- **Coûts bornés sous KVM** : minimum de cinq tours dans le noyau ;
  `xtask` exige au plus 60, 20 et 30 ns (création, recherche, destruction
  par poignée) sous KVM, rapporte seulement sans KVM.
- **MADT** : une structure de processeur d'une longueur non standard est
  sautée par son champ de longueur (drapeaux lus s'ils y tiennent, sinon
  processeur compté) au lieu d'arrêter le démarrage (ACPI 6.5, tables
  5.21, 5.22 et 5.34, lues dans la spécification).
- Tests : `silex-acpi` (trois structures non standard puis une normale),
  `xtask` (ligne de la réserve, bornes des coûts) ; sous QEMU, réserve à
  0, tas non figé et création vingt fois plus lente échouent. Chaque
  contrôle montré capable d'échouer.
- Conception (6.3), README, guide du développeur (tas, scénarios, ACPI)
  et référence (lignes `cost:` et `quota: kernel reserve`) mis à jour.

## 0.4.6 — 2026-12-08 · « Sceau, lecture seule et vecteurs en quarantaine »

- **Sceau sur la source** : `FLAG_SEALED` est porté par la mémoire
  anonyme source (une fenêtre partage ses trames) ; `memory_map` et
  `memory_protect` refusent `WRITE` sur une mémoire scellée, par
  quelque poignée ou fenêtre que ce soit. Le jalon 1.5 posera le sceau à
  la première projection exécutable.
- **`ReadOnlyRam` en lecture seule par son genre** : jamais projetée ni
  protégée en écriture, quels que soient les droits de la poignée.
- **Vecteurs MSI pris en tournant** : un vecteur rendu ne revient
  qu'après tous les autres vecteurs libres ; le masquage de la source à
  la fin d'un `Interrupt` est une obligation écrite du jalon 1.6.
- Obligations écrites dans la conception (6.3) : vue utilisateur de KPTI
  (1.5), démontage hors du verrou unique et PAT sur chaque cœur (1.8).
- Tests : sceau posé par une fenêtre de fenêtre puis projection et
  protection en écriture refusées par la source, la fenêtre et la
  sous-fenêtre ; `ReadOnlyRam` ; ordre des vecteurs après un vecteur
  rendu. Chaque contrôle montré capable d'échouer.
- Guide du développeur mis à jour.

## 0.4.5 — 2026-12-08 · « Comptes, tables et travail bornés »

- **`E_RECEIVERS` tenu** : le nombre de poignées portant `RECEIVE` vers
  une `Endpoint` suit chaque poignée posée ou vidée (le jalon 1.6 en tire
  la fin d'un canal).
- **Projeter chez un autre exige `MANAGE`** sur lui : ses tables et
  l'enregistrement sont payés par son compte ; sa poignée de soi suffit
  pour lui-même. `memory_unmap` (et un `memory_map` qui échoue) rend les
  tables devenues vides, chacune après invalidation de son entrée : un
  détenteur de `MAP` ne peut plus remplir le quota d'un processus de
  tables orphelines.
- **Nombre de poignées d'un objet** : `TableFull` à `u32::MAX`, jamais de
  retenue dans l'octet du type.
- **Travail borné sous le verrou** : `MAX_MAP_PAGES` = 512 pages au plus
  par `memory_map`, `memory_unmap`, `memory_protect` (`silex-abi`,
  contrôlé par `silex_memobj::user_range`).
- Tests : un par défaut, reproduit d'abord (compte de `RECEIVE`, refus
  sans `MANAGE`, tables rendues à quatre adresses et table partagée
  gardée jusqu'à sa dernière entrée, invalidation avant chaque table
  rendue, limite du compte, borne des pages) ; chaque contrôle montré
  capable d'échouer.
- Conception (table des appels système, 6.3), guide du développeur et
  référence (`AccessDenied`, `InvalidArgument`, `TableFull`) mis à jour.

## 0.4.4 — 2026-12-08 · « Indices de départ réservés »

- **Défaut corrigé** : `insert_at` rendait libres les indices sautés de
  la table racine. Le premier objet créé par la racine prenait l'indice 4
  (tampon d'image, posé après le 5), et une arène ou une racine des
  périphériques absente laissait son indice au prochain objet du même
  type.
- Les indices 1 (`INIT_SELF`) à 7 (`INIT_ACPI_TABLES`) de la racine sont
  servis vides à sa création, hors de la liste des cases libres, et n'y
  entrent jamais, même fermés ; `insert_at` pose à l'un d'eux, dans
  n'importe quel ordre (`Busy` si la case est occupée, `InvalidArgument`
  hors de la réserve). Une capacité absente se lit `InvalidHandle` pour
  toujours.
- Tests : absences de l'arène et de la racine des périphériques, ordre
  libre, poignée de départ fermée ; autotest `caps: ok` étendu (objet
  créé au-delà de 7, indice de l'arène occupé si et seulement si elle
  existe), qui échoue sous `boot` et `unmapped` avec le comportement de
  0.4.3. Chaque contrôle montré capable d'échouer.
- Conception (6.3), référence (`caps: ok`, `dma: none`, `TableFull`) mises
  à jour.

## 0.4.3 — 2026-12-08 · « Un espace qui meurt est d'abord retiré »

- **Défaut corrigé** : à la mort d'un processus, ses tables de pages et
  les pages qu'il projetait revenaient à l'allocateur sans qu'aucune
  traduction ne soit invalidée, et `invalidate` ignorait les espaces
  inactifs.
- Nouvelle obligation de la machine, `Machine::retire_space` : appelée au
  début de `kill`, avant toute trame rendue ; le noyau ramène le cœur à
  la racine du noyau si l'espace mourant est actif (l'écriture de `CR3`,
  `CR4.PCIDE` nul, vide les entrées non globales et les caches de
  structures : SDM vol. 3A, 4.10.4.1) ; la branche de l'espace inactif
  de `invalidate` est écrite et justifiée ; `objects::init` vérifie que
  `CR4.PCIDE` est nul. `Kernel::space_root` donne la racine d'un
  processus vivant.
- **Arène** : toute dérivation depuis sa racine met la plage à zéro
  (`Machine::zero_frame`) ; un pilote ne voit plus les tampons du
  précédent.
- Tests : journal de la machine simulée (retrait avant la première trame
  rendue), plage de l'arène rendue puis tirée à nouveau (zéro), mise à
  zéro d'une page de la simulation ; autotest `caps: ok` étendu (cœur
  placé dans l'espace d'un processus détruit, plage de l'arène remise à
  zéro). Chaque contrôle montré capable d'échouer, sur l'hôte et sous
  QEMU.
- Conception (6.3 : ce que les PCID et les autres cœurs exigeront),
  guide du développeur et référence (`caps: ok`) mis à jour.

## 0.4.2 — 2026-12-08 · « Un processus mort ne peut plus rien »

- **Défaut corrigé** : `kill` rendait la table et le répertoire d'un
  processus mais laissait sa liste de cases libres et son prochain
  indice. Un processus détruit par une poignée de lui-même, qui appelait
  encore, écrivait dans des trames rendues à l'allocateur ou lisait la
  page physique 0 comme répertoire ; la construction d'un processus qui
  échouait à sa première trame lisait aussi la page 0.
- `ProcessRef` : type opaque fabriqué par `silex-cap` seule
  (`Kernel::root`, `Kernel::process_of`) ; chaque fonction `sys_*`
  résout son appelant par `Kernel::live` (`BadState` s'il est mort), et
  ses processus visés par `Kernel::target` (sauf `process_status`, qui
  lit un mort). `insert`, `new_record` et `charge` refusent un mort ;
  `kill` remet la liste et l'indice à zéro et saute un répertoire nul ;
  le parcours des tables s'arrête sur un espace nul.
- Frontière de confiance en type : `machine`, `Cap::object`, `drain`,
  `lookup_as` deviennent internes ; `lookup`, `account`, `translate`,
  `copy_handle` prennent des `ProcessRef` ; `back_page` prend une poignée
  `Memory` portant `READ`.
- Commentaire `SAFETY` de `KernelMachine` rendu exact (la racine des
  tables du noyau, trame `Loader`, est lue).
- Tests : l'attaque exacte puis chaque appel système (`BadState`), les
  défenses internes, l'échec de construction à chacune des trois trames,
  la propriété des poignées étendue aux processus morts (appelants et
  destinations) avec des droits tirés parmi ceux de la source. Chaque
  contrôle montré capable d'échouer.
- Conception (6.3), guide du développeur et référence (`BadState`) mis à
  jour.

## 0.4.1 — 2026-12-08 · « La racine des périphériques ne se projette plus »

- **Défaut critique corrigé** : depuis 0.3.13, la poignée de la racine
  des périphériques portait `READ`, `WRITE` et `MAP`, et `memory_map` ne
  consultait pas les exclusions : `memory_map(racine, soi, racine des
  périphériques, va, trame du noyau, 1, RW)` projetait en lecture et
  écriture n'importe quelle page de mémoire vive (noyau, tables de pages,
  objets des autres processus), les tables ACPI et l'APIC local.
- Nouveau genre `DeviceRoot` (`silex-memobj`) : la poignée de la racine ne
  porte plus que `DUPLICATE`, `TRANSFER` et `MANAGE` (`DEVICE_ROOT_RIGHTS`)
  et la racine ne donne aucune trame ; ses dérivées (`Device`) reçoivent
  les droits demandés parmi `DEVICE_RIGHTS` (jamais `EXECUTE` ni `DMA`).
- Défense en profondeur : le contrôle des exclusions est en un seul lieu,
  `Kernel::device_range`, par où passent toute dérivation d'un `Device` ou
  de la racine et toute page de périphérique projetée (`Kernel::frame_at`,
  seul chemin d'une `Memory` vers une table de pages).
- `BootInfo` version 8 : `EfiReservedMemoryType` et tout type de mémoire
  inconnu deviennent `Firmware` (exclus) ; seule la MMIO déclarée (types
  11 et 12) reste `Reserved`, dérivable. Le noyau exclut par liste
  positive. Observé sous OVMF : l'ECAM (`0xE0000000`, type 0) est donc
  exclue ; le jalon 1.7 l'autorisera depuis la table ACPI `MCFG`.
- Tests : l'attaque exacte refusée (hôte et autotest `caps: ok`, sur une
  page de l'allocateur et sur la racine des tables du noyau) ; une
  `Memory` de périphérique posée à la main sur une plage exclue jamais
  projetée ; propriété : suites aléatoires de dérivations, projections,
  protections et retraits sur la racine et ses dérivées, aucune trame
  exclue atteinte. Chaque contrôle montré capable d'échouer.
- Conception (4.2, 6.3 : corrections de 0.4.1 et suivantes), README, guide du
  développeur (périphériques, conversion des types UEFI, `BootInfo`
  version 8) et référence (`caps: ok`, `AccessDenied`, droits) mis à jour.

## 0.4.0 — 2026-12-08 · « Objets du noyau et capacités »

- **Fin du jalon 1.4** : objets du noyau, tables de poignées, droits
  décroissants, étiquettes, comptes de pages ; `Memory` de tous les
  genres, arène DMA, racine des périphériques, PAT en `WC`, espaces
  d'adressage sans fil et projections, vecteurs d'interruption et message
  MSI — fonctions du noyau, appelées par l'autotest `caps: ok` et par le
  scénario `quota-exhaust` ; le jalon 1.5 les branchera sur `syscall`.
- Guide du développeur : jalon 1.4 marqué fait, figure 6 (liste des
  poignées d'un objet à travers les tables). Référence : nouvelle section
  « Erreurs et droits du noyau » (les seize codes d'erreur et quand le
  noyau les rend ; les dix droits, ce qu'ils permettent, sur quels types).
  Accueil et guide de l'utilisateur : jalons 1.1 à 1.4 faits.
- README (état, feuille de route) et conception (6.1 : `dma:` et
  `caps: ok` dans la sortie attendue, quinze lignes, dix-neuf au plus ;
  6.2 : jalon 1.4 fait ; 6.3 : lignes relevées, coût de la révocation
  mesuré) mis à jour.
- Test `runner::tests::each_line_is_stamped_when_it_is_read` rendu
  indépendant de la charge (un échec vu pendant `check`) : la seconde
  ligne n'est plus écrite après un `sleep` mais après que la première a
  été vue par la boucle, 300 ms plus tard ; l'écart vérifié ne mesure
  plus le retard du lecteur. Aucune borne relâchée.
- **Mesures** (0.4.0) :
  - noyau (`kernel/src`) : 3 247 lignes de Rust, dont 2 060 hors
    commentaires et lignes vides (2 711 et 1 650 à la 0.3.7) ; la logique
    du jalon est hors du noyau : `lib/cap` 1 190 lignes hors tests,
    `lib/memobj` 256 ;
  - `kernel.elf` : 140 920 octets (138 Kio, 111 576 à la 0.3.7) ;
    chargeur `BOOTX64.EFI` : 83 968 octets (82 Kio, inchangé) ;
  - scénario `boot` (`cargo xtask test boot`, artefacts déjà construits) :
    1,5 s avec KVM, 1,1 à 1,2 s sans ;
  - `frames: 59439 free of 59439`, avec et sans KVM (63 542 à la 0.3.7 :
    les 4 096 trames de l'arène DMA et 7 autres en moins, autant
    que les 29 Kio gagnés par l'image du noyau ; non vérifié trame à
    trame) ;
  - coûts (`quota-exhaust`, TSC) : création d'une `Endpoint` 20 ns avec
    KVM, 360 à 374 ns sans ; recherche d'une poignée 1 à 2 ns, 12 ns
    sans ; destruction 2 à 3 ns par poignée (objet tenu par 1 001
    poignées), 29 ns sans ;
  - `quota: exhausted at 59226 pages` sous 256 Mio.

## 0.3.14 — 2026-12-08 · « Épuisement d'un quota »

- **Jalon 1.4, tâche 7.** Nouveau scénario **`quota-exhaust`**
  (fonctionnalité `selftest-quota`, 38 scénarios, 32 variantes) : un
  processus au quota de tout ce que la racine peut donner crée des
  `Memory` et en prend chaque page par `back_page` jusqu'au refus du
  quota ; l'allocateur de trames ne manque jamais avant ; tout détruit,
  compte racine et trames revenus. Ligne `quota: exhausted at <n> pages,
  frames intact` avec n ≥ 27 320 (mesuré : 59 226 pour 59 439 trames
  libres sous 256 Mio). Nouvelle attente `Expect::AtLeastEnding`.
- Coûts mesurés dans la même variante (ligne `cost:`) : sous KVM,
  création d'une `Endpoint` 20 ns, recherche d'une poignée 2 ns,
  destruction 3 ns par poignée ; sans KVM, 374, 12 et 29 ns.
- `big-memory` exige désormais la ligne `dma:` et `caps: ok` à 8 Gio.
- Tailles des objets vérifiées par `const` asserts dans le noyau.
- Décisions consignées en 6.3 (ce que prouve `quota-exhaust` et ce qu'il
  ne prouve pas, tailles). README (38 scénarios), guide de
  l'administrateur (compte des scénarios et des variantes), guide du
  développeur (tableau des scénarios : `boot`, `truncate`, `unmapped`,
  `big-memory` remis à jour, `quota-exhaust` ajouté) et référence mis à
  jour.

## 0.3.13 — 2026-12-08 · « Périphériques, PAT et interruptions »

- **Jalon 1.4, tâche 6.** Racine des périphériques (indice 2 de la
  racine) : une `Memory` `Device` sur `[0, 2^MAXPHYADDR)`, sans `EXECUTE`
  ni `DMA`, tenue par le noyau ; toute dérivation qui touche la mémoire
  vive, le micrologiciel, la page de l'APIC local ou l'arène est refusée
  (`AccessDenied`), `Reserved` reste dérivable. Sur une carte tronquée ou
  dont de la mémoire vive a été mise de côté, ou au-delà de 128 plages
  exclues, aucune racine n'est posée et le noyau écrit **`devices: none,
  …`** ; les scénarios `truncate` et `unmapped` exigent cette ligne,
  `boot` et `big-memory` l'interdisent.
- PAT : l'entrée 4 est programmée à `WC` au démarrage (`wrmsr`,
  `wbinvd`, TLB vidée entrées globales comprises, relecture ; panique
  `pat: entry 4 not write-combining` sinon). `memory_derive(…, 1)` d'une
  mémoire de périphérique donne des pages `WC` (bit PAT), `UC` par défaut.
- Interruptions : racine (indice 5, vecteurs 33 à 249 ; 250 à 254 gardés
  pour le jalon 1.8, `silex_trap::LAST_MSI_VECTOR`), `interrupt_create`
  (`MANAGE`, cœur 0, plus petit vecteur libre, `Exhausted`, vecteur rendu
  à la destruction), `interrupt_msi_message` (`0xFEE00000 | id << 12`,
  vecteur ; `NotSupported` au-delà de l'identifiant APIC 255).
- `silex-apic` : `pat_with`, `PAT_WC`, `WRITE_COMBINING_PAT_INDEX`,
  `apic_id`, `msi_address`, `msi_data` (3 tests) ; `silex-cap` :
  `install_device_root`, `install_interrupt_root`, objets `Interrupt`
  (7 tests). Formats vérifiés dans le SDM vol. 3A (14.12.3, 14.12.4,
  tableaux 14-10 et 14-11 ; 13.11.1, 13.11.2 ; 13.4.6 ; 2.2.1).
- L'autotest `caps: ok` refuse une page de mémoire vive à la racine des
  périphériques et vérifie le message MSI d'un vecteur créé.
- Décisions consignées en 6.3 ; faits matériels de 1.4 passés de « à
  vérifier » à vérifiés. Guide de l'utilisateur (dix-neuf lignes au
  plus), référence, guide du développeur, README et
  `docs/dependencies.md` mis à jour.

## 0.3.12 — 2026-12-08 · « Espaces d'adressage et projections »

- **Jalon 1.4, tâche 5.** Chaque processus, racine compris, a son espace
  d'adressage : une table de niveau 4 prise sur son compte (le quota
  minimal de 3 pages la comptait déjà), entrées 256 à 511 copiées de la
  racine du noyau, moitié basse vide. `Kernel::new` reçoit la racine du
  noyau.
- `silex-cap` : `memory_map` (`MAP` sur le processus et la mémoire, accès
  avec lecture et inclus dans les droits de la mémoire, exécution
  `NotSupported` jusqu'au jalon 1.5, plage alignée dans l'espace
  utilisateur, chevauchement `Busy`, pages présentes dès le retour, tables
  et enregistrement payés par le processus dont c'est l'espace, rien de
  projeté sans quota), `memory_unmap` (projections entières, trous
  ignorés), `memory_protect` (plage entièrement projetée, jamais au-delà
  des droits de la projection), `process_status` (état
  `PROCESS_CREATED`, pages débitées, limite), `Kernel::translate`. **N9** :
  une projection tient sa `Memory`, dont les trames reviennent au dernier
  retrait. Un processus mort rend projections, tables et racine. Trait
  `Machine` avec `invalidate` (TLB) après chaque entrée retirée ou
  réduite. 9 tests de plus.
- `silex-memobj` : `check_access`, `rights_of_access`, `user_range`,
  encodage des entrées utilisateur (`pte` : présente, utilisateur, jamais
  exécutable ; `UC` par `PCD|PWT`, `WC` par le bit PAT de l'entrée de
  4 Kio, indice vérifié dans le SDM vol. 3A, table 14-11). 3 tests de plus.
  `silex-abi` : `PROCESS_CREATED`, `Rights::union`.
- Noyau : invalidation de la TLB quand l'espace est actif ; l'autotest
  `caps: ok` projette une mémoire dans l'espace du processus de test, la
  détruit, la relit par ses tables, la retire (trames revenues) et lit son
  compte par `process_status`.
- Décisions consignées en 6.3 (parcours des tables dans `silex-cap`, pages
  présentes dès la projection, payeur des tables, tables gardées jusqu'à la
  mort, retrait par projections entières, accès sans lecture refusé,
  invalidation, état `PROCESS_CREATED`). README, guide du développeur
  (appels, objets, figure des dépendances sur deux lignes), référence et
  `docs/dependencies.md` mis à jour.

## 0.3.11 — 2026-12-08 · « Mémoire et arène DMA »

- **Jalon 1.4, tâche 4.** Nouvelle crate `silex-memobj` (`lib/memobj`,
  sans `unsafe`, hôte et Miri) : genres de `Memory` (`Anonymous`,
  `Window`, `Arena`, `Device`, `ReadOnlyRam`), modes de cache (`WC` sur une
  mémoire de périphérique seulement), sous-plages sans dépassement,
  taille bornée à 2²⁴ pages, arbre des pages en nœuds de 512 entrées
  (hauteur 0 à 3, nœuds comptés par `nodes_for`, pris à la demande avec
  la page), exclusions triées et fusionnées de la racine des
  périphériques. 10 tests.
- `silex-cap` : `memory_create` (pages et nœuds débités à la création au
  compte désigné, `MANAGE` exigé sur un autre compte ; trames prises à la
  première utilisation par `Kernel::back_page`, chemin de la future faute
  de page), `memory_derive` (`DUPLICATE`, sous-plage, droits jamais
  agrandis, `DMA` jamais ajouté ; fenêtre qui partage les trames de sa
  source et la garde en vie, fenêtre de fenêtre rapportée à la source ;
  sous-arène), `memory_physical` (`DMA` exigé, arène seulement),
  `handle_info` rend la taille d'une `Memory`, fin d'une mémoire anonyme
  (trames et nœuds rendus et remboursés), `insert_at` pour les indices
  figés de départ, arène déclarée à l'indice 3 de la racine (tenue par le
  noyau, sans `EXECUTE`). 7 tests de plus, dont une suite aléatoire de
  dérivations. `silex-abi` : `Rights::without`.
- `silex-frame-alloc` : `Bootstrap::with_arena` (16 Mio alignés sur 2 Mio
  à la plus basse adresse de la première part qui les contient, jamais
  sous 1 Mio ni sur les métadonnées) et `Bootstrap::pieces` (la région
  privée de l'arène). 3 tests.
- Noyau : arène DMA découpée avant l'amorçage de l'allocateur, mise à
  zéro, nouvelle ligne **`dma: 16 MiB at 0x<adresse>`** après `frames:`
  (dont le total ne la compte plus). Sans place (cartes réduites de
  `truncate` et `unmapped`), le noyau démarre sans arène et écrit
  `dma: none, no 16 MiB contiguous region` (écart au plan, qui prévoyait
  une panique : ces scénarios doivent démarrer) ; les deux scénarios
  exigent cette ligne, `boot` l'interdit.
  L'autotest `caps: ok` prend les pages d'une mémoire anonyme, épuise le
  quota du processus de test par `memory_create`, vérifie `memory_physical`
  refusé sans `DMA` et rendu dans l'arène avec. Le scénario `boot` exige
  la ligne `dma:`.
- Décisions consignées en 6.3 (place de l'arène, démarrage sans arène,
  arène sans `EXECUTE`,
  fenêtres rapportées à la source, exclusions à chaque dérivation, indices
  figés). README, guide de l'utilisateur (quinze lignes, dix-huit au
  plus), référence, guide du développeur (allocateur de trames, objets,
  figure du démarrage, crates) et `docs/dependencies.md` mis à jour.

## 0.3.10 — 2026-12-08 · « Poignées, droits et étiquettes »

- **Jalon 1.4, tâche 3.** Nouvelle crate `silex-cap` (`lib/cap`, sans
  `unsafe`, hôte et Miri) : `Kernel` générique sur la machine, processus
  racine (son compte reçoit les trames libres moins la réserve du noyau),
  objets payés par le compte de leur créateur sur ses pages de slab, tables
  de poignées (répertoire d'une page, pages de 64 cases de 64 octets prises
  à la demande, 32 767 poignées au plus, génération avancée à chaque vidage
  et case retirée à la génération maximale), liste doublement chaînée des
  poignées de chaque objet, morts en boucle par une liste d'attente (aucun
  appel récursif). Fonctions d'appel système : `handle_close`,
  `handle_duplicate` (droits décroissants, `SET_TAG` réservé au détenteur
  de `RECEIVE` ou de `MANAGE` d'une `Endpoint`, poignée étiquetée limitée à
  `SEND`, `DUPLICATE`, `TRANSFER`), `handle_info` (étiquette rendue sur
  preuve seulement), `object_destroy`, `endpoint_create`, `process_create`
  (sans espace d'adressage ; quota minimal 3 pages). 13 tests, dont des
  suites aléatoires (droits jamais agrandis ; listes cohérentes, liens
  symétriques, nombre égal à la longueur, comptes rendus) et une chaîne de
  300 processus détruite sans récursion.
- Noyau : `kernel/src/objects.rs` (machine `KernelMachine` sur la
  projection physique et l'allocateur de trames, verrou `KERNEL`) ; la MADT
  donne le nombre de processeurs à la réserve ; nouvelle ligne
  **`caps: ok`** avant `boot: ok`, écrite par un autotest au nom d'un
  processus de test sans fil (duplication réduite, élargissement refusé,
  poignée fermée refusée, `Endpoint` détenue dans deux tables détruite) ;
  compte racine et trames libres revenus à leur valeur de départ. Le
  scénario `boot` l'exige.
- Écarts au plan consignés en 6.3 : `Kernel` dans `silex-cap`, objet
  `Process` payé par le créateur (quota minimal 3), poignée de soi hors de
  la liste, morts en boucle, étiquette toujours cachée sans preuve,
  `process_create` et l'autotest dès cette tâche.
- README (lignes du noyau, sortie attendue complète), guide de
  l'utilisateur (quatorze lignes, dix-sept au plus), référence (ligne
  `caps: ok`), guide du développeur (section « Objets du noyau et
  capacités », séquence de démarrage, crates, appels « fonction du
  noyau ») et `docs/dependencies.md` mis à jour.

## 0.3.9 — 2026-12-08 · « Comptes de pages et objets par compte »

- **Jalon 1.4, tâche 2.** Nouvelle crate `silex-quota` (`lib/quota`, sans
  `unsafe`, hôte et Miri) : `Account` (limite, pages débitées, pages
  réservées aux comptes enfants), invariant `used + reserved ≤ limit`,
  refus `QuotaExceeded` qui ne change rien, débit et réserve sans
  dépassement arithmétique, remboursement au-delà du débit traité comme une
  faute du noyau ; `kernel_reserve` (une page par tranche de 2 Mio de
  mémoire vive, 16 pour les vues utilisateur, 18 par processeur) et
  `root_limit`. 7 tests, dont une suite aléatoire sur un arbre de comptes
  (40 graines de 400 opérations ; une de 120 sous Miri).
- Nouvelle crate `silex-slab` (`lib/slab`, sans `unsafe`, hôte et Miri) :
  objets du noyau par compte sur des pages physiques vues par mots
  (`PhysMem`) et prises par `FrameSource` ; classes de 64 à 2 048 octets,
  en-tête de 64 octets par page, liste des pages partielles par classe,
  page vide rendue et remboursée, objet mis à zéro à l'allocation,
  `OutOfMemory` sans rien débiter si l'allocateur est vide. Machine simulée
  `sim` (trames dans un tableau de mots, `alloc` seulement) qui panique à
  tout accès hors d'une trame prise, lecture après libération comprise.
  7 tests, dont une
  suite aléatoire (aucun chevauchement, aucune écriture croisée, débit égal
  aux pages tenues).
- `silex-acpi` : la MADT rend le nombre de processeurs annoncés (types 0
  et 9, drapeau `Enabled` ou `Online Capable`) ; une structure de
  processeur de mauvaise longueur rend la MADT invalide. 2 tests.
- Écarts au plan consignés en 6.3 : pages partielles en liste (le « au plus
  une par classe » du plan est faux), partie noyau de la tâche reportée à
  la tâche 3, faute d'appelant.
- README, guide du développeur et `docs/dependencies.md` mis à jour.

## 0.3.8 — 2026-12-08 · « Interface figée et genre `Firmware` »

- **Jalon 1.4, tâche 1.** Nouvelle crate `silex-abi` (`lib/abi`, sans
  `unsafe`, testée sur l'hôte et sous Miri) : les nombres figés pour toute
  l'étape 1 — `Syscall` (42 appels, numéros groupés par dizaine, deux de
  développement), `Error` (codes 1 à 16, `SUCCESS` = 0), `ObjectType` (1 à
  6), `Rights` (dix bits, droits valides par type, droits du créateur sans
  `DMA`, `SELF_PROCESS` = `READ` + `MAP`, `TAGGED`), `Handle` (indice de
  15 bits jamais nul, génération de 17 bits ; une valeur de registre dont
  le haut n'est pas nul est refusée), mot de `handle_info`, mot `info` et
  tampon des messages, indices de départ d'`init`, codes de sortie
  réservés, bandes, accès et modes de cache, bornes de l'espace
  utilisateur. 11 tests.
- **`BootInfo` version 7** : nouveau genre `MemoryKind::Firmware` (6) pour
  les services d'exécution UEFI, la mémoire défectueuse, le code PAL, la
  mémoire persistante et la mémoire non acceptée (types UEFI 5, 6, 8, 13,
  14, 15, vérifiés sur l'énumération d'EDK2) ; hors de la projection
  physique comme `Reserved`, il sera exclu de la racine des périphériques.
  `Reserved` garde la MMIO et `EfiReservedMemoryType`. Chargeur et noyau
  reconstruits sur la version 7.
- Conception (6.3 : décisions prises en réalisant le jalon 1.4), README,
  guide du développeur (crates, conversion des types UEFI, historique des
  versions de `BootInfo`) et `docs/dependencies.md` mis à jour.

## 0.3.7 — 2026-12-08 · « Plans des jalons 1.4 à 1.8 »

- **Plans** : les plans des jalons 1.4 (objets et capacités), 1.5
  (processus et ordonnanceur), 1.6 (messages), 1.7 (`init`) et 1.8
  (plusieurs cœurs) rejoignent `docs/plans/`. Le plan 1.4 numérote ses
  versions à partir de 0.3.8.
- **Conception d'ensemble amendée** pour dire la même chose que les
  plans : types, droits (tableau par type), genres de `Memory` et
  d'`Interrupt`, capacités de départ d'`init` et espace de capacités
  (poignée `u32` à génération, liste des poignées de chaque objet, coûts
  de la révocation, objets sur des pages de slab par compte) en 4.2 ;
  disposition des messages (quatre mots, mot `info`, page de messages par
  fil) en 4.3 ; table des 42 appels système, convention de registres,
  échéances, erreurs, `ThreadSpec`, codes de sortie réservés en 4.4 ;
  isolation des tables du noyau (contre Meltdown) et protections contre
  l'exécution spéculative au jalon 1.5, liste des expositions acceptées
  en 4.6 ; `silex-interleave` à la place de `loom` en 4.7 ; ordre de
  dépendance des jalons et nouvelle répartition (`Interrupt`, `Memory`
  dérivée, processus sans fil en 1.4 ; `Notification` en 1.5) en 6.2 ;
  lignes ajoutées à 6.1, faits du matériel vérifiés et « à vérifier »,
  projection révisée de la taille du noyau en 6.3 ; trois patrons en 7.
  Les 47 silences ou contradictions tranchés par les plans y figurent,
  chacun dans la section qu'il amende, avec sa décision et son coût.
- README des spécifications : `loom` remplacé par `silex-interleave`.
- README (feuille de route, plans) et guide du développeur (appels
  système prévus, marqués comme tels ; jalons ; tests de concurrence)
  mis à jour.
- **Mesures non reprises à 0.3.6**, relevées sur ce commit (code du noyau
  inchangé depuis 0.3.6) :
  - noyau (`kernel/src`) : 2 711 lignes de Rust, dont 1 650 hors
    commentaires et lignes vides (2 536 et 1 552 à la 0.3.0) ;
  - `kernel.elf` : 111 576 octets (109 Kio) ; chargeur `BOOTX64.EFI` :
    83 968 octets (82 Kio) ;
  - scénario `boot` (`cargo xtask test boot`, artefacts déjà construits) :
    1,5 à 2,5 s avec KVM, 1,1 s sans ;
  - `frames: 63542 free of 63542`, avec et sans KVM.

## 0.3.6 — 2026-12-08 · « Ce que les jalons suivants reprendront »

- **Conception, 6.3** : liste de ce que les jalons 1.5 et 1.8 devront
  reprendre du jalon 1.3, sans faute aujourd'hui : écriture du seul champ
  `RSP0` du TSS, `swapgs` à l'entrée et au retour d'une trappe venue du
  niveau 3 et forme « paranoïaque » des chemins IST, fautes en mode
  utilisateur routées vers le processus et non vers une panique, portes
  de niveau 0 gardées, retour de trappe qui rend la pile à reprendre pour
  la préemption (`mov rsp, rax`), compte des battements par cœur, GDT,
  TSS et piles IST par cœur ; plages des tables ACPI gardées pour 1.7.

## 0.3.5 — 2026-12-08 · « Tâches de test bornées par la mémoire »

- **Nombre de cœurs inconnu : une tâche**, comme promis : `test` passait
  `available_parallelism()` réduit à 1 cœur en cas d'erreur, donc deux
  tâches. `default_jobs` prend désormais `Option<NonZeroUsize>`
  (`available_parallelism().ok()`, via `host_default_jobs`) ; `None` donne
  une tâche.
- **Tâches bornées par la mémoire** : au plus une machine virtuelle par
  384 Mio de `MemAvailable` (`/proc/meminfo`, `mem_available_mib` ; 256
  Mio de mémoire de la machine, que `oom` touche entière, et 128 Mio pour
  QEMU et OVMF, `vm_footprint_mib`), et au plus 32 (`MAX_DEFAULT_JOBS`).
  Mesuré sur 16 cœurs (37 scénarios, avec KVM / sans KVM) : 8 tâches
  18,0 s / 14,7 s, 16 tâches 12,9 s / 10,5 s, 32 tâches 10,8 s / 10,0 s,
  48 tâches 11,7 s / 10,5 s. RSS d'une machine de 256 Mio : 170 Mio au
  plus ; `big-memory` (8 Gio) : 123 Mio.
- **Test d'étalonnage utile** : `calibration_takes_four_samples_of_5_ms`,
  qui recopiait deux constantes, devient une propriété : une fenêtre ne
  vide jamais le compte pour toute horloge dont le compte de 100 Hz tient
  sur 32 bits, une horloge lente compte encore 300 décomptes, et
  l'étalonnage coûte 20 ms au plus (ces deux-là vérifiés à la compilation).
- README, guide de l'administrateur, référence et guide du développeur
  mis à jour.

## 0.3.4 — 2026-12-08 · « Interruptions reconnues à l'ISR, LVT entièrement masquée »

- **Toute la LVT masquée** : seule `LINT0` l'était, et OVMF laisse `LINT1`
  en NMI non masquée. `apic::init` masque désormais chaque entrée qui
  existe (minuterie, `LINT0`, `LINT1`, erreur, puis selon le champ « Max
  LVT Entry » du registre de version : compteurs de performance, capteur
  thermique, CMCI — `silex_apic::lvt_entries`, SDM vol. 3A, 13.4.8 et
  figure 13-8 ; écrire une entrée absente fauterait en x2APIC) et les
  relit : panique `apic: LVT entry <décalage> not masked` sinon.
- **Une interruption n'est plus prise pour une exception** : `trap` lit le
  bit du vecteur dans l'ISR de l'APIC (`apic::in_service`) avant toute
  chose, et `silex_trap::classify(vector, in_service)` en tire le rôle.
  Une interruption en service sur un vecteur de 16 à 31 (que l'APIC livre,
  SDM 13.5.2) est annoncée sans lire le cadre : `unexpected interrupt
  (vector n) on an exception vector` (elle passait pour `misaligned trap
  frame`). Le vecteur 32 n'est un battement qu'en service : avant la prise
  en main de l'APIC ou par `int 32`, c'est une interruption inattendue
  (il était compté, puis la fin d'interruption paniquait).
- **IOAPIC** : non touché (Silex n'emploie que MSI et MSI-X) ; une broche
  laissée active par le micrologiciel, vers tout vecteur de 16 à 254,
  finit en panique décrite ; le jalon 1.4 masquera toutes les broches.
- **Registres de l'APIC typés** : `apic::read` et `apic::write` prennent un
  `silex_apic::Register`, qui ne se construit que dans la bibliothèque
  (décalage aligné sur 16 dans la page, MSR de 0x800 à 0x83F, testé pour
  chaque registre, IRR et ISR compris) : l'argument de sûreté vaut par
  construction. Nouveaux registres : version, ICR, `LVT_CMCI`,
  `LVT_THERMAL`, `LVT_PERFORMANCE`, `LVT_LINT1`, `LVT_ERROR`, `isr_bit`,
  `self_interrupt`.
- **Exceptions AMD** : `#HV` (28), `#VC` (29) et `#SX` (30) nommées ; `#VC`
  et `#SX` empilent un code d'erreur (manuel AMD vol. 2, rév. 3.38,
  15.35.5 et 15.12.20), désormais dans `ERROR_CODE_VECTORS` et les points
  d'entrée ; `#HV` n'en a pas (15.36.16).
- **Adresse de faute exacte** : les scénarios `lowhalf` et `page-fault`
  exigent une ligne qui *finit* par `cr2 0x1000` ou `cr2
  0xffffffffd1000000` (`Expect::EndsWith`) ; `cr2 0x10000` n'est plus
  accepté.
- **Deux scénarios** : `interrupt-17` (interruption envoyée à soi par
  l'ICR sur le vecteur 17) et `early-vector-32` ; 37 scénarios rapides, 31
  variantes compilées, 38 avec le lent.
- Manuel (développeur, référence, administrateur), README et conception
  (révision 0.3.4 des décisions de l'APIC) mis à jour.

## 0.3.3 — 2026-12-08 · « Tables ACPI hors de la mémoire vive »

- **Une table illisible n'arrête plus la recherche de la MADT** : une
  entrée de la XSDT dont la signature est illisible (table d'un fabricant
  en mémoire réservée) est passée ; seules une RSDP, une XSDT ou une MADT
  illisibles sont des erreurs.
- **Fenêtre de lecture des tables** : les lectures sont découpées par page
  (`silex_acpi::PageByPage` sur le trait `PageWindow`) ; une page hors de
  la projection physique est projetée le temps de la copie à
  `ACPI_WINDOW` (`0xFFFF_FFFF_F000_1000`), en lecture seule, non
  exécutable, non cachable, puis retirée, sa trame jamais rendue. Une
  RSDP dans la zone du BIOS ou une table en mémoire réservée se lisent
  ainsi ; panique `acpi: table window left mapped` si la fenêtre reste
  projetée.
- **Plages des tables gardées** (`TABLE_RANGES`, pour le jalon 1.7) et
  vérifiées hors des régions `Usable` (`silex_boot_info::overlaps_usable`,
  panique `acpi: table at <adresse> lies in usable memory`).
- **Scénario `acpi-reserved`** : chargeur `selftest-acpi-reserved` qui
  transmet les régions ACPI `Reserved` ; toutes les tables passent par la
  fenêtre (`acpi: table at 0xfe6b014 not readable` avant la révision).
  `silex-acpi` dépend désormais de `silex-arch` (taille de page).
- 35 scénarios rapides (29 variantes compilées) et 1 lent. Manuel, README
  et conception mis à jour.

## 0.3.2 — 2026-12-08 · « Une base de temps vérifiée »

- **Le contrôle des battements n'était pas une preuve du temps** : il
  mesure au même TSC qui a étalonné la minuterie, si bien qu'une
  fréquence du TSC fausse d'un facteur k donnait une minuterie à 100/k Hz
  acceptée. Le manuel dit désormais ce que `timer: 10 ticks` prouve
  (l'accord de la minuterie et du TSC) et ce qu'il ne prouve pas.
- **Feuille `CPUID` 0x16 abandonnée** : le SDM (vol. 1, tableau 21-54) la
  réserve à l'affichage. La feuille 0x15 n'est retenue que complète
  (rapport et fréquence du cristal, tableau 21-53).
- **Le chargeur mesure toujours** le TSC autour de `Stall` et transmet la
  mesure et la valeur de `CPUID` (`BootInfo` version 6, champ
  `cpuid_tsc_hz`, 88 octets).
- **La mesure est la base de temps** (`silex_tsc::choose_tsc_hz`) :
  `CPUID` n'est retenu que s'il s'en écarte de 1 % au plus ; au-delà, la
  mesure l'emporte. Nouvelle ligne `tsc: <n> MHz, measured` (ou
  `cpuid (measured <m> MHz)`, ou `measured (cpuid <n> MHz ignored)`).
- **Fréquence invraisemblable refusée** : hors de 100 MHz à 20 GHz, ou
  absente, panique `timer: implausible TSC frequency <n> Hz` au lieu d'un
  étalonnage qui ne finirait pas (remplace `TSC frequency unknown`).
- **Scénario `tick-wall`** (noyau `selftest-tick-wall`) : le banc relève
  l'instant de lecture de chaque ligne et exige 1,6 à 3 s entre deux
  lignes écrites à 200 battements d'écart (2 s attendues). Relevé : 2000
  à 2006 ms avec et sans KVM, la suite entière en parallèle. Fréquence du
  TSC doublée à la main : `boot` passe, `tick-wall` échoue (4001 ms).
- 34 scénarios rapides (28 variantes compilées) et 1 lent. Manuel (quatre
  guides), README et conception mis à jour ; les lignes du démarrage
  ordinaire passent à treize, seize au plus (le guide de l'utilisateur
  oubliait la ligne des trames laissées de côté).

## 0.3.1 — 2026-12-08 · « Contrôle des battements sûr sous charge »

- **TSC lu avant l'armement** : le contrôle des battements lit le TSC
  avant l'écriture du compte initial qui démarre la minuterie, et non
  plus après ; une pause de la machine virtuelle entre les deux
  raccourcissait la mesure et donnait une fausse panique « trop rapide »
  qui n'était jamais remesurée.
- **Règle des fenêtres revue** (`silex_apic::check_ticks`) : une pause,
  des battements perdus ou un gestionnaire servi en retard ne font
  qu'allonger une fenêtre ; un battement de la fenêtre précédente la
  raccourcit d'une période au plus. Aucune fenêtre hors bornes n'est donc
  un verdict à elle seule, d'un côté ou de l'autre : la première dans les
  bornes conclut, cinq fenêtres au plus ; sinon le verdict est celui de
  la plus courte. Bornes inchangées (80 à 150 ms).
- **Minuterie simulée sur l'hôte** : le contrôle passe par le trait
  `TickTimer`, que le noyau implémente et que les tests simulent (pause
  injectée après l'armement, battements perdus, battement en retard,
  minuterie à 200 et 50 Hz).
- Panique unique : `timer: 10 ticks took <n> ms at best in 5 windows
  (expected 80 to 150)`. Manuel (guide du développeur, référence) et
  conception mis à jour.

## 0.3.0 — 2026-12-08 · « Jalon 1.3 : exceptions, interruptions, minuterie »

Fin du jalon 1.3 (versions 0.2.19 à 0.3.0, locales).

- **Bilan du jalon** : toute exception du noyau décrite au lieu d'une
  triple faute (GDT complète, TSS et trois piles de secours gardées, IDT
  de 256 portes, `silex-trap`) ; tables ACPI lues et vérifiées
  (`silex-acpi`) ; fréquence du TSC par `CPUID` ou mesurée par le
  chargeur (`silex-tsc`, `BootInfo` version 5) ; APIC local en x2APIC ou
  xAPIC, 8259 masqués (`silex-apic`) ; minuterie à 100 Hz étalonnée et
  contrôlée à chaque démarrage ; verrou éprouvé interruptions permises.
  Trois lignes de plus avant `boot: ok` : `traps: ok`,
  `apic: x2apic, timer 100 Hz`, `timer: 10 ticks`. Quatre scénarios de
  plus : `page-fault`, `divide-error`, `stack-overflow`, `no-x2apic`
  (33 rapides et un lent).
- **Manuel** : schéma du chemin d'une interruption (guide du
  développeur, figure 5), « Ce que le jalon 1.3 ajoute », tableau des
  jalons ; référence : vecteurs. README (état, jalons, plans),
  présentation du manuel, guide de l'utilisateur, conception (6.1 :
  sortie attendue ; 6.2 : jalon 1.3 fait).
- **Mesures** (QEMU 256 Mio, hôte de développement, à cette version) :
  - noyau (`kernel/src`) : 2 536 lignes de Rust, dont 1 552 hors
    commentaires et lignes vides (1 592 et 946 à la 0.2.5) ; logique pure
    ajoutée dans `lib/`, hors tests, hors commentaires et lignes vides :
    `silex-trap` 307, `silex-acpi` 229, `silex-apic` 147, `silex-tsc` 45 ;
  - `kernel.elf` : 100 960 octets (99 Kio) ; chargeur `BOOTX64.EFI` :
    83 968 octets (82 Kio) ;
  - scénario `boot` (`cargo xtask test boot`, artefacts déjà construits) :
    0,8 à 1,5 s avec KVM, 1,1 s sans ;
  - `frames: 63544 free of 63544`, avec et sans KVM ;
  - fréquence du TSC mesurée par le chargeur : environ 3,69 GHz ;
    dix battements : 98 à 104 ms observés sous charge.

## 0.2.22 — 2026-12-08 · « La minuterie bat »

- **Jalon 1.3, tâche 4.** Fréquence du TSC lue par le noyau (`CPUID`,
  sinon `BootInfo::tsc_hz`) ; **étalonnage** de la minuterie de l'APIC
  local contre le TSC (diviseur 16, quatre fenêtres de 5 ms, lectures
  encadrées, la mieux encadrée gagne) ; **battement périodique à
  100 Hz** sur le vecteur 32 ; interruptions permises seulement dans
  l'attente `sti; hlt; cli`. Ligne `apic: x2apic, timer 100 Hz`.
- **Contrôle des battements** : dix battements en 80 à 150 ms du TSC de
  l'invité, de l'armement au dixième (TSC relevé par le gestionnaire) ;
  fenêtre trop lente mesurée de nouveau, cinq fois au plus (un battement
  perdu ne peut qu'allonger) ; trop rapide : panique. Ligne
  **`timer: 10 ticks`**. Relevé : 98 à 104 ms sous QEMU sans KVM, quatre
  scénarios à la fois sur deux cœurs (`taskset`), sans nouvelle mesure.
- **Gestionnaire** `timer::tick` : atomiques et fin d'interruption
  seulement (ni allocation, ni verrou, ni attente).
- **Verrou éprouvé interruptions permises**
  (`sync::check_interrupts_with_timer`, silencieux) : masquées pendant la
  tenue et permises au rendu ; deux verrous imbriqués ; battement arrivé
  pendant la tenue (bit de l'IRR) servi seulement au rendu. Le premier
  essai a échoué faute d'une instruction après `sti` avant la relecture du
  compte (fenêtre d'une instruction, SDM vol. 3A, 7.8.1) :
  `cpu::instruction_boundary`.
- **`silex-apic`** : entrées de la minuterie, diviseur, étalonnage
  (`timer_hz`, `initial_count`), verdict sur les battements
  (`judge_ticks`, `TickVerdict`). 15 tests (7 vus en échec d'abord).
- Scénarios `boot`, `big-memory` et `no-x2apic` : nouvelles lignes,
  vues manquantes avec le noyau de la 0.2.21.
- Mutations détectées : verrou sans `cli` (`sync: interrupts enabled
  while a lock is held`), rendu sans `sti` (`… not enabled again after
  unlock`), rendu toujours avec `sti` (`… after the banner's unlock`),
  battement à 200 Hz (`10 ticks took 50 ms`), à 50 Hz (`200 ms in each of
  5 windows`) ; sans fin d'interruption, le scénario `boot` échoue sur
  son délai.
- Manuel (guide du développeur : minuterie, séquence, scénarios ;
  référence : lignes, paniques `timer:` et `sync:`, valeurs fixes ;
  guides de l'utilisateur et de l'administrateur), README, conception
  (6.3, verrous ; écart au plan : contrôle du verrou après la minuterie).

## 0.2.21 — 2026-12-08 · « APIC local »

- **Jalon 1.3, tâche 3.** Le noyau masque les deux 8259 hérités, lit et
  vérifie les tables ACPI (RSDP transmise par le chargeur, XSDT, MADT ;
  panique `acpi: …` sinon), compare l'adresse de l'APIC donnée par la MADT
  à celle d'`IA32_APIC_BASE`, puis prend l'APIC local en mode **x2APIC**
  (registres par MSR) ou, à défaut, **xAPIC** : page des registres
  projetée à `XAPIC_BASE` (`0xFFFF_FFFF_F000_0000`), non exécutable, non
  cachable, après vérification que l'entrée 3 de la PAT est UC. Priorité
  0, LINT0 masquée, APIC activé avec le vecteur parasite 255, registre
  relu. Nouvelle ligne **`apic: x2apic`** (ou `apic: xapic`).
- **`silex-apic`** (`lib/apic`, nouvelle crate de logique) : registres
  xAPIC et MSR x2APIC, choix du mode par `CPUID`, `IA32_APIC_BASE`,
  registre du vecteur parasite, bit de l'IRR d'un vecteur, entrée de la
  PAT. 7 tests.
- **`silex-paging`** : `PageFlags::uncached` (bits `PCD` et `PWT`), relu
  par la traduction ; test de l'encodage d'une feuille non cachable.
- **Scénario `no-x2apic`** : QEMU sans x2APIC (`-cpu …,x2apic=off`,
  nouveau champ `Scenario::cpu_flags`, `QemuCommand::cpu_flags`), le
  noyau prend le mode xAPIC ; `boot` et `big-memory` attendent
  `apic: x2apic` (QEMU l'offre avec et sans KVM). 33 scénarios rapides et
  un lent.
- Tests et scénarios écrits avant le code et vus en échec (7 sur 7 pour
  `silex-apic`, feuille non cachable, 3 tests de `xtask`, `boot` et
  `no-x2apic` sans la ligne `apic:`) ; mutations détectées : x2APIC jamais
  choisi (`boot` échoue), page xAPIC non projetée (faute de page décrite
  dans `no-x2apic`), propriété `x2apic=off` non transmise à QEMU
  (`no-x2apic` voit `apic: x2apic`, test de `xtask` en échec).
- Manuel (guide du développeur : APIC local, séquence de démarrage,
  crates, scénarios ; référence : ligne `apic:`, paniques `acpi:` et
  `apic:` ; guides de l'utilisateur et de l'administrateur), README,
  conception (6.3).

## 0.2.20 — 2026-12-08 · « Tables ACPI et fréquence du TSC »

- **Jalon 1.3, tâche 2.** **`silex-acpi`** (`lib/acpi`, nouvelle crate de
  logique, hôte et Miri) : RSDP (révision 2 ou plus), XSDT et MADT lues
  sur un trait `PhysicalMemory`, chacune vérifiée (signature, longueur
  bornée à 1 Mio avant toute lecture du corps et cohérente avec le
  contenu, pas de débordement de l'espace d'adressage, somme de
  contrôle) ; adresse de l'APIC local (remplacement de type 5 compris),
  drapeau `PCAT_COMPAT`, plages lues ; erreurs typées, jamais de panique,
  aucune allocation. 25 tests sur des tables fabriquées, valides et
  malformées.
- **`silex-tsc`** (`lib/tsc`, nouvelle crate de logique) : fréquence du
  TSC par `CPUID` (feuille 0x15, puis 0x16, jamais au-delà de la plus
  haute feuille annoncée), par la mesure du chargeur (plus court des
  échantillons), conversion d'une durée en cycles. 7 tests.
- **Chargeur** : si `CPUID` ne donne pas la fréquence du TSC, il la
  mesure par `lfence; rdtsc` autour de trois appels à `Stall` de 10 ms et
  la transmet dans **`BootInfo::tsc_hz`** (nouveau champ, décalage 72 ;
  `BootInfo` passe à 80 octets, **version 5**) ; 0 sinon.
- Relevé sous QEMU : la plus haute feuille `CPUID` est 0x23 avec KVM
  (feuilles 0x15 et 0x16 nulles) et 0x0d sans KVM (la feuille 0x15 y rend
  des valeurs sans sens, d'où la borne) ; la mesure du chargeur sert dans
  les deux cas : 3 687 560 600 Hz avec KVM, 3 692 069 200 Hz sans.
- Tests écrits avant le code et vus en échec (24 sur 25 pour
  `silex-acpi`, 6 sur 6 pour `silex-tsc`, disposition de `BootInfo`) ;
  mutations détectées : borne de 1 Mio retirée (le test de la longueur
  géante, qui ne la touchait pas, a été corrigé pour la viser), somme de
  contrôle ignorée, lecture des feuilles sans la borne, plus long
  échantillon retenu.
- Manuel (guide du développeur : crates, étapes du chargeur, `BootInfo` ;
  référence : valeurs fixes), README, conception (6.3),
  `docs/dependencies.md`.

## 0.2.19 — 2026-12-08 · « Exceptions décrites »

- **Jalon 1.3, tâche 1** : le noyau attrape toute exception du processeur
  et la décrit sur le port série au lieu de finir en triple faute :
  `panic: <nom> at rip <adresse>[, error <code>]`, et pour une faute de
  page le sens du code d'erreur et `cr2` ; une faute dans la page de garde
  de la pile du noyau est annoncée `kernel stack overflow`.
- **`silex-trap`** (`lib/trap`, nouvelle crate de logique, hôte et Miri) :
  format de `TrapFrame` (176 octets), exceptions 0 à 31 (nom, mnémonique,
  code d'erreur, table 7-1 du SDM), bits du code d'erreur d'une faute de
  page, description d'une faute, vecteurs (0–31 exceptions, 32 minuterie,
  33–254 libres, 255 parasite), piles de secours par vecteur, encodage de
  la GDT, du descripteur de TSS, du TSS et des portes de l'IDT.
- **GDT complète** (nul, code et données du noyau, données et code
  utilisateur, TSS) dans l'ordre de `SYSCALL`/`SYSRET`, en `.data` (`ltr`
  y écrit) ; **TSS** avec trois **piles de secours** de 16 Kio (double
  faute, NMI, erreur machine) prises dans l'allocateur de trames, chacune
  au-dessus d'une page de garde vérifiée non projetée ; **IDT de 256
  portes** chargée dès l'entrée du noyau, points d'entrée en
  `global_asm!`, chemin commun unique, liste des codes d'erreur partagée
  avec la crate, cadre mal aligné détecté.
- **Autotest du point d'arrêt** à chaque démarrage (`int3`, cadre relu,
  registres restaurés) : nouvelle ligne `traps: ok`.
- **Scénarios** : `page-fault`, `divide-error`, `stack-overflow` (double
  faute servie sur sa pile de secours) ; `lowhalf` attend désormais la
  faute de page décrite (`cr2 0x1000`, code 35) au lieu d'une triple
  faute ; `boot` et `big-memory` attendent `traps: ok`. 32 scénarios
  rapides et un lent, 27 variantes compilées.
- **Règle des gestionnaires** écrite dans la conception : ni allocation ni
  verrou dans un gestionnaire d'interruption (plus stricte que ce que le
  verrou permettait).
- Tests et scénarios écrits avant le code et vus en échec ; mutations
  (code d'erreur de `#PF` oublié, `rax` non relevé ou non restauré, double
  faute sans pile de secours) toutes détectées.
- Manuel (guide du développeur : section « Exceptions et interruptions »,
  séquence de démarrage, scénarios ; référence : `traps: ok`, paniques des
  exceptions ; guides de l'utilisateur et de l'administrateur, dont
  l'exemple de `cargo xtask test` avec la règle de 0.2.17), README,
  conception (4.6, 6.3), `docs/dependencies.md`.

## 0.2.18 — 2026-12-08 · « Archive des seuls fichiers suivis »

- **`NOTICE` dans l'archive** : `cargo xtask dist` joint le fichier
  `NOTICE` de la racine (ressources tierces et leurs licences) aux
  licences, notes et à `docs/dependencies.md`.
- **Seuls les fichiers suivis par git** de `docs/manual`, `docs/design` et
  `docs/plans` entrent dans l'archive (`git ls-files -z`) : une page de
  maquette générée et ignorée (`docs/design/desktop/mockups/*.html`) n'y
  glisse plus. Un dossier sans fichier suivi ou un dépôt où `git ls-files`
  échoue arrête `dist` avant l'archivage. Les entrées de dossiers des
  documents ne figurent plus dans l'archive, seulement leurs fichiers.
- **Preuve** : tests de l'hôte écrits avant le code, vus en échec (`NOTICE`
  absent, page ignorée archivée, liste vide), sur un dépôt git factice ;
  sur une copie du dépôt, deux `cargo xtask dist`, sans puis avec une page
  ignorée dans `docs/design/desktop/mockups/`, donnent la même archive
  (même empreinte SHA-256), sans cette page et avec `NOTICE`.
- README, guides de l'utilisateur, de l'administrateur et du développeur,
  référence mis à jour.

## 0.2.17 — 2026-12-08 · « Deux scénarios par cœur »

- **Règle des tâches revue d'après des mesures** : `cargo xtask test`
  lance par défaut deux scénarios par cœur disponible (un seul si le
  nombre de cœurs est inconnu), au lieu de la moitié des cœurs. Sur
  2 cœurs, l'ancienne règle n'en lançait qu'un, quatre fois plus lent.
- **Mesures** (29 scénarios, machine réduite par `taskset`, durée totale
  avec KVM / sans KVM) : 2 cœurs, 1 tâche 91,1 s / 75,6 s, 2 tâches
  49,4 s / 38,9 s, 4 tâches 27,8 s / 26,8 s, 6 tâches 23,6 s / 24,8 s,
  8 tâches 21,5 s / 25,2 s ; 4 cœurs, 1 tâche 90,7 s / 76,4 s, 4 tâches
  26,1 s / 21,9 s, 8 tâches 17,5 s / 16,7 s. Sans KVM, le gain s'arrête
  vers trois tâches par cœur ; deux par cœur en prennent presque tout et
  laissent de la marge aux scénarios sensibles au temps.
- **Stabilité** : à la nouvelle règle, 5 suites de suite dans chacune des
  quatre configurations (2 et 4 cœurs, avec et sans KVM), toutes vertes
 .
- Test de la règle écrit avant elle (`default_jobs`), mesures dans sa
  documentation ; README, guide de l'administrateur, guide du développeur
  et référence mis à jour.

## 0.2.16 — 2026-12-08 · « Plan du jalon 1.3 »

- **Plan du jalon 1.3** (exceptions, interruptions, minuterie) versé dans
  `docs/plans/2026-12-07-silex-jalon-1.3-interruptions.md`, accordé aux
  documents d'étape : battement de 10 ms (résolution des échéances N4 et
  des budgets N13), TSC étalonné pour `clock_now` et l'heure UTC (N5),
  `silex-acpi` réutilisable par l'étape 2 (`MCFG`) et pages des tables
  gardées pour `init` (N10), page de l'APIC local réservée au noyau,
  vecteurs 33 à 254 pour MSI.
- **Étalonnage sans PIT** : à défaut de CPUID, la fréquence du TSC est
  mesurée par le chargeur contre le service UEFI `Stall` et transmise
  dans `BootInfo` (le PIT est un anti-objectif de la conception).
- **Verrou et interruptions** : le chemin « interruptions permises,
  masquées pendant la tenue, permises de nouveau au rendu », non
  éprouvable au jalon 1.2, devient un contrôle de démarrage du jalon 1.3
  (verrous imbriqués et battement différé compris).
- Versions intermédiaires du jalon à partir de 0.2.17, locales.
- README (plans des jalons 1.1 à 1.3), guide du développeur (jalon 1.3).

## 0.2.15 — 2026-12-08 · « Sept étapes : spécifications et conception amendée »

- **Spécifications des étapes 2 à 7** versées dans `docs/design/` :
  `README.md` (ordre des étapes, système minimal viable, décisions
  transversales, règle multi-fil, localisation, ajouts au noyau N1 à N19,
  publication) et un document par étape — pilotes, fichiers et terminal,
  bibliothèque standard, compilateur, bureau, réseau et pare-feu —,
  approuvés le 2026-12-08, reliés entre eux par des liens relatifs.
- **Nouvel ordre** : 1 noyau, 2 pilotes, 3 fichiers et terminal, 4
  bibliothèque standard, 5 compilateur (« Silex construit Silex »,
  système minimal viable, 0.33.0), 6 bureau développé sur Silex, 7
  réseau, pare-feu et SSH ; versions 0.1.0 à 0.49.0.
- **Conception d'ensemble amendée** : intention et priorités (sécurité,
  performance, légèreté, qualité, stabilité, beauté) ; autorisations
  explicites par un courtier, invite infalsifiable (focus initial sur
  « Refuser », `Entrée` n'accorde rien), quotas, droits réseau jusqu'au
  port, pare-feu, bac à sable (Fichiers ne lit pas les dossiers des
  autres applications) ; droit `DMA`, étiquettes de 64 bits, révocation
  par étiquette, fils, attente par adresse ; une trentaine d'appels
  système ; pas d'`async` dans `rt` ni dans les services ; règle
  « stable » amendée citée de l'étape 4 ; multi-fil, localisation,
  licences permissives (0BSD comprise ; SIL OFL pour les polices) ;
  dépôt, `toolchain/`, `assets/` ; feuille de route en sept étapes ;
  ajouts N1 à N19 répartis sur les jalons 1.4 à 1.8 ; nouveaux patrons ;
  publication : seule 0.1.0 publiée, porte de qualité locale
  (`cargo xtask check`, suite sans KVM, `cargo xtask dist`).
- **Corrections des documents d'étape** à l'intégration : statut et
  liens ; libellé unique du troisième choix (« Tant que l'application est
  ouverte ») aussi dans l'invite texte, où `Entrée` ne choisit rien ;
  deux points laissés au plan de l'étape 3 ; 8 Gio de mémoire physique
  constatés depuis 0.2.13 (reste : espaces d'adressage de plusieurs Gio,
  jalon 1.5) ; mesures « consignées » et non « publiées » ; une seule
  mention de l'inspiration de la boîte à outils.
- **README** : objectif et principes, état (0.2.5 locale), feuille de
  route en sept étapes avec versions, jalons 1.4 à 1.8 avec leurs ajouts,
  règle de publication, liens vers les spécifications et la charte ;
  l'intégration continue ne tourne plus avant la publication du bureau.
- **Manuel** : accueil (principes, sept étapes, services prévus,
  schéma des couches), guide de l'utilisateur (feuille de route, « Ce qui
  vient », versions publiées), guide de l'administrateur (publication
  réécrite, porte locale, chaîne de l'étape 4 annoncée, sécurité « pas
  encore » complétée), guide du développeur (ajouts N1 à N19, attente
  vers le bas, copier puis valider, patrons, tests prévus, conventions,
  jalons), glossaire (bac à sable, capacité réseau, catalogue, courtier,
  étape et jalon, invite du système, quota, schéma de couleurs,
  sélecteur de fichiers).

## 0.2.14 — 2026-12-08 · « Charte graphique du bureau, icônes et polices »

- **Charte du bureau versée** dans `docs/design/desktop/` : `charte.md`
  (intention, couleurs des deux thèmes et des six schémas, typographie,
  grille, icônes, composants et états, sécurité visible — demandes
  d'autorisation, indicateurs, sélecteur, pare-feu, stockage —,
  Réglages, localisation, besoins de la boîte à outils) et son
  `README.md`. Demande d'autorisation : quatre choix dans l'ordre
  « Refuser », « Cette fois », « Tant que l'application est ouverte »,
  « Toujours », focus initial sur « Refuser », `Entrée` n'accorde rien.
  Fichiers ne lit pas les dossiers des autres applications : leur
  gestion est dans Réglages › Applications.
- **Sources versées** : `tokens.toml` (jetons que lira la boîte à
  outils), `outils/sources.toml`, `outils/dimensions.toml`,
  `outils/retouches.toml` (retouches déclarées de sept icônes), gabarits
  des maquettes (`mockups/src/`) et `mockups/silex.css`.
  `outils/construire.py` et `outils/capturer.sh` sont versés comme
  outils de documentation (Python, Chromium), pas comme étapes de
  construction : `cargo xtask check` n'en dépend pas, et la dérivation
  passe dans `xtask` au jalon 6.1. Les pages assemblées, `tokens.css`
  et les captures se régénèrent et sont ignorées par Git
  (`.gitignore`) ; `construire.py` relancé redonne `tokens.toml` et
  `charte.md` à l'octet près.
- **Ressources tierces** : 73 icônes IconPark (Apache-2.0, commit amont
  `8dc132da`, fichiers intacts, modifications des images dérivées
  déclarées dans `mockups/icons/NOTICE`) et les polices Atkinson
  Hyperlegible Next 2.001 et JetBrains Mono 2.211 (SIL OFL 1.1, sans
  modification), avec leurs licences et leurs `NOTICE`. Nouveau fichier
  `NOTICE` à la racine ; `docs/dependencies.md` gagne les sections
  « Ressources tierces » (origine, commit, licence, modifications,
  raison) et « Outils de conception », et la règle : une licence
  « à vérifier » l'est au jalon qui introduit la dépendance.
- **Publication** : seule 0.1.0 est publiée ; les versions suivantes
  restent locales jusqu'au bureau (manuel, page d'accueil).
- README (licence et ressources tierces), manuel (accueil : version et
  licence ; guide du développeur : carte du dépôt).

## 0.2.13 — 2026-12-07 · « Silex avec 8 Gio de mémoire »

- **Scénario `big-memory`** (rapide) : le noyau et le chargeur ordinaires,
  QEMU lancé avec 8 Gio (`-m 8192M`, 32 fois les 256 Mio des autres
  scénarios). Il exige `memory: <n> MiB usable` avec 7936 ≤ n ≤ 8192,
  les contrôles de pagination (moitié basse retirée, alias, non-RAM,
  régions utilisables projetées), `frames: <n> free of <m>` avec
  n ≥ 2 011 299 (`BIG_MEMORY_MIN_FRAMES` : les trames de 7936 Mio, moins
  1 % pour les métadonnées) et m ≤ 2 097 152 (les trames de 8 Gio),
  `heap: ok` et `boot: ok`. Il prouve que les métadonnées de
  l'allocateur de trames (12 octets par trame, 25 Mio ici) et la
  projection physique tiennent bien au-delà de 256 Mio.
- **Résultat** : aucun défaut révélé. Relevé avec et sans KVM :
  `memory: 8185 MiB usable`, `frames: 2087673 free of 2087673`, `heap:
  ok`, `boot: ok`, en 0,6 à 2,4 s avec KVM et 1,0 s sans (aussi sur
  4 cœurs sans KVM, délai de 180 s). QEMU n'occupe qu'environ 124 Mio
  (KVM) à 145 Mio (sans KVM) de mémoire de l'hôte : celle de l'invité
  n'est allouée qu'à la première écriture.
- **Mémoire par scénario** : `Scenario::memory_mib` (`MEMORY_MIB`,
  256 Mio, pour tous sauf `big-memory`), `QemuCommand::memory_mib`, testés.
  L'attente `Expect::Frames` borne aussi le total `m` (au plus les trames
  de la mémoire de la machine), pour tous les scénarios qui l'emploient.
- **Comptes** : 29 scénarios rapides et un lent, 30 en tout
  (`test` : `29 scénarios, 8 à la fois au plus`, 16,4 s ; aucune
  variante de plus, 24). README, guide de l'administrateur (listing
  mesuré), guide du développeur (tableau des scénarios), référence,
  guide de l'utilisateur et conception mis à jour.

## 0.2.12 — 2026-12-07 · « Le scénario lent à côté des autres »

- **`test --slow` exécute tous les scénarios**, lents compris, et non plus
  les seuls lents. Mesuré : pendant son attente de 330 s, le QEMU du
  scénario lent `watchdog` consomme 0 % d'un cœur avec KVM et 1,6 % sans
  KVM ; un lent ne prend donc pas l'une des tâches de `--jobs` : chacun
  est lancé dès le début, dans sa propre tâche, à côté d'elles
  (`Schedule::beside`, testé : avec une seule tâche, les rapides passent
  un par un pendant que le lent tourne). Un scénario `serial` reste seul,
  même lent. Première ligne : `29 scénarios, 8 à la fois au plus, et 1
  lent à côté`.
- **Gain** : toute la suite en 332,9 s avec KVM (29 réussis), le temps du
  seul `watchdog` (333,4 s à la 0.2.5), au lieu de `test` puis
  `test --slow` (16,5 s + 333,4 s ; 101,2 s + 333,4 s à la 0.2.5). Sur
  4 cœurs sans KVM, comme l'intégration continue : 332,0 s, 29 réussis
  (`2 à la fois au plus, et 1 lent à côté`) ; l'intégration continue y
  repasse les 28 scénarios rapides de `check`, sans allonger l'étape.
- **`-icount` écarté** : le scénario envoie sa touche 330 s d'horloge de
  l'hôte après l'arrêt du compte à rebours, et rien de ce que le
  micrologiciel affiche pendant l'attente ne dit combien de temps a passé
  pour lui. Avec `-icount shift=auto,sleep=off`, le temps de la machine
  virtuelle n'est plus lié à celui de l'hôte : on ne pourrait plus
  démontrer que la touche arrive après les 5 minutes du chien de garde,
  ni raccourcir l'attente sans perdre ce que le scénario prouve (et
  `-icount` est incompatible avec KVM). L'attente reste de 330 s.
- Guide de l'administrateur, référence, guide du développeur, accueil du
  manuel et README : `test --slow`.

## 0.2.11 — 2026-12-07 · « Le plus long test de Miri à part »

- **Mesuré** : sous Miri, un seul test de `silex-paging`,
  `physmap::tests::the_walk_decides_like_a_walk_over_every_block` (le
  parcours de tous les blocs de 24 Mio, comparé au parcours par plages),
  prend 19,2 s ; les 97 autres ensemble 17,5 s. `miri-paging` (36,6 s
  seul, 41,1 s parmi les autres) bornait `check`.
- **Une étape pour lui** : `MIRI_ALONE` nomme les tests exécutés seuls sous
  Miri ; chacun a son étape (`miri-paging-walk`, `-- --exact <test>`) et
  l'étape de son paquet l'écarte (`-- --exact --skip <test>`) : chaque
  test tourne une fois (vérifié : 97 tests d'un côté, 1 de l'autre). Un
  test de `xtask` vérifie que chaque test nommé existe encore dans
  `src/<module>.rs` (sinon son étape tournerait à vide ; il échoue si le
  nom change d'une lettre).
- **Gain** : `check` 41,1 s → 24,8 s (16 cœurs, KVM) ; l'étape la plus
  longue est maintenant `miri-paging-walk` (24,8 s), suivie de
  `miri-heap` (22,9 s), `miri-paging` (21,8 s) et `qemu-test` (19,5 s).
- Guide de l'administrateur, référence, guide du développeur et README.

## 0.2.10 — 2026-12-07 · « Une étape Miri par bibliothèque »

- **Miri, une bibliothèque par processus** : Miri exécute les tests d'un
  paquet l'un après l'autre ; l'étape unique `miri` (`-p` pour chaque
  bibliothèque, 95,2 s) devient une étape `miri-<dossier>` par
  bibliothèque de `lib/` (`miri_steps`, testé), chacune dans son groupe :
  toutes tournent en même temps que les autres étapes, dans le même
  dossier `target` (mesuré : cargo n'y tient le verrou que pendant la
  compilation ; les huit ensemble finissent en 39,7 s, celui de
  `silex-paging` seul en 36,6 s). Sans bibliothèque, une seule étape
  `miri`, sautée, comme avant ; `check --changed` ne lance que les étapes
  Miri des paquets de son plan.
- **Gains mesurés** (16 cœurs, KVM) : `check` 95,2 s → 41,1 s (202,1 s
  avant la 0.2.6), borné par `miri-paging` (41,1 s ; puis `miri-heap`
  21,3 s, `qemu-test` 16,6 s). Sur 4 cœurs sans KVM (`taskset -c 0-3`,
  `SILEX_NO_KVM=1`, `SILEX_TEST_TIMEOUT=180`, comme l'intégration
  continue) : 180,0 s à la 0.2.5 → 51,3 s ; sur 2 cœurs : 172,5 s →
  106,5 s ; tous les scénarios réussis.
- Guide de l'administrateur (étapes, tableau des durées mesuré,
  dépannage), référence, guide du développeur et README : étapes
  `miri-<dossier>`.

## 0.2.9 — 2026-12-07 · « Miri à côté des autres étapes »

- **Miri en même temps que le reste** : Miri compile dans son propre
  dossier (`target/miri`) et ne dispute pas le verrou de `target` aux
  autres étapes ; `check` le lance à côté d'elles (`lanes`, fonction pure
  testée), qui s'enchaînent dans leur ordre et s'affichent au fil de
  l'eau. La sortie de Miri, recueillie (sorties standard et d'erreur dans
  un même tube, dans l'ordre), s'affiche d'un bloc après elles. Mesuré :
  `check` 120,1 s → 95,2 s (Miri 95,2 s, le reste 23,8 s pendant ce
  temps) ; le total du tableau `==> durées` est le temps écoulé, plus la
  somme des étapes.
- **Mêmes échecs qu'en séquence** : la première étape en échec arrête
  toutes les suivantes (`==> <étape> : pas lancée (étape <étape> en
  échec)`), et Miri, s'il tourne encore, est interrompu
  (`==> miri : interrompue (…)`) avec tous les processus qu'il a lancés
  (`kill_tree` : arbre lu dans `/proc`, arrêté par `SIGSTOP` jusqu'à ce
  qu'il ne grandisse plus, puis tué ; testé avec un `sleep` petit-enfant
  qui garde la sortie ouverte). Un `fmt` en échec rend la main en 0,2 s
  (93,0 s si Miri était attendu). Un échec de Miri n'arrête pas les autres
  étapes, qui venaient avant lui. Miri reste dans le groupe de processus
  de `xtask` : un Ctrl-C l'arrête avec le reste (vérifié : aucun
  processus restant 3 s après).
- **Deux tests rendus indépendants de la charge**, révélés par la charge
  de Miri pendant `test-host` :
  `run_with_timeout_stops_the_child_when_the_input_cannot_be_written`
  échouait 4 fois sur 30 sous charge (un autre test lançant un processus
  au même moment garde brièvement une copie de l'extrémité de lecture du
  tube, entre son `fork` et son `exec`, et un texte court s'écrivait sans
  erreur dans le tampon) : il écrit maintenant 4 Mio, plus que tout
  tampon de tube, et l'écriture échoue dès la fermeture de la dernière
  copie. Les tests de `parallel` ne comptent plus sur des durées
  (rendez-vous au lieu de `sleep`) : l'un échouait 1 fois sur 10 sous
  charge. 30 exécutions de toute la suite de `xtask` sous charge (24
  processus de calcul sur 16 cœurs) : aucun échec.
- Guide de l'administrateur, référence, guide du développeur et README :
  Miri en parallèle, nouveaux messages, tableau des durées mesuré.

## 0.2.8 — 2026-12-07 · « Chaque variante compilée une fois, avant QEMU »

- **Compilations d'abord** : `test` compile, avant le premier scénario,
  chaque variante (noyau, chargeur ou `silex-testos` avec des
  fonctionnalités) qu'emploient les scénarios choisis, chacune une fois,
  et celles-là seules (`scenario::variants`, fonction pure testée : 24
  variantes pour toute la suite — 5 noyaux, 8 chargeurs, 11 testos —,
  deux pour `test boot`, aucun noyau pour une image `Garbage`). Plus aucun
  scénario ne lance cargo : les lignes `Blocking waiting for file lock`
  de cargo, entremêlées depuis la 0.2.7, disparaissent ; la sortie de
  cargo n'est affichée qu'en cas d'échec, entière, et une compilation en
  échec arrête `test` avant QEMU (`<n> compilation(s) en échec : aucun
  scénario lancé`), au lieu des anciens `chargeur indisponible` et
  `silex-testos indisponible` par scénario. Nouvelle ligne
  `<n> variantes compilées (<durée>)`.
- **Un dossier par paquet pour ses variantes** :
  `target/variants/<paquet>/` remplace `target/variants/<fonctionnalités>/`
  (`variant_target_dir`). Mesuré : chaque dossier de variante recompilait
  toutes les dépendances du paquet (`uefi`, macros…) ; les 24 variantes
  dans 21 dossiers coûtaient 50,9 s une à une, 19,1 s à 8 en même temps
  (21,4 s à 16, 24,1 s à 24 : la machine est alors surchargée, chaque
  cargo lançant ses propres compilateurs). Dans un dossier par paquet,
  les dépendances ne sont compilées qu'une fois : les variantes d'un
  paquet se compilent l'une après l'autre, les dossiers en même temps
  (`build_chains`, au plus six cargo à la fois) — 4,9 s pour les 24 à
  froid, 0,3 s quand rien n'a changé ; `target/variants/` passe de 925 Mo
  à 116 Mo. Cargo garde chaque variante dans son propre fichier
  (`deps/<paquet>-<empreinte>`) et ne recompile pas une variante
  inchangée (vérifié : chargeur `selftest-la57`, puis `selftest-no-nx`,
  puis de nouveau `selftest-la57` en 0,03 s, mêmes octets que la
  première fois) ; comme il ne copie à l'emplacement lu que la dernière
  variante compilée, l'artefact est lu aussitôt après cargo, sous le
  verrou `target/variants/<paquet>.lock` (un autre `xtask` lancé en même
  temps ne peut pas le remplacer entre-temps). Les chemins que lisent
  `build`, `run` et `dist` restent écrits par les seules constructions
  sans fonctionnalité. Les anciens dossiers
  `target/variants/<fonctionnalités>/` ne servent plus et peuvent être
  supprimés.
- **Gains** (28 scénarios, 8 à la fois, KVM) : `test` 17,5 s → 16,5 s
  quand rien n'a changé ; 30,2 s → 22,3 s quand `target/variants/` est
  vide ; 17,5 s après une modification du noyau (5 noyaux recompilés,
  1,0 s).
- Guide de l'administrateur, guide du développeur et référence : dossier
  des variantes, compilations d'abord, nouveaux messages.

## 0.2.7 — 2026-12-07 · « Plusieurs scénarios à la fois »

- **Scénarios QEMU en parallèle** : `cargo xtask test` (et l'étape
  `qemu-test` de `check`) répartit les scénarios entre plusieurs tâches
  (`run_in_order`, nouveau module `xtask/src/parallel.rs`). Mesuré sur
  16 cœurs, les 28 scénarios : avec KVM, 96,2 s un à la fois, 27,7 s à 4,
  17,5 s à 8, 13,6 s à 16 ; sans KVM, 77,6 s, 22,6 s, 14,7 s et 10,5 s ;
  à 4 tâches sur 4 cœurs sans KVM (conditions de l'intégration continue),
  22,0 s. Aucun échec dans ces mesures.
- **Nombre de tâches** : `--jobs <n>` en tête (`test --jobs 4`,
  `test --jobs 1 --slow`), sinon `SILEX_TEST_JOBS`, validée avant toute
  compilation avec les autres variables `SILEX_*`, sinon la moitié des
  cœurs disponibles, au moins un (`default_jobs`). Même règle avec ou sans
  KVM : chaque machine attend l'essentiel du temps (délais de grâce,
  compte à rebours, touches) ; les 28 scénarios consomment environ 55 s
  de processeur avec KVM et 61 s sans, pour 96 s et 78 s d'exécution un
  par un, et quatre machines sans KVM sur quatre cœurs n'en occupent que
  deux. `--jobs 1` retrouve l'exécution un par un.
- **Sortie lisible et stable** : première ligne `<n> scénarios, <j> à la
  fois au plus`, puis une ligne par scénario dans l'ordre de la liste,
  quel que soit l'ordre de fin ; la sortie série d'un échec est affichée
  d'un bloc, jamais entremêlée.
- **Mêmes échecs qu'un par un** : trois scénarios volontairement cassés
  (attente absente dans `panic`, `la57` et `oom`) échouent à l'identique,
  mêmes raisons, à 1 tâche et à 8 (165,7 s contre 62,4 s, les délais
  dépassés courant en même temps). Chaque scénario a ses propres
  partitions et variables UEFI, ce qu'un nouveau test vérifie
  (`no_two_scenarios_share_a_file_so_they_can_run_at_once`) ; QEMU ne
  partage rien d'autre (sortie série sur son tube, fichier temporaire de
  la partition `fat:rw:` unique, réseau utilisateur isolé).
- **Marque `serial`** : un scénario sensible au temps s'exécute seul,
  avant les autres (`schedule`), au lieu de voir son délai allongé ; aucun
  scénario ne la porte aujourd'hui, aucune mesure ne l'ayant demandé.
- Guide de l'administrateur, guide du développeur (modules `parallel.rs`
  et `timing.rs`), référence et README : `--jobs`, `SILEX_TEST_JOBS`,
  marque `serial`, ordre de lancement.

## 0.2.6 — 2026-12-07 · « Savoir où va le temps »

Premier pas pour accélérer les tests : mesurer avant de changer quoi que
ce soit.

- **Durée de chaque étape de `check`** : chaque étape se termine par une
  ligne `==> <étape> : <durée>` (secondes, un chiffre après la virgule,
  arrondi vers le haut), réussie ou non.
- **Tableau `==> durées`** à la fin de `check` (et de `check --changed`),
  succès ou échec : les étapes exécutées, de la plus coûteuse à la moins
  coûteuse (à égalité, dans l'ordre d'exécution), puis le temps écoulé de
  toute la commande. Mise en forme pure dans le nouveau module
  `xtask/src/timing.rs`, testée sur l'hôte.
- **Durée de chaque scénario** : `scénario <nom> ... ok (<durée>)` ou
  `scénario <nom> ... FAILED (<durée>) : <raison>`, compilations,
  inscription et exécution vérifiée comprises.
- **Mesures de référence** (machine de développement, 16 cœurs, à chaud,
  avec KVM) : `check` 202,1 s, dont `qemu-test` 102,1 s et `miri` 94,4 s ;
  toutes les autres étapes réunies moins de 6 s. `test` seul 101,2 s avec
  KVM, 77,4 s sans ; à froid, `check` 252,9 s. Ce sont ces deux étapes que
  les versions suivantes attaquent.
- Correction de l'entrée 0.2.4 : `silex-paging` compte 98 tests, pas 100.
- Guide de l'administrateur, référence et README : lignes de durée et
  tableau `==> durées` décrits.

## 0.2.5 — 2026-12-07 · « Le noyau gère sa mémoire, version publiée »

Cette version publie le jalon 1.2 de l'étape 1 : le noyau gère sa
mémoire — trames physiques, projections dans ses propres tables, tas —
(détail dans l'entrée 0.2.0 ci-dessous ; corrections des versions 0.2.1 à
0.2.4 : mémoire sous 1 Mio en réserve, régions non alignées arrondies,
repli sans panique quand les métadonnées ne tiennent pas, verrou qui
masque les interruptions, projections du noyau sous règles, tests
renforcés).

- **Commentaires `SAFETY` exacts** :
  - `GlobalAlloc` du noyau : une demande impossible rend nul ; une
    panique (projection, retrait, libération de trame) signale un bogue
    du tas ou des tables, et n'est acceptable dans l'allocateur que parce
    que le noyau est compilé avec `panic = "abort"` ;
  - écriture dans une trame allouée (`frames::alloc_zeroed`, scénario
    `oom`) : la trame est inscriptible dans la projection physique par
    construction (le chargeur ne transmet `Usable` que des régions
    entièrement projetées, et `silex_paging::physmap_page` pose toute
    trame de mémoire vive inscriptible hors des plages du noyau en lecture
    seule), et non parce que `check_usable_mapped`, qui ne vérifie que la
    première et la dernière page de chaque région, l'aurait contrôlé.
- **Version publiée** : README (état, sortie d'exemple, tableau des
  jalons), présentation du manuel et guide du développeur désignent
  désormais 0.2.5 comme la version qui publie le jalon 1.2.
- **Mesures** (QEMU 256 Mio, hôte de développement, à cette version) :
  - noyau (`kernel/src`) : 1 592 lignes de Rust, dont 946 hors
    commentaires et lignes vides (1 394 et 852 à la 0.2.0) ;
  - `frames: 63552 free of 63552` (mémoire sous 1 Mio en réserve) ;
  - scénario `boot` (`cargo xtask test boot`, artefacts déjà construits) :
    1,32 à 1,37 s avec KVM, 0,95 à 0,97 s sans ;
  - `oom` : 63 533 trames allouées avant le refus ; `heap-guard` : refus
    après 15 Mio, 59 694 trames encore libres.

## 0.2.4 — 2026-12-07 · « Les projections du noyau sous règles »

Jalon 1.2, règles des projections du noyau en vue des espaces
d'adressage et du mode utilisateur.

- **Entrées de niveau 4 figées** : `vmm::map` refuse toute projection qui
  créerait une entrée de niveau 4 dans la moitié haute
  (`VmmError::Refused`, `new upper-half level-4 entry`). Celles qui existent
  à la fin du démarrage (image du noyau, pile, tas, projection physique)
  sont définitives et seront partagées telles quelles par les espaces
  d'adressage à venir. Contrôle de démarrage silencieux
  `heap::check_top_level`, avant tout usage de la région du tas : l'entrée
  de niveau 4 de sa première et de sa dernière page existe (panique
  `heap: no level-4 entry for <adresse>` sinon).
- **Aucune projection exécutable** pour l'instant : `vmm::map` refuse une
  page exécutable (`executable kernel mapping`), puisque toute trame de
  l'allocateur garde un alias inscriptible dans la projection physique.
  Les projections exécutables viendront au jalon 1.5 avec leur propre
  règle (aucun alias inscriptible de la trame).
- Décision pure dans `silex-paging` (`kernel_map_refusal`,
  `top_level_entry_present`, `KernelMapRefusal`), testée sur l'hôte
  (98 tests) ; les deux refus et le contrôle du tas éprouvés sous QEMU
  par des appels volontairement fautifs (page exécutable, adresse sous
  une entrée de niveau 4 absente).
- **Tas non remis à zéro à la réutilisation** : règle écrite dans la
  conception (6.3) et le guide du développeur — rien n'est copié vers
  l'espace utilisateur depuis un bloc du tas qui n'a pas été entièrement
  initialisé — et ajoutée, avec celle des projections exécutables, aux
  règles que le jalon 1.5 doit imposer (conception 4.6).
- Documentation : conception (4.6, 6.3), guide du développeur (étape du
  démarrage, projections, tas, rôle de `silex-paging`), référence.

## 0.2.3 — 2026-12-07 · « Un verrou qui masque les interruptions »

Jalon 1.2, verrou du noyau prêt pour les interruptions du jalon 1.3.

- **`SpinLock` masque les interruptions** : prendre un verrou enregistre
  `RFLAGS.IF` puis exécute `cli` ; le rendre libère le verrou puis remet
  le drapeau tel qu'il était (`sti` seulement s'il était levé). Un chemin
  entré interruptions masquées les garde masquées. Règle écrite dans la
  conception : un gestionnaire d'interruption peut allouer sans
  interblocage, mais ne doit jamais bloquer.
- **Contrôle de démarrage** silencieux `sync::check_interrupt_masking`,
  juste après la bannière : interruptions masquées après les verrous déjà
  pris (console), pendant la tenue d'un verrou et après sa libération ;
  panique `sync: …` sinon. Il échoue si la libération lève toujours le
  drapeau (implémentation volontairement cassée, éprouvée sous QEMU).
- Documentation : conception (6.3, verrous), guide du développeur (étape
  du démarrage, modules qui contiennent de l'`unsafe` mis à jour :
  `sync.rs`, `physmap.rs`, `frames.rs`, `vmm.rs`, `heap.rs`,
  `selftest.rs`, `main.rs` ; `console.rs` n'en contient pas), référence
  (paniques `sync: …`). Formulation corrigée : l'allocateur de trames a
  son propre verrou, du même type que celui de la console, et non un
  verrou partagé avec elle.

## 0.2.2 — 2026-12-07 · « Des tests de la mémoire qui ne laissent rien passer »

Jalon 1.2, tests de l'allocateur de trames et du tas renforcés.

- **Suites aléatoires de `silex-frame-alloc`** : allocateurs de 512 à
  5 111 trames (et non plus 1 023 au plus), tous les ordres de 0 à 10 (et
  non plus 0 à 5), blocs de l'ordre maximal réellement alloués (vérifié
  hors Miri) ; à chaque pas, contrôle d'intégrité des listes libres
  (`check_lists`, réservé aux tests) : tête sans prédécesseur, liens
  `prev`/`next` symétriques, état libre de l'ordre de la liste, alignement,
  aucune boucle, somme des blocs égale au compteur de trames libres.
- **Blocs libres par ordre** : `FrameAllocator::free_blocks` devient
  public ; le noyau l'expose (`frames::free_blocks`) au scénario `oom`, qui
  exige désormais, tout rendu, exactement les blocs libres de chaque ordre
  d'avant l'épuisement (et non plus un seul bloc de 4 Mio : une fusion
  manquée en partie passait). Panique `oom: freed frames did not merge
  back: …` avec les deux suites.
- **Autotest du tas** : le tampon du `Vec` passe par `black_box` à chaque
  ajout (ses allocations et la somme ne peuvent plus être supprimées ou
  calculées d'avance par le compilateur), et les 2 pages de son tampon
  final doivent être retirées à sa destruction.
- Chaque test renforcé échoue sur une implémentation volontairement
  cassée, que l'ancien test laissait passer : compteur faux pour les
  ordres au-delà de 5 (suites aléatoires), fusion abandonnée dans la
  moitié haute de la mémoire (scénario `oom`), bloc de 8 Kio jamais rendu
  (autotest du tas).
- Documentation : conception (6.3), guide du développeur, référence.

## 0.2.1 — 2026-12-07 · « Amorçage des trames : mémoire basse en réserve, repli sans panique »

Jalon 1.2, corrections de l'amorçage de l'allocateur de trames.

- **Mémoire basse en réserve** : la mémoire libre sous 1 Mio
  (`LOW_MEMORY_END`) n'est plus donnée à l'allocateur général et ne reçoit
  plus ses métadonnées ; elle est gardée pour le code d'entrée en mode
  réel des autres cœurs (jalon 1.8). La ligne `frames:` compte ce que gère
  l'allocateur général : `frames: 63553 free of 63553` sous QEMU avec
  256 Mio (63 713 auparavant ; 160 trames basses en réserve).
- **Régions non alignées** : une région `Usable` non alignée est arrondie
  vers l'intérieur aux pages entières par `plan_bootstrap` (début vers le
  haut, fin vers le bas), ignorée si elle n'en contient aucune ; elle ne
  fait plus paniquer le noyau.
- **Métadonnées trop grandes** : si elles ne tiennent dans aucune région
  (mémoire très haute et clairsemée), les plus hautes régions sont
  laissées de côté une à une jusqu'à ce qu'elles tiennent
  (`Bootstrap::unmanaged`), et le noyau l'annonce par
  `frames: <k> usable frames (<n> MiB) left unmanaged, no room for their
  metadata` au lieu de paniquer.
- **Second amorçage** : `frames::init` refuse un second appel avant toute
  écriture dans les métadonnées de l'allocateur en service (drapeau
  atomique), et non plus après les avoir réécrites.
- Tests de l'hôte : arrondi d'une région non alignée, mémoire basse jamais
  donnée ni porteuse des métadonnées, régions hautes laissées de côté (une
  puis deux), plan complet qui fait tourner un allocateur
  (`silex-frame-alloc` : 29 tests).
- Mesures (QEMU 256 Mio) : `oom: 63534 frames allocated, then refused`,
  `heap-guard: refused after 15 MiB, 59694 frames still free`.
- Documentation : conception (6.1, 6.3), README, guides de l'utilisateur
  et du développeur, référence (nouvelle ligne, nouveau message de
  panique).

## 0.2.0 — 2026-12-07 · « Le noyau gère sa mémoire »

Fin du jalon 1.2 de l'étape 1 : la mémoire du noyau. Résumé des versions
0.1.1 à 0.1.6, plus la mise à jour de l'état du projet.

- **Ce que le noyau sait faire désormais** :
  - distribuer la mémoire physique libre que le chargeur lui laisse :
    allocateur de trames en buddy binaire (ordres 0 à 10, 4 Kio à 4 Mio),
    logique dans la crate `silex-frame-alloc` sans `unsafe`, métadonnées
    placées au début de la première région libre assez grande, trames
    mises à zéro à l'allocation, double libération refusée ;
  - projeter et retirer des pages de 4 Kio dans ses propres tables
    (`kernel/src/vmm.rs`), tables manquantes prises dans l'allocateur,
    jamais une page à la fois inscriptible et exécutable, TLB invalidée à
    chaque retrait (contrôle de démarrage qui échoue sans `invlpg`) ;
  - allouer pour ses propres structures : tas de 16 Mio à
    `0xFFFF_FFFF_D000_0000`, agrandi à la demande (crate `silex-heap` sans
    `unsafe`, classes de 16 octets à 2 Kio puis pages entières), derrière
    l'allocateur global — `Box` et `Vec` dans le noyau ;
  - refuser proprement quand la mémoire manque, et tout récupérer
    (scénarios `oom` et `heap-guard`).
- **Sortie série** : deux lignes de plus avant `boot: ok`,
  `frames: <n> free of <m>` et `heap: ok` (neuf lignes dans un démarrage
  ordinaire).
- **Preuves** : tests de l'hôte et Miri pour `silex-frame-alloc` (25 tests,
  dont des suites aléatoires), `silex-heap` (13 tests) et les ajouts de
  `silex-paging` (`unmap`, `range_is_writable`) ; 28 scénarios QEMU,
  avec et sans KVM, dont `oom` et `heap-guard`.
- **Mesures** (QEMU, 256 Mio, hôte de développement) :
  - noyau (`kernel/src`) : 1 394 lignes de Rust, dont 852 hors commentaires
    et lignes vides (715 et 427 à la 0.1.0) ; logique pure ajoutée dans
    `lib/` : 415 lignes hors commentaires et lignes vides
    (`silex-frame-alloc` 250, `silex-heap` 165), hors tests ;
  - trames libres au démarrage : `frames: 63713 free of 63713`
    (249 Mio) ;
  - scénario `boot` (`cargo xtask test boot`, artefacts déjà construits) :
    1,34 s avec KVM, 1,02 s sans ;
  - `oom` : 63 694 trames allouées avant le refus ; `heap-guard` : refus
    après 15 Mio, 59 855 trames encore libres.
- **Documentation** : README (état, ce qui fonctionne, jalons), présentation
  du manuel, guides de l'utilisateur et du développeur (jalon 1.2, tableau
  des jalons), conception 6.4. Correctif : le README annonçait le scénario
  lent comme le 27e ; c'est le 29e.

## 0.1.6 — 2026-12-07 · « À court de mémoire, sans panique »

Jalon 1.2, tâche 4 (troisième partie) : l'épuisement de la mémoire éprouvé.

- Nouveau module `kernel/src/selftest.rs` et deux fonctionnalités du noyau,
  `selftest-oom` et `selftest-heap-guard`, absentes d'un démarrage
  ordinaire.
- Scénario `oom` : toutes les trames libres allouées une à une jusqu'au
  refus (`oom: <n> frames allocated, then refused`, 63 694 sous 256 Mio),
  le tas renvoie alors nul pour un bloc de pages, sans panique ; tout
  rendu, le compte revient et un bloc de 4 Mio s'alloue de nouveau
  (`oom: all frames returned`).
- Scénario `heap-guard` : blocs de 1 Mio jusqu'au refus du tas à sa borne
  de 16 Mio (`heap-guard: refused after 15 MiB, 59855 frames still free`),
  rien de projeté après la région, bloc plus grand que la région refusé ;
  tout rendu (`heap-guard: all pages returned`).
- Constaté en écrivant ces scénarios : le compilateur supprimait les
  allocations dont le résultat ne sert qu'à une comparaison avec nul et les
  tenait pour réussies. Les pointeurs des autotests (et de l'autotest du
  tas au démarrage) passent désormais par `core::hint::black_box`.
- Banc de test : 28 scénarios ; tests de l'hôte pour les deux nouveaux
  (épuisement trop tôt, retour manquant, panique d'allocation refusés).
- Documentation : guide du développeur (étapes du noyau, tableau des
  scénarios), guide de l'administrateur (liste des scénarios), référence
  (lignes et paniques `oom:` et `heap-guard:`), README, conception 6.3.

## 0.1.5 — 2026-12-07 · « Le noyau a un tas »

Jalon 1.2, tâche 4 (deuxième partie) : le tas du noyau en service.

- Région du tas `KERNEL_HEAP_BASE` = `0xFFFF_FFFF_D000_0000`,
  `KERNEL_HEAP_MAX` = 16 Mio (`kernel/src/layout.rs`, vérifiées à la
  compilation : au-dessus de la pile, alignées sur 2 Mio).
- `kernel/src/heap.rs` : enveloppe `GlobalAlloc` (`#[global_allocator]`)
  autour de `silex_heap::Heap` ; pages projetées par `vmm` sur des trames
  mises à zéro, liens lus et écrits dans les blocs libres. Une demande
  impossible renvoie nul ; le gestionnaire d'échec d'allocation est celui
  par défaut de `alloc`, qui panique avec un message. La crate `alloc`
  (`Box`, `Vec`…) est disponible dans le noyau.
- `heap::init` crée au démarrage les tables de niveau 1 de toute la
  région : ensuite, les trames que tient le tas sont exactement ses pages
  projetées.
- Autotest à chaque démarrage (`heap::self_test`) puis nouvelle ligne
  `heap: ok`, après `frames:` et avant `boot: ok`. Éprouvé par mutation :
  un tas qui oublie de rendre la trame d'une page retirée fait paniquer le
  scénario `boot` (`heap: 17 frames used for 9 pages kept by the heap`).
- Banc de test : `boot`, `truncate` et `unmapped` attendent `heap: ok`.
- Documentation : README (sortie réelle), guides de l'utilisateur et du
  développeur (section « Tas du noyau », figure 4 : espace d'adressage du
  noyau avec le tas, constantes, séquence de démarrage, graphe des
  dépendances), référence (ligne et paniques du tas), conception 6.1 et
  6.3.

## 0.1.4 — 2026-12-07 · « Des classes pour le tas »

Jalon 1.2, tâche 4 (première partie) : la logique du tas du noyau.

- Nouvelle crate `silex-heap` (`lib/heap`), `no_std`, sans `unsafe` :
  `size_class` range une demande dans une classe — puissance de deux de
  16 octets à 2 Kio, taille et alignement compris — ou en pages entières
  au-delà (alignement jusqu'à 4 Kio ; plus grand, ou pas une puissance de
  deux, refusé).
- `Heap` gère une région virtuelle d'au plus 4 096 pages : blocs libres
  de chaque classe chaînés par un lien écrit dans le bloc, page neuve
  découpée quand une classe est vide ; pages entières contiguës au premier
  trou assez grand d'une table d'un bit par page, retirées et rendues à la
  libération ; compteur `mapped_pages`.
- Toute la mémoire passe par le trait `HeapMemory` (projeter, retirer une
  page, lire et écrire un lien) : le noyau l'implémentera avec ses tables,
  les tests avec un double qui vérifie que chaque lien tombe dans une page
  projetée.
- Refus propres : région pleine (même avec des trames libres), plus de
  trame (les pages déjà projetées par la tentative sont retirées), demande
  impossible.
- 13 tests sur l'hôte et sous Miri : classes, réutilisation, alignements de
  1 octet à 4 Kio, blocs de plusieurs pages, épuisement de la région et
  des trames, suites aléatoires sans chevauchement.
- Documentation : README, guide du développeur (carte du dépôt, graphe des
  dépendances), `docs/dependencies.md`, conception 6.3 (tas du noyau).

## 0.1.3 — 2026-12-07 · « Projeter, retirer, oublier »

Jalon 1.2, tâche 3 : le noyau projette et retire ses propres pages.

- `silex-paging` : `unmap` retire la page de 4 Kio qui couvre une adresse
  (entrée de niveau 1 à zéro, trame renvoyée, tables intermédiaires
  laissées en place) ; refus typés `UnmapError` (`NotMapped`, `LargePage`
  pour une adresse dans une page de 2 Mio), sans rien changer. Testé sur
  l'hôte et sous Miri, dont la reprojection au même endroit sans nouvelle
  table. `Mapper` documenté pour une racine déjà en service.
- Noyau : `vmm::map` et `vmm::unmap` (`kernel/src/vmm.rs`) sur les tables
  actives, tables manquantes prises dans l'allocateur de trames, W^X
  imposé par `Mapper::map`, `invlpg` après chaque retrait, verrou des
  tables. Droits `KERNEL_DATA` : lecture et écriture, NX, globale.
- Noyau : `frames::alloc_zeroed` (bloc mis à zéro avant d'être rendu,
  jamais à la libération), `frames::free` (panique sur un refus : double
  libération), `frames::counts`.
- Contrôle de démarrage silencieux `vmm::check_remap` : projeter une trame
  à `KERNEL_HEAP_BASE` (nouvelle constante, `kernel/src/layout.rs`), y
  écrire, retirer, reprojeter sur une trame neuve et relire. Sans `invlpg`,
  le scénario `boot` échoue avec `panic: vmm: stale TLB entry after unmap`,
  avec KVM comme sans.
- Documentation : guide du développeur (projections du noyau, étape du
  démarrage), référence (paniques `vmm:` et `frames: free`), conception
  6.3 (amorçage, mise à zéro, projections, ordre des verrous).

## 0.1.2 — 2026-12-07 · « La mémoire prise en main »

Jalon 1.2, tâche 2 : le noyau amorce son allocateur de trames.

- Le noyau calcule, d'après la carte, la taille des métadonnées de
  l'allocateur (12 octets par trame jusqu'à la plus haute trame libre), les
  place au début de la première région `Usable` alignée assez grande,
  vérifie qu'elles sont projetées inscriptibles, les initialise, puis donne
  à l'allocateur chaque région `Usable` moins ces métadonnées
  (`kernel/src/frames.rs`). Tout refus est une panique qui nomme la cause.
- Nouvelle ligne série `frames: <n> free of <m>`, après les lignes
  `paging:` et avant `boot: ok` ; sous QEMU avec 256 Mio :
  `frames: 63718 free of 63718`.
- Le verrou tournant du noyau quitte la console pour `kernel/src/sync.rs`,
  partagé avec l'allocateur ; l'ordre de prise des verrous y est fixé.
- `silex-paging` : `range_is_writable`, toutes les pages d'une plage
  projetées et inscriptibles (testé sur l'hôte et sous Miri).
- Banc de test : attente `Expect::Frames` (`frames: <n> free of <m>` avec
  `min <= n <= m`) ; le scénario `boot` exige au moins 32 440 trames libres
  (128 Mio moins 1 %), `truncate` et `unmapped` au moins 64.
- Documentation : nouvelle ligne dans le README, les guides de
  l'utilisateur et du développeur (séquence de démarrage, scénarios,
  nouvelle section « Mémoire du noyau ») et la référence (ligne et
  paniques) ; conception 6.1.

## 0.1.1 — 2026-12-07 · « Le compte des trames »

Jalon 1.2, tâche 1 : l'allocateur de trames physiques, en logique pure.

- Nouvelle crate `silex-frame-alloc` (`lib/frame-alloc`), `no_std`, sans
  `unsafe` : allocateur par compagnons (buddy binaire), ordres 0 à 10
  (4 Kio à 4 Mio), blocs alignés sur leur taille, découpage et fusion des
  compagnons en temps logarithmique.
- Aucune mémoire propre : les métadonnées (`FrameMeta`, 12 octets par
  trame : un octet d'état et deux liens qui chaînent les listes libres par
  indice de trame) vivent dans un tampon fourni par l'appelant ; une trame
  libre n'est jamais lue ni écrite.
- Refus typés (`FrameError`), sans rien changer : région non alignée, hors
  des métadonnées ou déjà donnée, ordre trop grand, épuisement, libération
  d'un bloc qui n'est pas alloué à cet ordre (double libération comprise).
- Plan d'amorçage `plan_bootstrap` : métadonnées pour chaque trame jusqu'à
  la plus haute trame libre, placées au début de la première région libre
  alignée assez grande ; `Bootstrap::handed_over` donne la part de chaque
  région à confier à l'allocateur.
- 25 tests sur l'hôte et sous Miri, dont des suites aléatoires
  d'allocations et de libérations tirées d'un générateur déterministe
  (xorshift) qui vérifient alignement, absence de chevauchement, compteurs
  et fusion complète une fois tout rendu.
- Documentation : crate ajoutée au README, au guide du développeur (carte
  du dépôt, graphe des dépendances redessiné), à `docs/dependencies.md`, et
  décision consignée dans la conception (6.3) ; plan du jalon 1.2 versé au
  dépôt.

## 0.1.0 — 2026-12-07 · « Premier souffle »

Première version publiée : le jalon 1.1 est terminé. Elle rassemble les
versions 0.0.4 à 0.0.108, détaillées ci-dessous.

- **Silex démarre.** Sous QEMU et OVMF, le chargeur UEFI charge le noyau,
  lui passe la carte mémoire et le noyau écrit sa bannière, la mémoire
  utilisable et ses contrôles de pagination sur le port série, puis arrête
  la machine proprement.
- **Chargeur UEFI écrit pour Silex** : lecture de l'exécutable ELF64,
  segments projetés page par page sans jamais être à la fois inscriptibles
  et exécutables, pile avec page de garde, mémoire physique projetée pour
  la seule mémoire vive et sous une borne, refus explicite de tout ce qui
  sort du contrat (pagination à 5 niveaux, processeur sans NX, noyau
  corrompu, segment mal placé), mémoire rendue au micrologiciel sur chaque
  erreur.
- **Menu de démarrage** : Silex par défaut après 3 s, et les autres
  systèmes inscrits dans le micrologiciel (Windows, Linux…) lancés depuis
  le même menu — chemins complets, chemins abrégés par partition, entrées
  réduites à un fichier, disques connectés à la demande. Limite connue :
  un système dont le chiffrement est scellé par le TPM (BitLocker) peut
  demander sa clé de récupération s'il est lancé ainsi.
- **Noyau minimal** : ses propres tables de segments et d'interruptions,
  moitié basse de l'espace d'adressage retirée, et à chaque démarrage la
  vérification, dans les tables réellement chargées, des droits de chacune
  de ses pages.
- **Six crates de logique sans `unsafe`**, testées sur l'hôte et sous
  Miri : `silex-arch`, `silex-elf`, `silex-boot-info`, `silex-paging`,
  `silex-uart16550`, `silex-bootmenu`.
- **`cargo xtask`** : `check`, `build`, `run`, `test`, `dist`, `docs`,
  `bump` ; 26 scénarios QEMU rapides et un scénario lent, avec et sans
  KVM ; archive de distribution reproductible.
- **Manuel** en HTML (utilisateur, administrateur, développeur, référence)
  dans `docs/manual/`, joint à l'archive.
- **Mesures** : noyau de 427 lignes de code (715 avec commentaires), pour
  une cible de moins de 10 000 ; `kernel.elf` de 25 Kio et chargeur de
  74 Kio ; scénario `boot` complet, du lancement de QEMU à l'arrêt de la
  machine, en 1,4 s avec KVM sur la machine de développement.

## 0.0.108 — 2026-12-07 · « derniers points du jalon 1.1 »

- `cargo xtask dist` : la vérification de l'arbre de travail est extraite
  dans `refuse_dirty_tree(root)`, seule appelée par `dist`, et éprouvée
  dans un dépôt git temporaire : arbre propre accepté, fichier non suivi
  mais ignoré accepté, fichier suivi modifié refusé et nommé.
- Entrée réduite au fichier : chaque volume n'est classé (amovible, fixe,
  sans périphérique bloc) qu'une fois par recherche, au lieu d'une
  ouverture de BlockIO par passe ; au-delà de 64 volumes, la classe est
  relue à chaque passe.
- Ordre des volumes d'une entrée réduite au fichier : le commentaire du
  chargeur, le README (limites connues) et les guides de l'administrateur
  et du développeur précisent qu'il ne vaut que parmi les volumes déjà
  connectés, la connexion de tous les contrôleurs n'ayant lieu qu'après
  un premier échec, alors qu'EDK2 connecte tout avant d'ordonner.
- `silex-testos` : la documentation de `OPTIONS_DISCONNECT` retrouve sa
  place, et chacune des couleurs laissées au retour est documentée.

## 0.0.107 — 2026-12-07 · « procédure de publication épurée »

- Guide de l'administrateur, procédure de publication : l'étape « attendre
  la CI verte » dit seulement ce qu'il faut vérifier — l'exécution dont le
  SHA est celui du commit poussé — sans note de travail sur la ligne de
  commande employée.

## 0.0.106 — 2026-12-07 · « un plan tout en français »

- Plan du jalon 1.1 : les intitulés du gabarit sont en français, de façon
  uniforme — « Objectif », « Architecture », « Technologies »,
  « Conception », « Contraintes générales », « Points de relecture »,
  « Tâche N », « Étape N », « Fichiers », « Interfaces », et dans leurs
  listes « Créer », « Modifier », « Fournit », « Utilise ». Aucun fichier
  suivi ne renvoyait aux anciennes ancres.
- Étape 4 de la tâche 11 : l'entrée 0.1.0 résume les versions 0.0.4 à
  0.0.x qui la précèdent, comme le dit l'amendement des contraintes
  générales, et non plus « 0.0.4 à 0.0.13 ».

## 0.0.105 — 2026-12-07 · « même commit, même archive »

- `cargo xtask dist` refuse, avant toute construction, un arbre de
  travail qui diffère de `HEAD` (fichier suivi modifié ou nouveau fichier
  non ignoré) : `archive refusée : arbre de travail modifié (<n>
  fichiers : …)`, cinq fichiers nommés au plus. Une archive est ainsi
  toujours celle d'un commit. Décision pure `dirty_tree_refusal`, tests
  hôte.
- README, guides de l'utilisateur et de l'administrateur, référence à
  jour.

## 0.0.104 — 2026-12-07 · « mêmes commandes partout »

- Emplacements d'OVMF connus : le guide de l'administrateur et le README
  citent aussi Fedora (chemins toujours marqués non vérifiés), comme le
  code et le tableau des emplacements.
- Miri : le README, le guide de l'administrateur et
  `docs/dependencies.md` installent le nightly figé avec les mêmes
  composants que l'intégration continue, `miri,rust-src` ; la note qui
  présentait `rust-src` comme facultatif disparaît, et la cause d'échec
  de l'étape `miri` le cite.

## 0.0.103 — 2026-12-07 · « partitions imbriquées et chemins complets »

- Forme courte : chaque nœud « Hard Drive » du chemin d'un volume est
  comparé, ceux d'une partition imbriquée compris, comme le fait EDK2
  (`BmMatchPartitionDevicePathNode`) ; seul le premier l'était. Le
  fichier est placé sur le volume jusqu'à sa partition la plus
  intérieure (`matches_partition`, `expand_short_form`, tests hôte).
- Chemin complet : si `LoadImage` échoue, tous les contrôleurs sont
  connectés une fois et le chargement refait une fois
  (`load_connecting_once`) — un contrôleur pas encore connecté en
  démarrage « rapide » n'empêche plus le lancement. Nouveau scénario QEMU
  `reconnect-full-path` (volume déconnecté par `silex-testos`), qui
  échoue avec le chargeur précédent.
- README (26 scénarios), conception, guides de l'administrateur et du
  développeur à jour.

## 0.0.102 — 2026-12-07 · « signalé avec le menu »

- `boot: entry Boot#### skipped (too large)` n'est plus écrit pendant la
  lecture des entrées, même quand aucun menu ne suit : `keep_entries`
  retient les entrées trop grandes dans `KeptEntries` (huit nommées au
  plus, `MAX_SKIPPED_NAMED`, les suivantes comptées) et le chargeur les
  signale juste avant le menu, seulement s'il y en a un
  (`KeptEntries::skipped_reports`, `more_skipped`) ; tests hôte.
- Nouvelle ligne `boot: <n> more entries skipped (too large)`
  (`MoreSkipped`) au-delà des huit nommées. `EntryStore::skipped`
  disparaît.
- README, conception, guides et référence à jour ; le scénario
  `many-entries` voit toujours la ligne juste avant le menu.

## 0.0.101 — 2026-12-07 · « le fichier seul, comme EDK2 »

- Entrées réduites au fichier : les volumes sont essayés dans l'ordre
  d'EDK2 (`BmExpandFileDevicePath`) — supports amovibles, puis disques
  fixes, puis volumes sans périphérique bloc, l'ordre du micrologiciel
  dans chaque classe — et non plus dans le seul ordre des poignées.
  Décision pure `in_expansion_order` (`MediaKind`) dans `silex-bootmenu`,
  tests hôte ; le chargeur lit `RemovableMedia` du périphérique bloc de
  chaque volume.
- Si aucun volume ne convient, tous les contrôleurs sont connectés une
  fois et la recherche refaite une fois, comme pour les partitions des
  entrées en forme courte : décision pure `load_connecting_once`, tests
  hôte. Nouveau scénario QEMU `reconnect-file-only` (volume déconnecté
  par `silex-testos`) ; il échoue avec le chargeur précédent.
- Le commentaire du chargeur qui disait suivre EDK2 sans le faire est
  corrigé ; README (25 scénarios), conception, guides de
  l'administrateur et du développeur à jour.

## 0.0.100 — 2026-12-07 · « gris clair sur noir »

- Après une image qui a rendu la main, le chargeur réinitialise la
  console puis la remet explicitement en gris clair sur noir : la
  réinitialisation d'EDK2 ne remet que le fond à noir et garde la couleur
  du texte choisie par l'image (un texte noir aurait rendu le menu
  invisible).
- `silex-testos` (`register-return`) laisse la console en jaune sur bleu
  avant de rendre la main ; le scénario `returns` attend, sur la ligne du
  retour, l'effacement de l'écran et la séquence du gris clair sur noir
  qu'écrit le terminal série d'OVMF (`ESC[0m ESC[37m ESC[40m`). Sans la
  remise explicite, seule la séquence jaune sur noir apparaît et le
  scénario échoue.
- Guide de l'utilisateur : la console revient aussi au premier mode
  texte (80 × 25 sous EDK2). Conception et guide du développeur à jour.

## 0.0.99 — 2026-12-07 · « la touche attend le menu »

- Scénario `self-entries` : `1` était envoyé dès la ligne
  `boot: error: cannot start Silex on another volume`, juste avant que le
  chargeur ne jette les touches en attente pour réafficher le menu ; la
  touche pouvait être perdue et le scénario finir en délai dépassé (vu
  une fois dans `cargo xtask check`). Elle part désormais sur le menu
  réaffiché, `> 3. Silex on another volume`.
- Tous les scénarios audités : `reconnect` attend déjà le menu
  réaffiché, `chainload-fail` et `returns` attendent la fin du compte à
  rebours, `watchdog` 330 s ; `early-keys` frappe exprès avant le menu.
  Nouveau test hôte `no_input_races_the_key_flush_after_a_launch` : aucune
  touche déclenchée par une ligne de lancement sans attente.
- Guide du développeur : le scénario et la règle d'écriture des envois.

## 0.0.98 — 2026-12-07 · « la garde, quelle que soit la page »

- `check_stack_guard` ne s'appuie plus sur `translate`, qui ignore les
  pages de 1 Gio : il refuse toute entrée présente qui couvre la page de
  garde en descendant vers elle, page de 4 Kio, de 2 Mio ou de 1 Gio, et
  même une entrée de la racine marquée `HUGE` (`Mapper::is_covered`).
  Tests hôte avec une page de 1 Gio et une entrée `HUGE` de la racine
  écrites à la main.
- Commentaire du chargeur, conception, guide du développeur et référence
  disent la règle exacte.

## 0.0.97 — 2026-12-07 · « le contrat dit ce que fait le code »

- `BOOT_INFO_TRUNCATED` : la documentation dit aussi la seconde cause du
  drapeau, une moitié de région `Usable` perdue faute de place pendant le
  rognage (`clip_usable`). Format binaire inchangé (`BOOT_INFO_VERSION`
  reste 4).
- `BootInfo::regions_ptr` : régions triées par début, aucune région
  `Usable` n'en chevauche une autre (invariant que le noyau vérifie).
- Même texte dans le contrat de la conception, dans le guide du
  développeur et pour `memory: map truncated` dans la référence.

## 0.0.96 — 2026-12-07 · « rien hors de portée du noyau »

- Toutes les pages du chargeur (tables de pages, segments, pile, zone du
  `BootInfo`) sont allouées sous `LOADER_ALLOCATION_MAX` =
  `PHYSMAP_LIMIT − 1` (allocation UEFI `MaxAddress`, au lieu de
  `AnyPages`) : un micrologiciel qui sert les allocations du haut de la
  mémoire ne peut plus les placer là où la projection physique ne va pas
  (le noyau aurait fini en triple faute muette).
- Contrôle de défense avant la sortie des services de démarrage : la
  racine du noyau, chacune de ses tables de la moitié haute, chaque
  segment et la pile doivent être couverts par la projection physique.
  Décision pure `silex_paging::check_reachable_by_kernel` (tests hôte) ;
  refus `boot: error: cannot map kernel: kernel memory outside the
  physical mapping` (`MapFailure::OutsidePhysicalMapping`), pages rendues.
- Nouveau scénario QEMU `outside-physmap` : fonctionnalité
  `selftest-outside-physmap` du chargeur, qui donne la racine pour non
  couverte au contrôle ; refus, `boot: freed`, puis main rendue au
  micrologiciel. Sans le contrôle, le noyau démarre.
- Commentaires du chargeur corrigés (`physical_memory`, `check_mapped`,
  passage de relais). Documentation : README (24 scénarios, limite des
  128 Tio), conception, guides de l'administrateur et du développeur,
  référence.

## 0.0.95 — 2026-12-07 · « toutes les formes d'entrée »

- Entrées réduites au fichier (premier nœud « File Path », sans support
  ni partition) : lancées depuis le premier volume, dans l'ordre que donne
  le micrologiciel, où `LoadImage` n'échoue pas ; elles échouaient
  jusqu'ici (`boot: error: cannot start …`). Décisions pures
  `expand_file_only` et `load_from_first` dans `silex-bootmenu` (tests
  hôte) ; une image refusée par la politique de sécurité arrête aussi la
  recherche, pour être déchargée.
- Disques clonés : « la première partition qui correspond gagne » est
  décidé par `expand_with_first` sur la suite des volumes (tests hôte),
  et non plus par une boucle du chargeur.
- Entrée sans données optionnelles : `launch` reçoit les données et ne
  demande pas d'options de chargement quand elles sont vides (test hôte) ;
  le chargeur ne décide plus rien.
- Nouveaux scénarios QEMU : `arrows` (flèche bas puis Entrée),
  `full-path` (chemin complet), `file-only` (fichier seul) et
  `no-options` (sans données optionnelles). `self-entries` lance aussi
  l'entrée « Silex on another volume », dont l'échec est signalé.
  `silex-testos` écrit au démarrage le format de sa partition :
  `chainload` vérifie qu'il s'agit d'une partition MBR (disque vvfat de
  QEMU).
- `silex-testos` : fonctionnalités `register-full-path`,
  `register-file-only`, `register-no-options` ; lignes
  `testos: started (no options)` et `testos: on an MBR partition`.
- Documentation : README (formes d'entrées, 23 scénarios), conception,
  guides de l'administrateur et du développeur, référence.

## 0.0.94 — 2026-12-07 · « le menu dit ce qu'il ne montre pas »

- Entrées de 4 Kio : une variable `Boot####` est lue jusqu'à 4 Kio
  (`MAX_ENTRY_BYTES`, au lieu de 1 Kio). Au-delà, elle n'est plus
  ignorée en silence : la ligne `boot: entry Boot#### skipped (too
  large)` la signale (`SkippedEntry`).
- Plus de huit autres systèmes : les suivants sont lus et comptés, et le
  menu affiche sous la liste `boot: <n> more entries not shown`
  (`MoreEntries`, `render_menu`).
- La limite du nombre d'entrées, le comptage et le signalement sont
  décidés par `keep_entries` dans `silex-bootmenu`, sur un trait
  `EntryStore` (tests hôte) ; le chargeur ne fait que lire les variables.
- Pile : les variables des entrées (neuf emplacements de 4 Kio) et le
  chemin développé d'un lancement (`EXPANDED_PATH_MAX`, 5 Kio, au lieu
  de 2 Kio) sont dans une zone allouée au micrologiciel, plus sur la
  pile, qu'utilise aussi l'autre système lancé. Mesuré sous QEMU : environ
  10 Kio de pile au plus profond d'un lancement.
- Nouveau scénario `many-entries` (`silex-testos` avec
  `register-many-entries` : neuf entrées de plus, dont une sans
  description, puis une de 4,5 Kio) : la ligne de l'entrée trop grande,
  `3. Boot0103`, `9. Silex test OS extra`, `boot: 2 more entries not
  shown`, puis Silex au bout du compte à rebours.
- Scénario `reconnect` : le second `2` est envoyé dès le menu
  réaffiché (`> 2. Silex test OS`) et non plus dès la ligne
  `boot: Silex test OS returned`. Depuis la 0.0.93, une touche arrivée
  avant le réaffichage est jetée avec les touches en attente : le
  scénario échouait alors par intermittence (délai dépassé).
- Documentation des touches et des limites du menu (huit entrées, 4 Kio,
  64 caractères ASCII et `?`, entrées sans fichier comme USB et PXE non
  proposées) : README, conception, guides de l'utilisateur, de
  l'administrateur et du développeur, référence (messages et valeurs).

## 0.0.93 — 2026-12-07 · « touches d'avant le menu jetées, console remise en état »

- Menu : les touches en attente sont jetées (réinitialisation de
  l'entrée, ou lecture d'au plus 64 touches si elle échoue) avant le
  premier affichage du menu, au démarrage puis à chaque retour au menu
  après un lancement. Une touche frappée pendant le démarrage du
  micrologiciel, ou dans un autre système, ne lance plus rien et
  n'arrête plus le compte à rebours. Règle dans `silex-bootmenu`
  (`discards_pending_keys`, tests hôte).
- Menu : après une image qui a rendu la main, la console est
  réinitialisée (état par défaut, écran effacé) avant la ligne
  `boot: <entrée> returned` et le menu. Décision `Launch::resets_console`
  (tests hôte) ; un lancement manqué ne touche pas à l'écran.
- Nouveau scénario `early-keys` : `2` puis `Entrée` envoyés dès la ligne
  `BdsDxe: starting`, chargeur compilé avec `selftest-early-keys` (2 s
  d'attente avant le menu, sans quoi les touches du banc arrivent après
  le premier affichage) ; le compte à rebours doit aller au bout et
  démarrer Silex, testos ne doit pas démarrer. Sans le vidage, `2` lance
  testos.
- Scénario `returns` : la ligne `boot: Silex test OS returned` doit
  suivre l'effacement d'écran `ESC[2J` écrit par la réinitialisation de
  la console. Nouvelle attente `Expect::AllOf` (plusieurs textes sur une
  ligne).
- README (18 scénarios, plus un lent), plan, conception, guides de
  l'utilisateur, de l'administrateur et du développeur mis à jour.

## 0.0.92 — 2026-12-07 · « un chemin réparti sur plusieurs nœuds »

- Reconnaissance du chargeur : UEFI permet de répartir le chemin d'un
  fichier sur plusieurs nœuds « Media / File Path » consécutifs (chacun
  avec ou sans `\` en tête ou en fin). `file_path_of` les assemble dans
  un tampon borné (`FILE_PATH_MAX`, 512 octets), un seul `\` entre deux
  morceaux ; si plusieurs suites sont séparées par d'autres nœuds, la
  dernière compte. Une entrée de Silex écrite en plusieurs nœuds est
  donc cachée ; un chemin trop long pour le tampon n'est jamais pris pour
  celui du chargeur (l'entrée est proposée).
- Le chemin du chargeur lui-même est assemblé de la même façon ; le repli
  sur `\EFI\BOOT\BOOTX64.EFI` (chemin inconnu, sans nœud « fichier » ou
  trop long) est décidé par `own_file_path` dans `silex-bootmenu`, testé
  sur l'hôte, au lieu de l'être dans le chargeur.
- Guide de l'administrateur (entrées retenues) et référence (valeurs
  fixes) mis à jour.

## 0.0.91 — 2026-12-07 · « jamais de ligne sans nom dans le menu »

- Menu : une entrée à la description vide n'est plus affichée comme une
  ligne blanche (`  2. `) ; elle porte le nom de sa variable, par exemple
  `Boot0003`. Décision dans `silex-bootmenu` (`entry_label`, tests hôte),
  le chargeur ne fait que l'appeler.
- Guide de l'utilisateur et référence (lignes du menu) mis à jour.

## 0.0.90 — 2026-12-07 · « les applications du micrologiciel ne sont pas des systèmes »

- Menu : une entrée `Boot####` n'est proposée que si elle est de
  catégorie `BOOT` (bits 8 à 12 de ses attributs nuls). Une entrée de
  catégorie `LOAD_OPTION_CATEGORY_APP` (`0x100` : shell UEFI, outil de
  diagnostic du constructeur) ou d'une catégorie réservée n'est plus
  listée comme un système d'exploitation.
- `LoadOption` porte `boot_category` ; `is_bootable_entry` l'exige
  (test hôte : chaque bit de la catégorie exclut l'entrée, les bits
  voisins non).
- Conception, guides de l'administrateur (entrées retenues, dépannage)
  et de l'utilisateur mis à jour.

## 0.0.89 — 2026-12-07 · « le module testos hors du chargeur »

- `silex-bootmenu` : le module `testos` (conventions de `silex-testos`
  et l'aide aux tests `other_partition`) passe derrière une
  fonctionnalité cargo `testos`, activée par `silex-testos` et `xtask`
  seulement. Le chargeur compile la crate sans ce module : une référence
  à `silex_bootmenu::testos` depuis `boot/` ne compile plus. Les tests de
  la crate elle-même le voient toujours (`cfg(test)`).
- `xtask` : test qui vérifie, dans les manifestes, que seuls
  `silex-testos` et `xtask` activent la fonctionnalité.
- Guide du développeur : rôle de la fonctionnalité dans la table des
  crates.

## 0.0.88 — 2026-12-07 · « des textes qui restent vrais après la publication »

- README, manuel : plus aucun texte qui se périme à la publication. La
  ligne d'état du README dit « jalon 1.1 terminé » et que la 0.1.0 le
  publie ; l'accueil du manuel aussi, au lieu de « en cours de
  finition ». Le guide de l'utilisateur ne dit plus que le dépôt n'est
  pas encore public : chaque version publiée y porte l'étiquette
  `v<version>`, et son archive est jointe à sa page de publication
  (lien vers `github.com/yrbane/silex/releases`). Le contenu de l'archive
  qu'il décrit suit celui de la 0.0.85 (dépendances, conception, plans ;
  reproductible). Le guide de l'administrateur ne dit plus que les
  versions 0.0.x « restent des commits locaux » : la 0.1.0 est la
  première version publiée, les 0.0.x sont des commits de l'historique
  sans étiquette, et chaque version suivante suit la procédure de
  publication.
- Plan du jalon 1.1, document public : un en-tête dit qu'il a été
  exécuté, que la 0.1.0 publie son résultat et que l'état final fait foi
  dans `CHANGELOG.md` et le manuel ; ses 55 cases sont cochées ; la
  correspondance tâche → version (0.0.4 à 0.0.13) est amendée comme
  caduque ; « sept étapes » de `check` est amendé (neuf aujourd'hui).
- Conception : `xtask` n'assemble pas d'image disque mais une partition
  en dossier, que QEMU présente comme disque FAT (`vvfat`).

## 0.0.87 — 2026-12-07 · « OVMF de Fedora, prérequis Debian complets »

- OVMF est aussi cherché à l'emplacement du paquet `edk2-ovmf` de Fedora
  (`/usr/share/edk2/ovmf/OVMF_CODE.fd` et `OVMF_VARS.fd`), après Arch
  Linux et Debian/Ubuntu ; chemins non vérifiés sur une machine Fedora,
  ce que le guide de l'administrateur et le README disent (test de
  l'hôte : ce couple seul présent est trouvé).
- La ligne d'installation Debian/Ubuntu est complète comme celle d'Arch :
  `apt-get install qemu-system-x86 ovmf build-essential git rustup`
  (Debian 13 et suivantes, Ubuntu 24.04 et suivantes ; ailleurs,
  `rustup` depuis rustup.rs), identique dans le README et le guide.
- Dépannage : le texte réel d'OVMF introuvable est cité en entier, avec
  sa dernière ligne (`définir SILEX_OVMF_CODE et SILEX_OVMF_VARS pour
  indiquer un autre emplacement`) ; il est le même sous `run`, `test` et
  `check`, affiché avant toute compilation (validation des variables
  `SILEX_*` de la 0.0.84), code de sortie 1 — observé pour les trois
  commandes, OVMF masqué.

## 0.0.86 — 2026-12-07 · « build et run à part, pas de démarrage par le réseau »

- `cargo xtask build` et `cargo xtask run` ont leur propre partition,
  `target/run/esp/`, et leur propre fichier de variables UEFI,
  `target/run/ovmf-vars.fd` : une fenêtre de `run` ouverte pendant
  `cargo xtask test` ne voit plus sa partition ni ses variables récrites
  par le scénario `boot`, qui garde `target/esp/boot/` et
  `target/ovmf-vars-boot.fd` (test de l'hôte : aucun chemin de `build` et
  `run` n'est celui d'un scénario, ni dans l'un d'eux).
- La machine virtuelle de l'outillage n'essaie plus de démarrer par le
  réseau (PXE) après chaque option refusée : la carte réseau est une
  `e1000e` sans ROM (`romfile=` vide), sur un réseau utilisateur isolé
  (`-netdev user,id=net0,restrict=on`) ; test de l'hôte sur les
  arguments. `-nic none`, d'abord essayé, a été écarté : avec QEMU 11.1
  et KVM, la machine gelait au démarrage du micrologiciel dans un
  lancement sur quatre environ (scénarios en échec par délai dépassé),
  débloquée par la seule connexion au moniteur ; aucun gel en vingt
  essais avec ce réseau. Suite des scénarios : 70 s avant, 59 s et 62 s
  après.
- Manuel : fichiers produits, commandes QEMU à la main (guide du
  développeur, guide de l'utilisateur), sortie de `build`, README.

## 0.0.85 — 2026-12-07 · « une archive reproductible et anonyme, complète »

- `cargo xtask dist` produit une archive reproductible et anonyme :
  `tar` (GNU) avec `--sort=name`, `--owner=0 --group=0 --numeric-owner`,
  `--mode=u=rwX,go=rX`, `--format=gnu`, toutes les entrées datées du
  commit `HEAD` (`git log -1 --format=%ct`, l'époque 0 hors de git) et
  compression par `gzip -n` (ni nom ni date). Tests sur l'hôte : liste
  des options, archive sans propriétaire et à la date donnée, mêmes octets
  après que les fichiers ont été récrits, date tirée de git ou fixe.
- En le prouvant, deux constructions du chargeur à partir des mêmes
  sources différaient (date de l'en-tête PE et identifiant de débogage),
  et le chargeur contenait des chemins de la machine qui construit (le
  dossier de cargo, dans les emplacements de panique de la crate `uefi`).
  Le chargeur est désormais construit avec `--remap-path-prefix` (dossier
  de cargo → `/cargo`, racine du dépôt → `/silex`), `/Brepro` et
  `/DEBUG:NONE` (`build::loader_rustflags`, drapeaux hérités gardés en
  tête, testée sur l'hôte) ; `dist` refuse un chargeur ou un noyau qui
  contiendrait encore l'un de ces chemins (`archive refusée : <binaire>
  contient le chemin local <chemin>`, `local_path_in` testée sur l'hôte).
  Deux `dist` successifs, le second après avoir touché toutes les
  sources, donnent la même somme SHA-256.
- L'archive contient tout ce que le README cite : `docs/dependencies.md`,
  `docs/design/` et `docs/plans/` s'ajoutent au manuel (test de l'hôte :
  chaque lien relatif du README est dans l'archive).
- `[workspace.package]` déclare `repository =
  "https://github.com/yrbane/silex"` et `rust-version = "1.96"`, hérités
  par chaque crate (test de l'hôte : la version minimale est celle de
  `rust-toolchain.toml`, chaque membre hérite des deux).
- README et manuel (commandes, fichiers produits, `RUSTFLAGS`, messages)
  mis à jour.

## 0.0.84 — 2026-12-07 · « variables SILEX_* validées d'un coup, avant de compiler »

- OVMF : `SILEX_OVMF_CODE` et `SILEX_OVMF_VARS` définies, elles seules
  comptent — un fichier absent est une erreur qui le nomme
  (`SILEX_OVMF_CODE désigne un fichier absent : <chemin>`), jamais
  remplacé en silence par un emplacement connu ; une seule des deux
  définie est une erreur (`SILEX_OVMF_CODE est définie mais pas
  SILEX_OVMF_VARS : définir les deux, ou aucune`, ou l'inverse). Fonction
  pure `locate_ovmf`, erreur typée `OvmfError`, tests de l'hôte (RED
  constaté sur l'ancienne fonction).
- Toutes les variables `SILEX_*` d'une commande qui lance QEMU sont lues
  et validées en une fois, avant toute compilation, toutes les erreurs
  affichées ensemble (`env::qemu_settings`, testée sur l'hôte : valeurs
  valides, erreurs groupées, valeur non Unicode, délai lu seulement par
  qui s'en sert) : `run` (`SILEX_NO_KVM`, OVMF), `test` (les quatre),
  `check` avant sa première étape quand son plan comprend `qemu-test`
  (`launches_qemu`). Une valeur refusée de `SILEX_NO_KVM` n'apparaît plus
  après la compilation, au lancement de QEMU.
- README et manuel (variables, commandes, messages) mis à jour.

## 0.0.83 — 2026-12-07 · « entrée par entrée, jamais de référence »

- `silex_paging::TableAccess` ne rend plus de référence à une table
  entière (`table(frame) -> &mut Table`) mais lit et écrit une entrée à la
  fois (`read`, `write`) : le processeur écrit les bits « accédé » et
  « modifié » des tables actives, et une référence Rust à une table qu'il
  modifie n'est pas correcte. `IdentityTables` (chargeur) et
  `PhysmapTables` (noyau) font des accès volatils par pointeur brut,
  indice vérifié ; leurs commentaires `SAFETY` disaient à tort que le
  processeur ne faisait que lire. `clear_lower_half` et
  `lower_half_is_clear` reçoivent l'accès et la racine ; la racine du
  chargeur est écrite entrée par entrée, celle du firmware seulement lue.
  Changement de structure sans effet observable : les 87 tests de
  `silex-paging` (arène de tables en mémoire), Miri et les scénarios QEMU
  le couvrent.
- Mémoire non initialisée : le fichier du noyau et les pages de ses
  segments, fraîchement allouées, sont mis à zéro par un pointeur brut
  (`write_bytes`) avant qu'une tranche ne les désigne. Revue des autres
  cas du chargeur et du noyau : tables de pages (écrites entrée par
  entrée), zone du `BootInfo` (écrite par pointeur brut), tableau des
  régions (initialisé emplacement par emplacement avant toute tranche),
  tampons du menu (déjà mis à zéro) : aucune autre référence sur de la
  mémoire non initialisée.
- Guide du développeur mis à jour (accès aux tables, contrats
  `unsafe`).

## 0.0.82 — 2026-12-07 · « phys_offset vérifié, aucune région libre qui en chevauche une autre »

- Le noyau vérifie le champ `phys_offset` du `BootInfo`, partie du
  contrat jamais contrôlée jusqu'ici : `invalid boot info: bad
  phys_offset` s'il ne vaut pas `PHYS_OFFSET` (prédicat pur
  `silex_boot_info::is_valid_phys_offset`, testé sur l'hôte).
- Chevauchements de régions : le chargeur, après la normalisation de la
  carte finale (donc après la sortie des services de démarrage), rogne en
  place chaque région `Usable` contre toute région qu'elle chevauche —
  la région non utilisable gagne, deux régions `Usable` qui se
  chevauchent n'en font qu'une, une région `Usable` qui en contient une
  autre est coupée en deux et, sans place libre pour la moitié droite,
  celle-ci est perdue et la carte marquée tronquée, jamais écrite au-delà
  du tableau. Fonction pure `silex_boot_info::clip_usable`, sans
  allocation, testée sur l'hôte : chevauchement à gauche, à droite,
  inclusion dans les deux sens, plages identiques, chaîne de
  chevauchements, union de deux `Usable`, coupe sans place, carte sans
  chevauchement inchangée.
- Le noyau vérifie à son entrée qu'aucune région `Usable` n'en chevauche
  une autre (`silex_boot_info::has_overlapping_usable`, testé sur
  l'hôte) et panique sinon : `memory: overlapping regions`. `usable_bytes`
  documente cet invariant, dont il dépend.
- Manuel (contrat, étapes du chargeur et du noyau, messages) et
  conception mis à jour.

## 0.0.81 — 2026-12-07 · « pas de NX, pas de saut »

- Le chargeur vérifie, dans `boot()` avant toute allocation, que le
  processeur offre le bit NX (`CPUID` `0x8000_0001`, bit 20 d'`EDX`, la
  feuille devant exister) : sans lui, l'activation de `EFER.NXE` au
  passage de relais fautait après la sortie des services de démarrage,
  arrêt silencieux. Refus : `boot: error: unsupported CPU: no NX`
  (`BootError::NoExecuteUnsupported`). Décision pure
  `silex_paging::supports_no_execute`, testée sur l'hôte (bit présent,
  absent, feuille étendue absente).
- Fonctionnalité `selftest-no-nx` du chargeur : seul l'`EDX` lu perd le
  bit NX, la décision et le refus sont ceux de toute exécution ; elle ne
  sert qu'à la variante du scénario. Nouveau scénario `no-nx` (refus
  attendu, puis le retour d'erreur au micrologiciel ; `boot: ok`
  interdit) : 17 scénarios ordinaires et un lent.
- README, manuel (étapes du chargeur, scénarios, messages, dépannage,
  limites) et conception mis à jour.

## 0.0.80 — 2026-12-07 · « chaque page de son alias »

- Le noyau contrôle l'alias, dans la projection physique, de CHAQUE page
  de 4 Kio de son texte et de ses données constantes (lecture seule, NX),
  de ses données et de sa `.bss` (inscriptibles, NX) et de sa pile (ses
  16 pages), au lieu d'une adresse témoin par partie : ce que la
  conception annonçait (« vérifiée par le noyau à chaque démarrage ») est
  désormais exact. `kernel/linker.ld` pose les bornes (`__text_start`,
  `__text_end`, `__rodata_start`, `__rodata_end`, `__data_start`,
  `__bss_end`).
- Fonctions pures de `silex-paging`, testées sur l'hôte :
  `pages_touching` (pages de 4 Kio d'une plage : bornes non alignées,
  plage vide ou renversée, fin de l'espace d'adressage sans débordement)
  et `check_physmap_aliases` (chaque page contrôlée et comptée ; une seule
  page fautive au milieu d'une partie est trouvée et nommée ; une adresse
  non canonique est `address not mapped`).
- La ligne du noyau donne le nombre de pages contrôlées :
  `paging: physmap aliases checked (<n> pages)` (21 aujourd'hui : 3 de
  texte, 1 de constantes, 1 de données, 16 de pile). Les scénarios `boot`,
  `truncate` et `unmapped` exigent au moins 19 pages (une par segment et
  toute la pile) ; la ligne sans compte, ou un compte trop petit, est
  refusée (test de l'hôte).
- README, manuel (guides, référence, schéma), conception et plan citent
  la nouvelle ligne.

## 0.0.79 — 2026-12-07 · « aucun segment sur la pile »

- `silex_paging::plan_segment` reçoit la plage réservée à la pile du
  noyau et à sa page de garde (`[KERNEL_STACK_GUARD, KERNEL_STACK_TOP)`,
  nouvelle constante `KERNEL_STACK_GUARD` de `silex-boot-info`) : un
  segment dont une page y tombe est refusé avant toute allocation pour
  lui, `cannot map kernel: segment overlaps the kernel stack` (nouvelle
  variante `MapFailure::OverlapsKernelStack`). Tests sur l'hôte : dernier
  octet dans la garde, garde seule, page de la pile, pile contenue ou
  contenante, taille non multiple de 4 Kio, segments juste à côté
  acceptés, dernière page de l'espace d'adressage sans débordement.
- Une fois segments, pile et projection physique posés, le chargeur
  vérifie que la page de garde ne se traduit en rien
  (`silex_paging::check_stack_guard`, `cannot map kernel: kernel stack
  guard page mapped` sinon, variante `MapFailure::StackGuardMapped`) ;
  test sur l'hôte avec une garde vide, une garde projetée en 4 Kio et une
  garde couverte par une page de 2 Mio.
- Manuel (référence des raisons de `cannot map kernel`, étapes du
  chargeur, constantes) et conception mis à jour.

## 0.0.78 — 2026-12-07 · « documents au propre, une bannière à jour »

- Conception et plan, désormais dans `docs/design` et `docs/plans`,
  relus et mis au propre (`git grep` sur les fichiers suivis) : une règle
  sur les messages de commit, propre au travail local et sans objet dans
  le projet, est retirée de la conception et du plan ; le plan parle
  d'« utilitaire de test » pour les fonctions qui fabriquent les données
  des tests ; les étapes de publication du plan qui sortaient du projet
  (création du dépôt, sites de présentation) se réduisent à « publication
  de la version », et la conception ne cite plus ces sites.
- `cargo xtask bump` met aussi à jour la bannière `silex X.Y.Z` de la
  sortie réelle citée par le README (restée à 0.0.71) : fonction pure
  `set_readme_banner` (une seule ligne `silex X.Y.Z`, erreur sinon), et un
  test de l'hôte vérifie que le README du dépôt porte la version de
  l'espace de travail. Guide de l'administrateur et référence (`bump`) mis
  à jour.
- README : `build` et `dist` ne demandent que la chaîne Rust (et `tar`),
  ni QEMU ni OVMF, comme la référence le disait déjà ; seuls `run`, `test`
  et `check` les exigent. Le workflow d'intégration continue et sa
  description (README, guide de l'administrateur) sont vérifiés conformes,
  scénario lent compris.

## 0.0.77 — 2026-12-07 · « sept lignes, neuf au plus »

- Lignes du noyau comptées dans le code (`kernel/src/main.rs`) : sept
  dans un démarrage ordinaire (`silex <version>`, `memory: <n> MiB
  usable`, `paging: lower half unmapped`, `paging: physmap aliases
  checked`, `paging: physmap excludes non-RAM (0xa0000 unmapped)`,
  `paging: usable regions mapped`, `boot: ok`), neuf au plus avec
  `memory: map truncated` et `memory: unmapped regions reserved`.
- Le guide de l'utilisateur, le README (sortie réelle), la conception et
  le plan le disent tous ; l'étape du plan qui annonçait encore « les
  trois lignes » est amendée.

## 0.0.76 — 2026-12-07 · « un Cargo.lock jamais en retard »

- `cargo xtask bump` récrit aussi la version des paquets de l'espace de
  travail dans `Cargo.lock`, par une fonction pure sur le texte du verrou
  (`set_lock_versions`) : seules les sections `[[package]]` dont le nom est
  celui d'un membre (lu dans son `Cargo.toml`) changent ; un paquet tiers
  ou étranger de même version reste tel quel ; un membre absent du verrou
  est une erreur, sans rien écrire.
- L'alias `cargo xtask` devient `run --locked -p xtask --` : un
  `Cargo.lock` en retard est refusé (`cannot update the lock file … because
  --locked was passed`) au lieu d'être récrit en silence par le premier
  appel ; les étapes de `check` passaient déjà `--locked`.
- Tests de l'hôte : verrou récrit paquet par paquet, membre manquant,
  noms des membres tirés de `members` et des manifestes, `bump` complet
  sur un dépôt minimal (verrou compris), alias verrouillé.
- README (commandes), guide de l'administrateur (alias, `bump`), guide du
  développeur (`version.rs`) et référence (alias, `bump`) mis à jour.

## 0.0.75 — 2026-12-07 · « BitLocker : la clé de récupération sera demandée »

- Avertissement en évidence là où l'on décide de lancer Windows ou un
  Linux chiffré par Silex : limites du README (en tête), limites de la
  conception, guide de l'utilisateur (« Choisir un système » et limites),
  guide de l'administrateur (« Cohabitation avec d'autres systèmes »). Le
  mécanisme en une phrase : la chaîne de démarrage mesurée change (Silex
  s'y ajoute, PCR 4), si bien que la clé du disque scellée au TPM n'est
  pas libérée et que la clé de récupération est demandée. Le conseil :
  avoir la clé de récupération sous la main, ou démarrer ce système depuis
  le menu de démarrage du micrologiciel lui-même.
- Guide de l'administrateur : la dernière mention d'une « règle UEFI » de
  comparaison des partitions devient la règle d'EDK2 (oubli de 0.0.73).

## 0.0.74 — 2026-12-07 · « les disques que le micrologiciel n'a pas connectés »

- Une entrée en forme courte dont la partition est introuvable n'échoue
  plus aussitôt : le chargeur connecte une fois les pilotes de tous les
  contrôleurs (`locate_handle_buffer(AllHandles)` puis
  `connect_controller(…, récursif)`, échecs par poignée ignorés) et cherche
  une seconde et dernière fois. Un micrologiciel en démarrage « rapide » ne
  connecte que le disque de démarrage : la partition de Windows sur un
  autre disque n'avait pas encore de volume.
- Décision pure dans `silex-bootmenu` : `find_partition` sur le trait
  `PartitionSearch` (`search`, `connect_all`), tests de l'hôte avec une
  simulation qui enregistre les appels (trouvée d'emblée : rien connecté ;
  introuvable : connexion puis seconde recherche ; jamais plus d'une
  connexion).
- Nouveau scénario QEMU `reconnect` : `silex-testos`, inscrit avec la
  fonctionnalité `register-disconnect` (options `silex-testos-disconnect`),
  déconnecte les pilotes de son volume, vérifie qu'il n'offre plus de
  système de fichiers et rend la main ; relancé depuis le menu, il n'est
  trouvé qu'après la connexion de tous les contrôleurs. Avec le chargeur
  précédent, le second lancement échouait (`boot: error: cannot start
  Silex test OS`).
- README (nombre de scénarios), conception, guide de l'administrateur
  (chemins courts, liste des scénarios), guide du développeur (tableau des
  scénarios) et référence (messages de `silex-testos`) mis à jour.

## 0.0.73 — 2026-12-07 · « partitions reconnues comme le micrologiciel les reconnaît »

- `same_partition` (`silex-bootmenu`) suit la règle d'EDK2 : mêmes numéro
  de partition, format de partition et type de signature, puis même
  signature (4 octets pour MBR, 16 pour un GUID). Le début et la taille ne
  comptent plus : une partition déplacée ou agrandie qui garde son GUID est
  toujours trouvée (le micrologiciel la démarre, Silex affichait
  `cannot start`). Un type de signature autre que MBR ou GUID (0,
  « aucune », notamment) ne correspond jamais, pas même à lui-même.
- Tests de l'hôte : un nœud qui ne diffère que par le début ou la taille
  correspond (GPT et MBR, et par `matches_partition`) ; numéro, format ou
  type de signature différents ne correspondent pas ; types 0, 3 et 0xFF
  ne correspondent jamais.
- README (limites), conception et guide de l'administrateur décrivent la
  règle d'EDK2 au lieu d'une « règle UEFI » qui n'en était pas une.

## 0.0.72 — 2026-12-07 · « projection physique bornée à sa fenêtre »

- La projection physique ne reçoit plus que les adresses physiques sous
  `PHYSMAP_LIMIT` (`KERNEL_BASE − PHYS_OFFSET`, nouvelle constante de
  `silex-boot-info`) : `PHYS_OFFSET + p` reste sous `KERNEL_BASE`, loin de
  la pile du noyau et de sa page de garde, même avec des adresses
  physiques de 52 bits. La mémoire vive au-delà n'est ni retenue ni
  projetée ; la comparaison de la carte finale la transmet `Reserved`
  (drapeau `BOOT_INFO_UNMAPPED_RESERVED`).
- Le parcours de la projection ne visite plus que les blocs de 2 Mio qui
  contiennent de la mémoire vive : d'une plage, il saute au bloc où
  commence la suivante. Un descripteur fantaisiste à 2^51 ne coûte plus
  des milliards de pas. Nouveau type pur `silex_paging::PhysicalMemory`
  (plages bornées, `pages`, `covers`), qui remplace `physmap_end` (retiré).
- Tests de l'hôte : pas comptés pour une plage à 2^51 (aucun, rien de
  couvert, région transmise `Reserved`), plage à cheval sur la limite,
  décisions identiques à un parcours de tous les blocs (droits des trames
  du noyau, 2 Mio ou 4 Kio, trames en partie vives jamais posées).
- Conception, plan et guide du développeur (étapes « projection
  physique » et « carte mémoire », constante `PHYSMAP_LIMIT`), référence
  (`no usable memory`) mis à jour.

## 0.0.71 — 2026-12-07 · « un README pour qui découvre Silex »

- README réécrit pour une personne qui découvre le projet : présentation
  et but à long terme, état et badge CI, ce qui fonctionne aujourd'hui,
  démarrage rapide (paquets Arch Linux et Debian/Ubuntu tels que le guide
  de l'administrateur les donne, nightly de Miri, `cargo xtask run` et
  `test`), sortie série réelle du scénario `boot`, tableau des commandes et
  de leurs messages, variables `SILEX_*`, organisation du dépôt (une ligne
  par crate), feuille de route avec le jalon 1.1 fait, limites connues,
  liens vers le manuel, la conception, le plan et le journal, licence.
  Chaque commande et chaque message cités sont ceux du manuel, à
  l'identique.
- Manuel : le noyau écrit sept lignes sur une machine neuve, pas six
  (guide de l'utilisateur, présentation et limites, en accord avec le
  tableau « Les sept lignes du noyau ») ; jalon 1.1 marqué fait dans les
  feuilles de route des guides de l'utilisateur et du développeur.

## 0.0.70 — 2026-12-07 · « documents publiables »

- Le document de conception et le plan du jalon 1.1 sont relus pour la
  publication, dans `docs/design` et `docs/plans` : chaque décision garde
  ses raisons et son contenu ; la section 8 de la conception devient
  « Décisions du projet » ; le plan reste le récit de la construction du
  jalon 1.1, notes « Amendé en … » comprises.
- Aucun contenu technique modifié.

## 0.0.69 — 2026-12-07 · « intégration continue »

- Nouveau workflow `.github/workflows/ci.yml` (`CI`) : à chaque poussée,
  sur toute branche, et à chaque demande de fusion, un travail sur
  `ubuntu-24.04` (45 minutes au plus, lecture seule du dépôt, exécution
  précédente de la même référence annulée) installe `qemu-system-x86` et
  `ovmf`, la chaîne de `rust-toolchain.toml` et le nightly de Miri (`miri`,
  `rust-src`), met en cache `~/.cargo/registry`, `~/.cargo/git` et
  `target` (clé : `Cargo.lock`, `rust-toolchain.toml`, nightly), puis lance
  `cargo xtask check`, `cargo xtask test --slow` et `cargo xtask dist`, et
  conserve l'archive comme artefact `silex-esp`. `SILEX_NO_KVM=1` et
  `SILEX_TEST_TIMEOUT=180` pour tout le travail.
- Le nightly de Miri reste défini dans `xtask` (`MIRI_TOOLCHAIN`) : le
  workflow le répète, et le test
  `the_ci_workflow_installs_the_miri_nightly_of_xtask` échoue s'ils
  diffèrent.
- `check --changed` : un changement dans `.github/` lance clippy et les
  tests de `xtask` sur l'hôte.
- Workflow non encore exécuté : il le sera à la première poussée.
- Manuel : la section « Intégration continue » décrit le workflow (fin de
  l'encadré « Prévu ») ; README : badge `CI` et scénario lent lancé par
  l'intégration continue.

## 0.0.68 — 2026-12-07 · « ne lancer que les tests qui comptent »

- `cargo xtask test <nom>…` n'exécute que les scénarios nommés, dans
  l'ordre donné, lents compris ; un nom inconnu est refusé avec la liste
  des noms valides. `cargo xtask test --list` affiche chaque scénario,
  `normal` ou `lent`, et ce qu'il prouve (nouveau champ `purpose` de
  `Scenario`). `test` et `test --slow` gardent leur sens ; une option
  combinée à autre chose est refusée.
- `cargo xtask check --changed [<git-ref>]` (par défaut `HEAD`) : boucle
  rapide qui ne lance que ce que les fichiers modifiés (`git diff
  --name-only --no-renames <ref>` et fichiers non suivis) peuvent toucher.
  Le plan est une fonction pure (`xtask/src/changed.rs`) des chemins et des
  manifestes : crates `lib/*` modifiées et leurs dépendantes, de proche en
  proche, testées sur l'hôte et sous Miri (`xtask` sur l'hôte s'il en
  dépend) ; clippy du noyau, du chargeur, de `silex-testos` et scénarios
  QEMU non lents s'ils sont touchés ; `docs` si le manuel change ; tout si
  `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.cargo/` ou `xtask/`
  change ; `fmt` toujours. Le plan est affiché avant d'être exécuté et la
  commande se termine par un rappel : `cargo xtask check` complet reste
  exigé avant chaque commit. `check` refuse désormais tout autre argument.
- Étapes de `check` construites par des fonctions communes aux deux modes.
- Usage, README et manuel (référence des commandes et des messages,
  guide de l'administrateur, stratégie de test et modules de `xtask` du
  guide du développeur) à jour.

## 0.0.67 — 2026-12-07 · « le plan liste la vraie sortie du noyau »

- Plan du jalon 1.1, tâche 7 : « Sortie série exacte du noyau, dans
  l'ordre » ne listait que trois lignes ; amendée avec toutes les lignes
  qu'écrit le noyau, dans l'ordre, les lignes conditionnelles et les
  variantes du contrôle de `0xA0000` signalées, ainsi que la panique
  `invalid boot info: unmapped`. L'ancienne liste est déclarée caduque.
- Rappel : le diagramme de séquence et sa description du guide du
  développeur (toutes les lignes du noyau, dans l'ordre, dont `paging:
  physmap excludes non-RAM …`) et l'historique de `BOOT_INFO_VERSION`
  (aujourd'hui 4, au lieu de « passée à 2 ») ont été corrigés en 0.0.62,
  avec le changement de contrat qui les touchait.

## 0.0.66 — 2026-12-07 · « drapeaux du noyau : l'ordre exact de cargo »

- `xtask` (`build::kernel_rustflags`) : les drapeaux hérités pour le
  noyau sont pris exactement comme cargo les prend. `CARGO_ENCODED_RUSTFLAGS`
  définie, même vide, l'emporte : `RUSTFLAGS` est alors ignorée (elle
  était reprise à tort quand la première était vide) ; `RUSTFLAGS` est
  coupée sur l'espace, chaque morceau débarrassé des blancs à ses
  extrémités (une tabulation au milieu d'un morceau y reste, comme pour
  cargo). Tests hôte de chaque cas.
- Limite documentée (commentaire de la fonction, guide de
  l'administrateur, référence, guide du développeur) : `xtask` définissant
  toujours `CARGO_ENCODED_RUSTFLAGS` pour le noyau, cargo ignore pour lui
  les drapeaux des fichiers de configuration (`[target.x86_64-unknown-none]
  rustflags`, `[build] rustflags`…), du dépôt comme de l'utilisateur ; on
  passe des drapeaux au noyau par les variables d'environnement.

## 0.0.65 — 2026-12-07 · « BootInfo lu seulement s'il est projeté »

- Noyau : la projection physique a des trous ; un `BootInfo` ou un
  tableau de régions dont l'adresse est dans la bonne moitié mais dans un
  trou aurait fait une triple faute muette. Avant toute lecture, le noyau
  parcourt ses tables actives (racine tirée de `CR3`) et exige que chaque
  page de la structure, puis du tableau des régions, soit projetée :
  panique `invalid boot info: unmapped` sinon.
- `silex-paging` : fonction pure `range_is_mapped`, qui parcourt les
  tables par `translate` sans lire la plage contrôlée ; testée sur l'hôte
  (pages de 4 Kio et de 2 Mio, trou au milieu, octet à cheval, débordement,
  adresse non canonique, plage vide).
- Manuel (contrat `BootInfo`, pas à pas du noyau, messages) et conception
  (§ 6.3) à jour.

## 0.0.64 — 2026-12-07 · « plages de mémoire vive : ordre, trames entières, bornes »

- `RamRanges::push` range chaque plage à sa place et la fusionne avec
  toutes les plages retenues qu'elle touche ou chevauche, des deux côtés :
  le résultat ne dépend plus de l'ordre d'ajout, et le nombre de plages
  est celui des morceaux de l'union. Le chargeur trie la carte avant de
  la parcourir (`MemoryMapMut::sort`) : `too many memory ranges` ne vient
  plus que d'une mémoire vraiment fragmentée (plus de 256 morceaux),
  refus testé sur l'hôte avec son message.
- Trames partielles : une trame qui n'est qu'en partie de la mémoire vive
  n'est jamais projetée. `RamRanges::push` arrondit le début à la trame
  supérieure et la fin à la trame inférieure ; `physmap_page` ne pose une
  page de 4 Kio que sur une trame entièrement couverte.
- Bornes : une plage qui finit pile à 2^64 fusionne (sa longueur est
  représentable) ; une union qui couvrirait les 2^64 octets est gardée en
  deux moitiés, le commentaire du test disant désormais ce que fait le
  code. Nouveaux tests de `map_range` acceptant une plage qui finit pile
  au trou canonique (dernière page `0x0000_7FFF_FFFF_F000`) et au sommet
  de l'espace d'adressage (4 Kio et 2 Mio).
- Manuel (projection physique, message `too many memory ranges`) et
  conception (§ 6.3) à jour.

## 0.0.63 — 2026-12-07 · « pas de conclusion sur une carte tronquée »

- Noyau : le contrôle « l'alias de `0xA0000` n'est pas projeté » se
  fiait à une carte qui pouvait être tronquée ; une région de mémoire vive
  perdue l'aurait fait paniquer à tort. Décision dans la fonction pure
  `silex_boot_info::non_ram_check` (énumération `NonRamCheck` : `Check`,
  `ListedAsRam`, `MapTruncated`), testée sur l'hôte : carte tronquée,
  contrôle sauté avant même de la consulter, ligne `paging: physmap
  non-RAM check skipped (map truncated)`.
- Scénario `truncate` : attend cette ligne et refuse désormais `paging:
  physmap excludes non-RAM (0xa0000 unmapped)`.
- Manuel (pas à pas du noyau, scénarios, messages, sortie attendue) et
  conception (§ 6.1, § 6.3) à jour.

## 0.0.62 — 2026-12-07 · « aucune mémoire utilisable hors de la projection »

- Chargeur : la projection physique est décidée sur une carte antérieure
  à la carte finale. Après la sortie des services de démarrage, sans
  allocation ni service UEFI, `HandoffArea::reserve_unmapped` compare la
  carte finale aux plages projetées (fonction pure
  `silex_boot_info::reserve_unmapped`, `RamRanges::covers`) : toute région
  de mémoire vive qu'elles ne couvrent pas entièrement (mémoire « non
  acceptée » acceptée à la sortie, par exemple) est transmise `Reserved`,
  en place, la carte est normalisée de nouveau, et le nouveau bit 1 de
  `BootInfo::flags` (`BOOT_INFO_UNMAPPED_RESERVED`) est posé.
- Contrat de démarrage : `BOOT_INFO_VERSION` passe à 4 (disposition
  inchangée, sens nouveau : une région `Usable` reçue est toujours
  projetée) ; `boot_flags(truncated, unmapped_reserved)`,
  `BootInfo::unmapped_regions_reserved`.
- Noyau : `memory: unmapped regions reserved` après les lignes de la
  mémoire si le bit est posé ; nouveau contrôle `physmap::check_usable_mapped`
  (fonction pure `silex_boot_info::first_unmapped_usable`) : la première et
  la dernière page de chaque région `Usable` doivent être projetées sur
  leur trame, tables parcourues par `translate` sans lire ces pages ;
  `paging: usable regions mapped`, panique `usable region <début> (<n>
  pages) not mapped` sinon.
- Chargeur : fonctionnalité `selftest-unmapped`, qui donne la plus grande
  région `Usable` pour non projetée à la seule décision du déclassement ;
  nouveau scénario `unmapped` (mémoire utilisable réduite à moins de la
  moitié, ligne du déclassement, démarrage complet). Les scénarios `boot`
  et `truncate` exigent `paging: usable regions mapped` et refusent la
  ligne du déclassement.
- Manuel (séquence du chargeur et du noyau, `BootInfo`, scénarios,
  messages, sécurité, sortie attendue) et conception (§ 6.1, § 6.3) à jour.

## 0.0.61 — 2026-12-07 · « silex-arch : les constantes de la machine à part »

- Nouvelle bibliothèque `silex-arch` (`lib/arch`, `no_std`, sans `unsafe`
  ni dépendance) : seule définition des constantes de la machine
  (`PAGE_SIZE`, `LARGE_PAGE_SIZE`, `TABLE_ENTRIES`, `ADDR_MASK`) et, dans
  son module `qemu`, du port et des valeurs d'`isa-debug-exit`
  (`EXIT_PORT`, `EXIT_SUCCESS`, `EXIT_FAILURE`, `exit_status`).
- `silex-boot-info` ne garde que le contrat de démarrage : `PAGE_SIZE` et
  les constantes QEMU en sont retirées. `silex-elf` et `silex-paging` ne
  dépendent plus de lui (seulement de `silex-arch` ; `silex-paging` pour
  ses tests, pour `KERNEL_BASE`) ; `silex-testos` ne dépend plus que de
  `silex-arch` et `silex-bootmenu`. `silex-paging` n'exporte plus
  `ADDR_MASK` ni `TABLE_ENTRIES`, pris dans `silex-arch` par le chargeur.
- Remaniement sans changement de comportement ; `silex-arch` est dans
  `default-members`, donc dans les tests hôte et Miri de `cargo xtask
  check`.
- `docs/dependencies.md` : bibliothèques de l'espace de travail et leurs
  dépendances. Manuel : carte du dépôt, graphe des dépendances et table
  des constantes de `silex-arch`.

## 0.0.60 — 2026-12-07 · « README, conception et plan d'accord avec le code »

- README : feuille de route au niveau des jalons (étape 1 en cours, jalon
  1.1 en cours, jalons 1.2 à 1.8 à faire) ; ligne d'état : le noyau
  affiche aussi le résultat de ses contrôles de pagination.
- Conception § 6.1 : sortie série attendue avec les lignes que le noyau
  écrit aujourd'hui, dans l'ordre (dont les trois lignes `paging:`), les
  deux lignes conditionnelles, et les jalons auxquels appartiennent les
  lignes `init:`, `ping:` et `pong:` ; `boot: ok` termine le jalon 1.1.
- Conception § 6.3 : l'image des binaires utilisateur arrive avec le
  jalon 1.5 (le chargeur de 0.1.0 ne charge que le noyau) ; taille réelle
  du chargeur. Adresse du tampon d'affichage du GOP mesurée sous QEMU
  11.1.3 et OVMF 202608, avec KVM comme avec TCG : `0x80000000`
  (1280 × 800), et la mesure est datée ; même précision dans le manuel.
- Conception § 4.6 : ce que 0.1.0 applique réellement, et le jalon qui
  apporte chaque autre protection (capacités : 1.4 ; SMEP, SMAP, placement
  aléatoire des espaces d'adressage, validation des pointeurs : 1.5).
- Plan : liste « Review Focus » renumérotée (1 à 6) ; amendements datés
  pour les identifiants disparus (`highest_address`, `BootInfo::is_valid`,
  `BOOT_INFO_VERSION` 1, `own_file_path`, `register_testos`, test
  `run_with_timeout_stops_when_done_returns_true`).

## 0.0.59 — 2026-12-07 · « le manuel relu contre le code »

- Manuel relu page par page contre le code : chaque commande, option,
  variable, message, code de sortie, scénario, constante et identifiant
  cité existe tel qu'écrit. Plus aucun encadré « Prévu pour 0.1.0 » ne
  décrit ce qui existe déjà : comparaison UEFI des nœuds « Hard Drive »,
  scénario lent `watchdog`, liaison stricte du noyau
  (`--orphan-handling=error`), scénario `truncate`, panique sur
  `Uart::attach`, `publish = false` partout, redessin du compte à rebours
  seul ; restent des « Prévu » sans échéance pour l'intégration continue,
  absente.
- Référence : constantes renommées corrigées (`BOOT_ORDER_MAX_BYTES` et
  `FIRMWARE_WATCHDOG_SECS` de `silex-bootmenu`, au lieu de
  `BOOT_ORDER_CAP` et `WATCHDOG_SECS`), constantes ajoutées
  (`BOOT_ORDER_INLINE`, `VARIABLE_READ_ATTEMPTS`, `MAX_RAM_RANGES`,
  `MEMORY_MIB`, `GRACE`) ; messages manquants de `xtask` (raisons
  d'échec, `docs`, `bump`, `chargeur indisponible`) et de `silex-testos`
  ajoutés ; `obtenu Matched`, impossible avec un code attendu, retiré.
- Guide de l'administrateur : `large-bootorder` éprouve la relecture à la
  taille annoncée dans un tampon alloué ; la croissance de `BootOrder`
  entre deux lectures n'est éprouvée que sur l'hôte (`read_growing`,
  `VARIABLE_READ_ATTEMPTS`). Liste des scénarios complétée (`truncate`),
  raisons d'échec complétées.
- Guide du développeur : tableau des scénarios dans l'ordre du code, avec
  `large-bootorder` et `watchdog` ; champs de `Scenario` à jour
  (`testos`, `max_count`, `slow`, `timeout`, `Expect::AtLeast`) ; figure de
  la séquence de démarrage avec la ligne du contrôle de `0xa0000` ; noms
  des types de mémoire UEFI tels que le code les écrit ; historique de
  `BOOT_INFO_VERSION` (2 puis 3).
- Guide de l'utilisateur et accueil : six lignes du noyau (et les deux
  lignes conditionnelles), redessin du menu tel qu'il est.

## 0.0.58 — 2026-12-07 · « depuis n'importe quel dossier »

- `xtask` : toute commande qu'il lance (étapes de `check`, compilations,
  QEMU, `tar`) part de la racine de l'espace de travail (`root_command`) ;
  tests du dossier courant de chaque commande (`step_command`,
  `cargo_build_command`, `tar_command`, `qemu_command`). Auparavant,
  `cargo xtask check` lancé dans `lib/elf` ne testait que `silex-elf` ;
  il teste désormais les six crates et passe Miri sur les cinq
  bibliothèques, comme depuis la racine.
- Manuel : `cargo xtask` utilisable depuis tout dossier du dépôt.

## 0.0.57 — 2026-12-07 · « le manuel vérifié, la version en une commande »

- `cargo xtask docs` et nouvelle étape `docs` de `check`, après
  `test-host` (sautée sans `docs/manual/`) : chaque page du manuel affiche
  `<span class="version">` avec la version de l'espace de travail ; chaque
  lien `<a href>` vise une page `.html` relative existante — et, avec
  `#ancre`, un `id` de cette page — ou une adresse `http(s)://` ; aucune
  balise ne charge de ressource externe (`src`, `<link href>`, `url(…)`
  d'un attribut `style`) et la feuille de style non plus (`url(…)`,
  `@import`). Lecteur de balises et vérification en fonctions pures
  (`tags`, `check_manual`), testées, plus un test sur le manuel du dépôt.
- `cargo xtask bump <X.Y.Z>` : écrit la version dans le `Cargo.toml`
  racine, le `<span class="version">` de chaque page du manuel et la ligne
  d'état du README ; refuse une version mal formée ou non supérieure à
  l'actuelle sans rien écrire ; ne touche ni `CHANGELOG.md` ni
  `Cargo.lock` (fonctions pures `Version`, `set_workspace_version`,
  `set_manual_version`, `set_readme_version`, `check_bump`, testées). Cette
  version est la première écrite par `bump`.
- `check` : une étape est sautée selon ce qui existe (`skip_reason`).
- Manuel : étapes de `check` avec leurs options réelles, commandes `docs`,
  `bump` et `test --slow`, arguments acceptés, modules de `xtask` ;
  encadrés « prévu » correspondants retirés. README et plan à jour.

## 0.0.56 — 2026-12-07 · « l'archive complète »

- `dist` : l'archive contient, à côté de l'arborescence de l'ESP, les
  licences (`LICENSE-MIT`, `LICENSE-APACHE`), `README.md`, `CHANGELOG.md`
  et le manuel (`docs/manual/`) (`create_archive`, testée sur la liste des
  fichiers archivés) ; un de ces fichiers manquant arrête `dist` avant
  l'archivage. Extraite telle quelle, l'archive se démarre toujours
  (vérifié sous QEMU : `boot: ok`, code 33).
- Manuel et plan : contenu de l'archive.

## 0.0.55 — 2026-12-07 · « refusé, puis démarré quand même : vu »

- Banc de test : `run_with_timeout` remet chaque ligne une seule fois à un
  observateur (`Watch::Continue`, `Stop`, `StopAfter(délai)`) au lieu de
  relire toute la sortie à chaque ligne ; `RunEnd::Stopped` pour un arrêt
  immédiat. Le moniteur d'un scénario (`Monitor`, testé) suit ses attentes
  ligne par ligne.
- Un texte interdit arrête QEMU aussitôt (tué et attendu), dans tout
  scénario, et le verdict le nomme — même quand les attentes ne sont pas
  satisfaites ; auparavant il n'était vu qu'au délai, rapporté comme
  « délai dépassé » (constaté : 15 s puis « délai dépassé » pour un
  `corrupt-kernel` modifié, arrêt immédiat désormais).
- Un scénario sans code de sortie attendu reste lu 2 s (`GRACE`) après ses
  attentes : un `boot: ok` qui suivrait un refus le fait échouer
  (auparavant QEMU était tué à la ligne du refus et le verdict acceptait).
  Les quatre scénarios de refus (`corrupt-kernel`, `lowhalf-segment`,
  `wx-segment`, `la57`) attendent en dernier la vraie fin du chargeur : la
  ligne d'OVMF `BdsDxe: failed to start …` (`FIRMWARE_LOAD_FAILED`), écrite
  quand il lui rend la main en erreur, et interdisent tous `boot: ok`.
- La vidange de la sortie après l'arrêt de QEMU a un délai total (500 ms) :
  un descendant qui garderait le tube ouvert en écrivant ne la prolonge
  plus sans fin (test).
- Manuel et plan : arrêt sur texte interdit, délai de grâce, ligne du
  micrologiciel attendue, raisons d'échec dans leur ordre.

## 0.0.54 — 2026-12-07 · « une variante, un dossier »

- `xtask` : chaque construction avec fonctionnalités (auto-tests du noyau
  et du chargeur, modes d'inscription de `silex-testos`) a son propre
  dossier cible, `target/variants/<fonctionnalités>` (noms triés, joints
  par `+` ; `variant_target_dir`, testée) ; les artefacts de
  `target/<cible>/release/`, que lisent `build`, `run` et `dist`, ne sont
  plus écrits que par des constructions simples. Avant, un `dist` ou un
  `run` lancé pendant un `test` pouvait reprendre un chargeur
  `selftest-truncate` laissé au même chemin (constaté : empreinte du
  chargeur changée par `cargo xtask test`, inchangée désormais).
- `xtask` : chaque appel de cargo qui compile passe `--locked` et un
  `--target-dir` explicite, celui d'où `xtask` lit les artefacts
  (`target_dir`, seule définition de `<racine>/target`) — constructions et
  étapes de `check` hormis `fmt` ; tests de la ligne de commande.
- `dist` compile lui-même le chargeur et le noyau sans fonctionnalité juste
  avant d'archiver, assemble sa propre partition `target/dist/esp/`, la
  relit et refuse d'archiver (`archive refusée : …`) si elle n'est pas
  exactement ces deux binaires (`verify_plain_esp`, testée).
- Manuel et plan : dossiers `target/variants/` et `target/dist/esp/`,
  sortie de `dist`, options passées à cargo.

## 0.0.53 — 2026-12-07 · « un délai invalide est une erreur »

- `xtask` : `SILEX_TEST_TIMEOUT` est lu strictement (`parse_timeout`,
  testée) : absente ou vide, 60 s ; sinon un entier de secondes supérieur
  à zéro écrit en chiffres seuls. `0`, `abc`, `-5`, `1.5`, `60s`, une valeur
  entourée de blancs ou trop grande arrêtent `cargo xtask test` avant toute
  compilation avec `SILEX_TEST_TIMEOUT vaut « <valeur> » : un nombre entier
  de secondes supérieur à zéro est attendu (défaut : 60)` ; auparavant elles
  donnaient en silence 60 s, ou un délai nul qui faisait échouer chaque
  scénario.
- `xtask` : l'effacement de l'ancienne ESP signale toute erreur autre que
  « introuvable » (chemin compris) au lieu de l'ignorer
  (`remove_dir_if_present`, testée).
- `xtask` : `QemuCommand::memory_mib` et son `#[allow(dead_code)]`
  retirés, faute d'appelant ; la mémoire de la machine virtuelle est la
  constante `MEMORY_MIB` (256), qui borne aussi la mémoire utilisable
  attendue par le scénario `boot`. Plan amendé.
- Manuel : variable `SILEX_TEST_TIMEOUT` décrite telle qu'elle est lue,
  encadrés « valeur invalide » et « prévu » retirés.

## 0.0.52 — 2026-12-07 · « le compte à rebours attendu vient du chargeur »

- `xtask` : les lignes `Booting 1 in N s` qu'attend le scénario
  `menu-default` sont rendues par `silex_bootmenu::render_countdown`
  (fonction `countdown_line`), plus recopiées à la main ; un test vérifie
  qu'elles sont celles d'un menu neuf, seconde par seconde, et qu'elles
  commencent par le préfixe que comptent les scénarios de retour au menu.
- `silex-bootmenu` : `other_partition`, qui ne sert qu'à forger des
  données de test, quitte la racine de la crate pour le module `testos`
  (documentée comme aide aux tests) ; `silex-testos` l'y prend.
- `silex-bootmenu` : test du lancement refusé par la politique de sécurité
  sans poignée rendue (`SECURITY_VIOLATION`, aucune image) : un seul appel,
  `LoadImage`.

## 0.0.51 — 2026-12-07 · « la carte tronquée, prouvée sous QEMU »

- Chargeur : fonctionnalité `selftest-truncate`, qui réduit le tableau des
  régions transmis au noyau à 4 entrées (`SELFTEST_REGION_CAPACITY`), bien
  moins que la carte d'OVMF ; jamais présente dans une construction normale
  (seul le scénario qui la demande la compile).
- Nouveau scénario `truncate` : `memory: map truncated` puis `boot: ok`
  (code 33), avec ses propres bornes de mémoire utilisable (1 à 32 Mio :
  seules les premières régions sont décrites). La ligne du noyau, qu'aucune
  exécution normale ne déclenche, est désormais prouvée.
- Manuel : scénario ajouté au tableau, ligne `memory: map truncated` de la
  référence complétée, encadrés « prévu » retirés.

## 0.0.50 — 2026-12-07 · « une seule définition par constante partagée »

- Constantes partagées entre crates unifiées (refactorisation sans
  changement de comportement) : `PAGE_SIZE` (`silex-boot-info`) sert à
  `silex-paging` et `silex-elf`, qui en dépendent désormais ; le masque
  d'adresse des entrées et de `CR3` (`silex_paging::ADDR_MASK`) remplace la
  copie du chargeur, qui lit `CR3` par `root_from_cr3` ; `TABLE_ENTRIES` et
  `LOWER_HALF_ENTRIES` remplacent les littéraux 512 et 256 du chargeur ;
  port et valeurs d'`isa-debug-exit` (`QEMU_EXIT_PORT`, `QEMU_EXIT_SUCCESS`,
  `QEMU_EXIT_FAILURE`, `qemu_exit_status`) définis une fois dans
  `silex-boot-info` pour le noyau, `silex-testos` et `xtask` ; chemin du
  noyau sur l'ESP (`KERNEL_PATH`) lu par le chargeur et écrit par `xtask`,
  qui dérive aussi les chemins du chargeur (`FALLBACK_LOADER_PATH`) et de
  `silex-testos` (`testos::FILE_PATH`) ; `END_NODE`, `TYPE_MEDIA`,
  `SUBTYPE_FILE_PATH` exportés par `silex-bootmenu` et réutilisés par
  `silex-testos`, qui nomme aussi ses variables `Boot####` par
  `boot_variable_name` ; `MENU_TITLE` et `COUNTDOWN_PREFIX` de
  `silex-bootmenu` attendus tels quels par `xtask`.
- `silex-bootmenu` : `LaunchOutcome` (`Display`) remplace
  `write_launch_outcome` ; la ligne qui suit un lancement n'a plus qu'une
  définition, écrite par le chargeur et attendue par `xtask`.
- `silex-boot-info` : `highest_address`, sans appelant, est retirée avec
  ses tests.
- Bibliothèques `lib/*` marquées `publish = false`.
- Manuel : rôles des crates, graphe des dépendances et constantes de
  `silex-boot-info` mis à jour.

## 0.0.49 — 2026-12-07 · « silex-elf et silex-paging : bornes vérifiées d'avance »

- `silex-elf` : les décalages des champs d'un en-tête de segment sont
  calculés par `checked_add`, et l'invariant de `parse` qui les rend sûrs
  (`e_phentsize >= 56`, table entière dans le fichier) est commenté. Tests
  sur l'hôte : `e_phentsize` de 0, 1 et 55 avec un segment (`TooShort`),
  `e_phentsize * e_phnum` au maximum et `e_phoff` qui fait déborder la fin
  de table (`TooShort`, sans panique). Les tests réutilisent les constantes
  de la crate au lieu de les redéfinir.
- `silex-paging` : `MapError::PhysAddrTooHigh` (`physical address beyond
  52 bits`) pour une page ou une plage physique qui finirait au-delà de
  2^52 (avant : adresse tronquée en silence par le masque des entrées) ;
  `map_range` refuse d'avance une plage qui franchit le trou canonique
  (avant : première page projetée, refus à la suivante) et documente
  qu'une erreur en cours de route laisse les pages déjà posées. Tests :
  limite de 2^52 (page et plage), franchissement du trou, plage virtuelle
  qui déborde après 2^64 (rien n'est alloué). L'aide de test `with_mapper`
  rend `(Arena, tables allouées)` au lieu d'un champ rempli après coup.
- Référence : messages `physical address beyond 52 bits` et
  `misaligned or out-of-range address` précisés.

## 0.0.48 — 2026-12-07 · « Sections orphelines refusées, modèle de relocalisation du noyau imposé par xtask »

- Noyau : `build.rs` passe `--orphan-handling=error` à l'éditeur de liens ;
  `linker.ld` nomme toute section (`.symtab`, `.strtab`, `.shstrtab` et les
  sections DWARF `.debug_*` d'une compilation de débogage hors de tout
  segment) et range `.data.rel.ro` dans le segment en lecture seule (lien à
  adresse fixe, rien n'y est relogé à l'exécution). Avant, une section
  inconnue (essai : une statique en `.silex_orphan`) rejoignait en silence
  le segment des données constantes ; elle fait maintenant échouer la
  liaison. Compilation de débogage du noyau vérifiée.
- `xtask` : `build_kernel` passe `-C relocation-model=static` par
  `CARGO_ENCODED_RUSTFLAGS`, après les drapeaux hérités de
  `CARGO_ENCODED_RUSTFLAGS` ou `RUSTFLAGS` (fonction pure
  `kernel_rustflags`, testée sur l'hôte) : un `RUSTFLAGS` défini ne fait
  plus ignorer le réglage de `.cargo/config.toml`. Avant, avec
  `RUSTFLAGS="-C opt-level=3"`, la compilation du noyau échouait (sections
  dynamiques d'un exécutable relogeable).
- `kernel_elf_is_well_formed` exige exactement trois segments, RX, R et RW,
  dans cet ordre.
- Guides de l'administrateur et du développeur, référence : `RUSTFLAGS`
  n'est plus à éviter ; disposition du noyau décrite telle qu'elle est.

## 0.0.47 — 2026-12-07 · « UART reprise sans reprogrammation, attente bornée »

- `silex-uart16550` : `Uart::attach(io, base)` reprend une UART déjà
  programmée sans rien y écrire (test : aucune écriture, aucune lecture) ;
  `Uart::new` s'appuie dessus. L'attente de l'émetteur vide est bornée à
  `TX_EMPTY_POLLS` (100 000) lectures du LSR, puis l'octet part quand même
  (test avec un double dont l'émetteur ne se dit jamais vide : avant, la
  boucle ne finissait pas). Les ports `base + décalage` sont calculés par
  `wrapping_add`, documenté : aucune base ne fait paniquer (test avec la
  base `0xFFFE` : avant, débordement et panique en mode test).
- Noyau : le gestionnaire de panique utilise `Uart::attach` et ne vide
  plus les FIFO de l'UART (les derniers octets de la console ne sont plus
  perdus).
- Guide du développeur : rôle de `silex-uart16550` et gestionnaire de
  panique à jour.

## 0.0.46 — 2026-12-07 · « BootInfo et régions vérifiés par le noyau, rendu en trop signalé »

- Noyau : l'adresse du `BootInfo` doit être alignée et la structure entière
  dans `[PHYS_OFFSET, KERNEL_BASE)` avant toute lecture
  (`invalid boot info: bad address` au lieu d'une faute muette) ; le
  tableau des régions doit être aligné, d'au plus `isize::MAX` octets et
  dans la même moitié avant de former la tranche
  (`invalid boot info: bad regions`, qui remplace `null regions`).
  Prédicats purs `is_boot_info_address` et `are_valid_regions` dans
  `silex-boot-info`, testés sur l'hôte (bornes, débordements, alignement).
- Chargeur (`selftest`) : plus de pages tenues après l'échec qu'avant donne
  `boot: LEAKED <n> pages`, moins donne désormais `boot: OVERFREED <n> pages`
  (au lieu de `LEAKED -<n>`) ; verdict pur `freed_verdict` / `FreedVerdict`
  dans `silex-boot-info`, testé sur l'hôte. Le scénario `lowhalf-segment`
  interdit aussi `boot: OVERFREED`.
- Noyau : commentaire de `_start` qui renvoyait à `boot_info` au lieu de
  `validated_boot_info`.
- `silex-boot-info` : test renommé `physmap_end_of_an_aligned_region_is_unchanged`
  (il ne testait plus le cas vide).
- Plan (tâche du noyau) : signature `_start(boot_info: *const BootInfo)`,
  `rsp = KERNEL_STACK_TOP − 8` et validation du `BootInfo` amendées ;
  conception (§ 6.3), guide du développeur et référence à jour.

## 0.0.45 — 2026-12-07 · « Projection physique limitée à la mémoire vive »

- Chargeur : la projection physique à `PHYS_OFFSET` ne couvre plus que la
  mémoire vive (`Usable`, `Loader`, `Kernel`, `AcpiReclaimable`,
  `AcpiNvs`). Jusqu'ici, tout bloc de 2 Mio de 0 à la fin de la plus haute
  région de mémoire vive était projeté en lecture et écriture, trous
  compris : zone VGA et ROM historiques, régions réservées, et, avec de la
  mémoire au-delà de 4 Gio, tout le trou PCI (tampon d'affichage, IOAPIC,
  APIC local). Désormais un bloc sans mémoire vive n'est pas projeté, un
  bloc entièrement vif et sans trame du noyau reste une page de 2 Mio, tout
  autre bloc est découpé en pages de 4 Kio posées pour ses seules trames
  vives.
- `silex-paging` : `physmap_page` prend aussi les plages de mémoire vive
  (`RamRange`) et rend `PhysmapPage::Unmapped(taille)` ou
  `PhysmapPage::Mapped { size, writable }` ; `RamRanges` retient au plus
  256 plages en fusionnant les plages contiguës (`MapFailure::TooManyRamRanges`,
  `too many memory ranges`). Tests sur l'hôte : bloc entièrement vif (une
  plage, plages contiguës dans le désordre, plages qui se chevauchent),
  bloc à cheval sur un trou, bloc sans mémoire vive, bloc vif avec du texte
  du noyau, trames à chaque frontière, sommet de la mémoire.
- `silex-boot-info` : `MemoryKind::is_ram_like` (public) et
  `is_ram_like_at(régions, adresse)`, testés sur l'hôte ; doc de
  `PHYS_OFFSET` et de `physmap_end` à jour.
- Chargeur : la carte est relevée une fois (`memory::physical_memory` : fin
  du parcours et plages vives) ; la zone du `BootInfo` et des régions est
  vérifiée projetée et inscriptible avant le passage de relais
  (`cannot map kernel: boot info outside the physical mapping` sinon).
- Noyau : nouveau contrôle après celui des alias, l'alias de `0xA0000`
  (zone VGA, jamais de la mémoire vive) ne doit pas être projeté —
  `paging: physmap excludes non-RAM (0xa0000 unmapped)`, panique
  `physmap maps 0xa0000, which is not RAM` sinon ; contrôle sauté (et dit)
  si la carte transmise range cette adresse dans la mémoire vive. Le
  scénario `boot` attend la nouvelle ligne (refuse la ligne « skipped »).
  Avec l'ancienne projection, le noyau paniquait sur ce contrôle.
- Conception (§ 6.3), plan, guides de l'utilisateur, de l'administrateur,
  du développeur et référence : projection décrite telle qu'elle est
  (mémoire vive seule, trous non projetés), nouvelles lignes et nouveaux
  messages.

## 0.0.44 — 2026-12-07 · « Limites connues complétées »

- README (« Limites connues »), guide de l'utilisateur, guide de
  l'administrateur et conception (§ 6.3) : refus de la pagination à
  5 niveaux (éprouvé par le scénario `la57`, sauf la lecture matérielle de
  `CR4`) ; deux cas imparfaits de la reconnaissance de Silex dans le menu
  — une entrée sans nœud « Hard Drive » qui désigne le fichier du chargeur
  (en général `\EFI\BOOT\BOOTX64.EFI`) est cachée comme si c'était Silex,
  et si le micrologiciel ne donne pas la partition du chargeur, Silex peut
  figurer dans son propre menu. Comportements couverts par les tests
  `an_entry_without_a_partition_is_compared_by_file_path_only` et
  `an_entry_on_a_partition_is_not_ours_when_our_partition_is_unknown`.
- Guide de l'administrateur : règle de reconnaissance de Silex (fichier et
  partition) et relecture d'un `BootOrder` qui grandit décrites telles
  qu'elles sont, à la place des encadrés « Prévu » correspondants ; cause
  « aucun menu » du dépannage à jour.

## 0.0.43 — 2026-12-07 · « Attente d'un tick décidée et testée dans silex-bootmenu »

- `silex-bootmenu::wait_key_or_tick` : la boucle d'attente d'un tick du
  menu, sur un trait `TickSource` (`wait` → `Wake::Keyboard` ou
  `Wake::Timer`, `read_key`, `timer_fired`). Un événement clavier sans
  touche à lire ne termine le tick que si la minuterie a sonné ; sinon
  l'attente reprend sur la même minuterie. Tests sur l'hôte : touche
  parasite avant l'échéance (l'attente continue jusqu'au tick), touche
  parasite après l'échéance (`Tick`), touche réelle après une parasite,
  minuterie avec ou sans touche en attente, échec de l'attente.
- Chargeur : `UefiTick` implémente `TickSource` avec `WaitForEvent`,
  `ReadKeyStroke` et `CheckEvent` ; il ne garde que les entrées-sorties.
- Manuel : rôle de `silex-bootmenu`.

## 0.0.42 — 2026-12-07 · « Reconnaissance de Silex prouvée de bout en bout »

- `silex-testos` : fonctionnalité `register-self-entries`, qui inscrit
  après `Boot0100` deux entrées désignant le fichier de Silex
  (`\EFI\BOOT\BOOTX64.EFI`) : `Boot0101` `Silex on this volume` sur sa
  propre partition, qui est celle de Silex, et `Boot0102`
  `Silex on another volume` sur une partition à la signature forgée.
  La construction d'une `EFI_LOAD_OPTION` est commune à toutes ses
  entrées (`build_load_option` paramétrée, `write_entry`).
- `silex-bootmenu` : `other_partition` (copie d'un nœud « Hard Drive »
  dont le premier octet de signature est inversé : une autre partition
  selon `same_partition`, MBR comme GPT ; tests sur l'hôte) et
  `FALLBACK_LOADER_PATH`, utilisé par le chargeur et par testos ;
  `testos::SELF_HERE` / `SELF_ELSEWHERE`.
- Nouveau scénario `self-entries` : `3. Silex on another volume` attendu,
  `Silex on this volume` interdit. Il échoue avec l'ancienne règle (fichier
  seul : `attente non satisfaite … « 3. Silex on another volume »`) comme
  sans reconnaissance (`texte interdit présent : « Silex on this volume »`).
- Manuel : tableau et liste des scénarios.

## 0.0.41 — 2026-12-07 · « Variables SILEX_* non Unicode refusées, définitions partagées par testos, chargeur et banc »

- `xtask` : les variables `SILEX_*` sont lues par `std::env::var_os`. Une
  valeur de `SILEX_NO_KVM` ou `SILEX_TEST_TIMEOUT` qui n'est pas de
  l'Unicode valide est une erreur qui nomme la variable (module `env`,
  tests sur l'hôte), au lieu d'être prise pour une variable absente ;
  `SILEX_OVMF_CODE` / `SILEX_OVMF_VARS` sont des chemins, acceptés même non
  Unicode (test sur l'hôte) au lieu d'être ignorés.
- Une seule définition, dans `silex-bootmenu`, de ce que testos, le
  chargeur et le banc de test partagent :
  - `FIRMWARE_WATCHDOG_SECS` (300 s), réarmé par le chargeur et attendu par
    le scénario `watchdog` ;
  - module `testos` : description `Silex test OS`, identifiants de
    rembourrage `PADDING_IDS` (300), lignes `testos: …` écrites par testos
    et attendues par le banc ;
  - les lignes `boot: error: cannot start Silex test OS` et
    `boot: Silex test OS returned` du banc sont produites par
    `write_launch_outcome`, la fonction même du chargeur ;
  - testos encode en UTF-16LE par `ascii_to_utf16le` au lieu de sa propre
    boucle.
- `Scenario.forbids` et `Scenario.input` deviennent des `Vec` (valeurs
  construites à partir de ces définitions).
- README et manuel (variables d'environnement, rôle de `silex-bootmenu`) à
  jour.

## 0.0.40 — 2026-12-07 · « Retour au menu prouvé : compte à rebours arrêté, sélection gardée »

- Menu : après un lancement manqué ou une image revenue, la sélection reste
  sur l'entrée essayée (`Menu::after_launch(entries, tried)`, qui remplace
  `without_countdown`, lequel la remettait sur Silex sans le dire) ;
  `Entrée` la relance, `1` démarre Silex ; tests sur l'hôte.
- Banc de test : `run_with_timeout` rend un `Run` qui note, pour chaque
  envoi, la longueur de la sortie déjà reçue ; nouveau champ
  `forbids_before_input` d'un `Scenario` : un texte interdit avant l'envoi
  de rang n (partout s'il n'a jamais été envoyé) ; tests sur l'hôte.
- Scénarios `chainload-fail` et `returns` : `1` envoyé 4 s après la ligne
  d'échec ou de retour (au-delà des 3 s du compte à rebours), `boot: ok`
  interdit avant cet envoi, une seule ligne `Booting ` (quelle que soit
  l'entrée sélectionnée), et `> 2. Silex test OS` attendu au retour au
  menu. Un chargeur qui relançait le compte à rebours (sabotage
  temporaire) les fait échouer : `texte interdit avant l'envoi n° 1
  présent : « boot: ok »`.
- Scénario `menu-default` : `Booting 1 in 3 s`, `2 s` puis `1 s` attendus
  dans l'ordre.
- `xtask` dépend de `silex-bootmenu` (bibliothèque de l'espace de travail)
  pour la durée du compte à rebours.
- Conception (§ 6.3, menu) et manuel (guide de l'utilisateur, référence
  des messages, tableau des scénarios, champs d'un scénario, graphe des
  dépendances) à jour.

## 0.0.39 — 2026-12-07 · « Refus de la pagination à 5 niveaux éprouvé »

- Chargeur : fonctionnalité `selftest-la57`, qui ajoute le bit `LA57` au
  `CR4` lu avant la décision du mode de pagination
  (`memory::paging_mode_cr4`) ; le prédicat, le refus et le message sont
  ceux de toute exécution.
- Nouveau scénario `la57` (chargeur compilé avec `selftest-la57` par le
  mécanisme `boot_features` déjà utilisé par `lowhalf-segment`) : attendu
  `boot: error: unsupported paging mode`, `boot: ok` interdit ; vert sous
  KVM et sous TCG (`SILEX_NO_KVM=1`). Avant la fonctionnalité, il échouait
  sur `texte interdit présent : « boot: ok »`.
- Seule la lecture matérielle de `CR4` sur un micrologiciel réellement en
  5 niveaux reste non éprouvée ; conception (§ 6.3) et manuel (scénarios,
  messages, note sur la pagination à 5 niveaux) le disent désormais.

## 0.0.38 — 2026-12-07 · « Lancement : rien de déchargé après StartImage, avertissements de LoadImage acceptés »

- `silex-bootmenu::launch` décide de l'enchaînement du lancement d'un autre
  système sur un trait `ImageServices` (`load`, `set_load_options`,
  `start`, `unload`) que le chargeur implémente avec les services UEFI ;
  tests sur l'hôte avec des services simulés qui enregistrent les appels.
- Une fois `StartImage` appelé, l'image n'est plus jamais déchargée et
  l'issue est toujours `Returned` (`boot: <entrée> returned`), même pour
  `SECURITY_VIOLATION` : EDK2 ne rend lui-même ce code que pour une image
  dont le `LoadImage` l'avait rendu, jamais démarrée ici ; c'est donc
  l'image qui l'a rendu en quittant, et le micrologiciel l'a déjà
  déchargée. Corrige un double `UnloadImage` et un faux
  `cannot start`. `start_image_outcome` disparaît.
- `load_image_outcome` : tout code sans bit d'erreur (avertissement) est
  `Loaded` ; l'image est démarrée au lieu de rester chargée sans poignée
  libérée.
- Conception (§ 6.3) et manuel (référence des messages, guide de
  l'utilisateur, Secure Boot, rôle de `silex-bootmenu`) à jour.

## 0.0.37 — 2026-12-07 · « Contrat de démarrage relu »

- Conception (§ 6.3) : la moitié haute ne projette plus « toute la mémoire
  physique d'un bloc » mais la mémoire vive seule, en pages de 4 Kio là où
  se trouve le noyau ; rien n'est projeté au-delà de la fin de la
  projection physique, en particulier pas le tampon d'affichage du GOP
  (sous QEMU à `0x8000_0000`) : `FramebufferInfo.addr` ne doit pas être lu
  à travers `PHYS_OFFSET` avant qu'un jalon ultérieur ne le projette ; une
  carte sans mémoire vive est refusée ; le noyau démarre avec
  `rsp = KERNEL_STACK_TOP − 8` (adresse de retour nulle empilée).
- Plan du jalon 1.1, tâche 8 : projection physique, marge du tableau des
  régions (+ 32) et pile d'arrivée mis en accord avec le code, avec la
  version de chaque amendement.
- Manuel : le champ `framebuffer` du `BootInfo` précise que le tampon
  n'est pas projeté.

## 0.0.36 — 2026-12-07 · « GDT du noyau sans valeurs répétées »

- Noyau, `takeover` : la limite passée à `lgdt` est tirée de la table
  elle-même (`size_of_val(&GDT)`) au lieu de répéter son type ; les
  sélecteurs `KERNEL_CODE` et `KERNEL_DATA` sont calculés à partir des
  indices des descripteurs dans `GDT` (`selector`, qui refuse à la
  compilation un indice hors de la table). Assertions à la compilation :
  sélecteurs `0x08` et `0x10`, limite sur 16 bits. Code machine inchangé.

## 0.0.35 — 2026-12-07 · « Refus du chargeur testés, carte sans mémoire refusée »

- `silex-paging` : `MapFailure` et son texte quittent le chargeur ;
  contrôles d'un segment avant allocation dans la fonction pure
  `plan_segment` (segment vide ignoré, sous la base du noyau,
  inscriptible et exécutable, fin qui déborde ou dernière page non
  canonique), liste bornée des plages du noyau `KernelRanges`
  (`too many kernel segments` au-delà de 16, vérifié avant l'allocation) ;
  tests hôte pour chaque refus et chaque texte.
- Nouvelle raison `no usable memory` : `physmap_end` rend une erreur
  (`PhysmapEndError::NoRam`) quand la carte n'a aucune région de mémoire
  vive non vide, au lieu d'une fin nulle qui faisait sauter dans le noyau
  sans projection physique ; un débordement donne
  `PhysmapEndError::Overflow` (raison `address overflow or non-canonical
  address`). Tests hôte.
- Harnais : image `KernelImage::WritableExecutableSegment` (dernier
  segment `PT_LOAD` rendu aussi exécutable) et scénario `wx-segment`, qui
  attend `boot: error: cannot map kernel: writable and executable
  segment`.
- Manuel : scénario, raisons de `cannot map kernel`, étapes du chargeur,
  liste des scénarios de `cargo xtask test`.

## 0.0.34 — 2026-12-07 · « Libération du chargeur prouvée »

- Chargeur : fonctionnalité `selftest` ; elle compte, avant `boot()` puis
  après son échec, les pages que la carte UEFI montre tenues (ni libres ni
  services de démarrage : fonction pure `silex_boot_info::held_pages`,
  testée) et affiche `boot: freed` si les deux comptes sont égaux,
  `boot: LEAKED <n> pages` sinon. La carte est lue dans un tampon
  `BOOT_SERVICES_DATA`, que le compte ignore.
- Harnais : champ `boot_features` des scénarios (chargeur compilé pour le
  seul scénario qui en a) ; `lowhalf-segment` utilise `selftest`, attend
  `boot: freed` après le refus et interdit `boot: LEAKED` : la libération
  par `LoadGuard` (segments déjà chargés, tables de pages) est désormais
  prouvée à chaque exécution.
- Manuel : scénario, messages et fonctionnalités du chargeur ; la
  référence ne prétend plus qu'un segment de la moitié basse est refusé
  « avant toute allocation » (les segments précédents sont déjà alloués,
  puis rendus).

## 0.0.33 — 2026-12-07 · « Alias de la projection physique vérifiés à chaque démarrage »

- Noyau : avant `boot: ok`, contrôle dans les tables de pages actives de
  l'alias, dans la projection physique, d'une adresse du texte (`_start`),
  des données constantes, des données et de la pile : la trame est trouvée
  en parcourant la racine active, puis `PHYS_OFFSET + trame` doit être une
  feuille de 4 Kio sur la même trame, NX, inscriptible seulement pour les
  données et la pile. Succès : `paging: physmap aliases checked` (attendu
  par le scénario `boot`) ; sinon panique nommant l'alias et ses bits.
  Nouveau module `physmap` (accès aux tables par la projection physique,
  construit par un `unsafe fn new` au contrat documenté), réutilisé par
  la reprise en main.
- `silex-paging` : `translate` devient une fonction libre sur une racine
  quelconque et rend la taille de la feuille (`Translation`) ; nouvelle
  fonction pure `check_physmap_alias` et son erreur `AliasError`, testées
  sur l'hôte (alias correct, inscriptible, exécutable, de 2 Mio, absent,
  vers une autre trame, hors de l'espace d'adressage).
- `physmap_page` : une trame couverte par plusieurs plages du noyau qui se
  chevauchent n'est inscriptible que si toutes le sont (auparavant, la
  première trouvée décidait) ; tests de plages qui se chevauchent et d'une
  plage qui finit pile sur une frontière de 2 Mio.
- Manuel (sortie attendue, messages, séquence du noyau) et conception
  (§ 6.3) mis à jour.

## 0.0.32 — 2026-12-07 · « BootInfo : drapeaux entiers, en-tête lu avant toute référence »

- `BootInfo` (version 3) : le champ `truncated: bool` devient `flags: u32`
  (bit 0 `BOOT_INFO_TRUNCATED`, accesseur `is_truncated`) ; un chargeur
  d'une autre version pouvait y laisser un octet autre que 0 ou 1, valeur
  invalide pour un `bool` : comportement indéfini précisément dans le cas
  que la vérification de version doit attraper. Disposition inchangée
  (72 octets, `flags` au décalage 12), figée par les tests hôte avec tous
  les décalages et l'alignement.
- Noyau : `_start` reçoit un pointeur brut ; signature et version sont lues
  par deux lectures brutes (`is_valid_header`, fonction pure testée) avant
  qu'une référence `&BootInfo` n'existe ; pointeur nul ou mal aligné →
  `panic: invalid boot info: bad address`. Le commentaire du point
  d'entrée donne la vraie pile d'arrivée (`KERNEL_STACK_TOP - 8`).
- Chargeur : `flags` rempli par `boot_flags`. Conception (§ 6.3) et manuel
  (contrat `BootInfo`, messages) mis à jour.

## 0.0.31 — 2026-12-07 · « Chargement de la GDT sûr par construction »

- Noyau, `takeover::load_kernel_gdt` : le registre temporaire du bloc
  assembleur était déclaré `lateout` alors qu'il était écrit (adresse de
  reprise du retour lointain) avant la dernière lecture de l'entrée qui
  portait le sélecteur de données ; un allocateur de registres qui les
  aurait confondus aurait chargé `DS`/`SS` avec les bits bas d'une adresse
  de code (#GP sans IDT : triple faute). Le sélecteur de données est
  maintenant une constante (`const`) copiée dans le temporaire, déclaré
  `out`, juste avant les `mov` vers les registres de segment ; la seule
  entrée en registre (`pointer`) n'est lue que par `lgdt`. Le commentaire
  `SAFETY` explique pourquoi le bloc est juste pour toute attribution.
- Revue de tous les blocs `asm!` du noyau et du chargeur (même classe de
  défaut, options `nomem`, `nostack`, `preserves_flags`, `noreturn`) :
  aucun autre défaut.

## 0.0.30 — 2026-12-07 · « Manuel HTML »

- Manuel HTML dans `docs/manual/` : accueil, guides de l'utilisateur, de
  l'administrateur et du développeur, référence (messages, commandes,
  variables) ; pages statiques et une feuille de style, sans ressource
  externe. Le README y renvoie.

## 0.0.29 — 2026-12-07 · « Image refusée déchargée »

- Lancement d'un autre système : `LoadImage` passe par l'appel brut des
  services de démarrage, car `boot::load_image` (crate `uefi`) jette la
  poignée quand le firmware répond par une erreur ; avec
  `EFI_SECURITY_VIOLATION`, l'image est pourtant chargée et sa poignée
  créée : elle est maintenant déchargée (`UnloadImage`). Décision pure
  `load_image_outcome` (`Loaded`, `Refused`, `Failed`) dans
  `silex-bootmenu`, testée. Les scénarios `chainload` (image chargée) et
  `chainload-fail` (fichier absent) passent par ce nouvel appel ; le cas
  `EFI_SECURITY_VIOLATION` lui-même n'est pas reproductible sous QEMU sans
  Secure Boot (hors périmètre).

## 0.0.28 — 2026-12-07 · « Menu redessiné sobrement »

- Menu : le texte n'est plus recopié en entier à chaque seconde. Règle pure
  `redraw` (`silex-bootmenu`, testée) : premier affichage, autre sélection
  ou compte à rebours arrêté → menu entier ; seule la seconde change →
  ligne du compte à rebours seule (`render_countdown`) ; sinon rien.
  Toujours des lignes simples, sans séquence d'échappement. Le scénario
  `menu-default` admet désormais un seul titre `Silex boot menu`.
- Un événement clavier parasite (rien à lire) ne compte plus pour un tick :
  l'attente reprend sur la même minuterie jusqu'à son échéance.
- Décisions déplacées du chargeur vers `silex-bootmenu`, avec tests hôte :
  plafond des autres entrées (`MAX_OTHER_ENTRIES = MAX_ENTRIES - 1`),
  vue du menu (`Menu::view`), règle de réaffichage, encodage ASCII →
  UTF-16LE du chemin de secours du chargeur (`ascii_to_utf16le`).

## 0.0.27 — 2026-12-07 · « Partitions comparées selon UEFI »

- `silex-bootmenu` : `same_partition` compare deux nœuds « Hard Drive »
  selon la règle UEFI (numéro, début, taille, format de partition, type de
  signature, et signature : 16 octets pour un GUID, 4 premiers seulement
  pour MBR) au lieu de leurs octets bruts ; `matches_partition` s'en sert.
  Tests : nœud MBR ne différant que par les 12 octets inutilisés (même
  partition), nœud GPT différant par n'importe quel octet du GUID (autre
  partition), chaque autre champ, nœud tronqué.
- Reconnaissance du chargeur dans le menu (`OwnImage` : nœud de sa
  partition et chemin de son fichier) : une entrée n'est la sienne que si
  le fichier correspond ET qu'elle n'a pas de nœud « Hard Drive » ou que
  ce nœud désigne la même partition. Le `\EFI\BOOT\BOOTX64.EFI` d'un autre
  volume (chargeur de secours d'un autre système) n'est plus masqué. Tests
  hôte des cas même partition, autre volume, chemin complet, entrée sans
  partition, partition du chargeur inconnue.
- Disques clonés : le comportement « première partition qui correspond »
  est documenté (`expand_with_partition`, limites du README et de la
  conception).

## 0.0.26 — 2026-12-07 · « Scénario lent du chien de garde »

- Harnais : chaque envoi (`Input`) peut attendre un délai après son
  déclencheur (`after_waiting`), même si QEMU n'écrit plus rien ; un
  déclencheur vide est atteint dès l'envoi précédent (tests hôte).
- Scénarios : délai propre (`timeout`, le plus long des deux avec
  `SILEX_TEST_TIMEOUT`), drapeau `slow`, et `max_count` (texte autorisé au
  plus n fois) ; `cargo xtask test --slow` ne lance que les scénarios
  lents, `test` (et donc `check`) les exclut ; tout autre argument est une
  erreur.
- Scénario lent `watchdog` : une touche ignorée arrête le compte à rebours,
  330 s d'attente (au-delà des 5 minutes du chien de garde du firmware),
  puis `1` et `boot: ok`, code 33. QEMU tournant avec `-no-reboot`, une
  réinitialisation l'arrêterait : `boot: ok` manquerait ; une seule
  bannière `BdsDxe: starting` et au plus deux menus sont admis. Sans le
  désarmement du chien de garde par le menu, le scénario échoue au bout
  de 300 s (vérifié, non conservé).

## 0.0.25 — 2026-12-07 · « BootOrder de toute taille »

- `silex-bootmenu` : `read_growing` relit une variable qui a grandi entre
  l'annonce de sa taille et sa lecture (au plus `VARIABLE_READ_ATTEMPTS`
  = 4 lectures, jamais au-delà de `BOOT_ORDER_MAX_BYTES`), testé ; le
  chargeur l'utilise pour `BootOrder` au-delà de 128 identifiants au lieu
  d'abandonner en silence à la seconde lecture.
- `silex-testos` lit `BootOrder` quelle que soit sa taille, comme le
  chargeur (tampon alloué, relecture bornée), au lieu de 512 octets.
- Nouveau mode d'inscription `register-large-bootorder` et scénario
  `large-bootorder` : 300 entrées inactives (`Boot2000`…) précèdent
  `Boot0100` dans `BootOrder` ; le menu montre `Silex test OS` (lecture par
  tampon alloué, prouvée : le scénario échoue si elle est neutralisée),
  le lance, et testos constate `BootOrder` à plus de 300 identifiants.
  Des identifiants sans variable `Boot####` ne conviennent pas : OVMF les
  retire de `BootOrder` au démarrage suivant (309 identifiants écrits,
  9 relus).

## 0.0.24 — 2026-12-07 · « Lancement manqué, image revenue »

- Harnais : l'entrée d'un scénario devient une liste ordonnée de paires
  (déclencheur, texte) ; chaque texte part une fois, dès que son
  déclencheur apparaît dans la sortie reçue après l'envoi du précédent
  (tests hôte de l'ordre et d'un déclencheur vu trop tôt).
- `silex-testos` se compile avec ses propres fonctionnalités par scénario,
  peut manquer sur l'ESP vérifiée (`Testos { features, on_esp }`), et, avec
  `register-return`, inscrit les options `silex-testos-return` : lancé avec
  elles, il écrit `testos: started (options ok), returning` et rend la main.
- Chargeur : une image qui a démarré puis rendu la main n'est plus une
  erreur ; `boot: <entrée> returned` la distingue de
  `boot: error: cannot start <entrée>` (chargement ou démarrage refusé).
  Décision et texte dans `silex-bootmenu` (`Launch`, `start_image_outcome`,
  `write_launch_outcome`, testés) ; une image refusée par `StartImage`
  (`EFI_SECURITY_VIOLATION`) est déchargée.
- Nouveaux scénarios : `chainload-fail` (testos inscrit mais absent de
  l'ESP : `2`, l'erreur, puis `1` et `boot: ok`) et `returns` (testos rend
  la main : `boot: Silex test OS returned`, puis `1` et `boot: ok`).

## 0.0.23 — 2026-12-07 · « QEMU sans pagination à 5 niveaux, chemin sans KVM »

- Commande QEMU : `-cpu max,la57=off` (TCG) et `-cpu host,la57=off` (KVM) ;
  un firmware qui activerait la pagination à 5 niveaux, offerte par
  `-cpu max`, ferait échouer tous les scénarios sur une machine sans KVM
  (`unsupported paging mode`). Test hôte de la liste d'arguments.
- `SILEX_NO_KVM=1` impose TCG même quand `/dev/kvm` est utilisable (fonction
  pure `use_kvm`, testée ; toute autre valeur que vide, `0` ou `1` est une
  erreur explicite). Documenté dans le README. Toute la suite de scénarios
  passe sous TCG.
- Refus de la pagination à 5 niveaux non éprouvable avec l'OVMF installé
  (edk2-ovmf 202608) : même avec `-cpu max,la57=on` sous TCG, le firmware
  reste en 4 niveaux (`CR4 = 0x668`, bit 12 absent) et Silex démarre ; le
  scénario `la57` n'est donc pas ajouté (limite notée dans la conception).

## 0.0.22 — 2026-12-07 · « Carte mémoire et chemins d'erreur du chargeur »

- `silex-boot-info` : `memory_kind_from_uefi` (type UEFI brut et type
  propre au noyau → `MemoryKind`) remplace la conversion du chargeur ;
  tests hôte de chaque type UEFI (0 à 15), du type du noyau et de types
  inconnus (`Reserved`).
- Carte tronquée signalée : marge portée à 32 entrées (`region_capacity`),
  copie et normalisation par la fonction pure `fill_regions`, qui signale
  les entrées sans place ; nouveau champ `BootInfo::truncated` (dans le
  bourrage après `version` : taille inchangée, décalages épinglés par les
  tests), `BOOT_INFO_VERSION` passe à 2 ; le noyau affiche
  `memory: map truncated` sur sa propre ligne quand il est posé, ligne
  interdite dans le scénario `boot`.
- La projection physique s'arrête à la fin de la plus haute région de
  mémoire vive (`Usable`, `Loader`, `Kernel`, `AcpiReclaimable`, `AcpiNvs`)
  arrondie à 2 Mio (fonction pure `physmap_end`, testée) : les régions
  `Reserved` au-delà (MMIO) ne sont plus projetées.
- `LoadGuard` : tout ce que le chargeur alloue pour le noyau (racine et,
  en la parcourant, chaque table de la moitié haute ; segments et pile ;
  zone du `BootInfo`) est rendu au firmware si le chargement échoue ; le
  garde est abandonné au noyau juste avant la sortie des services de
  démarrage. Parcours pur `visit_tables` dans `silex-paging` (tables
  filles avant leur parente, feuilles jamais suivies), testé ; le scénario
  `lowhalf-segment` passe par ce chemin d'erreur.
- `IdentityTables` ne se construit plus que par `unsafe fn new()`, dont le
  contrat (projection identité, seules des tables de pages) rend sa
  méthode `table` sûre par construction.

## 0.0.21 — 2026-12-07 · « Segments du noyau contrôlés, raisons des refus de projection »

- `silex-elf` : nouvelle erreur `EntryOutsideCode` (« entry point outside
  executable segments ») quand le point d'entrée ne tombe dans aucun
  segment `PT_LOAD` exécutable, vérifiée par `parse` sans débordement ;
  tests hôte (entrée dans le texte, juste après, avant, absente, segment
  non `PT_LOAD`, haut de l'espace d'adressage).
- Chargeur : tout segment sous `KERNEL_BASE` est refusé avant allocation
  (il ferait parcourir au `Mapper` les tables recopiées du firmware), de
  même qu'un segment inscriptible et exécutable.
- `cannot map kernel` porte désormais sa raison :
  `boot: error: cannot map kernel: <raison>` (`segment below kernel base`,
  `writable and executable segment`, `too many kernel segments`, texte du
  `MapError`…) ; `MapError` de `silex-paging` reçoit un `Display`, testé.
- La pile du noyau est projetée `global`, comme ses segments.
- Banc de test : l'ESP d'un scénario est décrite par `KernelImage`
  (`Built`, `Garbage`, `LowerHalfSegment`) ; nouveau scénario
  `lowhalf-segment` dont le dernier segment `PT_LOAD` du noyau est déplacé
  à `0x400000` (fonction pure `move_last_load_segment`, testée) et qui
  attend `boot: error: cannot map kernel: segment below kernel base`.
- Spécification §6.3 : contrat du passage de relais (ce que le chargeur
  garantit, ce que le noyau fait en premier) ; le plan ne prévoit plus le
  retrait de la moitié basse « au jalon 1.2 ».

## 0.0.20 — 2026-12-07 · « Le noyau retire la moitié basse »

- Le noyau reprend la main dès son entrée (module `takeover`, seul lieu de
  son `unsafe` processeur) : GDT propre en lecture seule (nul, code 64 bits,
  données ; bits « accédé » déjà posés), `CS` rechargé par retour lointain
  et registres de données rechargés ; IDT vide (`lidt` de limite 0) —
  jusqu'au jalon 1.3, toute exception finit en triple faute ; entrées 0 à
  255 de la table racine (atteinte par la projection physique) mises à
  zéro, puis `CR3` rechargé (et `CR4.PGE` basculé s'il est actif) pour
  vider la TLB. La projection identité du firmware (RWX sous OVMF) ne
  survit plus au passage de relais.
- Après la ligne mémoire, le noyau relit la table racine et affiche
  `paging: lower half unmapped` seulement si la moitié basse est vide
  (panique sinon) ; le scénario `boot` exige cette ligne.
- Nouvelle fonctionnalité `selftest-lowhalf` et scénario `lowhalf` : le
  noyau lit un octet à `0x1000` ; la faute de page, sans IDT, finit en
  triple faute et QEMU (`-no-reboot`) s'arrête avec le code 0, épinglé
  (`EXIT_TRIPLE_FAULT`). `lowhalf: STILL MAPPED` et `boot: ok` y sont
  interdits.
- `silex-paging` : `LOWER_HALF_ENTRIES`, `clear_lower_half`,
  `lower_half_is_clear` et `root_from_cr3`, testés sur l'hôte ; le noyau
  dépend désormais de `silex-paging` (crate interne, aucune dépendance
  tierce).

## 0.0.19 — 2026-12-07 · « Projection physique sans alias inscriptible du noyau »

- La projection de toute la mémoire physique à `PHYS_OFFSET` ne donne plus
  d'alias inscriptible du texte et des données constantes du noyau : un bloc
  de 2 Mio qui contient une trame du noyau (segment ou pile) est projeté en
  pages de 4 Kio, et une trame du noyau n'y est inscriptible que si son
  segment l'est ; les autres blocs restent des pages de 2 Mio. Toute la
  projection reste non exécutable.
- Décision pure `physmap_page` (et type `KernelRange`) dans `silex-paging`,
  testée sur l'hôte : bloc sans trame du noyau, trames en lecture seule ou
  inscriptibles, plage à cheval sur deux blocs, plusieurs plages, plages
  vides ou en haut de l'espace physique.
- Le chargeur relève la plage physique de chaque segment non vide et de la
  pile (16 plages au plus, sinon `cannot map kernel`).

## 0.0.18 — 2026-12-07 · « Menu de démarrage : chemins courts, chien de garde, sélection visible »

- Entrées en forme courte (`HD(...)/Fichier`, écrites par Windows et
  `efibootmgr`) : le chargeur cherche la partition (porteuse d'un système de
  fichiers) dont le nœud « Hard Drive » est identique et développe le chemin
  avant `LoadImage` (tampon de 2 Kio sur la pile). Sans partition
  correspondante : `boot: error: cannot start <description>` et retour au
  menu. Les chemins complets fonctionnent comme avant.
- `silex-bootmenu` : `is_short_form`, `hard_drive_node`, `matches_partition`,
  `expand_short_form` (sans allocation, arithmétique contrôlée, nouvelles
  erreurs `NotShortForm`, `NoMatchingPartition`, `BufferTooSmall`) et
  `boot_order_ids` (identifiants de `BootOrder` sans doublon, octet final
  isolé ignoré), testés sur l'hôte.
- Chien de garde UEFI : désarmé dès que le menu s'affiche (le menu sans
  compte à rebours attend indéfiniment), réarmé à 5 minutes avant
  `StartImage`, désarmé au retour de l'image ; un échec est ignoré.
- Menu : l'entrée sélectionnée est précédée de `> `, les autres de deux
  espaces.
- Correctif : un `BootOrder` plus grand que le tampon sur la pile n'efface
  plus tous les autres systèmes ; il est relu dans un tampon alloué de la
  taille annoncée (jusqu'à 128 Kio). Un identifiant répété ne donne plus
  deux lignes.
- `silex-testos` inscrit `Boot0100` en forme courte avec les données
  optionnelles `silex-testos` et vérifie ses options de chargement
  (`testos: started (options ok)` / `(options MISSING)`) ; il tronque un
  `BootOrder` de longueur impaire et n'y ajoute pas `0x0100` deux fois. Le
  scénario `chainload` attend `testos: started (options ok)` : développement
  du chemin court et transmission des options sont prouvés sous QEMU.
- Correctif (harnais) : si l'écriture sur l'entrée de QEMU échoue, le
  processus est tué et l'erreur contient la sortie recueillie, au lieu de
  laisser QEMU tourner.

## 0.0.17 — 2026-12-07 · « Menu de démarrage : Silex lance les autres systèmes connus du firmware »

- Le chargeur lit `BootOrder` puis chaque `Boot####` avant de charger le
  noyau, et garde les autres systèmes amorçables (au plus 8) ; une entrée
  illisible, trop grande ou mal formée est ignorée. Sans autre système :
  aucun menu, aucune attente, démarrage de Silex comme avant.
- Menu `Silex boot menu` en lignes simples sur la console, réaffiché à chaque
  changement de sélection ou de seconde, compte à rebours de 3 s vers Silex ;
  chiffres, Entrée et flèches haut/bas. Choisir un autre système le lance par
  `LoadImage`/`StartImage` avec ses données optionnelles comme options de
  chargement ; en cas d'échec ou de retour : `boot: error: cannot start
  <description>` et retour au menu, compte à rebours arrêté.
- `silex-bootmenu` : traduction des touches UEFI (`key_from_uefi`), menu sans
  compte à rebours (`Menu::without_countdown`), texte du menu
  (`render_menu`), nom des variables `Boot####` (`boot_variable_name`), le
  tout testé sur l'hôte.
- Nouvelle application UEFI de test `silex-testos` (`test/testos`, hors
  `default-members`) : inscrit `Boot0100` (`Silex test OS`,
  `\EFI\testos\testos.efi`) et l'ajoute à `BootOrder`, ou annonce
  `testos: started` ; arrête QEMU par `isa-debug-exit`.
- Harnais : scénarios `menu-default` (démarrage de Silex au bout du compte à
  rebours) et `chainload` (touche `2` envoyée sur la console série, lancement
  de `silex-testos`). Les scénarios `register_testos` font une exécution
  d'inscription vérifiée puis l'exécution vérifiée, avec le même fichier de
  variables et des ESP distinctes (`target/esp/<scénario>/register|run`).
- Harnais : textes interdits par scénario (`forbids`) — `boot` refuse
  `Silex boot menu`, `chainload` refuse `boot: ok` ; `run_with_timeout`
  écrit un texte sur l'entrée de QEMU après un déclencheur.
- `cargo xtask check` : nouvelle étape `clippy-testos` (huit étapes).
- Correctif : sur délai dépassé, la fin de la sortie du processus tué
  (lignes en file et ligne inachevée) est désormais recueillie avant le
  rapport d'échec.
- Correctif : la copie des variables OVMF remplace l'ancienne copie et est
  rendue inscriptible (elle héritait des droits du modèle installé : un
  modèle en lecture seule donnait une copie inutilisable par QEMU et
  impossible à remplacer).

## 0.0.16 — 2026-12-07 · « Filtre des entrées durci »

- `file_path_of` coupe le chemin au premier zéro UTF-16 aligné, comme le
  micrologiciel : une entrée propre au chargeur ne se déguise plus en autre
  système avec `00 00` + octets parasites.
- La comparaison avec le chemin du chargeur exige une longueur paire : un
  chemin de longueur impaire n'est égal à rien.
- Tests : alignement du terminateur de description (preuve par balayage
  octet par octet), repliement ASCII seul (signe Kelvin non replié), touche
  ignorée qui arrête quand même le compte à rebours.

## 0.0.15 — 2026-12-07 · « Logique du menu de démarrage »

- Nouvelle bibliothèque `silex-bootmenu` (`lib/bootmenu`, `no_std`,
  `forbid(unsafe_code)`), testée sur l'hôte et vérifiée sous Miri.
- `parse_load_option` lit une `EFI_LOAD_OPTION` (variable `Boot####`) :
  attributs actif/caché, description UTF-16LE, liste de nœuds de chemin
  validée (`TooShort`, `UnterminatedDescription`, `DevicePathOutOfBounds`,
  `MalformedDevicePath`), données optionnelles.
- `file_path_of` extrait le chemin du dernier nœud « Media / File Path » ;
  `is_bootable_entry` retient les entrées actives, visibles, désignant un
  fichier autre que celui du chargeur (comparaison insensible à la casse
  ASCII) ; `description_to_ascii` convertit la description pour l'affichage.
- `Menu` : machine à états du menu (entrée 0 = Silex, flèches, touche chiffre,
  `Enter`, compte à rebours de 3 s arrêté par toute touche, secondes
  restantes arrondies au supérieur).

## 0.0.14 — 2026-12-07 · « Pagination à 5 niveaux refusée »

- `silex-paging` : `CR4_LA57` et `uses_five_level_paging(cr4)`, prédicat pur
  testé sur l'hôte.
- Chargeur : lit `CR4` avant de construire la nouvelle racine ; un firmware
  en pagination à 5 niveaux (`CR4.LA57`) donne
  `boot: error: unsupported paging mode` au lieu d'une faute à la bascule de
  `CR3`.
- Chargeur : fin de chaque entrée de la carte UEFI calculée directement, en
  arithmétique saturée ; doc et justification `SAFETY` d'`IdentityTables`
  précisées (trames de tables de pages sous la projection identité).
- Noyau : `panic!("invalid boot info: null regions")` si `regions_ptr` est nul
  alors que `regions_len` ne l'est pas ; le commentaire `SAFETY` présente le
  tableau des régions comme un contrat du chargeur (`is_valid` ne contrôle
  que la signature et la version).

## 0.0.13 — 2026-12-07 · « Chargeur UEFI »

- Nouvelle crate `silex-boot` (`boot/`, cible `x86_64-unknown-uefi`, seule
  dépendance tierce : `uefi` 0.42.0 sans fonctionnalité) ; membre de l'espace
  de travail mais pas de `default-members`. Silex démarre pour la première
  fois : les scénarios QEMU `boot`, `panic` et `corrupt-kernel` passent.
- Lecture de `\silex\kernel.elf` sur le volume de démarrage, validation par
  `silex-elf` ; en cas d'échec, `boot: error: <raison>` sur la console UEFI
  (`kernel not found`, `cannot read kernel`, texte de l'erreur ELF,
  `out of memory`, `cannot map kernel`) et retour `LOAD_ERROR`.
- Segments copiés dans des pages d'un type UEFI propre au noyau
  (`0x80000000`, signalé `Kernel`), reste mis à zéro jusqu'à la fin de la
  dernière page (`.bss`) ; fin de segment vérifiée en arithmétique contrôlée.
- Tables de pages neuves en mémoire `LOADER_DATA` : moitié basse recopiée du
  firmware, segments du noyau en pages de 4 Kio avec leurs permissions
  (`global`), pile de 16 pages RW NX sous `KERNEL_STACK_TOP` avec page de
  garde, toute la mémoire physique à `PHYS_OFFSET` en pages de 2 Mio RW NX.
- Tampon GOP (ouvert sans exclusivité) et RSDP ACPI 2.0 relevés ; `BootInfo`
  et tableau des régions (entrées de la carte + 8) réservés avant la sortie
  des services de démarrage ; carte UEFI convertie puis normalisée.
- Passage de relais en un seul bloc `asm!` : `cli`, `EFER.NXE`, `CR0.WP`,
  `CR3`, `rsp = KERNEL_STACK_TOP`, adresse de retour nulle empilée,
  `rdi = BootInfo` (projection physique), saut au point d'entrée.
- `docs/dependencies.md` : `uefi`, sa raison et ses dépendances transitives.

## 0.0.12 — 2026-12-07 · « Noyau minimal »

- Nouvelle crate `silex-kernel` (`kernel/`, `no_std`, `no_main`, sans
  dépendance tierce) : point d'entrée `extern "sysv64" fn _start(&'static
  BootInfo) -> !` ; affiche `silex <version>`, `memory: <n> MiB usable` et
  `boot: ok` sur COM1, puis écrit `0x10` sur le port `0xf4` (arrêt de QEMU).
- `BootInfo` invalide → `panic!("invalid boot info")` ; fonctionnalité
  `selftest-panic` → `panic!("selftest")` après la bannière. Le gestionnaire
  de panique écrit `panic: <message>` puis `  at <fichier>:<ligne>`, écrit
  `0x11` sur `0xf4` et boucle sur `hlt`.
- Ports d'E/S réels (`X86Ports`, `in`/`out`), console série derrière un verrou
  tournant maison, macro `println!`.
- Édition de liens : modèle de relocalisation statique pour
  `x86_64-unknown-none` (ELF `ET_EXEC`), script `kernel/linker.ld` à
  `0xFFFFFFFF80000000`, trois segments alignés sur 4 Kio (texte RX, données
  constantes R, données + bss RW).
- `panic = "abort"` dans les profils `dev` et `release` de l'espace de
  travail (le noyau est aussi vérifié par clippy sur l'hôte).
- `kernel` est membre de l'espace de travail mais pas de `default-members`.
- Test `xtask` `kernel_elf_is_well_formed` : compile le noyau et vérifie son
  ELF (exécutable, point d'entrée et segments dans la moitié haute, aucun
  segment à la fois inscriptible et exécutable).

## 0.0.11 — 2026-12-07 · « Banc de test QEMU »

- `xtask` gagne les commandes `build`, `run`, `test` et `dist` : compilation
  du chargeur et du noyau en `--release`, assemblage de l'ESP
  (`target/esp/<scénario>`), lancement de QEMU, archive
  `target/dist/silex-<version>-esp.tar.gz`.
- Modules `ovmf` (localisation d'OVMF, `SILEX_OVMF_CODE` / `SILEX_OVMF_VARS`),
  `qemu` (constructeur de ligne de commande), `runner` (délai, lecture de la
  sortie série en continu, processus toujours tué et attendu), `scenario`
  (scénarios `boot`, `panic`, `corrupt-kernel`, vérification ordonnée de la
  sortie, panique inattendue) et `build`.
- KVM utilisé quand `/dev/kvm` est inscriptible ; délai de 60 s, modifiable par
  `SILEX_TEST_TIMEOUT`.
- `cargo xtask check` ajoute `clippy-kernel`, `clippy-boot` et `qemu-test`
  uniquement lorsque `kernel/` et `boot/` existent tous deux.
- `cargo xtask test` échoue tant que les crates noyau et chargeur n'existent
  pas (tâches suivantes).

## 0.0.10 — 2026-12-07 · « Pilote UART générique pour la sortie série »

- Nouvelle crate `silex-uart16550` (`lib/uart16550`, `no_std`, sans `unsafe`) :
  trait `PortIo`, constante `COM1` et `Uart<P: PortIo>` (115200 8N1, FIFO
  activée, interruptions coupées) ; `write_byte` attend le bit « émetteur
  vide » ; implémente `core::fmt::Write` avec `\n` émis comme `\r\n`.
- Testable sur l'hôte grâce à un double de ports d'E/S.
- Test ajouté dans `silex-paging` : `raw_entries_match_the_x86_64_layout`
  vérifie le contenu brut des tables (entrées intermédiaires, feuille 4 Kio
  avec NX, feuille 2 Mio avec bits huge et global) sans passer par `translate`.

## 0.0.9 — 2026-12-07 · « Adresses typées et construction des tables de pages »

- Nouvelle crate `silex-paging` (`lib/paging`, `no_std`, sans `unsafe`) :
  `PhysAddr`, `VirtAddr` (canonique, sinon `NonCanonical`), `PageFlags`,
  `PageSize` (4 Kio, 2 Mio).
- `Mapper` générique sur `FrameAllocator` et `TableAccess`, donc testable sur
  l'hôte : `map`, `map_range` et `translate`. Tables intermédiaires mises à zéro,
  présentes et inscriptibles (+ utilisateur si demandé) ; bit NX sur les pages
  non exécutables ; pages inscriptibles et exécutables refusées.
- Erreurs typées `MapError` : `OutOfFrames`, `AlreadyMapped` (y compris conflit
  avec une page de 2 Mio), `Misaligned` (adresses, longueur, débordement),
  `WritableExecutable`. Rien n'est alloué sur une erreur de validation.

## 0.0.8 — 2026-12-07 · « Carte mémoire déterministe »

- `normalize` : supprime les entrées vides, trie par `(début, nature)`, ne
  fusionne que les régions exactement adjacentes de même nature ; les
  chevauchements sont laissés tels quels (documenté, à la charge de l'appelant).
- Tests de mise en page partagée : tailles de `BootInfo` et `FramebufferInfo`,
  discriminants, signature « SILEX_BI ».
- `MemoryRegion::len_bytes` factorise le calcul de taille saturant.
- README : ligne d'état générique, qui n'énumère plus les crates.

## 0.0.7 — 2026-12-07 · « Contrat de démarrage entre chargeur et noyau »

- Nouvelle crate `silex-boot-info` (`lib/boot-info`, `no_std`, sans `unsafe`) :
  structure `BootInfo` (`repr(C)`, signature et version), liste de régions
  mémoire (`MemoryRegion`, `MemoryKind`), `FramebufferInfo` et constantes
  d'adresses fixes (`KERNEL_BASE`, `PHYS_OFFSET`, pile du noyau, `PAGE_SIZE`).
- Fonctions `usable_bytes`, `normalize` (tri et fusion en place) et
  `highest_address` ; arithmétique saturante, aucune panique sur débordement.
- `cargo xtask check` : chaque étape lancée reçoit `Stdio::null()` en entrée
  standard, ce qui évite le blocage de Miri sur un terminal interactif.

## 0.0.6 — 2026-12-07 · « Lecture des exécutables ELF64 »

- Nouvelle crate `silex-elf` (`lib/elf`, `no_std`, sans `unsafe`) : lecture d'un
  exécutable ELF64 x86-64 petit-boutiste de type `ET_EXEC`, point d'entrée et
  segments `PT_LOAD` (adresse, taille en mémoire, données, permissions).
- Erreurs typées `ElfError` avec `Display` en anglais, réutilisable par le
  chargeur ; aucune indexation ni arithmétique d'offset pouvant paniquer.
- Premier passage réel de l'étape Miri de `cargo xtask check`.

## 0.0.5 — 2026-12-07 · « Miri au bon endroit »

- `cargo xtask check` : les paquets testés sous Miri sont nommés
  `silex-<dossier>` (et non le nom du dossier) ; la liste des étapes est une
  fonction pure des dossiers `lib/*`, testée.
- `lib/` est résolu depuis la racine de l'espace de travail, pas depuis le
  dossier courant ; l'étape Miri est sautée quand la liste est vide.
- README : état corrigé (le code de l'espace de travail existe).

## 0.0.4 — 2026-12-07 · « Espace de travail »

- Espace de travail Cargo (résolveur 3, édition 2024, Rust 1.96.0 figé) avec
  lints `unsafe` au niveau de l'espace de travail.
- Commande `cargo xtask check` : formatage, clippy, tests, puis Miri sur les
  crates `lib/*` (étape sautée tant qu'il n'y en a aucune), nightly figé.
- `docs/dependencies.md` : aucune dépendance tierce, raison du nightly Miri.

## 0.0.3 — 2026-12-07 · « Cohabiter »

- Conception : le chargeur doit pouvoir lancer les autres systèmes présents
  sur la machine (entrées de démarrage UEFI, menu texte, passage de relais
  par `LoadImage` / `StartImage`).
- Plan du jalon 1.1 : deux tâches ajoutées (logique du menu, intégration et
  scénarios QEMU), renumérotation des versions.

## 0.0.2 — 2026-12-07 · « Plan du jalon 1.1 »

- Plan d'implémentation du jalon 1.1 : espace de travail, chargeur UEFI,
  noyau minimal sur port série, banc de test QEMU, CI et publication.
- Conception : patrons de conception retenus, décisions de nom, de licence et
  de dépôt public.

## 0.0.1 — 2026-12-07 · « Première pierre »

- Document de conception : architecture d'ensemble (micro-noyau à capacités),
  feuille de route en six étapes, détail de l'étape 1 (noyau) en huit jalons.
- README, double licence MIT + Apache-2.0.
