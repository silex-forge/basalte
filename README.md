# Silex

[![CI](https://github.com/yrbane/silex/actions/workflows/ci.yml/badge.svg)](https://github.com/yrbane/silex/actions/workflows/ci.yml)

Silex est un système d'exploitation écrit de zéro en Rust : un micro-noyau à
capacités, léger, rapide, sans couche de rétrocompatibilité. Le noyau ne
garde que la mémoire, l'ordonnancement, les messages et les capacités ; tout
le reste — pilotes, fichiers, réseau, fenêtrage — vivra dans des processus
isolés qui ne peuvent agir que sur ce qu'on leur a explicitement confié.
Le but à long terme : démarrer sur un bureau graphique avec gestionnaire de
fichiers, terminal, réseau, SSH et compilateur Rust — et, avant d'avoir un
bureau, que Silex se construise lui-même. Chaque application y démarre sans
autorité : elle n'obtient le micro, la caméra, le réseau ou un fichier
qu'avec l'accord explicite de l'utilisateur, reste bornée par des quotas
(mémoire, processeurs, disque, débit), ne parle au réseau qu'à travers un
pare-feu intégré, port par port, et ne voit que ses propres dossiers (bac à
sable). Tout le système est localisable et multi-fil partout où c'est
possible ; quand deux exigences s'opposent, l'ordre tranche : sécurité,
performance, légèreté, qualité, stabilité, beauté.

**État : 0.5.11 — jalon 1.6 en cours.** Les jalons 1.1 (démarrage), 1.2
(mémoire du noyau), 1.3 (exceptions, interruptions, minuterie), 1.4
(objets du noyau et capacités) et 1.5 (processus et ordonnanceur),
premiers des huit de l'étape 1, sont terminés : 0.1.0 est publiée sur
GitHub, 0.2.5, 0.3.0, 0.4.0, 0.5.0 (fins des jalons 1.2 à 1.5) et les
autres versions sont locales — rien d'autre n'est poussé avant que le
bureau fonctionne. Silex démarre sous QEMU, gère lui-même sa mémoire,
décrit toute exception, tient ses objets et leurs capacités sous quota,
exécute des processus et des fils en mode utilisateur sur un cœur, avec un
ordonnanceur préemptif à bandes, des budgets de processeur, des échéances
et l'attente par adresse, se protège des failles du processeur, se
vérifie, écrit sur le port série et sait passer la main à un autre
système. Les processus s'échangent des messages synchrones (`call`,
`receive`, `reply`, transfert de poignées ; le reste du jalon 1.6 est en
cours) ; il n'y a ni
de bureau, ni de fichiers : le seul programme est un `init` de test, qui
éprouve le noyau puis arrête la machine.

## Ce qui fonctionne aujourd'hui

- **Chargeur UEFI maison** (`silex-boot`) : il lit le noyau ELF sur la
  partition EFI ; il refuse un noyau invalide, un segment à la fois
  inscriptible et exécutable, un segment dans la moitié basse ou un
  micrologiciel en pagination à 5 niveaux, et rend alors la main au
  micrologiciel.
- **Tables de pages construites avant le noyau** : noyau dans la moitié
  haute, jamais une page à la fois inscriptible et exécutable, NX actif,
  seule la mémoire vive visible dans la projection de la mémoire physique.
- **Menu de démarrage** : s'il existe d'autres systèmes connus du
  micrologiciel (variables `BootOrder` et `Boot####`), le chargeur les
  propose avec un compte à rebours de 3 secondes, puis lance celui qu'on
  choisit par le micrologiciel (`LoadImage`/`StartImage`) ; un lancement
  manqué ramène au menu.
- **Noyau** (`silex-kernel`) : il prend le contrôle du processeur, retire
  la moitié basse de l'espace d'adressage, vérifie ses tables de pages
  réelles et écrit ses contrôles sur le port série ; une panique s'affiche
  sur le port série et arrête QEMU en échec.
- **Exceptions, interruptions, minuterie** (jalon 1.3) : GDT complète, TSS avec
  trois piles de secours gardées, IDT de 256 portes ; toute exception du
  processeur est décrite sur le port série (nom, `rip`, code d'erreur,
  `cr2`) au lieu d'une triple faute, débordement de la pile du noyau
  compris ; autotest du point d'arrêt à chaque démarrage (`traps: ok`).
  Tables ACPI lues et vérifiées (`silex-acpi`), APIC local en mode x2APIC
  ou, à défaut, xAPIC (page des registres projetée non cachable), 8259
  hérités masqués ; minuterie de l'APIC étalonnée par le TSC, 100 Hz,
  dix battements à 1 kHz contrôlés à chaque démarrage (`timer: 10 ticks
  at 1000 Hz in <n> us`), puis battement réarmé à 100 Hz ;
  verrou du noyau éprouvé interruptions permises.
- **Objets et capacités** (jalon 1.4) : processus racine dont le
  compte reçoit les trames libres moins la réserve du noyau ; tables de
  poignées (indice de 15 bits, génération de 17 bits), droits décroissants,
  étiquettes réservées au détenteur de `RECEIVE` ou de `MANAGE`, liste des
  poignées de chaque objet, objets payés par le compte de leur créateur sur
  ses propres pages ; `handle_close`, `handle_duplicate`, `handle_info`,
  `object_destroy`, `endpoint_create`, `process_create`, `memory_create`
  (pages débitées à la création, prises à la première utilisation),
  `memory_derive` (fenêtres, sous-arènes, droits jamais agrandis),
  `memory_physical`, `memory_map`, `memory_unmap`, `memory_protect`
  (espaces d'adressage par processus, projections qui gardent leur mémoire
  en vie), `process_status` ;
  `interrupt_create`, `interrupt_msi_message` ; arène DMA de 16 Mio
  contigus découpée avant l'allocateur (`dma:`) ; racine des périphériques
  (tout l'espace physique moins tout ce qui n'est pas de la MMIO déclarée
  et l'APIC local), qui ne se projette pas elle-même et dont les dérivées
  et leurs projections sont contrôlées contre ces exclusions ; entrée 4 de
  la PAT en `WC` ;
  autotest à chaque démarrage (`caps: ok`) ; quota épuisé page par page
  sans que l'allocateur ne manque (scénario `quota-exhaust`).
- **Processus et ordonnanceur** (jalon 1.5) : entrée `syscall` et sortie
  `sysretq`/`iretq`, 31 appels servis, plus `debug_write` en développement (table dans la
  [référence](docs/manual/reference.html#appels)), chacun à travail borné,
  aucun ne pouvant faire paniquer le noyau ; SMEP, SMAP, UMIP, état
  x87/SSE/AVX par fil ; `init` chargé depuis une image de démarrage
  (`boot.img`) à une adresse tirée au hasard ; fils, ordonnanceur
  préemptif à quatre bandes, budgets de processeur par groupe,
  notifications à échéance, attente par adresse (futex), stockage local
  aux fils ; pages prises à la demande, mémoires exécutables scellées ;
  mort d'un processus et de ses descendants démontée par pas bornés ;
  isolation des tables du noyau (contre Meltdown, avec PCID) et
  protections contre l'exécution spéculative, annoncées par les lignes
  `cpu: kpti …` et `spec: …` ; mesures sous KVM : appel nul 90 ns,
  changement de fil 348 ns, de processus 600 ns.
- **Mémoire du noyau** : allocateur de trames physiques (buddy binaire,
  `silex-frame-alloc`), projection et retrait de pages dans ses propres
  tables (avec invalidation de la TLB), tas de 16 Mio agrandi à la demande
  jusqu'à la création des objets du noyau, figé ensuite (`silex-heap`) derrière l'allocateur global : `Box` et `Vec` dans le
  noyau. Épuisement des trames et du tas éprouvé : refus propre, tout
  rendu.
- **Vérification automatique** : une commande, `cargo xtask check`, enchaîne
  formatage, clippy, tests sur l'hôte, vérification du manuel, Miri et
  65 scénarios QEMU qui démarrent réellement Silex et lisent sa sortie
  série (dont un avec 8 Gio de mémoire, un qui chronomètre la minuterie à
  l'horloge de l'hôte, des modèles de processeur qui forcent chaque
  défense, un qui démarre l'ESP de l'archive, et trois bancs de mesure) ;
  un 65e scénario, lent, éprouve le
  chien de garde du micrologiciel.
- **Archive de la partition de démarrage** (`cargo xtask dist`). La porte
  de qualité est locale : `cargo xtask check`, la suite aussi sans KVM
  (`SILEX_NO_KVM=1`) et `cargo xtask dist` ; l'intégration continue sur
  GitHub Actions (qui a vérifié 0.1.0) ne tournera de nouveau qu'à la
  publication du bureau, puisque rien n'est poussé d'ici là.

## Démarrage rapide

Hôte Linux x86_64. Prérequis (paquets du
[guide de l'administrateur](docs/manual/admin.html#prerequis)) :

```sh
# Arch Linux (en root)
pacman -S --needed qemu-system-x86 edk2-ovmf base-devel git rustup

# Debian 13 et suivantes, Ubuntu 24.04 et suivantes (en root)
apt-get install qemu-system-x86 ovmf build-essential git rustup
```

Ailleurs (Debian 12, autre distribution), `rustup` s'installe depuis
https://rustup.rs. Fedora : OVMF est cherché à l'emplacement de son paquet
`edk2-ovmf`, chemins non vérifiés sur une machine Fedora.

La chaîne Rust est figée dans `rust-toolchain.toml` (stable 1.96.0, avec
`rustfmt`, `clippy` et les cibles `x86_64-unknown-none` et
`x86_64-unknown-uefi`) ; `rustup` l'installe à la première commande. Miri,
utilisé seulement par `cargo xtask check`, demande un nightly figé :

```sh
rustup toolchain install nightly-2026-12-06 --profile minimal --component miri,rust-src
```

Puis :

```sh
git clone https://github.com/yrbane/silex.git
cd silex
cargo xtask run    # construit et démarre Silex dans une fenêtre QEMU
cargo xtask test   # les scénarios QEMU, sans fenêtre
```

`cargo xtask run` affiche la sortie série dans le terminal. Voici la sortie
réelle du scénario `boot` sous KVM (machine virtuelle neuve, sans autre
système, donc sans menu ; le nombre de Mio dépend de la version d'OVMF,
les lignes `cpu:` et `spec:` du processeur) : deux lignes du
micrologiciel, la ligne du chargeur qui annonce un noyau de test, les
lignes du noyau, puis celles d'`init` (vingt-quatre, abrégées ici) et les
bilans du noyau :

```text
BdsDxe: loading Boot0002 "UEFI QEMU HARDDISK QM00001 " from PciRoot(0x0)/Pci(0x1F,0x2)/Sata(0x0,0xFFFF,0x0)
BdsDxe: starting Boot0002 "UEFI QEMU HARDDISK QM00001 " from PciRoot(0x0)/Pci(0x1F,0x2)/Sata(0x0,0xFFFF,0x0)
boot: test kernel
silex 0.5.11
memory: 249 MiB usable
paging: lower half unmapped
paging: physmap aliases checked (85 pages)
paging: physmap excludes non-RAM (0xa0000 unmapped)
paging: usable regions mapped
bootimg: 1 file, init 51400 bytes
time: utc 1796779811
frames: 59382 free of 59382
dma: 16 MiB at 0xa00000
heap: ok
traps: ok
ioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)
tsc: 3687 MHz, measured
apic: x2apic, timer 100 Hz
timer: 10 ticks at 1000 Hz in 10014 us
devices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused
caps: ok
cpu: smep smap umip, xsave 832 bytes
cpu: kpti off (rdcl_no)
spec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune
entry: ok
pcid: reused slot kept, reload after an inactive unmap flushed, alias seal and unseal flushed the other spaces (6 kernel, 0 user flushes)
user: init entered at 55 ms
init: started
pcid: page removed while inactive unreadable after reload
fault: faulty child killed alone, dead with vector 14 at its address
…
vm: 173 MiB mapped, first and last page touched
abi: hostile arguments refused
init: all checks passed
pcid: 1 reloads after an inactive unmap, all flushed
physmap: 0 large pages split by seals, 0 kernel frames
```

Après le bilan `physmap:`, QEMU s'arrête de lui-même et `run` affiche
`QEMU terminé (exit status: 33)` : le code 33 signifie le succès. Chaque
ligne est expliquée dans le
[guide de l'utilisateur](docs/manual/user.html#sortie-attendue). Le noyau
de l'archive (`cargo xtask dist`) n'est pas un noyau de test et son `init`
n'est pas celui des tests (`user/dist-init`) : il vérifie sans rien écrire
l'horloge et les notifications, puis attend sans fin ; le noyau finit sur
`kernel: idle, every thread waiting without deadline`, le cœur au repos,
et QEMU tourne jusqu'à ce qu'on l'arrête (scénario `dist-boot`).

## Commandes

`cargo xtask` est un alias de `cargo run --locked -p xtask --`,
utilisable depuis n'importe quel dossier du dépôt ; un `Cargo.lock` en
retard est refusé au lieu d'être récrit en silence.

| Commande | Effet |
|---|---|
| `cargo xtask check` | Toute la suite : `fmt`, `clippy-host`, `test-host`, `docs`, `clippy-kernel`, `clippy-boot`, `clippy-testos`, `qemu-test` dans l'ordre et, à côté, une étape Miri par bibliothèque (`miri-<dossier>`, plus `miri-paging-walk` pour le plus long test de `silex-paging` et `miri-cap-protect`, `-chain`, `-random`, `-sparse` pour les quatre plus longs de `silex-cap`, toutes en même temps, chacune affichée d'un bloc après les autres étapes) ; la première étape en échec arrête toutes les suivantes, Miri compris (interrompu) ; affiche la durée de chaque étape puis le tableau `==> durées` (étapes de la plus coûteuse à la moins coûteuse, puis le total). Exigée avant chaque commit. |
| `cargo xtask check --changed [<git-ref>]` | Boucle rapide : seulement ce que les fichiers modifiés depuis `<git-ref>` (par défaut `HEAD`) peuvent toucher ; affiche son plan avant de l'exécuter et se termine par ``rappel : --changed est une boucle rapide ; avant chaque commit, `cargo xtask check` complet``. |
| `cargo xtask build` | Compile le chargeur et le noyau et assemble la partition EFI dans `target/run/esp` ; affiche `ESP assemblée : <chemin>`. |
| `cargo xtask run` | Comme `build`, puis démarre QEMU avec une fenêtre ; affiche `QEMU terminé (<statut>)`. |
| `cargo xtask test [--jobs <n>]` | Tous les scénarios QEMU sauf les lents, sans fenêtre, `<n>` à la fois au plus (par défaut `SILEX_TEST_JOBS`, sinon deux par cœur, bornés par la mémoire disponible et à 32) ; les lignes de résultat restent dans l'ordre des scénarios ; affiche `scénario <nom> ... ok (<durée>)` ou `scénario <nom> ... FAILED (<durée>) : <raison>`. |
| `cargo xtask test --slow` | Tous les scénarios, lents compris : le lent (`watchdog`, environ 6 minutes, presque toujours à attendre) tourne à côté des autres, sans occuper de tâche ; la commande dure le temps du lent. |
| `cargo xtask test <nom>…` | Les seuls scénarios nommés, lents compris. |
| `cargo xtask test --list` | Chaque scénario, `normal` ou `lent`, et ce qu'il prouve. |
| `cargo xtask dist` | Crée `target/dist/silex-<version>-esp.tar.gz` (partition, licences et `NOTICE`, `README.md`, `CHANGELOG.md`, `docs/dependencies.md`, fichiers suivis par git du manuel, de la conception et des plans — un fichier ignoré n'y entre jamais), reproductible : deux constructions du même commit donnent la même archive, octet pour octet ; refuse un arbre de travail modifié (fichier suivi modifié ou nouveau fichier non ignoré), pour que l'archive soit toujours celle d'un commit ; affiche `archive : <chemin>`. |
| `cargo xtask docs` | Vérifie le manuel HTML ; affiche `manuel vérifié : <n> fichiers, version <X.Y.Z>`. |
| `cargo xtask bump <X.Y.Z>` | Écrit la version partout où elle figure, sauf `CHANGELOG.md` ; affiche `version écrite : <chemin>` par fichier. |

`build` et `dist` ne demandent que la chaîne Rust (et `tar` pour `dist`) :
ni QEMU ni OVMF. `run` et `test` exigent QEMU et OVMF ; `check` exige en
plus le nightly de Miri.

## Variables d'environnement

| Variable | Effet | Défaut |
|---|---|---|
| `SILEX_OVMF_CODE` | Fichier de code d'OVMF ; à définir avec `SILEX_OVMF_VARS` (l'une sans l'autre est refusée), et seuls ces fichiers comptent alors : un fichier absent est refusé, jamais remplacé par un emplacement connu. | emplacements connus (Arch Linux, Debian/Ubuntu, Fedora non vérifié) |
| `SILEX_OVMF_VARS` | Modèle des variables d'OVMF, jamais modifié : chaque scénario en reçoit une copie neuve. | emplacements connus |
| `SILEX_NO_KVM` | `1` : émulation (TCG) imposée même si KVM est utilisable ; `0` ou vide : KVM s'il est utilisable. Toute autre valeur est refusée. | KVM si utilisable |
| `SILEX_TEST_TIMEOUT` | Délai de chaque exécution de QEMU, en secondes (nombre entier supérieur à zéro) ; toute autre valeur est refusée avant de compiler. | `60` |
| `SILEX_TEST_JOBS` | Nombre de scénarios exécutés en même temps quand `--jobs` n'est pas donné (nombre entier supérieur à zéro ; `1` : un à la fois) ; toute autre valeur est refusée avant de compiler. | deux par cœur, au plus une machine par 384 Mio de `MemAvailable`, au plus 32 (1 si le nombre de cœurs est inconnu) |

Une valeur de `SILEX_NO_KVM`, `SILEX_TEST_TIMEOUT` ou `SILEX_TEST_JOBS` qui
n'est pas de l'Unicode valide est refusée ; les chemins d'OVMF sont lus tels quels.
`run`, `test` et `check` (pour son étape `qemu-test`) lisent et valident
toutes leurs variables `SILEX_*` d'un coup, avant de compiler quoi que ce
soit, et affichent toutes les erreurs ensemble, une par ligne.

## Organisation du dépôt

| Dossier | Crate | Rôle |
|---|---|---|
| `boot/` | `silex-boot` | Chargeur UEFI : menu, lecture et projection du noyau, carte mémoire, passage de relais. |
| `kernel/` | `silex-kernel` | Noyau : prise de contrôle du processeur, exceptions, mémoire, console série, panique, arrêt de QEMU. |
| `lib/acpi/` | `silex-acpi` | Lecture vérifiée des tables ACPI (RSDP, XSDT, MADT) sur un accès abstrait à la mémoire physique. |
| `lib/arch/` | `silex-arch` | Constantes de la machine et du périphérique de test `isa-debug-exit` de QEMU. |
| `lib/boot-info/` | `silex-boot-info` | Contrat entre le chargeur et le noyau : `BootInfo` et régions mémoire. |
| `lib/bootmenu/` | `silex-bootmenu` | Logique du menu de démarrage : entrées `Boot####`, `BootOrder`, machine à états, texte affiché. |
| `lib/elf/` | `silex-elf` | Lecture validée d'un exécutable ELF64 x86-64 : le noyau (`ET_EXEC`) et les exécutables statiques indépendants de la position que charge le noyau (`pie` : relocations `R_X86_64_RELATIVE` seules, ni W+X, ni pile exécutable, ni TLS). |
| `lib/bootimg/` | `silex-bootimg` | Format de l'image de démarrage `\silex\boot.img` (programmes, `init` d'abord) : lecture validée par le noyau, écriture par `xtask`. |
| `lib/sched/` | `silex-sched` | Ordonnanceur sans matériel : files par bande, tourniquet et préemption au battement, roue des échéances, temps monotone et UTC. |
| `lib/msg/` | `silex-msg` | Messages sans matériel : mot `info`, tampon de messages, files d'une `Endpoint`, emplacement de réponse, transfert de poignées tout ou rien, filtre de révocation. |
| `lib/frame-alloc/` | `silex-frame-alloc` | Allocateur de trames physiques par compagnons (buddy), métadonnées fournies par l'appelant. |
| `lib/heap/` | `silex-heap` | Tas par classes de taille sur une région virtuelle bornée, mémoire abstraite par un trait. |
| `lib/paging/` | `silex-paging` | Adresses typées, tables de pages à 4 niveaux, projection de la mémoire physique. |
| `lib/trap/` | `silex-trap` | Exceptions et interruptions sans matériel : cadre de trappe, décodage et description des exceptions, descripteurs de la GDT, du TSS et de l'IDT. |
| `lib/abi/` | `silex-abi` | Interface figée entre le noyau et l'espace utilisateur : numéros d'appel système, erreurs, types d'objets, droits, poignées, messages ; masquage des indices venus de l'espace utilisateur (`IndexClamp`). |
| `lib/quota/` | `silex-quota` | Comptes de pages : limite, pages débitées, pages réservées aux comptes enfants ; réserve du noyau et compte racine. |
| `lib/slab/` | `silex-slab` | Objets du noyau par compte, sur des pages de mémoire physique débitées au compte. |
| `lib/cap/` | `silex-cap` | Objets du noyau et capacités : tables de poignées, droits, étiquettes, liste des poignées de chaque objet, fonctions d'appel système. |
| `lib/memobj/` | `silex-memobj` | Objets `Memory` : genres, dérivation, modes de cache, arbre des pages, exclusions de la racine des périphériques. |
| `lib/uspace/` | `silex-uspace` | Bornes de l'espace utilisateur et validation de toute plage `(adresse, longueur)` venue d'un processus, avant copie ; cache de PCID d'un cœur ; règle de la vue utilisateur des tables du noyau isolées. |
| `lib/cpufeat/` | `silex-cpufeat` | Décodage de `CPUID` : protections exigées (SMEP, SMAP, XSAVE), choix de `XCR0`, classe de la zone XSAVE ; mode des tables du noyau (isolées sauf processeur immunisé) et verdict des protections spéculatives. |
| `lib/tsc/` | `silex-tsc` | Fréquence du TSC : mesure du chargeur autour de `Stall`, base de temps ; CPUID (feuille 0x15) retenu seulement d'accord avec elle ; bornes de vraisemblance. |
| `lib/uart16550/` | `silex-uart16550` | Pilote du port série UART 16550. |
| `test/testos/` | `silex-testos` | Application UEFI de test qui joue « l'autre système » ; jamais livrée. |
| `user/sys/` | `silex-sys` | Bibliothèque des programmes : `_start`, enveloppes des appels système, panique vers `process_exit`. |
| `user/init/` | `silex-init` | `init` de test, premier programme de l'image de démarrage des tests ; jamais livré. |
| `user/dist-init/` | `silex-dist-init` | `init` de l'archive `dist` : vérifie sans écrire l'horloge et les notifications, puis attend sans fin. |
| `xtask/` | `xtask` | Construction, partition EFI, QEMU, scénarios, `check`, `dist`, `docs`, `bump`. |

Les crates `lib/*` sont `no_std` et interdisent `unsafe`
(`#![forbid(unsafe_code)]`) ; elles sont testées sur l'hôte et sous Miri.
La seule dépendance tierce est la crate `uefi`, pour le chargeur et
`silex-testos` (voir [docs/dependencies.md](docs/dependencies.md)).

## Feuille de route

Sept étapes ; le jalon N.M donne une version mineure qui suit la
précédente sans trou. Silex en est à l'**étape 1**, jalons 1.1 à 1.5
faits.

| Étape | Contenu | Ce qu'on voit à la fin | Versions | État |
|---|---|---|---|---|
| 1 | Noyau : mémoire, fils, messages, capacités | deux processus isolés qui s'échangent des messages | 0.1.0 – 0.8.0 | en cours (jalons 1.1 à 1.5 faits) |
| 2 | Bus PCI et pilotes virtio (disque, écran, entrées) | une image à l'écran, clavier et tablette lus, disque lu et écrit | 0.9.0 – 0.14.0 | à faire |
| 3 | Système de fichiers, terminal ; autorisations et quotas (forme texte), localisation | un shell qui lit et écrit des fichiers, en français ou en anglais | 0.15.0 – 0.21.0 | à faire |
| 4 | Bibliothèque standard Rust sur Silex | un programme Rust ordinaire tourne sur Silex | 0.22.0 – 0.26.0 | à faire |
| 5 | Compilateur Rust sur Silex | **Silex construit Silex** (système minimal viable) | 0.27.0 – 0.33.0 | à faire |
| 6 | Compositeur, bureau, fichiers, autorisations graphiques — développés sur Silex | on démarre sur le bureau | 0.34.0 – 0.41.0 | à faire |
| 7 | Pile réseau, pare-feu, DNS, SSH | on se connecte en SSH depuis l'hôte | 0.42.0 – 0.49.0 | à faire |

L'étape 1 est découpée en huit jalons ; le jalon 1.N donne la version
0.N.0. Les ajouts au noyau demandés par les étapes 2 à 4 (N1 à N19, voir
la [conception](docs/design/2026-12-07-silex-os-design.md), 6.2) y sont
répartis :

| Jalon | Contenu | État |
|---|---|---|
| 1.1 | Espace de travail, `xtask`, chargeur UEFI et menu de démarrage, noyau qui écrit sur le port série, banc de test QEMU | fait (version 0.1.0, publiée) |
| 1.2 | Allocateur de pages physiques, tables de pages, tas du noyau | fait (version 0.2.5, locale) |
| 1.3 | GDT, IDT, exceptions, APIC local, minuterie | fait (version 0.3.0, locale) |
| 1.4 | Objets du noyau, table de capacités, quotas ; étiquettes de 64 bits, `handle_info`, modes de cache, arène DMA, message MSI, espaces d'adressage sans fil, comptes de pages (N1–N3, N7, N9, N11, N12) | fait (version 0.4.0, locale) |
| 1.5 | Mode utilisateur, appels système, processus, ordonnanceur, notifications ; isolation des tables du noyau et protections contre l'exécution spéculative ; heure UTC, budget de processeur, priorités, stockage local aux fils, attente par adresse (N5, N8, N11, N13, N16–N18) | fait (version 0.5.0, locale) |
| 1.6 | Messages, notifications liées, interruptions livrées ; échéances, `PeerClosed`, révocation par étiquette, plusieurs fils en réception (N4, N6, N15, N19) | en cours (tâches 1 et 2 faites) |
| 1.7 | `init`, manifeste, surveillance et relance ; tables ACPI pour `init` (N10) | plan écrit, à faire |
| 1.8 | Plusieurs cœurs (SMP) ; affinité, interruptions dirigées (N3, N14) | plan écrit, à faire |

**Publication.** Seule la version 0.1.0 est publiée sur GitHub. Rien
d'autre n'y est poussé avant que le bureau fonctionne (fin du jalon 6.8) :
chaque commit donne une version locale (manifestes, `CHANGELOG.md`,
manuel à jour), vérifiée par la porte de qualité locale.

## Limites connues

- **Windows avec BitLocker, Linux chiffré avec une clé scellée au TPM** :
  lancé par le menu de Silex, un tel système demandera sa **clé de
  récupération**. La chaîne de démarrage mesurée change (Silex s'y
  ajoute), si bien que la clé du disque scellée au TPM n'est pas libérée
  et que la clé de récupération est demandée. Ayez-la sous la main avant
  d'essayer, ou démarrez ce système depuis le menu de démarrage du
  micrologiciel lui-même.
- Validé sous QEMU et OVMF seulement ; jamais démarré sur un ordinateur
  réel. Le chargeur n'est pas signé et ne démarre donc pas sur une machine
  où Secure Boot est activé.
- Port série seulement : après le passage au noyau, rien n'est dessiné à
  l'écran et aucune touche n'est lue.
- Un seul cœur est utilisé (plusieurs : jalon 1.8) ; les messages n'ont
  pas encore de chemin rapide, de notification liée ni de révocation par
  étiquette (jalon 1.6, en cours) ; le seul programme est l'`init` de test
  (ses enfants `ping` et `pong` sont des points d'entrée de son image). Démarrage jusqu'au premier processus : 55 ms sous
  KVM depuis 0.5.2 (cible de 100 ms, vérifiée par les bancs), 84 ms sans
  KVM.
- Pagination à 5 niveaux : un micrologiciel qui l'a activée (`CR4.LA57`)
  est refusé (`boot: error: unsupported paging mode`), le chargeur ne
  construisant que des tables à 4 niveaux. Ce refus est prouvé par le
  scénario `la57`, qui marque `LA57` dans le `CR4` lu (l'OVMF de QEMU
  n'active jamais ce mode) ; la lecture matérielle de `CR4` sur un
  micrologiciel réellement en 5 niveaux n'est pas éprouvée.
- Processeur sans NX (bit `NX`/`XD` absent de `CPUID`, par exemple désactivé
  dans le micrologiciel) : refusé avant toute allocation
  (`boot: error: unsupported CPU: no NX`), le chargeur activant `EFER.NXE`
  avant le saut. Ce refus est prouvé par le scénario `no-nx`, qui retire
  le bit NX de la valeur lue (le processeur virtuel de QEMU l'offre
  toujours) ; la lecture matérielle de `CPUID` sur un processeur sans NX
  n'est pas éprouvée.
- Mémoire vive au-delà de 128 Tio moins 2 Gio (`PHYSMAP_LIMIT`) : ni
  projetée ni utilisable, le noyau la reçoit réservée. Le chargeur prend
  toutes ses pages en dessous et vérifie, avant le passage de relais, que
  le noyau pourra lire ses tables de pages, ses segments et sa pile
  (`boot: error: cannot map kernel: kernel memory outside the physical
  mapping` sinon, prouvé par le scénario `outside-physmap`) ; une machine
  réelle aussi grande n'a jamais été essayée.
- Reconnaissance de Silex dans le menu : une entrée est prise pour Silex
  si elle désigne son fichier (en général `\EFI\BOOT\BOOTX64.EFI`) sur sa
  partition. Deux cas restent imparfaits :
  - une entrée sans nœud « Hard Drive » (sans partition) dont le fichier
    est celui de Silex est cachée comme si c'était Silex, même si elle
    désigne un autre support ;
  - si le micrologiciel ne donne pas la partition du chargeur, une entrée
    qui désigne ce fichier sur une partition est proposée : Silex peut alors
    figurer dans son propre menu (le choisir relance Silex).
- Menu de démarrage : touches `1` à `9` (démarrent la
  ligne de ce numéro), flèches haut et bas (sélection), Entrée (démarre la
  ligne sélectionnée) ; toute touche arrête le compte à rebours. Ses
  limites :
  - huit autres systèmes au plus (neuf lignes, une touche chiffre
    chacune) ; les suivants ne sont pas proposés, et le menu le dit sur
    une ligne `boot: <n> more entries not shown` ;
  - une entrée `Boot####` de plus de 4 Kio n'est pas lue : elle est
    signalée sur sa ligne, juste avant le menu,
    `boot: entry Boot#### skipped (too large)` (huit au plus, les
    suivantes comptées par `boot: <n> more entries skipped (too large)`) ;
    sans autre système, donc sans menu, rien n'est signalé ;
  - les descriptions sont limitées à 64 caractères ASCII imprimables,
    tout autre caractère étant montré `?` ; une entrée sans description
    est nommée d'après sa variable (`Boot0003`) ;
  - une entrée sans nœud « fichier » (les entrées que le micrologiciel
    crée lui-même pour un support USB, le réseau PXE, un disque entier)
    n'est pas proposée, pas plus qu'une application du micrologiciel
    (catégorie `APP` : shell UEFI, outils du constructeur).
- Forme des entrées lancées : chemin complet (support, partition,
  fichier ; introuvable, il est chargé une seconde fois après la
  connexion de tous les contrôleurs, scénario `reconnect-full-path`),
  forme courte (partition puis fichier, ci-dessous) ou fichier
  seul (sans support ni partition) ; une entrée en fichier seul est
  lancée depuis le premier volume où le chargement du fichier réussit,
  dans l'ordre d'EDK2 : supports amovibles, puis disques fixes, puis
  volumes sans périphérique bloc (dans chaque classe, l'ordre du
  micrologiciel). Introuvable, elle est cherchée une seconde fois après
  la connexion de tous les contrôleurs (scénario `reconnect-file-only`).
  Cet ordre ne vaut que parmi les volumes déjà connectés : la connexion
  n'a lieu qu'après un premier échec, alors qu'EDK2 connecte tout avant
  d'ordonner. Si un disque fixe déjà connecté et un support amovible pas
  encore connecté portent tous deux le fichier, Silex lance celui du
  disque fixe, EDK2 celui du support amovible. Une entrée sans
  données optionnelles est lancée sans options de chargement. Tout cela
  est éprouvé sous QEMU (scénarios `chainload`, `full-path`, `file-only`,
  `no-options`), sur le disque de QEMU, partitionné en MBR ; une partition
  GPT n'est éprouvée que par les tests sur l'hôte.
- Disques clonés : une entrée de démarrage en forme courte (nœud « Hard
  Drive » puis fichier, comme l'écrivent Windows et `efibootmgr`) est
  lancée depuis la première partition qui désigne la même partition selon
  la règle du micrologiciel de référence (EDK2), chaque nœud « Hard
  Drive » du volume étant comparé, ceux d'une partition imbriquée
  compris : mêmes numéro de
  partition, format et type de signature, et même signature (16 octets de
  GUID, ou 4 octets de signature MBR) ; le début et la taille ne comptent
  pas, si bien qu'une partition déplacée ou agrandie qui garde son GUID
  démarre toujours. Deux disques copiés bloc à bloc ont des partitions
  identiques : c'est alors la première trouvée par le micrologiciel qui
  démarre, peut-être celle de l'autre disque.
- Hôtes exercés : la machine de développement, sous Arch Linux ; Ubuntu
  24.04 seulement par l'intégration continue de la version 0.1.0, en
  émulation (sans KVM).

## Documentation

- [Manuel HTML](docs/manual/index.html) : guides de l'utilisateur, de
  l'administrateur et du développeur, référence des appels système,
  messages, commandes et variables ; il s'ouvre dans un navigateur, sans ressource externe.
- [Conception d'ensemble et étape 1](docs/design/2026-12-07-silex-os-design.md) :
  architecture, objectifs, feuille de route et décisions.
- [Spécifications des étapes 2 à 7](docs/design/README.md) : ordre des
  étapes, décisions transversales (autorisations, quotas, pare-feu, bac à
  sable, localisation, multi-fil), ajouts au noyau, et un document par
  étape.
- [Charte graphique du bureau](docs/design/desktop/charte.md) : couleurs,
  six schémas en clair et sombre, typographie, icônes, composants,
  sécurité visible ; maquettes HTML à construire depuis leurs sources
  ([mode d'emploi](docs/design/desktop/README.md)).
- Plans des jalons, tâche par tâche :
  [1.1](docs/plans/2026-12-07-silex-jalon-1.1-demarrage.md),
  [1.2](docs/plans/2026-12-07-silex-jalon-1.2-memoire.md) et
  [1.3](docs/plans/2026-12-07-silex-jalon-1.3-interruptions.md)
  (exceptions, interruptions, minuterie),
  [1.4](docs/plans/2026-12-08-silex-jalon-1.4-objets-capacites.md)
  (objets et capacités) et
  [1.5](docs/plans/2026-12-08-silex-jalon-1.5-processus-ordonnanceur.md)
  (processus et ordonnanceur ; écarts et mesures dans sa section
  « Clôture ») : faits ;
  [1.6](docs/plans/2026-12-08-silex-jalon-1.6-messages.md) (messages),
  [1.7](docs/plans/2026-12-08-silex-jalon-1.7-init.md) (`init`) et
  [1.8](docs/plans/2026-12-08-silex-jalon-1.8-plusieurs-coeurs.md)
  (plusieurs cœurs) : écrits, à faire. Les nombres qu'ils figent (appels
  système, erreurs, droits) et les décisions qu'ils prennent sont portés
  dans la conception d'ensemble (4.2 à 4.6, 6.2, 6.3).
- [Journal des versions](CHANGELOG.md).

## Licence

Double licence, au choix : [MIT](LICENSE-MIT) ou
[Apache-2.0](LICENSE-APACHE).

Ressources tierces, sous leur propre licence (charte et maquettes du
bureau, `docs/design/desktop/`, pas encore livrées dans le système) :
icônes IconPark — Copyright 2019-present Bytedance Inc. — Apache License
2.0, fichiers intacts, images dérivées par des retouches déclarées ;
polices Atkinson Hyperlegible Next — Copyright 2020-2024 The Atkinson
Hyperlegible Next Project Authors — et JetBrains Mono — Copyright 2020
The JetBrains Mono Project Authors — sous SIL Open Font License 1.1.
Mentions complètes dans le fichier `NOTICE`, origine et versions dans
[docs/dependencies.md](docs/dependencies.md).
