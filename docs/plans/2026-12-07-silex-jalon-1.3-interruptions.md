# Jalon 1.3 — exceptions, interruptions, minuterie

**Objectif :** le noyau attrape et décrit toute exception du processeur au
lieu de laisser la machine redémarrer, reçoit des interruptions par l'APIC
local, et dispose d'une minuterie périodique.

**Conception :** [conception d'ensemble](../design/2026-12-07-silex-os-design.md)
(sections 4.6, 6.2 jalon 1.3, 6.3 « Interruptions » et « Mémoire du
noyau », verrous) ; ce que les étapes suivantes attendent de ce jalon :
[README des spécifications](../design/README.md), section 7, et
étape 2 (dépôt Silex, `docs/design/2026-12-07-silex-etape-2-pilotes.md`), sections 5 et 13.

**Version livrée :** 0.3.0. Chaque commit intermédiaire prend la version de
correctif suivante, à partir de la version courante (0.2.17 si le jalon
commence après 0.2.16) ; versions locales, rien n'est poussé.

## Ce que les étapes suivantes attendent de ce jalon

- **Battement de 10 ms** : c'est la résolution des échéances de
  `receive`, `reply_receive` et `wait` (N4, jalon 1.6) et des budgets de
  processeur (N13, jalon 1.5) ; une minuterie ponctuelle n'amendera ce
  jalon que si une mesure l'exige.
- **TSC étalonné** : sa fréquence sert ensuite à `clock_now(Monotonic)`
  et à l'heure UTC transmise dans `BootInfo` (N5, jalon 1.5).
- **`basalte-acpi` réutilisable** : l'étape 2 y ajoute la table `MCFG` et
  l'emploie en espace utilisateur ; le noyau garde la liste des pages des
  tables parcourues, que `init` recevra en lecture seule (N10, jalon 1.7).
- **Pages de l'APIC local réservées au noyau** : en mode xAPIC, la page
  des registres n'est jamais donnée à un pilote (la racine de la mémoire
  des périphériques l'exclura, jalon 1.4).
- **Vecteurs 33 à 254** libres pour les interruptions MSI, dirigées vers
  le cœur 0 jusqu'au jalon 1.8 (N3).

## Contraintes générales

Celles des jalons précédents : Rust stable épinglé, noyau sans dépendance
tierce, `#![forbid(unsafe_code)]` dans les crates de logique, commentaire
`// SAFETY:` sur chaque bloc `unsafe`, tests écrits avant le code,
`cargo xtask check` vert avant chaque commit, manuel et README mis à jour
dans le même commit que ce qu'ils décrivent.

## Décisions

- **GDT complète et TSS** : code et données du noyau, code et données
  utilisateur (posés dès maintenant dans l'ordre exigé par `syscall` /
  `sysret`, inutilisés avant le jalon 1.5), descripteur de TSS. Le TSS porte
  trois piles de secours (IST) : double faute, NMI, erreur machine. Chaque
  pile de secours a sa page de garde. Les piles viennent de l'allocateur de
  trames du jalon 1.2.
- **IDT de 256 entrées**, points d'entrée en assembleur (`global_asm!` ou
  fonctions `naked`, l'ABI `x86-interrupt` exigeant nightly). Un seul chemin
  commun sauvegarde les registres dans une structure `TrapFrame` au format
  fixe, appelle une fonction Rust `trap(frame: &mut TrapFrame)`, restaure et
  rend la main par `iretq`. Le format de `TrapFrame` et le décodage des
  exceptions (nom, présence d'un code d'erreur, bits du code d'erreur d'une
  faute de page) vivent dans une crate de logique `lib/trap`
  (`basalte-trap`), testée sur l'hôte.
- **Exception dans le noyau = panique décrite**, jamais une triple faute :
  le noyau écrit le nom de l'exception, `rip`, le code d'erreur, `cr2` pour
  une faute de page, puis s'arrête avec le code d'échec de QEMU. Une double
  faute et un débordement de pile du noyau sont décrits depuis leur pile de
  secours.
- **APIC local** : mode x2APIC s'il est disponible (accès par MSR), sinon
  xAPIC (registres projetés explicitement, non exécutables, hors de la
  projection de la mémoire vive). L'adresse vient de la table ACPI MADT,
  trouvée par le pointeur RSDP que le chargeur transmet dans `BootInfo`
  (nouveau champ, version de `BootInfo` augmentée). La lecture des tables
  ACPI (RSDP, XSDT, MADT : sommes de contrôle, longueurs, bornes) vit dans
  une crate de logique `lib/acpi` (`basalte-acpi`), testée sur l'hôte avec des
  tables fabriquées, y compris malformées. Le PIC 8259 historique est
  masqué ; le vecteur des interruptions parasites est géré.
- **Minuterie** : minuterie de l'APIC local, périodique, 100 battements par
  seconde. Étalonnage par le TSC, dont la fréquence vient de CPUID (feuilles
  0x15 puis 0x16) et, à défaut, d'une mesure faite par le chargeur avant
  la sortie des services de démarrage : TSC lu avant et après le service
  UEFI `Stall`, fréquence transmise dans `BootInfo` (nouveau champ). Pas
  de PIT : il fait partie des anti-objectifs de la conception (section 2).
  Le calcul d'étalonnage est une fonction pure testée sur l'hôte. Le mode
  « TSC-deadline » n'est pas utilisé à ce jalon.
- **Vecteurs** : 0 à 31 exceptions ; 32 minuterie ; 33 à 254 libres pour les
  interruptions MSI des jalons suivants ; 255 parasite.
- **Interruptions masquées par défaut dans le noyau** : elles ne sont
  démasquées que dans la boucle d'attente (`hlt`). Le verrou tournant du
  jalon 1.2 masque les interruptions tant qu'il est tenu.
- **Verrou et interruptions, chemin non éprouvé au jalon 1.2** : le
  chemin « interruptions permises avant la prise, masquées pendant la
  tenue, permises de nouveau au rendu » n'a pas pu être testé tant que
  les interruptions restaient masquées. Dès qu'elles peuvent être
  permises, un contrôle de démarrage (`sync::check_interrupt_masking`
  étendu) l'éprouve : interruptions permises, prise d'un verrou →
  `RFLAGS.IF` à 0 pendant la tenue → rendu → `RFLAGS.IF` à 1 ; puis la
  même chose avec deux verrous imbriqués rendus dans l'ordre inverse ; et
  un battement de minuterie qui arrive pendant la tenue n'est servi
  qu'après le rendu. Panique décrite sinon.

## Sortie série attendue

Après `heap: ok` et avant `boot: ok` :

```
traps: ok
apic: x2apic, timer 100 Hz
timer: 10 ticks
```

`traps: ok` est écrite après un autotest fait à chaque démarrage : une
exception « point d'arrêt » (`int3`) est déclenchée, attrapée et reprise.
`apic:` indique le mode retenu (`x2apic` ou `xapic`). `timer: 10 ticks` est
écrite quand dix battements ont été comptés ; le noyau vérifie par le TSC
qu'ils ont pris entre 80 et 150 ms, et panique sinon.

## Preuves

- Tests de l'hôte et Miri : `basalte-trap` (décodage de chaque exception, bits
  de faute de page, format de `TrapFrame`), `basalte-acpi` (tables valides,
  somme de contrôle fausse, longueur qui déborde, MADT absente, RSDP en
  révision 0 refusé), étalonnage de la minuterie.
- Scénarios QEMU, avec et sans KVM : `boot` attend les trois nouvelles
  lignes ; `page-fault` (fonctionnalité de test : lecture d'une adresse non
  projetée, le noyau écrit `page fault` avec `cr2` et s'arrête avec le code
  d'échec) ; `stack-overflow` (récursion sans fin : la page de garde est
  touchée, la double faute est décrite depuis sa pile de secours) ;
  `divide-error` ; `no-x2apic` (QEMU sans x2APIC : le mode `xapic` est
  retenu et la minuterie bat).
- Le contrôle du verrou ci-dessus passe à chaque démarrage (silencieux,
  avant `traps: ok`).
- Les scénarios existants passent sans modification de leur sens, avec
  et sans KVM (`BASALTE_NO_KVM=1`), et `cargo xtask dist` produit
  l'archive.

## Tâches

1. `basalte-trap` ; GDT complète, TSS et piles de secours ; IDT et chemin
   commun ; autotest `int3` ; scénarios `page-fault`, `divide-error`,
   `stack-overflow`.
2. `basalte-acpi` ; RSDP et, à défaut de CPUID, fréquence du TSC mesurée
   par le chargeur, transmis dans `BootInfo`.
3. APIC local (x2APIC et xAPIC), PIC masqué, vecteur parasite ; scénario
   `no-x2apic`.
4. Étalonnage et minuterie périodique ; ligne `timer:` ; contrôle du
   verrou avec interruptions permises.
5. Manuel (guide du développeur : exceptions et interruptions, avec un
   schéma du chemin d'une interruption ; référence : lignes, vecteurs,
   messages de panique), README, conception (6.1, 6.3), feuille de route,
   version 0.3.0.
