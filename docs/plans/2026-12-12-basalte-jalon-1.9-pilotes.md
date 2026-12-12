# Jalon 1.9 — ce que les premiers pilotes exigent du noyau

**Objectif :** qu'un processus pilote d'écran, puis un processus pilote de
clavier, tournent sur Basalte hors du noyau. But fixé par l'utilisateur :
un bureau fonctionnel. Source des exigences : Quartz,
`docs/design/exigences-basalte.md` (QB-1 à QB-12, lues à Basalte 0.6.23) ;
décisions du contrôleur du 2026-12-12 : QB-1 et QB-2 acceptées, QB-12 à
faire tôt.

Ce document est un plan, pas un état : rien de ce qu'il décrit n'existe
tant que la table des tâches ne le dit pas.

## Où en est chaque exigence

| N° | Exigence | État dans Basalte | Où |
|---|---|---|---|
| QB-12 | `basalte-abi` et `basalte-sys` consommables par un autre dépôt | **fait (0.6.26)** : dépendance git épinglée, `ABI_REVISION`, règle de compatibilité | manuel du développeur, « Consommer l'interface depuis un autre dépôt » |
| QB-3 | géométrie du tampon d'écran en espace utilisateur | **déjà offert** : `rdx` et `r8` d'`init` depuis 0.6.10, bloc de départ d'un service qui déclare `framebuffer` depuis 0.6.25 | plan du jalon 1.7 |
| QB-4 | cession de l'écran par la console du noyau | **déjà offert (0.6.19)** : le noyau cesse de dessiner à l'entrée d'`init` (`screen: handed to init…`), ne reprend l'écran que pour une panique ou à la fin d'`init` ; scénarios `dist-boot`, `screen-panic-late` | manuel du développeur, « Écran du noyau » |
| QB-5 | fin du jalon 1.7 | tâche 3 faite (0.6.25 : un service déclaré reçoit ses capacités) ; tâches 4 à 6 à faire (surveillance, relance) | plan du jalon 1.7 |
| QB-2 | interruptions héritées (IRQ 1 et 12) livrées par notification | **à faire, ce jalon** | ci-dessous |
| QB-1 | objet de ports d'entrée-sortie borné | **à faire, ce jalon** | ci-dessous |
| QB-10 | attente courte sous le battement | à faire, ce jalon s'il reste court ; sinon le pilote attend un battement (10 ms) et le dit | ci-dessous |
| QB-9 | mort d'un superviseur = mort de ses descendants | à vérifier par un scénario (le démontage en chaîne existe depuis 1.5) | tâche 5 |
| QB-6, QB-7, QB-8, QB-11 | plusieurs cœurs et affinité, IOMMU, révocation des projections, banc `irq-latency` | hors de ce jalon (1.8 et étape 2) | — |

## Ordre

Le pilote d'écran n'attend plus rien du noyau que la fin du jalon 1.7 :
un service qui déclare `framebuffer` reçoit déjà le tampon et sa
géométrie. Le clavier attend QB-2 puis QB-1. D'où l'ordre : finir 1.7
(tâches 4 à 6), puis ce jalon, **avant** le jalon 1.8 (plusieurs cœurs),
qui n'est sur le chemin d'aucun des deux pilotes.

## Décisions proposées (à relire avant d'écrire le code)

### Interruptions héritées (QB-2)

- Nouvel appel `interrupt_create_line(racine, irq)` : `racine` est la
  racine des interruptions (indice 5), `irq` une ligne ISA de 0 à 15. Le
  noyau applique la redirection du MADT (ligne → entrée globale,
  polarité, déclenchement), choisit un vecteur dans sa plage, écrit
  l'entrée de l'IOAPIC **masquée**. Une seule `Interrupt` par entrée
  globale (`Busy` sinon) ; les lignes que le noyau garde (minuterie
  héritée, cascade) sont refusées.
- `interrupt_bind` démasque ; à chaque interruption le noyau masque
  l'entrée, signale la notification, clôt l'interruption ;
  `interrupt_ack` démasque. C'est le masquage déjà en place pour les
  vecteurs MSI (0.6.13), appliqué à l'entrée de l'IOAPIC.
- Destruction de l'objet : entrée masquée, vecteur rendu.

### Ports d'entrée-sortie (QB-1)

- Nouveau type d'objet `IoPorts` (numéro de type 7 : un ajout, pas une
  rupture) : une plage contiguë `[premier, premier + nombre)` fixée à la
  création, jamais étendue.
- Autorité : une capacité de départ d'`init`, la **racine des ports**
  (indice 9), d'où `ioports_derive(racine, premier, nombre)` tire un
  objet borné. Le noyau refuse toute plage qui touche un port qu'il
  emploie lui-même (PIC, PIT, port série du journal, `0xCF9`, ports de
  QEMU des noyaux de test). Une dérivée ne se dérive pas en plus large.
- `ioports_read(objet, port)` et `ioports_write(objet, port, octet)` :
  un octet, `port` dans la plage, sinon `InvalidArgument` ; droits `READ`
  et `WRITE` distincts. Jamais d'accès général : pas de bitmap d'E/S
  dans le TSS, pas d'IOPL.
- Manifeste : capacité `ports:<premier>+<nombre>`, refusée à la bande
  `app`. L'i8042 en déclare deux (`0x60`, `0x64`).

### Attente courte (QB-10)

À décider à la tâche 4 après mesure : une échéance de `wait` plus fine
que le battement (minuterie à un coup) ou une attente active bornée par
le budget du fil. Tant que ce n'est pas fait, un pilote attend un
battement.

## Preuves prévues

| Scénario | Ce qu'il prouve | Comment une mise en œuvre fausse échoue |
|---|---|---|
| `irq-line` | un service lié à l'IRQ 1 reçoit une notification par touche injectée (moniteur de QEMU, `sendkey`), et aucune sans acquittement | entrée jamais démasquée : délai ; non masquée à la livraison : tempête comptée |
| `ioports` | lecture de `0x64` et de `0x60` par l'objet borné ; port hors plage, plage qui touche un port du noyau, élargissement : refusés | accès hors plage accepté : ligne `FAILED` |
| `keyboard-probe` | un service de test lit le code de la touche injectée (IRQ 1 + ports) | code faux ou absent |
| `supervisor-death` (QB-9) | la mort d'un superviseur tue ses descendants | descendant encore en vie : ligne `FAILED` |

Tests de l'hôte et Miri pour `basalte-cap` (objet, dérivation, bornes,
destruction) et `basalte-apic` (entrée de redirection, redirections du
MADT).

## Tâches

1. `basalte-acpi` : redirections de source d'interruption du MADT
   (ligne ISA → entrée globale, polarité, déclenchement).
2. `interrupt_create_line`, masquage à la livraison, `interrupt_ack` ;
   scénario `irq-line`.
3. Objet `IoPorts`, racine des ports, appels de lecture et d'écriture ;
   capacité `ports:` du manifeste ; scénario `ioports`.
4. Attente courte (QB-10), après mesure.
5. Scénarios `keyboard-probe` et `supervisor-death` ; manuel, README.

## Non décidé

- La liste exacte des ports que le noyau garde (à écrire d'après le code,
  pas de mémoire).
- La souris (IRQ 12) sur un matériel sans contrôleur i8042 : hors du
  noyau, à Quartz de le dire.
