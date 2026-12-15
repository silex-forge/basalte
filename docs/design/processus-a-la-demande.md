# Processus à la demande

Réponse de Basalte aux besoins du terminal (Jaspe, `docs/design/terminal.md`,
section 4) : lancer un enfant hors d'`init`, échanger des octets avec lui,
attendre sur plusieurs sources, savoir qu'il est mort, le tuer.

État : conception. Ce document dit ce qui existe, ce qui manque, le modèle
de sécurité, et l'ordre des commits. Il est mis à jour à chaque étape.

## 1. Constat : le noyau a déjà presque tout

Lecture du code (`lib/cap/src/sys.rs`, `process.rs`) et de la référence, à
la version 0.10.0. Rien de ce qui suit n'est réservé à `init`.

| Besoin | Ce qui existe | Sert tel quel ? |
|---|---|---|
| Créer un enfant | `process_create(quota, bande, notification, bits)` (20), sans capacité requise | oui |
| Lui donner des capacités | `process_grant(proc, h, droits)` (21) | oui |
| Y charger une image | `memory_create`, `memory_map(proc, …)`, `memory_protect`, `thread_create(proc, spec)` | oui, mais le code n'existe que dans `init` |
| Le démarrer | `process_start(proc)` (22) | oui |
| Savoir qu'il est mort | notification de fin de `process_create` ; `process_status` (25) : état, cause, code de sortie, adresse de faute | oui |
| Le tuer | `process_kill(proc)` (24) : lui puis ses descendants | oui |
| Attendre sur plusieurs sources | une `Notification` porte 64 bits ; `wait(notif, échéance)` (53) rend les bits levés ; `notification_bind` joint une notification à un point de réception | oui |
| Mémoire partagée | `memory_create`, don de la poignée, `memory_map` | oui |
| Tube d'octets | rien | à écrire, hors du noyau |

Ce qui manque n'est donc pas dans la table des appels :

1. **Le chargeur d'image n'est pas réutilisable.** Découpage du binaire,
   disposition aléatoire, pile, bloc de départ, fil initial : tout est dans
   `user/init/src/main.rs`. Un service ne peut pas s'en servir.
2. **Le bloc de départ ne sait dire que ce qu'un manifeste dit.** Un enfant
   lancé à la demande reçoit des choses qu'aucun manifeste ne nomme : ses
   tubes, ses arguments.
3. **Aucun tube.** Ni la structure, ni la convention de réveil.
4. **Aucune preuve.** Aucun scénario ne montre un processus autre
   qu'`init` créer, peupler, attendre et tuer un enfant dans un noyau
   livré.

## 2. Ce qui est proposé, et ce qui est écarté

### 2.1 Pas de droit de créer un processus

La demande dit « un service muni du droit ». Proposition : **aucun droit
nouveau**. Créer un enfant ne donne aucune autorité que l'appelant n'a
pas :

- l'enfant est payé sur le quota de l'appelant (`reserve_child`), rendu à
  sa mort ;
- sa bande de priorité est au mieux celle de l'appelant (`AccessDenied`
  sinon) ;
- il naît dans le groupe de budget de l'appelant ;
- sa table de poignées ne contient que ce que l'appelant y met par
  `process_grant`.

Un droit « créer » serait une autorité sans objet : il ne protégerait
rien que le quota ne protège déjà. Ce qui borne un service bavard en
enfants, c'est son quota et son budget, donnés par le manifeste.

### 2.2 Pas de tube dans le noyau

Un tube noyau ajouterait un type d'objet, deux appels, une file d'attente
et une copie par octet échangé, pour ce que la mémoire partagée et une
notification font déjà. Proposition : **un anneau à un écrivain et un
lecteur, en bibliothèque**, sur une `Memory` partagée, réveils par
`notify`. Le noyau ne voit que des objets qu'il connaît.

Conséquence pour l'attente multiple : le lecteur choisit la notification
et le bit que l'écrivain lèvera. Le terminal donne donc **la même
notification** à son lien avec le bureau (`notification_bind`), à la
sortie de l'interpréteur (bit « octets à lire »), et à `process_create`
(bit « enfant mort ») : un seul `wait`, ou un seul `receive`, les attend
tous. C'est l'attente « sur un ensemble » demandée ; elle existe.

### 2.3 Pas de lanceur central pour l'instant

Un service lanceur (Géode) reste possible plus tard : il ne serait qu'un
client de la même bibliothèque, avec sa propre politique. Rien dans le
noyau ne l'impose ni ne l'empêche.

### 2.4 Ce qui est ajouté

- **`basalte_sys::spawn`** : le chargeur d'`init`, sorti de `init`, que
  `init` emploie lui-même (un seul code). Entrée : les octets d'une image
  (binaire à position indépendante), un quota, une bande, la notification
  de fin et ses bits, la liste des dons. Sortie : la poignée de l'enfant,
  prêt à être démarré.
- **Bloc de départ étendu** : des dons numérotés par le parent (`Given(n)`,
  à côté des capacités de manifeste) et une suite d'octets d'arguments.
  L'enfant lit le tout par `start_block`, comme un service.
- **`basalte-pipe`** (bibliothèque, essais sur l'hôte, Miri) : l'anneau, et
  dans `basalte_sys` ses deux bouts (`Writer`, `Reader`) avec leurs
  notifications.
- **D'où vient l'image.** Aujourd'hui : la capacité de manifeste
  `boot-image` (toute l'image de démarrage, en lecture seule), dont le
  service tire un programme par son nom. Demain : des octets lus par le
  service de fichiers. La bibliothèque prend des octets ; elle ne sait pas
  d'où ils viennent.

## 3. Modèle de sécurité

**Aucune autorité ambiante.** Un enfant ne tient à sa naissance que sa
propre poignée. Il n'a ni journal, ni horloge privilégiée, ni image de
démarrage, ni point d'appel, sauf don explicite. Il n'existe aucun espace
de noms global par lequel retrouver un service.

**Délégation monotone.** `process_grant` exige `DUPLICATE` sur la poignée
donnée et des droits inclus dans les siens (`checked_rights`). Un parent
ne peut donc donner que ce qu'il tient, au plus avec ses droits — et
seulement ce que son propre donneur a voulu délégable : `init` retire
`DUPLICATE` aux capacités sensibles (journal du noyau, arrêt, tables
SMBIOS) et ne le met pas sur le journal de service. Déléguer est un droit,
pas un défaut.

**Quotas hérités.** Le quota de l'enfant est pris sur celui du parent et y
revient à sa mort. La somme des descendants d'un service ne dépasse jamais
ce que le manifeste lui a donné. Le budget de processeur est celui du
groupe du parent : un enfant ne s'achète pas de temps.

**Priorité non croissante.** La bande de l'enfant est celle du parent ou
moins prioritaire.

**Pas d'orphelin.** Un processus vivant que plus personne ne tient meurt.
La mort d'un parent ferme ses poignées : ses enfants meurent, puis les
leurs. `PROCESS_SUPERVISOR` étend cela à la mort spontanée.
`process_kill` exige `MANAGE` : seul qui tient l'enfant le tue.

**Le tube ne fait confiance à personne.** Les deux bouts partagent une
mémoire que l'autre peut écrire à tout moment. Chaque bout borne les
indices qu'il lit avant de s'en servir ; un pair hostile peut corrompre les
octets qu'il envoie, jamais faire lire ou écrire hors de l'anneau.

## 4. Ce qui reste hors du noyau, et pourquoi

Discipline de ligne, taille de fenêtre, interruption (Ctrl+C) : un
en-tête du tube et des bits de notification, dans la bibliothèque que le
terminal et l'interpréteur partagent. Ctrl+C sans discipline de ligne :
le terminal appelle `process_kill` sur la commande qu'il tient, ou lève un
bit que l'interpréteur traduit. Sessions, groupes, signaux : non.

## 5. Ordre des commits

Chaque étape : essais d'abord, scénario QEMU sur noyau livré, version.

1. **Lancer, attendre, tuer** — `basalte_sys::spawn` extrait d'`init` ;
   scénario où un service qui n'est pas `init` lance un enfant depuis
   l'image de démarrage, lit son code de sortie après la notification, en
   tue un second qui boucle, et où l'enfant constate qu'il ne tient rien
   d'autre que lui-même. Refus vérifiés : droits élargis, bande plus
   prioritaire, quota au-delà du sien, don d'une poignée sans `DUPLICATE`.
2. **Dons numérotés et arguments** — bloc de départ étendu.
3. **Tube** — `basalte-pipe`, deux bouts, scénario parent-enfant avec
   attente unique sur « octets », « enfant mort » et échéance.
4. **Annonce** « ABI PROCESSUS » avec les signatures.

## 6. Ce qui n'est pas su

- Le coût d'un lancement (chargement page par page par des appels) n'est
  pas mesuré.
- Aucun de ces chemins n'a tourné sur matériel réel hors d'`init`.
- Le débit du tube n'est pas mesuré ; rien n'est promis.
- Si l'étape 1 montre un manque du noyau que la lecture n'a pas vu, il
  sera dit ici.
