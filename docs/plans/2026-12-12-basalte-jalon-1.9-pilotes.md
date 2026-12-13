# Jalon 1.9 — ce que les premiers pilotes exigent du noyau

**Terminé en 0.7.1**, après le jalon 1.7 et avant le jalon 1.8.
Le service d'état de l'archive utilise l'écran. Les services de test
pilotent le clavier i8042 de QEMU en espace utilisateur. Le bureau et les
pilotes de distribution relèvent de Quartz.

## Exigences de Quartz

| Demande | Réponse de Basalte | Vérification |
|---|---|---|
| QB-12, interface pour les autres dépôts | `basalte-abi`, `basalte-sys`, `ABI_REVISION` depuis 0.6.26. Les ajouts conservent les numéros existants. | table figée des appels et des droits |
| QB-3, QB-4, écran | Le service reçoit la géométrie du tampon dans son bloc de départ. Le noyau ne reprend l'écran qu'en cas de panique ou à la fin d'`init`. | `dist-boot`, `screen-panic-late` |
| QB-5, supervision | Le même `init` démarre l'archive et les scénarios depuis 0.7.0. | `services`, `restart-limit`, `start-failed` |
| QB-2, IRQ 1 et 12 | Les redirections ISA, la polarité et le déclenchement viennent de la MADT. La broche est réservée masquée et démasquée à la liaison. Une ligne de niveau est masquée entre la livraison et l'acquittement ; une ligne sur front ne l'est pas (0.7.4), le front est retenu par la porte et signalé à l'acquittement. | `irq-line`, `irq-line-level`, `irq-line-smp4` et tests des bibliothèques ACPI, APIC et capacités |
| QB-1, ports bornés | Objet 7 `IoPorts`, racine d'indice 9, dérivation de plages et accès par octet. | `ioports`, `keyboard-probe` |
| QB-10, attente courte | `basalte_sys::spin_delay(ns)` est préemptible et consomme le budget du fil. La demande est limitée à 2 ms. | `ioports` mesure huit attentes de 1 ms et exige que la meilleure reste sous un battement de 10 ms. |
| QB-9, mort des descendants | `init` crée chaque service avec le bit `PROCESS_SUPERVISOR`. Une sortie, une faute ou la fin du dernier fil entraîne la mort des descendants. Les autres processus gardent le rattachement au grand-parent. | `supervisor-death` et tests du démontage |
| QB-13, format de l'écran | Le noyau n'accepte que RGB et BGR. Une géométrie de format inconnu ne donne aucune poignée d'écran. | `bad-pixel-format` |

Le placement des fils et des interruptions (QB-6) relève de 1.8.

## Ce qui reste des exigences de Quartz (relu le 2026-12-13, 0.7.5)

Dans cet ordre, après les tâches 4 à 6 du jalon 1.8 :

| Demande | État | Ce qu'il faut |
|---|---|---|
| QB-6, plusieurs cœurs, interruptions dirigées, affinité | cœurs démarrés et arrêtés sur panique ; aucun fil n'y tourne | tâches 4 (ordonnancement), 5 (TLB) et 6 (affinité par processus, `interrupt_create(racine, cœur)` avec un cœur non nul, registres des IOAPIC sous verrou) du jalon 1.8. L'affinité par fil demandée par Quartz n'est pas au plan : masque par processus seulement, à trancher. |
| QB-11, banc `irq-latency` | absent | un scénario de banc : ligne ou vecteur déclenché par `interrupt_trigger`, temps du déclenchement au retour de `wait` dans le pilote, médiane sur 10 000 passes, avec et sans isolation des tables. Une version, sans changement d'interface. |
| QB-8, révocation des projections | absent : `object_destroy` révoque les poignées, les projections déjà faites gardent l'objet | un appel `memory_revoke(mémoire)` (`MANAGE`) qui retire, par pas bornés, toutes les projections de l'objet et de ses dérivées dans tous les espaces, puis invalide les TLB (tâche 5 de 1.8 sur plusieurs cœurs). Ajout d'un numéro d'appel, aucun numéro existant ne change. Deux versions : la liste des projections par objet, puis l'appel et son scénario (client qui relit un anneau après la relance du pilote : faute de page). |
| QB-7, IOMMU | absent | voir ci-dessous. |

### QB-7 : ce que coûte l'IOMMU

Sans IOMMU, un pilote qui programme un périphérique capable de DMA lit
et écrit toute la mémoire physique, noyau compris, et dirige ses
messages MSI vers n'importe quel cœur et n'importe quel vecteur. Les
bornes posées par le noyau (arène DMA, droit `DMA`, adresse physique
rendue au seul détenteur) ne valent que pour un pilote honnête.

Le premier bureau n'en dépend pas : le tampon d'écran et le contrôleur
i8042 ne font aucun DMA. Tout pilote de disque, de réseau ou d'USB en
dépend.

Travail, pour Intel VT-d d'abord (QEMU l'émule : `-device
intel-iommu,intremap=on` avec `kernel-irqchip=split`) :

1. Table DMAR dans `basalte-acpi` (unités DRHD, régions RMRR à laisser
   projetées à l'identité) : une version.
2. Bibliothèque `basalte-iommu` sans `unsafe`, testée sur l'hôte et par
   modèle : tables racine et de contexte, tables de second niveau par
   domaine, invalidation, lecture des fautes. Deux versions.
3. Noyau : registres de l'unité, activation de la traduction avec tout
   périphérique bloqué par défaut, journal des fautes DMA. Une version.
4. Capacités : un objet qui désigne une fonction PCI (segment, bus,
   périphérique, fonction), dérivé de la racine des périphériques, et
   un appel `dma_attach(fonction, arène)` qui projette l'arène dans le
   domaine de la fonction. Deux numéros d'appel ajoutés, `ABI_REVISION`
   inchangée. Deux versions.
5. Remappage des interruptions : table des entrées, messages MSI et
   entrées des IOAPIC au format remappable ; `interrupt_msi_message`
   rend alors un message que le périphérique ne peut plus détourner.
   Deux versions.
6. Scénarios : un périphérique virtio piloté par une sonde qui tente un
   DMA hors de son arène (faute journalisée, mémoire intacte) et un MSI
   vers un vecteur qui n'est pas le sien (refusé). Une version.

Soit neuf versions environ et de l'ordre de 4 000 à 5 000 lignes, tests
compris. AMD-Vi (table IVRS, autre format de tables et de commandes)
demande à peu près la moitié de plus et ne se prouve bien que sur
matériel réel : l'émulation de QEMU est moins complète.

Place : un jalon 1.10 de Basalte, après la clôture de 1.8, avant que les
jalons Q.6 à Q.8 de Quartz (virtio-blk, puis les pilotes DMA) quittent
le banc d'essai. Il ne retarde pas le premier bureau.

## Autorité

La racine des ports n'a que le droit `MANAGE`. Seule la racine permet
de dériver. PIC, PIT et commande de sa voie 2, sortie de QEMU, COM1,
configuration PCI autour de 0xCF9 et registre de réinitialisation de la
FADT sont réservés. La liste exacte figure dans `lib/cap/src/ioports.rs`.
Il n'y a ni bitmap d'accès direct ni élévation de l'IOPL.

```text
caps = [ports:0x60+1, ports:0x64+1, irq:1]
```

Le service reçoit seulement les deux plages en lecture et écriture et
le droit de réception sur la ligne. Les deux genres sont refusés à la
bande `app`. Le service de vérification des réservations déclare
`irq-root` pour lire les compteurs. Le pilote de clavier s'en passe.

## Épreuves

```sh
cargo xtask test ioports irq-line irq-line-level irq-line-smp4 keyboard-probe supervisor-death virtio-probe
```

- Ligne de niveau (`irq-line-level`, noyau `selftest-isa-level`) : sans
  masquage de l'entrée avant la fin d'interruption, la ligne encore
  levée interrompt pendant que le pilote diffère l'acquittement. La
  sonde écrit `i8042: FAILED interrupt count after the break`.
- Ligne sur front (`irq-line`) : jusqu'à 0.7.3 elle était masquée de
  même, et un octet arrivé avant l'acquittement ne produisait aucune
  interruption, ni alors ni plus tard, le contrôleur tenant sa ligne
  levée. Le scénario exige l'interruption retenue et son signal à
  l'acquittement, et interdit la ligne `masked until ack`.
- Sur 4 processeurs (`irq-line-smp4`, et le contrôle `smp::check` de
  chaque démarrage) : jusqu'à 0.7.3 le battement d'un autre cœur levait
  l'étranglement à la place du cœur 0, dont la priorité de tâche restait
  levée ; la touche suivante n'arrivait plus.
- Sans démasquage à la liaison, le service ne reçoit pas l'appui dans le
  délai de deux secondes. L'appui et le relâchement de la touche x doivent
  donner 0x2D et 0xAD.
- Si une plage qui chevauche COM1 est autorisée, le premier service du
  manifeste `ioports.silex` démarre à tort. La suite exige son refus et
  vérifie aussi la lecture et l'écriture hors plage et la fermeture.
- Avant la correction de la supervision, le pilote fils de `pong`
  continuait de calculer en tenant la ligne 12 après la faute de son
  parent. Le quota ne revenait pas et la relance restait bloquée.
  La sonde exige maintenant deux récupérations successives de la ligne.
