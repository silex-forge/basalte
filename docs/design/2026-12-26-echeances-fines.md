# Des échéances plus fines que le battement (0.39.0)

Demande B-BATTEMENT de l'assemblage de Silex. Les échéances (attentes,
pauses, appels bornés) étaient servies au battement de 10 ms : un appel
borné à 5 ms rendait la main après 5 à 23 ms, une pause de quelques
microsecondes coûtait un battement entier.

## Ce qui est garanti

- **Jamais en avance.** L'échéance est arrondie au-dessus à 10 µs
  (`FINE_NS`) et n'est servie que si l'horloge monotone l'a atteinte. Une
  interruption partie trop tôt ne sert rien et réarme la minuterie.
- **Retard du service.** Au plus 10 µs d'arrondi, puis la prise de
  l'interruption, qu'une section du noyau, bornée, peut retarder. Sur un
  cœur qui exécute un fil, s'y ajoute le repos ci-dessous si une
  interruption d'échéance vient d'avoir lieu : 50 µs en général, 300 au
  plus.
- **Réveillé n'est pas élu.** Le fil échu devient prêt. Il prend la main à un
  fil moins prioritaire tout de suite ; dans sa propre bande, il attend un
  cœur libre ou le battement, comme pour tout réveil.
- **Une foule échue à la fois** est servie par pas de 64 (`WAKE_STEP`), les
  plus anciennes d'abord : `n` échéances retardent la dernière de `n / 64`
  services. **L'ordre suit l'heure, pas la bande** : un programme de la bande
  des applications dont 4 096 fils arrivent à échéance juste avant celle d'un
  service la retarde de 64 passes, soit 3 à 19 ms sur un cœur occupé (repos
  de 50 à 300 µs entre deux passes). Les quotas de fils bornent `n`.
- **Sur un cœur qui ne le permet pas**, rien de tout cela : voir « Repli ».

Le battement reste à 10 ms : tourniquet, budgets, pas du démontage,
étranglement des interruptions. Une interruption d'échéance ne fait rien de
tout cela et n'est comptée dans aucune statistique de battements.

## Comment

**Minuterie.** Après le contrôle de démarrage, la minuterie de l'APIC local
passe en mode « une fois ». Chaque cœur l'arme au plus tôt de son prochain
battement et de l'échéance qui lui est confiée. Son gestionnaire la réarme
toujours au prochain battement, sans verrou : un cœur ne reste jamais sans
minuterie.

L'échéance au TSC (`IA32_TSC_DEADLINE`) éviterait une conversion, mais
n'existe pas partout : il faudrait un chemin de plus, moins essayé.

**Étage fin.** La roue compte en battements. Elle garde ce rôle, avec deux
battements d'avance (`FINE_AHEAD`) : les échéances du battement présent et
des deux suivants sont dans 3 000 cases de 10 µs (`basalte_sched::Fine`),
avec une table de bits. Inscrire, retirer et trouver la prochaine échéance
sont en temps constant, quel que soit le nombre de fils.

**Qui s'arme.** La roue est commune à tous les cœurs. Avant de rendre la main
à un fil ou de se reposer, un cœur lit la prochaine échéance
(`Kernel::next_event`) et s'arme pour elle, sauf si un autre a déjà une
interruption **d'échéance** armée pour elle ou avant, et n'est pas en retard
de plus de 50 µs pour la prendre (`basalte_sched::covers`). Le simple
battement d'un autre cœur ne compte pas. Sans échéance proche, rien n'est
armé : au repos, il n'y a pas une interruption de plus qu'avant.

**Filets.**

- Le battement de chaque cœur sert toute échéance passée, quel que soit le
  cœur qui s'en chargeait : un cœur retenu la retarde d'un battement au
  plus. Deux exceptions : il est seul, ou il est retenu alors qu'il tient le
  verrou du noyau, que tous attendent ; elle attend alors son retour.
- Une minuterie périodique repart seule, une minuterie « une fois » non. À
  chaque battement et à chaque réveil, un cœur envoie donc le vecteur de la
  minuterie à ceux qui n'ont pas battu depuis plus de deux battements
  (`smp::revive`) ; leur gestionnaire les réarme. Sur un seul cœur, ce filet
  n'existe pas : une interruption perdue y arrêterait la minuterie. Aucun
  chemin qui la perde n'est connu.

## Repli

Chaque cœur choisit au démarrage. Il ne sert les échéances fines que si :

1. sa minuterie bat aussi au repos profond (ARAT, `CPUID.06H:EAX[2]`) ;
2. son TSC est invariant (`CPUID.80000007H:EDX[8]`) : il sert à compter les
   battements et à armer les échéances ;
3. sa minuterie « une fois » est partie deux fois de suite, à 1 ms, attendue
   200 ms au plus en boucle active.

Sinon il garde la minuterie **périodique** de 10 ms, comme jusqu'en 0.38.1 :
même mode, même compte, aucun réarmement. Une échéance inscrite depuis ce
cœur attend alors un battement, ou le passage d'un cœur qui sert les fines.
Le noyau le dit en une ligne au démarrage : `timer: fine deadlines: yes`, ou
`no on <n> of <m> cpus`, avec les trois raisons comptées.

Aucune attente nouvelle du démarrage n'est sans borne, et aucune ne panique :
essai de 200 ms par départ, attente du choix des autres cœurs de 2 s.
L'étalonnage impossible, lui, panique, comme déjà en 0.38.1 (`timer:
calibration failed`) : sans lui, le battement périodique non plus n'aurait
pas de compte.

QEMU cache le TSC invariant sous KVM ; il faut `-cpu host,+invtsc` pour avoir
les échéances fines. L'émulation (TCG) ne sait pas l'offrir : le noyau s'y
tient au battement.

## Invariants

1. Sous le verrou, rendu par un cœur qui va exécuter un fil, se reposer ou
   ouvrir une fenêtre d'interruption entre deux tours de l'élection :
   si une échéance est inscrite dans l'étage fin, un cœur a une interruption
   armée au plus tard à cette échéance, ou au bout de son repos (si ce cœur,
   ou un autre, sert les échéances fines).
2. Le gestionnaire efface l'échéance armée par le cœur (`EVENT`) avant que ce cœur
   ne prenne le verrou pour servir. Un autre cœur qui lit l'ancienne valeur
   sait donc que le service viendra ; s'il la lit effacée, il s'arme
   lui-même. Aucun ordre des deux ne perd l'échéance.
3. L'étage fin ne porte jamais plus de trois battements : la roue n'avance que
   si toutes les échéances passées de l'étage fin sont servies. Une case ne
   contient donc qu'une échéance (à 10 µs près).
4. Une échéance d'un battement `T` est dans l'étage fin avant le début de
   `T` : un service pendant `T - 2`, ou à défaut pendant `T - 1`, l'y a mise.
   Un seul des deux peut manquer à un cœur à l'heure, dont les battements
   tombent 156 µs plus tôt ou un peu plus tard que leur cadence.
5. Le passage direct (chemin rapide des messages) n'est pris que si rien
   n'est dû à l'instant présent, étage fin compris.
6. En service, le noyau ne prend la minuterie qu'à deux endroits : depuis
   l'anneau 3, et dans la boucle de `run_next`, qui sert les échéances et se
   réarme à chaque tour. Partout ailleurs les interruptions sont masquées,
   attente d'un verrou comprise ; l'interruption reste en attente. Les
   permettre ailleurs sans servir ensuite laisserait une échéance attendre le
   battement suivant.
7. L'heure d'un armement et l'instant dont il part viennent d'une seule
   lecture du TSC ; le décompte écrit trop tard est refait.

## Abus

Un programme peut armer sans cesse des échéances très proches. Deux bornes :

- **Repos.** Sur un cœur qui exécute un fil, l'interruption d'échéance
  suivante attend au moins 50 µs, et trois fois la durée du service
  précédent (`event_rest`) : le fil interrompu garde les trois quarts du
  temps. Le repos s'arrête à 300 µs. Le service est borné (64 réveils) ; s'il
  dure plus de 100 µs, c'est le plus souvent que l'hôte a suspendu le cœur,
  et tripler cette durée retardait les échéances de plusieurs millisecondes.
  Sur une machine où 64 réveils prendraient vraiment plus de 100 µs, la part
  du fil descendrait sous les trois quarts.
- **Service borné.** 64 réveils par interruption.

Ces bornes portent sur les interruptions, pas sur la priorité : des fils plus
urgents qui se relaient (l'un échoit pendant que l'autre tourne) occupent un
cœur devant un moins urgent, comme s'ils calculaient. Seul un budget de
processeur les borne.

Une interruption partie trop tôt n'impose pas de repos : elle n'a rien servi.
Le temps du service n'est compté ni au fil interrompu ni au budget de son
groupe : il ne l'a pas demandé. Il n'apparaît donc dans le temps d'aucun
processus. Un cœur au repos n'a pas de plancher : il ne prend rien à
personne, sauf le verrou du noyau, comme le ferait une boucle d'appels.

## Ce que les essais exigent

`deadline-lag` et `deadline-lag-smp4` : 1 000 échéances de 5 µs à 5 ms et 60
de 11 à 60 ms, au repos, puis tous les cœurs pris par un calcul moins
prioritaire.

- **Aucune en avance**, sans tolérance.
- **Aucune perdue**, sans tolérance. L'horloge ne distingue pas une échéance
  oubliée d'un hôte chargé ; le noyau, si. Quand le battement ou le réveil
  d'un cœur trouve une échéance passée de plus de 1 ms, il cherche un cœur
  retenu pendant ce temps : interruption armée à temps et prise trop tard,
  pas encore prise, ou prise sans que ce cœur ait servi depuis
  (`basalte_sched::held`, essayée sur l'hôte). Son interruption ne l'excuse
  que si le décompte réellement écrit tenait l'heure voulue. S'il n'y en a pas, elle est comptée perdue
  (`stats_read`, page des cœurs). Le compte doit être nul.
- **Le plancher est exercé** : un fil, puis un par cœur, plus urgents que le
  calcul, ne font que des pauses de 1 µs. Chaque cœur prend au plus une interruption
  d'échéance par 50 µs (un dixième de plus admis), au moins un dixième de ce
  nombre en tout (sinon la rafale n'a pas eu lieu), et le calcul garde 40
  centièmes de son allure devant un seul de ces fils.
- Retard médian de 100 µs et neuf sur dix de 1 ms, au plus. Le plus grand est
  dit, sans être jugé. Pour les échéances lointaines, 1 ms et 5 ms : après un
  long repos, le réveil du processeur de l'hôte compte (voir « Mesures »).
- Chaque cœur bat encore à la fin.

Les pertes sont comptées et dites dans tous les cas, avant tout jugement sur
les retards : une borne dépassée (hôte surchargé) n'arrête pas la sonde. Sont
aussi comptées perdues les minuteries mal programmées, en retard de plus de
100 µs sur l'heure voulue, même si un autre cœur a servi à temps. Un cœur
retenu à chacun des trois essais d'armement n'est pas compté là : le retard
est celui de l'hôte. Si une échéance passe pendant ce retard, elle peut
encore être comptée perdue.

Sur un hôte lui-même virtuel (la CI publique), les bornes de temps sont dites
sans être jugées ; les pertes, les avances et le plancher le sont partout.

Ce que le compte ne voit pas : une échéance servie avec moins de 1 ms de
retard, une interruption que le matériel n'aurait pas livrée (elle
ressemble à un cœur retenu), et une fréquence mal étalonnée : le décompte est
jugé avec cette même fréquence. Une échéance déjà passée quand un fil la demande
n'est pas une perte.

`deadline-no-arat` et `deadline-no-invariant-tsc` : la raison est dite, et le
battement sert les échéances. `timer-faults` : la minuterie du cœur 1 est
muette à l'essai, celle du cœur 2 se perd en service, le cœur 3 reste sourd
une demi-seconde ; les trois pannes sont dites, et tous battent encore.
`deadline-held` : un cœur est retenu pendant qu'il s'arme ; aucune perdue.

Ces essais ont été vus rouges sur quatre noyaux abîmés exprès : repos rendu
nul (22 310 interruptions pour 6 003 permises), armement oublié une fois sur
cinquante (échéances perdues, à un et quatre cœurs), relance retirée (cœur
sans battement), ARAT ignoré.

## Mesures

Retards en µs. Machine sans autre charge sur ses cinq cœurs réservés, 20
passes sous KVM ; pire passe pour la médiane, les 9 sur 10 et les 99 sur 100,
pire échéance pour le maximum. Passe 17 mise à part, dite plus bas.

| KVM | Médiane | 9 sur 10 | 99 sur 100 | Maximum | Au-delà de 100 µs |
|---|---|---|---|---|---|
| 1 cœur, repos | 23 | 31 | 52 | 150 | 4 sur 19 000 |
| 1 cœur, occupé | 14 | 33 | 49 | 72 | 0 |
| 4 cœurs, repos | 23 | 39 | 61 | 569 | 7 sur 19 000 |
| 4 cœurs, occupé | 13 | 32 | 48 | 161 | 1 sur 19 000 |
| 11 à 60 ms, repos | 364 | 402 | 499 | 499 | |
| 11 à 60 ms, occupé | 15 | 21 | 51 | 51 | 0 |

- **Passe 17**, quatre cœurs, occupé : 86 échéances proches entre 0,1 et
  4 ms, et 35 lointaines : sans doute un cœur repris par l'hôte (non prouvé).
- **Hôte surchargé** (cinq programmes de calcul sur les mêmes cinq cœurs, 150
  passes à quatre cœurs) : **aucune échéance perdue sur les 150 passes**,
  toutes comptées (16,5 millions d'échéances). À part : 44 passes ont dépassé
  une borne de temps, que l'hôte ne laisse plus tenir.
- **Échéances lointaines au repos** : médianes en deux paquets, vers 50 µs et
  vers 365 µs. L'hôte annonce 310 µs pour sortir de son sommeil le plus
  profond (C10), où il entre quand la machine virtuelle dort dix
  millisecondes. Sur une machine réelle, le noyau se repose par `hlt` seul et
  ne demande pas ces états.
- **Sans KVM** (repli au battement, 2 passes) : médiane de 2 à 10 ms, maximum
  de 10,3 ms.
- Avant (0.38.1, KVM, 1 cœur) : médiane 10 000, maximum 18 717.
- Avec 32 fils qui ne font que des pauses de 1 µs, un fil qui calcule dans
  leur bande garde au moins 96 centièmes de son allure sur un cœur, 76 sur
  quatre (deux fenêtres de 300 ms comparées, bruit de l'hôte compris).
- `heap-scale` ne régresse pas (3 passes : quatre fils ensemble à 20
  centièmes du temps du tas à `thread_yield`, un fil à 97 à 102).

Rien n'a été mesuré sur une machine réelle.

## Une échéance « perdue », et sa cause

Sur un hôte très chargé, de rares passes comptaient encore une échéance
perdue. Le relevé de tous les cœurs à cet instant a montré un cœur
qui venait de servir, puis n'avait rien armé pendant 4 ms, et s'armait enfin
pour « maintenant » au lieu de « il y a 4 ms ».

**C'était un défaut du noyau.** L'armement lisait l'horloge, puis relisait le
TSC, et partait de la différence. Retenu entre les deux lectures, un cœur
s'armait en retard d'autant : jusqu'au battement suivant, sans que rien ne le
montre. Le noyau d'essai `selftest-held-arming` retient un cœur 3 ms à cet
instant, toutes les 100 ms : 19 échéances perdues avant la correction,
aucune après (scénario `deadline-held`).

Corrigé partout où deux lectures se suivaient :

- l'heure de l'armement et celle d'un service viennent d'une seule lecture du
  TSC (`wallclock::ns_at`) ;
- le décompte de la minuterie part de son écriture : si le cœur a été retenu
  depuis la lecture du TSC, il est refait (`basalte_apic::arm_one_shot`,
  trois fois au plus).

Les deux moitiés sont essayées : `deadline-held` retient le cœur entre
l'heure et l'armement, et entre la lecture du TSC et l'écriture du décompte.
Aucune perdue avec le noyau livré ; 18 si l'armement relit le TSC, 95 si le
décompte n'est pas refait. Le scénario échoue si le noyau n'a pas dit avoir
été retenu aux deux endroits.

Sans KVM, ou si l'hôte n'offre pas de TSC invariant ou d'ARAT, `deadline-held`
et `timer-faults` n'éprouveraient rien : `xtask` ne les joue pas et l'écrit
(« sauté : … »). Partout ailleurs, ils échouent s'ils n'ont rien éprouvé.

La mesure avait aussi deux défauts, corrigés sans tolérance ajoutée. Elle
comparait l'heure de l'interruption à l'heure due, arrondie à 10 µs, et
accusait un cœur retenu entre son interruption et son service. Et le
battement suivant pouvait effacer la trace d'une interruption pas encore
servie (`basalte_sched::unserved` ; trouvé à la lecture, jamais observé).

## D'où venaient les 1,8 ms

Avant la relecture, une échéance au repos sur quatre cœurs avait été servie
1 822 µs en retard. Explication proposée : elle était laissée au battement
d'un autre cœur, que l'hôte retenait.

Le noyau d'alors a été instrumenté (chaque interruption de minuterie prise
plus de 0,33 ms en retard) et joué 82 fois à quatre cœurs, sur un hôte
disputé. 679 échéances ont eu plus de 0,4 ms de retard, toutes dans la partie
occupée :

| Ce que faisaient les cœurs | Échéances |
|---|---|
| une interruption de battement, armée à temps, prise en retard | 234 |
| une interruption d'échéance, armée à temps, prise en retard | 228 |
| un cœur retenu, mais armé pour plus tard | 107 |
| aucun cœur retenu vu | 110 |

Le mécanisme est donc réel, et pèse un tiers des cas au plus : le battement
retenu pouvait être celui du cœur même du fil. Ce tiers est ce que la règle
« qui s'arme » corrige. Le reste est un cœur que l'hôte retient pendant qu'il
tient l'échéance ou le fil réveillé ; le noyau n'y peut rien. **Le cas au
repos ne s'est pas reproduit** pendant ces passes : sa cause précise n'est
pas prouvée.
