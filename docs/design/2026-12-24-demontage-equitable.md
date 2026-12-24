# Démontage équitable : tourniquet par l'arbre des processus (0.36.0)

Constat B1 de l'audit indépendant du 24 décembre 2026. La liste de
démontage était une file unique, servie à `REAP_STEP` = 64 unités par
battement quand aucun cœur ne se repose. Un processus qui crée et tue des
enfants vides en boucle (environ 776 unités chacun) faisait attendre la
mort de tout autre processus derrière son arriéré. Essai rouge : un témoin
met 13 battements à mourir seul, et 2 434 derrière 200 enfants tués.

## Ce qui est servi

Le travail des processus est rangé dans l'arbre des **créateurs** : chaque
processus sous celui qui l'a créé et qui paie son enregistrement (`OWNER`).
Il y a deux sortes de travail :

- le démontage d'un mourant ;
- la libération d'une mémoire anonyme morte, rangée sous le processus qui
  la paie.

Les trois autres genres de la liste (révocation, congé d'un `Endpoint`,
orphelines) restent servis à tour de rôle avec ce travail, comme avant.

Un nœud est **actif** quand il a du travail propre (son démontage, ou ses
mémoires en libération) ou un enfant actif. Chaque nœud actif autre que la
racine est rangé **une fois** dans la file de son créateur. Les champs sont
fixes dans l'enregistrement du processus : tête et queue de sa file,
précédent et suivant dans la file du créateur, tête et queue de ses mémoires
mortes, profondeur, nombre d'enfants actifs dans sa file, et nombre
d'enfants servis depuis le dernier service de son travail propre.

Ranger un processus ne demande donc jamais d'allocation. Un mourant ne
peut pas échouer à être rangé.

Un **tour** se déroule ainsi :

1. Descente depuis la racine. À chaque nœud, le travail propre est choisi
   s'il existe et que la file est vide, ou que tous les enfants actifs
   ont eu leur tour depuis le sien. Sinon, la descente passe par la tête de
   la file, qui va aussitôt en queue. Le travail propre est ainsi un client
   de plus dans le tourniquet.
2. Le processus choisi est servi, une unité à la fois, jusqu'à la fin de son
   travail propre ou de l'appel à `reap`, donc `REAP_STEP` = 64 unités au
   plus. Un démontage qui attend un fil d'un autre cœur rend son tour.
3. S'il n'a plus de travail, il quitte la file de son créateur, et ainsi de
   suite pour chaque nœud devenu inactif au-dessus de lui.

Rien n'est gardé d'un appel à l'autre : le processus choisi peut disparaître
entre deux.

La première rédaction redescendait à chaque unité. Le démontage restait
linéaire en nombre de poignées, mais chaque unité payait tout le chemin :
2,5 fois le temps de la 0.35.0 pour un enfant direct de la racine, et
jusqu'à 63 fois les accès mémoire du travail nu à la profondeur 16. L'essai
`the_cost_of_a_teardown_is_that_of_its_units` compte les accès et borne le
total à deux fois le travail nu.

## Profondeur bornée

`process_create` refuse un enfant plus profond que
`MAX_TREE_DEPTH` = 16 sous la racine, avec `QuotaExceeded`. Avant, aucune
borne n'existait.

Le créateur d'un processus ne change jamais : la profondeur fixée à la
création reste exacte. La descente visite donc au plus 17 nœuds par
tour. Aucune boucle ne dépend d'un nombre choisi par un programme.

Au-delà de la borne, cas impossible si la création est bornée, le nœud
le plus profond est servi comme un seul client : son travail propre
seulement. Le cas est vérifié par une affirmation de débogage.

## Propriété

Soit un nœud N qui a m clients actifs : ses enfants actifs, plus son
travail propre s'il en a. Parmi m tours consécutifs qui passent par
N, chaque client en reçoit au moins un. La file tourne, et le travail
propre passe une fois par tour complet des enfants.

Le travail propre de N et chacun de ses enfants actifs reçoivent donc au
moins 1/m des tours qui passent par N, à un client près quand un enfant
devient actif en cours de tour.

Par récurrence le long du chemin racine → … → W, un témoin W reçoit au
moins un tour sur Π mᵢ, où mᵢ est le nombre de clients actifs au niveau i de
son chemin. Un tour lui donne `REAP_STEP` unités, ou ce qui lui reste. Si son
travail propre compte w unités, son démontage finit donc en au plus
⌈w / 64⌉ · Π mᵢ tours, auxquels s'ajoute le partage avec les trois autres
genres : ils alternent unité par unité avec le tour en cours, un facteur 4
au plus.

Cette borne ne dépend que de la taille de W et du nombre de frères actifs
le long de son chemin. Elle ne dépend pas de l'arriéré d'un frère :
1 000 enfants tués par A ne comptent que pour un client, A, au niveau de
A.

Pour un service de `init` qui meurt pendant qu'une application tue en
boucle, m vaut 2 au niveau de `init` (le service, le sous-arbre du
lanceur), plus les autres services en train de mourir.

## Pourquoi les créateurs et non les parents

À la mort d'un processus, ses enfants sont rattachés à son parent. Une
première écriture suivait ces parents. Un arbre de 2 041 processus tué
d'un coup s'aplatissait alors sous la racine pendant son propre
démontage : 2 041 clients au lieu d'un, et un témoin qui attendait
23 278 battements au lieu de 13. L'arbre des créateurs, lui, ne bouge pas.

Le nœud d'un créateur existe tant qu'il a un descendant à servir :

- il ne passe pas à `Dead` tant qu'une fin qu'il a payée est en cours
  (`P_ENDING`) ;
- mort, son enregistrement reste tant que son compte tient quelque chose,
  donc tant qu'un enfant qu'il a créé lui est débité.

Quand un nœud meurt, il reste dans la file de son créateur, avec un
travail propre en plus. Le rattachement de ses enfants ne touche à aucune
file. L'essai de propriété vérifie, sur des arbres tirés au hasard, que
rien n'est perdu ni rangé deux fois.

## Recréer plus vite qu'on ne démonte (0.35.0)

Depuis la 0.35.0, un mourant rend aussitôt à son parent le quota qu'il
n'emploie pas (`shed`). Ce qu'il tient encore (pages, tables,
enregistrements) reste débité à son compte, donc au compte du parent,
jusqu'à son démontage.

Un parent qui recrée en boucle ne peut donc pas dépasser sa propre
limite en mémoire réelle : il reçoit `QuotaExceeded`, vérifié par un essai.
Aucun `Busy` n'est ajouté.

## Multi-cœur

La file vit sous le verrou du noyau, comme la liste qu'elle remplace. Un
appel à `reap` y ajoute une descente de 17 nœuds au plus par tour.

Le démontage qui attend un fil tournant sur un autre cœur ne compte pas
comme un progrès, comme avant : le nœud passe en queue et la descente
suivante en sert un autre. Les scénarios de passage à l'échelle sont
rejoués.

## Écarté : faire payer le démontage au tueur

`process_kill`, `object_destroy` ou `process_create` auraient servi le
démontage de leurs propres morts sur le temps de l'appelant.

Écarté pour trois raisons :

- un mourant qui finit seul (sortie, faute) n'a pas de tueur à faire
  payer ;
- l'appel doit rester court sous le verrou du noyau ; un démontage de
  plusieurs millions d'unités s'y étalerait sur autant d'appels que le
  tueur voudrait bien faire, et un tueur hostile n'en fait aucun ;
- le travail resterait dans une file commune, donc l'arriéré non servi
  ferait encore attendre les autres.

Le partage par l'arbre borne le délai des autres sans demander rien à
personne.
