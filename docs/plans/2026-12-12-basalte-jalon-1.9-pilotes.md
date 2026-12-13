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
Le remappage DMA (QB-7), la révocation de projections d'un client
(QB-8) et la mesure d'une chaîne d'interruption complète (QB-11)
relèvent des travaux ultérieurs sur les pilotes.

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
cargo xtask test ioports irq-line irq-line-level irq-line-smp4 keyboard-probe supervisor-death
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
