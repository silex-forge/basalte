# Le battement et le verrou global du noyau — 23 décembre 2026 (0.33.1)

Note de conception courte, demandée avec la correction du tas de processus
(défaut mesuré par Pyrite). Elle dit ce que coûtent le battement et le
verrou global aujourd'hui, ce qui a été mesuré, et ce qui les réduirait.
Rien de ce qui suit n'est fait dans 0.33.1 : la suite approuvée (dernière
section) le reprend en trois étapes, une par version.

## Ce qui prend le verrou global aujourd'hui

`objects::KERNEL` est un verrou tournant unique (sans file depuis 0.17.3,
`basalte_smp::SpinFlag`). Le prennent :

- **chaque appel système** (`dispatch::syscall`), dès l'entrée, même un
  appel sans effet comme `system_info` ou `thread_yield` ;
- **chaque battement d'un cœur qui exécute un fil** (`dispatch::tick`,
  100 Hz, `TICK_NS` = 10 ms) : `serve_tick` (échéances et un pas du
  démontage), le compte du temps du fil, la décision de préemption ;
- **chaque réveil d'un cœur au repos** par son battement (`run_next`,
  `serve_idle`) : le minuteur de l'APIC est périodique, un cœur sans fil
  se réveille 100 fois par seconde et prend le verrou à chaque fois ;
- le relais de faute, les fautes de page servies, les réveils par
  interruption de périphérique.

Le noyau tourne interruptions masquées : un battement n'arrive jamais
pendant qu'un cœur est dans le noyau, il attend la sortie.

## Ce qui a été mesuré (0.33.1)

Les mesures ont été faites sur 3 cœurs de l'hôte (`lourd 9-11`) alors que
l'hôte était chargé (charge 5 à 10 sur 16 cœurs), avec 1 et 4 processeurs
simulés :

- **Un fil seul, sur 1 et sur 4 processeurs** (la phase « en série » de
  `heap-scale`, 30 mesures chacune). Avec KVM, médiane de 112 ms sur 1
  processeur et de 117 ms sur 4 (+4 %), minimum 92,7 ms et 91,6 ms. Sans
  KVM, le bruit (de 363 à 843 ms sur 1 processeur) couvre tout écart. Le
  coût des battements des trois cœurs au repos ne se distingue pas du
  bruit ici. Pyrite a mesuré 240 s contre 217 s (+10 %) pour sa suite
  memchr sans KVM avec un seul fil d'essai ; cette part peut venir de
  l'émulation de quatre processeurs autant que du noyau.
- **Durée d'un appel sans effet** (`system_info`, médiane de 1 001 appels,
  en cycles) pendant que quatre fils se disputent le tas, sur 4
  processeurs. Elle ne change pas, ni avec l'ancienne attente par
  `thread_yield` (4 010 cycles contre 4 328 au repos sans KVM, 1 318 contre
  1 320 avec KVM), ni avec la nouvelle : la file du verrou global ne
  s'allonge pas assez pour qu'un appel l'attende de façon mesurable.
- **Les battements « dans le noyau » de `stats_read` valent toujours 0.**
  Le noyau tourne interruptions masquées, donc un battement n'y est jamais
  reçu : le temps passé dans le noyau est compté dans le temps du fil qui
  l'a appelé (`charge`, au TSC), pas dans les battements du cœur. C'est
  une limite de la page `STATS_CPU` pour le moniteur de Jaspe, à dire dans
  sa documentation ou à corriger : compter au TSC le temps du noyau, et
  non plus par battement.

Le +4 % de `thread_yield` laissé non localisé en 0.32.0 n'a pas de lien
avec le tas : ce banc n'alloue pas, et `basalte_sys::heap` n'a pas changé
entre les deux versions comparées.

## Ce qui réduirait le coût, chiffré

Par ordre de gain sur coût :

1. **Repos sans verrou quand rien n'est dû** (≈ 120 lignes, risque
   moyen). Chaque cœur publie, sous le verrou, deux mots atomiques : le
   battement de sa prochaine échéance, et sa file de fils prêts non vide.
   Un cœur au repos réveillé par son battement relit ces mots sans
   verrou, et ne prend le verrou que si une échéance est due, si un fil
   est prêt, ou si un pas du démontage attend (un troisième mot). Gain :
   100 prises du verrou par seconde et par cœur au repos. Risque : un
   réveil perdu si un fil est mis en file sans que le mot soit levé. Le
   réveil est déjà demandé par IPI (`kick`) : le modèle d'entrelacements
   de `basalte-interleave` le prouverait comme les portes de `lib/msg`.
2. (La minuterie ponctuelle existe depuis 0.39.0, pour les échéances ; le
   battement au repos, lui, demeure.) **Minuteur à échéance au repos** (≈ 250 lignes, risque moyen) : en
   mode « deadline » du TSC, un cœur sans fil arme son minuteur sur sa
   prochaine échéance au lieu de battre à 100 Hz. Plus de réveil du tout
   sans travail ; économie d'énergie sur matériel réel. Suppose (1).
3. **`thread_yield` sans verrou quand la file du cœur est vide**
   (≈ 40 lignes, risque faible) : le cœur relit sa file de fils prêts (le
   mot de (1)) et rend aussitôt la main au fil s'il est seul. Un appel par
   tour d'une boucle d'attente ne prendrait plus le verrou global. Le
   temps du fil est quand même compté au battement suivant.
4. **Battement d'un cœur occupé en `try_lock`** (≈ 30 lignes, risque
   faible, change l'équité) : si le verrou est pris, le battement rend la
   main au fil et reporte son travail au battement suivant, deux fois au
   plus de suite, puis attend le verrou. Les échéances prennent au plus
   20 ms de retard sous contention.
5. **Verrous plus fins** (plusieurs versions, risque élevé) : une file de
   fils prêts et une roue d'échéances par cœur sous leur propre verrou, le
   verrou global ne gardant que les objets. C'est le seul changement qui
   fait passer à l'échelle les appels eux-mêmes ; il touche
   `basalte-cap` partout où un fil change d'état.

(1) et (3) ensemble sont le meilleur premier pas de la fin du verrou
global (0.35.0, ci-dessous) : ils
retirent du verrou global tout ce qu'un cœur fait sans rien à ordonnancer.
Mesure à faire avant et après, sur au moins 4 cœurs de l'hôte libres :
`heap-scale-smp4`, `boot-smp8`, la suite memchr de Pyrite à 1 et 4 cœurs,
et les bancs d'IPC.

## Les caches par fil du tas

Écartés pour 0.33.1 ; en 0.34.0, des caches communs choisis par la pile
les remplacent (`2026-12-24-tas-a-caches.md`). Un cache de blocs par fil (comme les tcache de
glibc ou les caches de mimalloc) ferait passer à l'échelle l'allocation
elle-même, que le seul verrou du tas met en série quel que soit son mode
d'attente. Mais il demande un stockage propre au fil (`fs`, déjà réglé par
`thread_set_tls` pour la std de Pyrite, dont le tas ne connaît pas la
disposition), un vidage à la fin du fil (sinon ses blocs sont perdus pour
les autres), et une borne de mémoire gardée par fil. C'est une
fonctionnalité nouvelle du tas, trop grosse pour un correctif.

## Après la relecture indépendante (0.33.1)

- **Sommeil refusé.** `futex_wait` prend la page des futex du processus
  au premier sommeil d'un de ses fils, sur son compte. Refusée, elle le
  restera tant que le compte est plein : le verrou recule alors (1 024 à
  65 536 `spin_loop`, en doublant) au lieu de redemander à chaque tour.
  C'est une attente active bornée, pas un sommeil : un processus au
  compte épuisé paie encore du processeur pendant la contention.
  **Réserver cette page à la création du premier fil supplémentaire**
  supprimerait le cas ; écarté pour 0.33.1 (changement de la
  comptabilité du noyau, une page payée par tout processus à plusieurs
  fils même sans futex, à faire avec ses propres essais de quota). À
  décider avec 0.34.0, qui ajoute des futex par classe de taille.
- **Horloge sans appel.** Lire la page de l'horloge peut, à la première
  lecture, demander une table de pages au compte du processus : un
  appelant au compte épuisé faute. Toute attente qui voudrait l'employer
  pour éviter le verrou global (comme `spin_delay`) doit d'abord la
  rendre sûre : projection posée à la création de l'espace, ou faute de
  ce cas rendue en erreur. Pas avant 0.35.0, où le battement change.
- **Ordre des verrous**, inchangé : le verrou du tas (espace
  utilisateur) n'est jamais tenu pendant un appel qui pourrait attendre
  ce même verrou ; dans le noyau, `futex_wait` et `futex_wake` ne prennent
  que le verrou global, toujours le dernier.

## Suite approuvée (23 décembre 2026)

Une étape par version, jamais deux dans la même. Chacune commence par sa
note de conception courte (ordre des verrous écrit, ce qui peut encore
bloquer quoi), porte ses essais de concurrence (modèle exhaustif de
`basalte-interleave` ou équivalent : réveil perdu, réveil double,
inversion) et un contrôle de passage à l'échelle bloquant avec une cible
chiffrée. Des verrous fins dans un noyau à capacités sont un risque de
failles : une étape qui ne peut pas être prouvée sûre est livrée plus
petite, et le dit.

1. **0.34.0 — tas du processus.** Cache de blocs par fil (la plupart des
   allocations sans verrou partagé), tas central à un verrou par classe
   de taille, attente courte puis futex (`FutexLock`). Mémoire d'un cache
   rendue au tas central à la fin du fil ; bornes sur ce qu'un cache
   retient (par classe et en tout). À trancher dans sa note : où vit le
   cache (mot de `fs` réservé avec Pyrite, ou table indexée par fil).
2. **0.35.0 — fin du verrou global, première tranche.** File de fils
   prêts par cœur avec vol de travail ; pas de battement sur un cœur au
   repos ni sur un cœur à un seul fil prêt (propositions 1 à 3
   ci-dessus). Puis, en tranches suivantes, verrous par objet (processus,
   point d'appel).
3. **Ensuite — appels entre services.** Réveil du service sur son cœur et
   attente active brève de l'appelant (aller-retour sans changement de
   contexte) ; fils qui se parlent gardés proches.

**Cibles proposées**, d'après les mesures de 0.33.1, à prendre sur au
moins quatre cœurs de l'hôte libres (avec 3 cœurs pour 4 processeurs
simulés, comme ici, aucune mesure de passage à l'échelle n'est
concluante) :

- travail indépendant (le calcul de `smp: speedup`, sans appel ni tas) :
  au moins ×3 sur 4 processeurs, avec KVM, dès 0.35.0 (la cible du
  coordinateur) ; sans KVM, ×2,5, l'émulation ajoutant son propre coût ;
- tas (charge de `heap-scale`, rapport inverse : série sur ensemble)
  après 0.34.0 : au moins ×2 sur 4 processeurs, avec et sans KVM, contre
  environ ×1 aujourd'hui (un seul verrou met les allocations en série) ;
- appels entre services (bancs d'IPC) : aucune régression du chemin
  rapide à chaque étape, et après l'étape 3, un aller-retour entre deux
  cœurs sous les 3 µs du chemin actuel sur un seul cœur.
