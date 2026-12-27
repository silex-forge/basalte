# Basalte

Basalte est le noyau du système d'exploitation
[Silex](https://github.com/silex-forge/silex) : un micro-noyau à capacités écrit
de zéro en Rust, pour x86_64, démarré par UEFI. Il ne garde que la mémoire,
l'ordonnancement, les messages et les capacités ; tout le reste — pilotes,
fichiers, réseau, fenêtrage — vivra dans des processus isolés qui ne
peuvent agir que sur ce qu'on leur a explicitement confié. Quand deux
exigences s'opposent, l'ordre tranche : sécurité, performance, légèreté,
qualité, stabilité, beauté.

**Place dans Silex.** Silex est découpé en projets à noms de pierres :
Silex, le système qui assemble le tout (dépôt
[`silex-forge/silex`](https://github.com/silex-forge/silex)) ; Basalte, ce dépôt,
le noyau et son banc de test QEMU ; Galet, le chargeur de démarrage UEFI
(dépôt `silex-forge/galet`) ; Jaspe, la boîte à outils graphique ; Pyrite, le
compilateur Rust et la bibliothèque standard ; Géode, le répertoire
d'applications.
Basalte correspond à l'étape 1 de la feuille de route de Silex ; les
étapes 2 à 7 (pilotes, fichiers, bibliothèque standard, compilateur,
bureau, réseau) sont décrites dans le dépôt Silex, `docs/design/`. Le
système démarré reste nommé Silex : menu de démarrage, dossier `\silex\`
de la partition EFI, bannière du noyau sur le port série.

**État : 0.44.1 — supervision, premiers pilotes, fils sur tous les cœurs, image partagée en lecture seule, DMA confiné par l'IOMMU, blocs DMA à la demande, heure murale réglable, interruptions remappées, pages épinglées, zones de l'affichage dérivables, mémoire partagée révocable, échéances à 10 µs.** Le noyau démarre sous UEFI,
isole les processus, borne leurs ressources et livre messages, capacités
et interruptions. Le premier processus, `init`, lit un manifeste compilé,
lance les services et les surveille. Un service peut tomber puis repartir
sans que ses clients changent de poignée. Si son démarrage échoue ou si
`init` l'abandonne, les clients reçoivent `PeerClosed`.

Un pilote en espace utilisateur peut demander deux ports et une ligne
d'interruption sans recevoir la racine qui les distribue. Lancez
`cargo xtask test virtio-probe` pour voir un pilote virtio complet en espace
utilisateur (ECAM, BAR, file en mémoire DMA, MSI-X), et
`cargo xtask test ioports irq-line keyboard-probe` pour voir le clavier
de QEMU livrer les codes d'appui et de relâchement d'une touche.

Pour voir la supervision en action, lancez
`cargo xtask test services restart-limit start-failed supervisor-death`. L'image de test
ordinaire lance le service de sondes `probes`, puis arrête QEMU.
L'archive de distribution utilise le même `init` avec un seul service
`status`, qui vérifie l'horloge et les notifications, dessine une ligne
en bas de l'écran puis se met au repos. Les fichiers, le réseau et le
bureau relèvent des étapes suivantes de Silex.

Les bibliothèques du noyau sont écrites en Rust sans dépendance tierce.
Les règles de livraison des interruptions sont testées sous Miri et
par un explorateur d'entrelacements en cohérence séquentielle et x86-TSO.
Le [manuel HTML](docs/manual/index.html) décrit les mesures, les
scénarios QEMU et les limites de chaque version. Les versions publiées
sont celles des tags `v*` du dépôt (0.8.1 à l'écriture de ces lignes).
Voir les correctifs ci-dessous avant toute utilisation d'une ancienne
version.

## Sécurité

**Les versions 0.6.2 à 0.6.10 portent un usage après libération dans le
noyau** (constat C1 de la relecture indépendante du 2026-12-12), y compris
la version 0.6.6 publiée sous tag : un processus sans privilège qui
appelle (`call`) un receveur d'un processus mourant en déplaçant dans le
message la dernière poignée de l'`Endpoint` fait rendre l'enregistrement
de cet objet avant que le noyau n'y inscrive l'appelant en attente —
écriture dans de la mémoire libérée, puis double libération. Corrigé en
0.6.11 (l'appelant tient l'`Endpoint` avant la livraison ; preuve sous
QEMU par la sonde `uaf:`). N'utilisez aucune version de 0.6.2 à 0.6.10.

**Jusqu'à 0.6.12, un pilote pouvait arrêter ou figer la machine par ses
interruptions** (constats m5 et s1 de la même relecture ; défaut latent :
aucun pilote réel n'existe avant l'étape 2). Une interruption levée sur un
vecteur étranger (16 à 32, 255 — le pilote écrit lui-même la donnée MSI de
son périphérique) était une panique du noyau ; une ligne qui se relève
sans acquittement interrompait chaque retour vers l'anneau 3, et plus
aucun fil n'avançait, pas même celui qui aurait tué le pilote. Depuis
0.6.13 un vecteur étranger est compté et clos, et le noyau masque le
vecteur relevé sans acquittement (priorité de tâche de l'APIC local)
jusqu'à l'acquittement, à défaut jusqu'au battement suivant : deux
interruptions par battement au plus. Les vecteurs 240 à 255 (dont 254,
la minuterie) ne peuvent pas être retenus ainsi : depuis 0.21.0, avec une
IOMMU Intel qui remappe les interruptions, un périphérique ne livre plus
que les vecteurs 33 à 239 que le noyau a posés dans sa table ; sans elle,
la limite demeure.

## Ce qui fonctionne aujourd'hui

- **Protocole de démarrage** : ce que le chargeur remet au noyau est
  défini ici, par les crates `basalte-boot-info` (contrat `BootInfo`),
  `basalte-paging` (tables de pages construites avant le noyau : noyau
  dans la moitié haute, jamais une page à la fois inscriptible et
  exécutable, seule la mémoire vive dans la projection de la mémoire
  physique), `basalte-elf`, `basalte-arch` et `basalte-tsc`. Le chargeur
  lui-même, Galet (menu de démarrage, lecture et projection du noyau),
  est un dépôt à part qui dépend de ces crates ; voir
  [Galet, le chargeur](#galet-le-chargeur).
- **Noyau** (`basalte-kernel`) : il prend le contrôle du processeur, retire
  la moitié basse de l'espace d'adressage, vérifie ses tables de pages
  réelles et écrit ses contrôles sur le port série ; une panique s'affiche
  sur le port série et arrête QEMU en échec.
- **Journal du noyau** (0.6.17) : tout ce que dit le noyau entre dans un
  tampon circulaire de 65 472 octets, de taille fixe et sans allocation —
  le « dmesg » du système. Le port série en est une sortie (absent, il est
  vu avant d'être programmé et ne coûte rien ; bloqué, il est coupé après
  un seul délai borné) ; la région préservée du contrat de démarrage
  version 11 en est une autre, tenue à jour ligne par ligne, panique
  comprise, pour que le chargeur l'écrive dans `\silex\dmesg.log` au
  démarrage suivant. Le chargeur épinglé réserve cette région : sous QEMU
  le noyau dit `dmesg: preserved in a 64 KiB region kept by the loader`.
  Les scénarios `dmesg` et `dmesg-panic` relisent une région de test ;
  aucun scénario de ce dépôt ne joue deux démarrages de suite pour voir
  le fichier écrit.
  Depuis 0.6.20 la région est prise dès la lecture de la carte mémoire
  (fenêtre à tables statiques, sans allocateur), et une panique plus
  précoce encore la cherche elle-même. Depuis 0.6.21 `init` reçoit le
  journal en lecture seule (capacité de départ d'indice 8 : seize pages au
  même format, tenues à jour ligne par ligne, jamais inscriptibles par un
  processus). Rien de secret n'entre dans le journal ; à noter pour plus
  tard : une panique y écrit des adresses du noyau en clair, ce qu'il
  faudra masquer le jour où le noyau sera chargé à une adresse aléatoire.
- **Interface pour les autres dépôts** (0.6.26) : `basalte-abi` et
  `basalte-sys` se prennent par dépendance git épinglée par révision ; la
  règle de compatibilité est écrite (ajouts compatibles, rupture marquée
  par `ABI_REVISION`), voir le manuel du développeur.
- **Démarrage de diagnostic** (0.6.20) : quand le chargeur pose le bit de
  diagnostic du contrat de démarrage, le noyau redémarre la machine **à
  chaud** dix secondes après le repos, et aussitôt après une panique, pour
  que le chargeur retrouve le journal en mémoire et l'écrive dans un
  fichier — utile sur une machine sans port série. Deux moyens, rien
  d'autre : le port `0xCF9`, puis le registre de réinitialisation de la
  FADT s'il est dans l'espace des ports ; aucun appel au micrologiciel.
  Sans ce bit, jamais de redémarrage automatique. Au mieux : rien ne
  garantit que la mémoire vive survive à la réinitialisation d'une
  machine réelle. Les scénarios `diag-panic`, `diag-panic-early` et
  `diag-rest` lèvent ce bit dans un noyau de test : l'entrée de
  diagnostic du chargeur elle-même n'est jouée par aucun scénario d'ici.
- **Journal de service** (0.7.13) : un service dont le manifeste déclare
  `log` reçoit un journal à son nom (`log_write`, une ligne de 120 octets
  au plus, écrite `nom: texte` par le noyau, débit borné, lignes refusées
  comptées). C'est la voie d'`init` et des services vers le journal du
  noyau, le port série et l'écran dans un noyau livré, sans appel de
  développement.
- **Arrêt et redémarrage** (0.7.14) : un service dont le manifeste
  déclare `power` peut éteindre la machine (`system_power`, état S5 de
  l'ACPI lu dans la FADT et le paquet `_S5` de la DSDT, sans interpréteur
  AML) ou la redémarrer (registre de réinitialisation de l'ACPI, port
  `0xCF9`, puis triple faute). Sans cette capacité, aucun appel ne le
  permet, et les ports qui éteignent la machine ne se donnent à aucun
  pilote. Une machine sans S5 lisible rend `NotSupported` et continue.
  L'arrêt a éteint un portable réel avec le noyau 0.7.16 (constat de
  l'assemblage, pas de ce dépôt) ; le redémarrage n'y a pas été essayé.
- **Variante du noyau dite au démarrage** (0.10.0) : la ligne qui suit la
  bannière est `kernel: shipped (no development system calls)` ou
  `kernel: development (debug system calls present)`, tirée de la
  condition qui compile ou non les appels de développement. Une image à
  livrer se vérifie en exigeant la première.
- **Tables SMBIOS** (0.9.0) : si le chargeur transmet leur point
  d'entrée (drapeau `BOOT_INFO_SMBIOS`, contrat version 11 conservé : un
  chargeur plus ancien démarre comme avant), le noyau le vérifie contre la
  carte mémoire, avec ses sommes de contrôle et les bornes de sa table,
  puis en remet une copie scellée, en lecture seule, au seul service dont
  le manifeste déclare `smbios`. Rien n'est remis si une vérification
  échoue. Ces tables portent des numéros de série : le service n'en expose
  que le fabricant et la version du micrologiciel. Le chargeur épinglé ne
  transmet pas encore ce point d'entrée : sous QEMU, un noyau de test joue
  son rôle ; rien sur matériel réel.
- **Mémoire de la machine** (0.8.0) : `system_info` rend à tout
  processus, sans capacité, les octets utilisables et les octets de
  mémoire vive de la carte du micrologiciel — des faits figés au
  démarrage, rien qui varie dans le temps, aucune adresse.
- **Écran** (0.6.19) : pendant le démarrage le noyau écrit ses lignes sur
  le tampon d'écran laissé par le chargeur, en texte seul, avec une police
  de 5 points sur 7 embarquée (`basalte-screen`, aucune dépendance) :
  largeur, hauteur, pas et format des points sont validés par le noyau,
  rien n'est écrit sans écran. Depuis 0.7.13 il y écrit aussi les lignes
  d'`init` et des services, et s'arrête quand un service projette le
  tampon (`screen: handed to a service`) ; le service `status` de l'archive
  dessine sa ligne d'état sur la dernière rangée. Une panique reprend
  l'écran, le repeint de tout ce qui a été dit et s'y écrit en rouge clair,
  même avant la lecture de la carte mémoire (projection par des tables
  statiques, sans allocateur) ; un `init` qui finit en échec rend aussi
  l'écran au noyau. Depuis 0.7.15 la poignée du tampon porte `TRANSFER` :
  le service qui la reçoit peut la passer à un autre dans un message.
  Éprouvé sous QEMU. Sur un ordinateur réel, rien n'est vérifié par ce
  dépôt : l'assemblage (dépôt Silex) rapporte un démarrage jusqu'au
  bureau sur un portable, seule machine essayée, avec le noyau 0.7.16.
- **Mémoire du noyau** (jalon 1.2) : allocateur de trames physiques (buddy
  binaire, `basalte-frame-alloc`), projection et retrait de pages dans ses
  propres tables, tas de 16 Mio (`basalte-heap`) derrière l'allocateur
  global. Épuisement des trames et du tas éprouvé : refus propre, tout
  rendu.
- **Exceptions, interruptions, minuterie** (jalon 1.3) : GDT, TSS avec
  trois piles de secours gardées, IDT de 256 portes ; toute exception du
  processeur est décrite sur le port série au lieu d'une triple faute ;
  tables ACPI lues et vérifiées (`basalte-acpi`), APIC local en x2APIC ou
  xAPIC, minuterie étalonnée par le TSC.
- **Objets et capacités** (jalon 1.4) : tables de poignées, droits
  décroissants, étiquettes, objets payés par le compte de leur créateur
  sous quota ; mémoires dérivées, projetées et protégées, espaces
  d'adressage par processus, racine des périphériques, arène DMA.
- **Processus et ordonnanceur** (jalon 1.5) : entrée `syscall`, appels à
  travail borné dont aucun ne peut faire paniquer le noyau (table dans la
  [référence](docs/manual/reference.html#appels)) ; SMEP, SMAP, UMIP, état
  x87/SSE/AVX par fil ; `init` chargé depuis une image de démarrage à une
  adresse tirée au hasard, pile et tampon de messages dans une même page
  de 2 Mio (0.30.1 : creuser la pile ne débite rien au compte) ; ordonnanceur préemptif à quatre bandes,
  budgets de processeur, échéances, attente par adresse ; isolation des
  tables du noyau (contre Meltdown, avec PCID) et protections contre
  l'exécution spéculative.
- **Messages et interruptions** (jalon 1.6) : `call`, `receive`, `reply`,
  `reply_receive` servis par les files d'une `Endpoint`, plusieurs fils en
  réception, transfert de poignées tout ou rien (le receveur
  déclare combien il en accepte dans le prochain message, aucune par défaut), échéances, chemin rapide
  qui bascule directement vers le fil réveillé (compté par le noyau et
  exigé par les scénarios), sorties d'attente par mort
  ou destruction de l'autre bout (`PeerClosed`) ; notification orpheline
  (0.35.0) : quand plus personne ne peut la signaler (aucune poignée
  `SEND`, plus de fin ni de vecteur qui la tienne), chaque `wait` rend
  aussitôt le bit réservé `NOTIFY_ORPHANED` (63), ses fils en attente
  réveillés avec lui, et `handle_info` compte ses émetteurs ; notifications liées et
  interruptions livrées (une porte d'un mot par vecteur, sans verrou dans
  le gestionnaire ; un vecteur relevé sans acquittement est masqué par le
  noyau, deux interruptions par battement au plus, et un vecteur étranger
  est compté sans panique) ; révocation par étiquette bornée et reprenable ; banc
  `ipc-bench` (un aller-retour mesuré entre 1,3 et 1,6 µs sous KVM sur la
  machine de développement, selon le passage). Depuis 0.24.0, les bancs
  ne dépendent plus de la fréquence de l'hôte : chaque mesure est
  rapportée à un travail de référence mesuré dans la même exécution
  (`basalte_abi::reference`) et tenue à sa valeur nominale avec une marge
  relevée et documentée ; le scénario `bench-regression` prouve qu'une
  régression de ×1,5 est refusée (manuel du développeur, « Bancs
  indépendants de l'hôte »).
- **Supervision** (jalon 1.7) et **pilotes** (jalon 1.9) : manifeste
  contrôlé au montage de l'image puis relu au démarrage, relances
  bornées, fin des descendants quand le service meurt. Le noyau applique
  les redirections ISA de la MADT. Une ligne de niveau est masquée de la
  livraison à l'acquittement ; une ligne sur front ne l'est jamais, le
  front reçu entre-temps est retenu puis signalé à l'acquittement. Les objets `IoPorts` bornent
  tout accès aux ports. La bibliothèque `basalte-sys` propose une attente
  active préemptible de 2 ms au plus par demande.
- **Fin d'un prêteur** (0.10.2) : un processus qui finit (sortie,
  panique, faute, mort) alors qu'un autre tient encore une mémoire qu'il
  lui a confiée est signalé mort aussitôt ; avant, `init` n'apprenait
  jamais sa fin et ne le relançait pas. Les pages prêtées restent débitées
  au mort, ni rendues ni réutilisées tant que l'emprunteur les projette,
  et le reste de sa limite revient à son superviseur avant la
  notification. Tout nouvel usage de la poignée prêtée (projection,
  dérivation, double, envoi) rend `PeerClosed` ; l'emprunteur la ferme et
  retire sa projection, et les dernières pages reviennent alors. Sonde
  `lend:` du scénario `boot`.
- **Variables locales aux fils** (0.11.0) : un programme indépendant de
  la position peut avoir un `PT_TLS` (alignement d'au plus 4 Kio, au plus
  1 Mio, `.tdata` dans un segment chargé ; un segment hostile est refusé
  par `ElfError::ThreadLocal`). `init` prépare le bloc du fil initial de
  chaque service qui en a un (variante II d'x86-64 : `.tdata` relogée,
  `.tbss` à zéro, `fs:0` qui pointe sur lui-même, `fs:8` et `fs:16`
  l'adresse et la taille de `.eh_frame_hdr`) et pose `FS`. Le service
  `ping` du scénario `services` lit et écrit ses variables par
  `fs:[x@tpoff]`, comme `#[thread_local]`.
- **Crates de l'exécution sous `std`** (0.11.0) : `basalte-abi`,
  `basalte-arch`, `basalte-heap`, `basalte-manifest` et `basalte-sys` ont
  la fonctionnalité `rustc-dep-of-std` (`basalte-elf` et `basalte-uspace`
  depuis 0.12.0, `basalte-bootimg` depuis 0.13.0) ; sous elle, `basalte-sys` ne
  définit ni `_start` ni gestionnaire de panique. `cargo xtask std-dep`
  les construit comme le fait `std` (Pyrite, la `std` de Silex).
- **Mémoire partagée révocable** (0.38.0) : qui dérive une mémoire avec
  le droit `REVOKE` la reprend par `memory_revoke` à tous ceux à qui il l'a
  confiée ; au retour, plus aucun cœur n'y lit ni n'y écrit. Un
  périphérique attaché à la source, lui, n'est pas arrêté (ordre à suivre
  dans la conception). La mort de celui qui a dérivé la reprend de même,
  avant que sa fin ne soit annoncée. Qui la projette l'accepte
  (`ACCESS_REVOCABLE`). Conception :
  `docs/design/2026-12-26-revocation-des-projections.md`.
- **Lancer depuis un processus** (0.12.0) : `basalte_sys::spawn`
  (fonctionnalité `spawn`) est le chargeur d'`init` rendu commun ; tout
  processus lance un programme sur son propre quota, ne lui donne que les
  poignées qu'il nomme, et lui passe arguments, environnement, dossier
  courant et poignées nommées par un bloc de lancement borné et validé
  (`basalte-manifest::launch`, lu par `basalte_sys::start::launch_block`).
  L'identifiant d'un processus vient du noyau (`process_status`, page
  `PROCESS_STATUS_ID`), et depuis 0.37.0 son quota entier en un appel :
  pages débitées, réservées à ses enfants, limite
  (`basalte_sys::process_quota`). Un fil peut apprendre sa propre faute
  (`thread_set_fault_handler`, appel 32, sur une pile de secours : « has
  overflowed its stack ») ; le parent lit cause, adresse et instruction.
  Le nombre de cœurs se lit sans capacité (`system_info`, page
  `SYSTEM_INFO_CPUS`). Scénario `spawn`.
- **Capacités transmissibles et espace de noms** (0.13.0) : `log+give` et
  `endpoint:<service>+give` au manifeste font donner ces capacités avec
  `DUPLICATE`, et seulement elles : un service peut alors passer son
  journal ou ses fichiers à ses enfants ; jamais par défaut. Le bloc de
  lancement porte un espace de noms (préfixes et poignées, drapeau
  héritable, version 2 seulement s'il y en a un) ; son sens est celui
  d'Ardoise (fichiers) et de Pyrite (`Command`). `basalte-bootimg` a
  `rustc-dep-of-std`.
- **Point de réception étiquetable** (0.14.0) : `receive+tag` au manifeste
  donne au service `SEND`, `DUPLICATE` et `TRANSFER` sur son propre point
  de réception (jamais `MANAGE`) : il y étiquette des poignées et les
  révoque dans l'espace `SERVER_TAG` (bit 63), qu'`init` n'utilise
  jamais. Scénario `receive-tag`.
- **Débit de journal accordé** (0.14.0) : `log:rate=<n>K` au manifeste
  élève le débit du journal d'un service, du défaut (2 Kio/s) au plafond
  du noyau (`LOG_RATE_MAX`, 8 Kio/s) ; ailleurs le défaut ne change pas.
  Scénario `log-rate`.
- **Horloge sans appel** (0.15.0) : le noyau publie l'horloge de
  `clock_now(0)` dans une page en lecture seule projetée dans chaque
  processus à `CLOCK_PAGE` ; `basalte_sys::clock_monotonic` la lit sans
  entrer dans le noyau et rend la même valeur. Scénario `clock-page`.
- **Fils sur tous les cœurs** (0.16.0) : chaque cœur démarré sert les
  fils des processus, une file par cœur, vol de travail et réveil par
  interruption entre processeurs ; invalidation des TLB sur tous les
  cœurs avant qu'une trame ne revienne ; le noyau reste sérialisé par un
  seul verrou. Les fils d'`init` restent au cœur 0. `cpu_count()` rend
  les cœurs en service. Sondes `smp:` (accélération d'un calcul, course
  sous un verrou, horloge entre cœurs, retrait d'une page lue ailleurs,
  mort pendant le calcul) ; scénarios `boot-smp2`, `boot-smp4`,
  `boot-smp8` et `BASALTE_TEST_SMP=<n>` pour toute la suite.
- **Image partagée en lecture seule** (0.17.0, A1 et A25 de Pyrite) :
  l'image de démarrage porte `EXECUTE` et `TRANSFER` ; un service qui
  déclare `boot-image+give` en dérive la fenêtre d'un fichier et la
  donne ; chaque lecteur la projette sans copie, sur les mêmes trames,
  sans débit que ses tables, et rien n'en devient jamais inscriptible.
  `basalte_sys::spawn::Loader::spawn_from` projette le texte et les
  données constantes d'un exécutable depuis l'image et ne copie que ses
  segments inscriptibles. `cargo xtask image … --data <nom>=<fichier>`
  range des entrées de données. 64 Mio : 24 ms copiés, 2,4 ms projetés
  sous KVM. Scénarios `shared-image` et `shared-image-smp4`.
- **Une entrée de l'image, pas toute l'image** (0.29.0) :
  `boot-entry:<entrée>` au manifeste donne à un service la fenêtre d'une
  seule entrée nommée, en lecture et projection seules, avec sa longueur
  exacte au bloc de départ (`StartBlock::entry`). Le pilote Wi-Fi lit son
  micrologiciel sans voir le réseau enregistré ni sa phrase de passe.
  Entrée absente ou ambiguë : la construction de l'image s'arrête.
  Scénario `boot-entry`. Avec `+give` (0.37.0), le service peut aussi
  lancer cette entrée et la confier à un programme : un shell reçoit ses
  outils un par un, jamais l'image. Scénario `boot-entry-give`.
- **Appel à échéance** (0.30.0) : `call` accepte `DEADLINE` (échéance
  à l'octet 280 du tampon, `basalte_sys::call_until`). En file comme en
  attente de la réponse, l'appelant sort à l'échéance avec `TimedOut` ;
  l'appel en file n'est jamais livré, la réponse tardive du serveur est
  refusée (`BadState`) et il continue de servir. Un pilote bloqué ne gèle
  plus son appelant, ni l'arrêt ni le bureau. Chemin rapide inchangé
  (banc `ipc-bench`). Scénarios `call-deadline` et `call-deadline-smp4`.
- **Échéances plus fines que le battement** (0.39.0) : une attente, une
  pause ou un appel borné finit à son échéance, arrondie au-dessus à 10 µs,
  jamais avant ; le battement de 10 ms ne sert plus qu'à l'ordonnancement.
  La minuterie de chaque cœur est armée à la demande, et un seul cœur se
  réveille par échéance. Conception et mesures :
  `docs/design/2026-12-26-echeances-fines.md`. Un cœur sans ARAT, sans TSC
  invariant ou dont la minuterie manque son essai s'en tient au battement,
  et le noyau le dit. Scénarios `deadline-lag`, `deadline-lag-smp4`,
  `deadline-no-arat`, `deadline-no-invariant-tsc`, `timer-faults` et
  `deadline-held`.
- **Relire le journal** (0.31.0) : `log-read` au manifeste, `log_read`
  (appel 79) : le journal du noyau relu par curseur, 256 octets au plus
  par appel dans le tampon de messages, jamais bloquant, octets recouverts
  comptés ; l'écrivain n'attend jamais un lecteur. Le journal porte tout
  ce qu'écrivent le noyau et les services : réservée au service qui le
  montre à l'administrateur, jamais à une application. Scénario
  `log-read`.
- **Statistiques du système** (0.32.0, pour le moniteur de Jaspe) :
  `stats` au manifeste, `stats_read` (appel 80) : par cœur, battements
  au repos, dans un processus et dans le noyau, interruptions et appels ;
  la mémoire (totale, libre, débitée, réservée), et depuis 0.37.0 les
  trames prises par les processus et par le noyau ; la liste des processus
  par pages de trois, avec nom, temps, mémoire, quota et poignées.
  Versionné, borné, jamais bloquant, rien sur le chemin des appels. Les
  processus portent un nom (`process_name`, appel 81, par qui les gère).
  Révèle ce qui tourne : réservée au moniteur système. Scénarios `stats`
  et `stats-smp4`.
- **DMA confiné par l'IOMMU** (0.18.0, demande W1 du pilote Wi-Fi) : avec
  une unité Intel (VT-d) décrite par la DMAR, le noyau met la traduction
  en marche ; un périphérique n'atteint plus que les plages réservées du
  micrologiciel, puis, sa fonction confinée par
  `memory_attach(mémoire DMA, page de configuration)`, que les mémoires
  que son pilote lui attache. Tout autre accès est refusé, écrit au
  journal (`iommu: blocked write by 00:03.0 at 0x…`), et le système
  continue. Sans unité : `iommu: none, DMA not confined`, rien ne change.
  `dma_confined(page de configuration)` (0.43.0, demande 9 de Quartz) le dit
  à un service pour une fonction, d'après les registres des unités ; toujours
  non derrière un pont, où des cartes peuvent s'écrire sans passer par l'IOMMU.
  Scénarios `iommu` (QEMU `intel-iommu`, périphérique d'école `edu`) et
  `iommu-none`. La carte graphique intégrée garde la lecture de l'image du
  micrologiciel, même sans plage réservée déclarée (0.40.0, scénario
  `iommu-inherited-screen`). Micrologiciel (W3) : une entrée `--data` de l'image,
  donnée seule au pilote ; remise à zéro (W4) : jamais faite par le noyau
  (manuel du développeur, « Pilotes PCI »).
- **Blocs DMA à la demande** (0.19.0, demande W2) :
  `memory_create_dma(arène, pages)` (appel 17) prend hors de l'arène un
  bloc contigu, aligné sur sa taille et mis à zéro, jusqu'à
  `DMA_BLOCK_PAGES_MAX` (1 024 pages, 4 Mio), autant de fois que le quota
  du pilote le permet : le bloc, arrondi à la puissance de deux, est
  débité à son compte et rendu à sa fin. La poignée de l'arène avec
  `DMA` sert d'autorité ; le bloc s'attache comme une mémoire de l'arène
  (`memory_attach`) et, avec l'IOMMU, n'est atteint par le périphérique
  qu'attaché. Scénarios `iommu` et `iommu-none` : un bloc de 1 024 pages
  reçoit une copie dans sa dernière page, un second dépasse le quota.
- **Zones réservées de l'affichage** (0.23.0, demande K5) : le noyau lit,
  dans l'espace de configuration de la fonction d'affichage intégrée
  (00:02.0, d'un seul fabricant), l'adresse de l'OpRegion, la base et la
  taille de la mémoire volée, juge chaque plage contre la carte (OpRegion :
  8 Kio en mémoire réservée ou ACPI NVS, sans page partagée avec la FACS
  ou une table ACPI ; mémoire volée : sa taille, en mémoire réservée) et la
  rend dérivable de la racine des périphériques, exactement, comme
  l'ECAM et le tampon d'écran en 0.7.12. Depuis 0.44.0, la mémoire volée des
  puces 8086:7d51 et 8086:7d55 aussi, située par les registres de la carte,
  sans la partie que celle-ci se réserve ; leur table d'adresses seulement si
  le DMA de la carte est traduit. Scénarios `display-regions`,
  `display-over-screen` et `display-table` (fonction simulée,
  `selftest-display-regions`), `display-recorded` (registres relevés sur la
  machine d'essai).
- **Pages épinglées** (0.22.0, demande K3) : `memory_pin(arène,
  surface)` (appel 18) épingle une mémoire vive anonyme, qui peut venir
  d'un autre processus par une poignée de lecture seule (le compositeur
  la passe au pilote graphique) ; `memory_pin_page` (appel 19) donne
  l'adresse physique de chaque page ; `memory_attach` l'attache page par
  page à une fonction, en lecture seule si l'épingle n'a pas `WRITE`. Les
  pages restent tenues tant que l'épingle vit, même si toutes les autres
  poignées de la surface sont fermées. Jamais d'écriture dans du code
  scellé : une épingle inscriptible empêche le sceau, une source scellée
  ne donne qu'une épingle de lecture seule ; deux épingles des mêmes
  pages ne s'ouvrent pas à la même fonction. Scénario `iommu` : `edu`
  relit une surface lâchée, son écriture y est refusée.
- **Interruptions remappées** (0.21.0, reste de la demande K1) : si
  chaque unité VT-d le permet (file d'invalidation et remappage), le
  noyau pose une table d'une entrée par vecteur de périphérique (33 à
  239, vers le cœur 0) et refuse le format compatible ; ligne
  `iommu: interrupts remapped, vectors 33 to 239 only`.
  `interrupt_msi_message` rend alors un message au format remappable qui
  désigne l'entrée du vecteur, et une broche d'IOAPIC désigne de même la
  sienne (déclenchement par niveau porté par l'entrée). Un message vers
  une entrée absente ou hors de la table est refusé par l'unité, écrit au
  journal (`iommu: blocked interrupt by 00:03.0 (entry 250, reason
  0x22)`), et le système continue. Toutes les invalidations passent par
  la file. Scénarios `iommu` (MSI d'`edu` reçu, deux messages forgés
  refusés), `irq-line-remapped` et `irq-line-level-remapped`.
- **Tas de processus sur plusieurs cœurs** (0.33.1, défaut mesuré par
  Pyrite) : le verrou de `basalte_sys::heap::ProcessHeap` attendait par
  `thread_yield` en boucle, un appel au noyau par tour, chacun prenant le
  verrou global du noyau. Il attend désormais activement avec un recul
  qui double, puis dort sur son mot (`basalte_uspace::lock::FutexLock`,
  futex), et recule au lieu de redemander si le noyau refuse le sommeil
  (compte épuisé). Les fils entrent par un tremplin
  (`basalte_sys::thread_entry!`) qui leur donne la pile alignée que
  suppose une fonction `extern "C"`. Scénarios `heap-scale` et
  `heap-scale-smp4`, dont un essai qui tient le verrou du tas et compte
  les appels (aucun `thread_yield`, des sommeils par futex) ; tic et
  verrou global : `docs/design/2026-12-23-tic-et-verrou-global.md`.
  Refait en 0.33.2 (la 0.33.1 n'a jamais été étiquetée) : la 0.33.1
  réveillait à chaque rendu tant que la contention durait ; le mot
  compte maintenant ses dormeurs et un seul réveil en route, l'état
  « disputé » retombe avec le dernier dormeur, l'attente active va de 4 à
  16 relectures (bornes mesurées), et `heap-scale` échoue au-delà de deux
  réveils par sommeil. Encore plus lent que `thread_yield` sous KVM sur 4
  processeurs et sur 1 processeur (mesures et causes écartées au
  CHANGELOG). **Caches devant le tas en 0.34.0** : 64 caches de petits blocs,
  communs à tous les fils (pas un par fil), désignés par la tranche de
  16 Kio de la pile, jamais attendus (un cache pris, le suivant, puis le tas central) ;
  le tas central garde son verrou, passé seulement par lots. Plus lent
  que le tas de 0.29.0 dans aucune des quatre colonnes (1 et 4
  processeurs, KVM et sans), et sous KVM 4 processeurs font le travail en
  0,36 du temps d'un seul ; `heap-scale` mesure en alternance ce tas et
  celui de la dernière version publiée (0.33.0), onze fois chacun,
  exécuté seul, et juge la médiane des rapports pris essai par essai.
  **Limite** : 192 Kio par cache découpés en petits blocs ne reviennent
  jamais au stock de pages, 12 Mio au pire ; un fil seul remplit au moins
  un cache par tranche de 16 Kio de pile qu'il traverse, plus les sondes
  (5 tranches au plus pour une pile de 64 Kio, les 64 caches pour une
  pile de 2 Mio), et deux fils peuvent partager un cache (même tranche ou
  collision du hachage ; mesuré par `heap-tight`) ; page des
  futex prise à la création du deuxième fil (`docs/design/2026-12-24-tas-a-caches.md`).
- **Audit du noyau** (0.36.0) : trois constats moyens et dix-sept mineurs,
  suites et limites dans `docs/audit/2026-12-24-noyau.md`. Démontage
  équitable entre créateurs, vecteur inondé fermé seul, une plage de
  l'arène DMA tenue par un seul pilote, sceau réservé à qui peut écrire.
- **Audit de sécurité de l'ABI** (0.28.0) : chaque appel relu argument
  par argument, et les chemins DMA et IOMMU ; rapport dans
  `docs/audit/2026-12-19-abi.md`. Corrigés, chacun avec un test qui
  échouait : W^X contourné par `memory_map`/`memory_protect` en
  `R|W|X` (critique), `memory_attach` qui ouvrait en écriture sans
  `WRITE`, appel en file d'un processus tué encore livré, IOTLB non
  invalidée après un `attach` partiel, relais de faute d'un processus
  mourant, bornes du relais, port 0x92 réservé. Fuzz de l'ABI dans la
  porte (scénario `abi-fuzz`, 4 processeurs, avec et sans KVM).
  Les deux constats bas laissés ouverts sont corrigés en 0.33.0 : les
  tables d'un domaine de l'IOMMU sont débitées au compte du pilote et
  rendues avec sa dernière page (B3), et le signal d'une interruption
  dont l'`Interrupt` est fermé puis le vecteur lié de nouveau n'atteint
  plus la nouvelle liaison (D2, génération dans le mot de porte).
- **32 capacités par service** (0.27.0) : le manifeste en accepte 32 par
  service au lieu de 8 (format binaire version 2, 32 emplacements). La
  borne ne venait que du manifeste et du bloc de départ, pas du noyau :
  la table des poignées d'un processus en tient bien davantage, et un
  processus ne paie rien de plus. Le bloc de départ reste celui de la
  version 2, à l'octet près, pour 8 capacités au plus (les services
  construits avant le lisent toujours) ; au-delà, version 3 de 552
  octets dans la même page. Scénario `many-caps` : un service reçoit
  seize capacités et se sert de chacune.
- **Interruptions dirigées vers un cœur choisi** (0.26.0, demande K6) :
  `interrupt_create(racine, cœur)` accepte tout cœur qui sert des fils.
  Interruptions remappées, l'entrée du vecteur désigne ce cœur (réécrite,
  cache des entrées invalidé) ; sinon le message compatible porte son
  identifiant APIC. Ce cœur reçoit le vecteur, le sert et l'étrangle
  (étranglement par cœur, relâché par son propre battement) ; reçu
  ailleurs, il est compté parasite et clos, puis étranglé là au-delà de
  huit par battement (0.36.0). `system_stats` compte les
  interruptions de périphérique par cœur. Le vecteur rendu revient au
  cœur 0. Scénarios `iommu-smp4` et `iommu-none-smp4` : un MSI d'`edu`
  dirigé vers chacun des 4 cœurs, reçu par lui seul.
- **Heure murale** (0.20.0, demande K4) : l'heure lue au démarrage (RTC,
  par le chargeur) est publiée dans la page de l'horloge ; tout processus
  la lit sans capacité (`basalte_sys::clock_utc`, ou `clock_now(1)`). Le
  seul service qui tient la capacité `clock` (indice 13 d'`init`) la
  règle par `clock_set` (appel 78). Le noyau n'en garde qu'un mot,
  l'origine UTC. Scénario `wall-clock` : le service de l'heure la règle
  au 1er janvier 2030, une application sans capacité le voit et ne peut
  pas la régler.
- **Pile de démarrage indépendante du compilateur** (0.17.2) : `Kernel`
  construit en place dans son emplacement statique ; le cœur 0 quitte tôt
  la pile du chargeur (64 Kio) pour la sienne, 256 Kio sous une page de
  garde. Ligne `stack: boot …` : 10 Kio atteints avec LLVM (34 Kio avant).
  Depuis 0.25.0, les autres cœurs aussi : 256 Kio chacun (16 Kio avant,
  que dépassait le noyau construit par Pyrite sur 4 cœurs), piles de
  secours de 64 Kio, une garde sous chacune, débordement nommé (`kernel
  stack overflow (cr2 …, cpu 2 stack)`) ; ligne `stack: cpu 1 …` : 7 à
  12 Kio atteints avec LLVM.
- **Vérification automatique** : `cargo xtask check` enchaîne formatage,
  clippy, tests sur l'hôte, vérification du manuel, construction des
  crates de l'exécution comme dépendances de `std`, Miri et
  152 scénarios QEMU qui démarrent réellement le noyau et lisent sa sortie
  série ; quelques-uns capturent aussi l'écran et le relisent avec la
  police du noyau. Le chargeur Galet est épinglé par `galet.rev` (0.4.6).
- **Tampon d'écran en mémoire réservée** (0.7.12) : sur du matériel
  réel le micrologiciel range le tampon du GOP dans une plage
  `EfiReservedMemoryType` (mémoire prise par le processeur graphique
  intégré) ; le noyau le refusait (`framebuffer: none (not derivable,
  AccessDenied)`) et le bureau n'avait pas d'écran. La plage du tampon
  annoncé par le chargeur, elle seule, arrondie à la page, est désormais
  dérivable si aucune de ses pages n'est dans de la mémoire utilisable,
  du noyau, du chargeur, de l'ACPI ou des services d'exécution
  (`basalte_boot_info::screen_span`, scénario `screen-reserved`). Vu
  sous QEMU seulement dans ce dépôt.
- **Jalons du passage de relais** (0.7.11) : le chargeur projette le
  tampon d'image dans les tables du noyau et laisse cinq pavés de couleur
  en bas à droite de l'écran ; le noyau peint les siens à la suite dès sa
  première instruction (cyan : entré ; vert : GDT et IDT en place ; bleu,
  en diagnostic : écran ouvert), sans rien projeter. Sur une machine sans
  port série dont l'écran reste figé, le dernier pavé dit où. **Jamais vu
  sur matériel réel par ce dépôt** : la cause du gel observé sur un
  portable avec une version antérieure, après la dernière ligne du
  chargeur, n'a pas été établie ici.
- **Archive de la partition de démarrage** (`cargo xtask dist`),
  reproductible octet pour octet.

## Construire et tester

Hôte Linux x86_64. Prérequis (paquets détaillés dans le
[guide de l'administrateur](docs/manual/admin.html#prerequis)) :

```sh
# Arch Linux (en root)
pacman -S --needed qemu-system-x86 edk2-ovmf base-devel git rustup

# Debian 13 et suivantes, Ubuntu 24.04 et suivantes (en root)
apt-get install qemu-system-x86 ovmf build-essential git rustup
```

Les scénarios d'IBRS demandent QEMU 9 ou plus (propriété `bhi-ctrl`) :
avec le QEMU 8.2 d'Ubuntu 24.04, ils échouent avant de démarrer.

La chaîne Rust est figée dans `rust-toolchain.toml` (stable 1.96.0, avec
`rustfmt`, `clippy` et les cibles `x86_64-unknown-none` et
`x86_64-unknown-uefi`) ; `rustup` l'installe à la première commande. Miri
et `std-dep`, utilisés seulement par `cargo xtask check`, demandent un
nightly figé et ses sources :

```sh
rustup toolchain install nightly-2026-12-06 --profile minimal --component miri,rust-src
```

Puis, depuis la racine du dépôt :

```sh
cargo xtask run      # construit et démarre le noyau dans une fenêtre QEMU
cargo xtask test     # les scénarios QEMU, sans fenêtre
cargo xtask check    # toute la porte de qualité, exigée avant chaque commit
cargo xtask dist     # archive de la partition EFI dans target/dist/
```

`cargo xtask run` affiche la sortie série dans le terminal. Voici la sortie
réelle du scénario `boot` sous KVM (machine virtuelle neuve, sans autre
système : le menu graphique de Galet, à l'écran, démarre Silex à la fin de son
compte à rebours ; le nombre de Mio dépend de la version d'OVMF,
les lignes `cpu:` et `spec:` du processeur) : deux lignes du
micrologiciel, la ligne du chargeur qui annonce un noyau de test, les
lignes du noyau, dont la bannière du système, puis `init: started`, les
lignes des sondes que lance `init` (abrégées ici), `init: all checks
passed` quand elles ont fini avec le code 0, et les bilans du noyau :

```text
BdsDxe: loading Boot0002 "UEFI QEMU HARDDISK QM00001 " from PciRoot(0x0)/Pci(0x1F,0x2)/Sata(0x0,0xFFFF,0x0)
BdsDxe: starting Boot0002 "UEFI QEMU HARDDISK QM00001 " from PciRoot(0x0)/Pci(0x1F,0x2)/Sata(0x0,0xFFFF,0x0)
dmesg: no previous kernel log
Démarrage de Silex...
boot: screen: 1280x800 BGR at 0x80000000
boot: reading \silex\kernel.elf
boot: test kernel
boot: loading the kernel (491224 bytes)
boot: reading \silex\boot.img
boot: mapping memory
boot: memory map: 119 entries, 6 RAM ranges (limit 256)
boot: measuring the clock
boot: leaving the firmware, starting the kernel
silex 0.44.1
kernel: development (debug system calls present)
start: handoff marks: 7 of 7 visible
screen: 1280x800, 106 columns by 50 rows, kernel lines until a service maps it (buffer at 0x80000000)
dmesg: preserved in a 64 KiB region kept by the loader
start: dropping the firmware's lower half
start: checking the processor
start: reading the boot contract
memory: 248 MiB usable
paging: lower half unmapped
paging: physmap aliases checked (137 pages)
paging: physmap excludes non-RAM (0xa0000 unmapped)
paging: usable regions mapped
bootimg: 3 files, init 71664 bytes
time: utc 1797325258
frames: 59269 free of 59269
dma: 16 MiB at 0xa00000
heap: ok
traps: ok
smbios: not given by the loader
ioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)
tsc: 3687 MHz, measured
apic: x2apic, timer 100 Hz
timer: 10 ticks at 1000 Hz in 10001 us
smp: 1 cpu online
power: off by ACPI S5 (PM1a 0x604 type 0), reboot by the ACPI reset register, port 0xcf9, triple fault
acpi: 9 tables copied for init (9464 bytes)
dmesg: readable by init at index 8 (64 KiB)
framebuffer: 1280x800, stride 1280, bgr at index 4
devices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused
devices: MCFG ECAM 0xe0000000-0xf0000000 derivable
caps: ok
cpu: smep smap umip, xsave 832 bytes
cpu: kpti off (rdcl_no)
spec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune, stibp eibrs
entry: ok
pcid: reused slot kept, reload after an inactive unmap flushed, alias seal and unseal flushed the other spaces (6 kernel, 0 user flushes)
user: init entered at 60 ms
init: started
init: kept 0 start capabilities, closed 10
…
init: all checks passed
pcid: 1 reloads after an inactive unmap, all flushed
physmap: 0 large pages split by seals, 0 kernel frames
```

Après le dernier bilan, QEMU s'arrête de lui-même et `run` affiche
`QEMU terminé (exit status: 33)` : le code 33 signifie le succès. Chaque
ligne est expliquée dans le
[guide de l'utilisateur](docs/manual/user.html#sortie-attendue).

## Commandes

`cargo xtask` est un alias de `cargo run --locked -p xtask --`,
utilisable depuis n'importe quel dossier du dépôt ; un `Cargo.lock` en
retard est refusé au lieu d'être récrit en silence.

| Commande | Effet |
|---|---|
| `cargo xtask check` | Toute la suite : `fmt`, `no-c`, `clippy-host`, `test-host`, `docs`, `std-dep`, `clippy-kernel`, `qemu-test` dans l'ordre et, à côté, une fois les scénarios finis (les bancs se mesurent seuls), une étape Miri par bibliothèque (`miri-<dossier>`, plus quelques étapes pour les plus longs tests de `basalte-paging` et `basalte-cap`) ; la première étape en échec arrête les suivantes ; se termine par le tableau `==> durées`. Exigée avant chaque commit. |
| `cargo xtask check --changed [<git-ref>]` | Boucle rapide : seulement ce que les fichiers modifiés depuis `<git-ref>` (par défaut `HEAD`) peuvent toucher. |
| `cargo xtask build` | Compile le chargeur (Galet, à la révision de `galet.rev`) et le noyau et assemble la partition EFI dans `target/run/esp`. |
| `cargo xtask run` | Comme `build`, puis démarre QEMU avec une fenêtre. |
| `cargo xtask test [--jobs <n>]` | Tous les scénarios QEMU sauf les lents, sans fenêtre, `<n>` à la fois au plus (par défaut `BASALTE_TEST_JOBS`, sinon deux par cœur, bornés par la mémoire disponible et à 32). |
| `cargo xtask test --slow` | Tous les scénarios, lents compris (aucun pour l'instant : le seul, `watchdog`, éprouvait le chargeur et est parti dans Galet). |
| `cargo xtask test <nom>…` | Les seuls scénarios nommés, lents compris. |
| `cargo xtask test --list` | Chaque scénario, `normal` ou `lent`, et ce qu'il prouve. |
| `cargo xtask dist` | Crée `target/dist/basalte-<version>-esp.tar.gz` (partition, licences et `NOTICE`, `README.md`, `CHANGELOG.md`, `docs/dependencies.md`, fichiers suivis du manuel, de la conception et des plans), reproductible ; refuse un arbre de travail modifié. |
| `cargo xtask kernel <dossier>` | Écrit `<dossier>/kernel.elf` et `<dossier>/boot.img`, le noyau et l'image de démarrage que démarrent les scénarios : ce que prend le banc d'un chargeur (Galet) pour démarrer le vrai noyau à une révision donnée. |
| `cargo xtask image --manifest <fichier.silex> --program <nom>=<elf>… [--data <nom>=<fichier>…] --out <boot.img>` | Compose une image de démarrage à partir de programmes construits ailleurs : `init` est compilé ici et rangé en tête (sauf `--program init=…`), chaque programme vérifié, le manifeste compilé contre eux ; les entrées de données (0.17.0) sont rangées telles quelles, au début d'une page, jamais lancées. |
| `cargo xtask esp --loader <efi> --image <boot.img> --out <dossier> [--debug-syscalls]` | Compile le noyau (celui de l'archive, ou avec les appels de développement) et pose chargeur, noyau et image à leurs chemins sous `<dossier>`. Avec `CARGO_TARGET_DIR`, ces deux commandes, comme toutes les autres, n'écrivent rien dans le dépôt. |
| `cargo xtask docs` | Vérifie le manuel HTML. |
| `cargo xtask std-dep` | Construit `basalte-sys` et ses dépendances du dépôt comme dépendances de `std` (fonctionnalité `rustc-dep-of-std`, `core` compilé depuis les sources du nightly de Miri), avec un programme qui a son propre `_start` et son propre gestionnaire de panique. |
| `cargo xtask no-c` | Contrôle « aucun C » : ni `cc`, `cmake`, `bindgen`, `pkg-config`, ni crate `*-sys` venue d'ailleurs que du dépôt dans `cargo tree` (hôte et cible du noyau), ni source C suivie. |
| `cargo xtask bump <X.Y.Z>` | Écrit la version partout où elle figure, sauf `CHANGELOG.md`. |

`build` et `dist` ne demandent que la chaîne Rust (et `tar` pour `dist`) :
ni QEMU ni OVMF. `run` et `test` exigent QEMU et OVMF ; `check` exige en
plus le nightly de Miri.

## Variables d'environnement

| Variable | Effet | Défaut |
|---|---|---|
| `BASALTE_OVMF_CODE` | Fichier de code d'OVMF ; à définir avec `BASALTE_OVMF_VARS` (l'une sans l'autre est refusée). | emplacements connus (Arch Linux, Debian/Ubuntu, Fedora non vérifié) |
| `BASALTE_OVMF_VARS` | Modèle des variables d'OVMF, jamais modifié : chaque scénario en reçoit une copie neuve. | emplacements connus |
| `BASALTE_NO_KVM` | `1` : émulation (TCG) imposée même si KVM est utilisable ; `0` ou vide : KVM s'il est utilisable. Toute autre valeur est refusée. | KVM si utilisable |
| `BASALTE_TEST_TIMEOUT` | Délai de chaque exécution de QEMU, en secondes (entier supérieur à zéro). | `60` |
| `BASALTE_TEST_JOBS` | Nombre de scénarios exécutés en même temps quand `--jobs` n'est pas donné (entier supérieur à zéro). | deux par cœur, au plus une machine par 384 Mio de `MemAvailable`, au plus 32 |
| `BASALTE_TEST_SMP` | `cargo xtask test` seulement : chaque scénario qui ne fixe pas son nombre de processeurs passe sur `<n>` (1 à 16) ; sa ligne `smp:` et ses sondes `smp:` attendent alors `<n>` cœurs en service (l'accélération n'est exigée que par `boot-smp*`, et depuis 0.17.1 seulement sous KVM avec au moins autant de cœurs physiques libres que de processeurs simulés : sinon elle est affichée sans seuil). | aucun (`-smp` du scénario) |
| `BASALTE_GALET_SOURCE` | Dépôt git (chemin ou URL) d'où cloner Galet, le chargeur, à la révision de `galet.rev`. | le dépôt frère `../galet` s'il existe, sinon `https://github.com/silex-forge/galet.git` |

`run`, `test` et `check` (pour son étape `qemu-test`) lisent et valident
toutes leurs variables `BASALTE_*` d'un coup, avant de compiler quoi que ce
soit, et affichent toutes les erreurs ensemble.

## Organisation du dépôt

| Dossier | Crate | Rôle |
|---|---|---|
| `kernel/` | `basalte-kernel` | Noyau : processeur, exceptions, mémoire, objets, processus, messages, console série. |
| `lib/abi/` | `basalte-abi` | Interface figée entre le noyau et l'espace utilisateur : appels, erreurs, droits, poignées, messages. |
| `lib/acpi/` | `basalte-acpi` | Lecture vérifiée des tables ACPI (RSDP, XSDT, MADT, MCFG) ; énumération de toutes les tables et copie lue par `init` (`enumerate`, 0.6.8). ; table DMAR des unités de remappage DMA (`dmar`, 0.18.0). |
| `lib/apic/` | `basalte-apic` | APIC local et IOAPIC sans matériel : registres, messages MSI. |
| `lib/arch/` | `basalte-arch` | Constantes de la machine et du périphérique `isa-debug-exit` de QEMU. |
| `lib/boot-info/` | `basalte-boot-info` | Contrat entre le chargeur et le noyau : `BootInfo`, régions mémoire, et format du journal du noyau préservé d'un démarrage à l'autre (`dmesg`, version 11 du contrat). |
| `lib/bootimg/` | `basalte-bootimg` | Format de l'image de démarrage `\silex\boot.img` : lecture validée par le noyau, écriture par `xtask`. |
| `lib/image/` | `basalte-image` | Composition d'une image de démarrage sur l'hôte, pour `xtask` et pour qui assemble un système hors de ce dépôt : programmes vérifiés, manifeste compilé contre eux, drapeaux de construction du noyau et des programmes, fichiers de la partition de démarrage (0.7.8). |
| `lib/cap/` | `basalte-cap` | Objets du noyau et capacités : tables de poignées, droits, étiquettes, fonctions d'appel système. |
| `lib/cpufeat/` | `basalte-cpufeat` | Décodage de `CPUID` : protections exigées, `XCR0`, tables du noyau isolées, protections spéculatives. |
| `lib/elf/` | `basalte-elf` | Lecture validée d'un exécutable ELF64 x86-64 (noyau et programmes indépendants de la position) ; bloc des variables locales du fil initial (`PT_TLS`, 0.11.0). |
| `lib/frame-alloc/` | `basalte-frame-alloc` | Allocateur de trames physiques par compagnons (buddy). |
| `lib/heap/` | `basalte-heap` | Tas par classes de taille sur une région virtuelle bornée : celui du noyau (16 Mio), et, dimensionné par sa table et servi par tranches, celui d'un processus. |
| `lib/memobj/` | `basalte-memobj` | Objets `Memory` : genres, dérivation, modes de cache, arbre des pages. |
| `lib/screen/` | `basalte-screen` | Console de texte sur un tampon d'écran : géométrie validée, police 5x7 embarquée, grille bornée, défilement, relecture d'une capture. |
| `lib/manifest/` | `basalte-manifest` | Manifeste d'`init` : lecture du texte (à la construction), validation à erreurs nommées, format binaire revalidé à la lecture, fenêtre glissante de relance, mot de départ, capacités de départ à garder (V2) (0.6.9), bloc de départ qui liste les capacités reçues et leurs poignées (0.7.10). |
| `lib/iommu/` | `basalte-iommu` | Remappage DMA Intel (VT-d) sans matériel (0.18.0) : registres, tables racine, de contexte et de second niveau, invalidations, activation, relevé des fautes ; essais sur une unité simulée. |
| `lib/interleave/` | `basalte-interleave` | Explorateur exhaustif d'entrelacements de modèles en pas atomiques, cohérence séquentielle et x86-TSO (tests seulement). |
| `lib/smp/` | `basalte-smp` | Démarrage des autres processeurs sans matériel : choix des cœurs de la MADT et des frères SMT, mot de l'`ICR`, pages basses et paramètres du code d'entrée, écart du TSC, verrou sans file (depuis 0.17.3 ; à tickets avant) et leurs modèles. |
| `lib/msg/` | `basalte-msg` | Messages sans matériel : mot `info`, tampon, files d'une `Endpoint`, emplacement de réponse, transfert de poignées, portes des vecteurs d'interruption et leurs modèles. |
| `lib/paging/` | `basalte-paging` | Adresses typées, tables de pages à 4 niveaux, projection de la mémoire physique. |
| `lib/quota/` | `basalte-quota` | Comptes de pages : limite, pages débitées, réserves. |
| `lib/sched/` | `basalte-sched` | Ordonnanceur sans matériel : bandes, tourniquet, échéances, temps. |
| `lib/slab/` | `basalte-slab` | Objets du noyau par compte, sur des pages débitées au compte. |
| `lib/trap/` | `basalte-trap` | Exceptions et interruptions sans matériel : cadre de trappe, GDT, TSS, IDT. |
| `lib/tsc/` | `basalte-tsc` | Fréquence du TSC et base de temps. |
| `lib/uart16550/` | `basalte-uart16550` | Pilote du port série UART 16550. |
| `lib/uspace/` | `basalte-uspace` | Bornes de l'espace utilisateur, validation des plages venues d'un processus, cache de PCID ; verrou d'espace utilisateur par futex (`lock::FutexLock`, 0.33.1). |
| `user/drivers/` | `basalte-drivers` | Service de test du clavier i8042, des interruptions ISA et des ports. |
| `user/sys/` | `basalte-sys` | Bibliothèque des programmes : `_start`, appels système, panique vers `process_exit` ; avec la fonctionnalité `alloc`, un tas de processus borné prêt à déclarer `#[global_allocator]` (`heap::ProcessHeap`, 0.7.9 ; depuis 0.33.1, son verrou attend un peu puis dort par futex au lieu d'appeler `thread_yield` en boucle ; depuis 0.34.0, caches de petits blocs devant lui) ; tremplin d'entrée des fils `thread_entry!` (0.33.1) ; avec `test-hooks`, appels comptés et verrou du tas tenu, pour les essais ; avec `start`, le bloc de départ du service (`start::start_block` : capacités reçues et leurs poignées, 0.7.10). |
| `user/init/` | `basalte-init` | `init` (jalon 1.7) : lit le manifeste compilé de l'image de démarrage (`user/init/manifests/`), charge et lance les services avec les capacités déclarées. |
| `user/probes/` | `basalte-probes` | Sondes : l'`init` de test des jalons 1.5 et 1.6, devenu un service que lance `init` ; éprouve le noyau depuis l'anneau 3 ; jamais livré. |
| `user/status/` | `basalte-status` | Service de l'archive qui reçoit uniquement l'écran, y dessine son état, puis attend sans fin. |
| `user/pingpong/` | `basalte-pingpong` | Client et serveur de test de la relance et de l'abandon. |
| `xtask/` | `xtask` | Construction (Galet compris, depuis son clone épinglé), partition EFI, QEMU, scénarios, `check`, `dist`, `docs`, `bump`. |
| `galet.rev` | — | Révision épinglée de Galet, le chargeur que construisent les scénarios et `dist`. |

Les crates `lib/*` sont `no_std` et interdisent `unsafe` ; elles sont
testées sur l'hôte et sous Miri. Basalte n'a aucune dépendance tierce ;
la crate `uefi` est celle de Galet (voir
[docs/dependencies.md](docs/dependencies.md)).

## Galet, le chargeur

Galet, le chargeur de démarrage UEFI de Silex (menu de démarrage,
lecture et projection du noyau, passage de relais), a quitté ce dépôt à
la version 0.5.16, avec son historique, pour un dépôt à part
(`silex-forge/galet`, public depuis la version 0.5.23 de Basalte). Les deux dépôts se
référencent ainsi :

- **Galet dépend de Basalte** par une dépendance git épinglée
  (`basalte-arch`, `basalte-boot-info`, `basalte-elf`, `basalte-paging`,
  `basalte-tsc`, à une révision poussée de ce dépôt) : le protocole de
  démarrage reste défini par le noyau. Son banc démarre le vrai noyau par
  `cargo xtask kernel <dossier>` de cette révision.
- **Basalte construit Galet** à la révision du fichier `galet.rev` (40
  chiffres hexadécimaux) : `xtask` le clone dans
  `target/galet/<révision>/` depuis `BASALTE_GALET_SOURCE` si elle est
  définie, sinon depuis le dépôt frère `../galet` s'il existe, sinon
  depuis `https://github.com/silex-forge/galet.git`, puis le compile en
  récrivant dans le clone ses dépendances git vers Basalte en chemins vers
  les crates de cet arbre (depuis 0.5.24 ; un `[patch]` exigeait encore
  la source git, absente d'une machine neuve) : le protocole éprouvé par les scénarios est
  toujours celui de l'arbre courant, jamais celui de la révision épinglée
  par Galet.
- **Mettre à jour la révision** : valider dans Galet, puis écrire son
  `git rev-parse HEAD` dans `galet.rev` et lancer `cargo xtask check` (le
  changement de `galet.rev` relance les scénarios QEMU, même avec
  `--changed`). Dans l'autre sens, quand le protocole change ici :
  pousser Basalte, attendre son intégration continue verte, puis mettre à
  jour la révision épinglée dans le `Cargo.toml` de Galet (voir son
  README) ; enfin, si Galet a changé, avancer `galet.rev` ici.
- **Intégration continue** : les deux dépôts sont publics, chacun lit
  l'autre sans clé. La CI de Basalte clone Galet par HTTPS et lance les
  scénarios QEMU et `cargo xtask dist` ; si Galet devenait injoignable,
  elle les sauterait avec un avertissement (« Galet injoignable ») ; ils
  restent exigés en local par `cargo xtask check`.


## Jalons

L'étape 1 de Silex compte neuf jalons. Le jalon 1.9 a été ajouté pour
les pilotes de Quartz et précède le 1.8 dans l'ordre de réalisation. Les ajouts au noyau demandés par les étapes 2 à 4
(N1 à N19, voir la [conception](docs/design/2026-12-07-silex-os-design.md),
6.2) y sont répartis.

| Jalon | Contenu | État |
|---|---|---|
| 1.1 | Espace de travail, `xtask`, chargeur UEFI et menu de démarrage (partis dans Galet à 0.5.16), noyau qui écrit sur le port série, banc de test QEMU | clos (0.1.0), relu |
| 1.2 | Allocateur de pages physiques, tables de pages, tas du noyau | clos (0.2.5), relu |
| 1.3 | GDT, IDT, exceptions, APIC local, minuterie | clos (0.3.0), relu |
| 1.4 | Objets du noyau, capacités, quotas (N1–N3, N7, N9, N11, N12) | clos (0.4.0), relu |
| 1.5 | Mode utilisateur, appels système, processus, ordonnanceur, notifications ; isolation des tables du noyau, protections spéculatives (N5, N8, N11, N13, N16–N18) | clos (0.5.0), relu à 0.5.4 |
| 1.6 | Messages, notifications liées, interruptions livrées ; échéances, `PeerClosed`, révocation par étiquette, plusieurs fils en réception (N4, N6, N15, N19) | clos (0.6.0) ; tâches 1 à 4 relues, relecture finale faite, constats corrigés de 0.6.2 à 0.6.6 |
| 1.7 | `init`, manifeste, surveillance et relance ; tables ACPI pour `init` (N10) | clos (0.7.0), y compris dans l'archive |
| 1.8 | Plusieurs cœurs (SMP) ; affinité, interruptions dirigées (N3, N14) | en cours : les fils répartis sur tous les cœurs, invalidation des TLB entre cœurs (0.16.0) ; restent les interruptions dirigées vers d'autres cœurs que le 0, et l'affinité, sans demande |
| 1.9 | Ce que les premiers pilotes exigent (Quartz) : interruptions héritées, objet de ports d'entrée-sortie borné | clos (0.7.1), avant 1.8 |

## Limites connues

- Variables locales aux fils : seul le fil initial d'un service reçoit
  son bloc d'`init` ; les autres le reçoivent de leur bibliothèque
  d'exécution (`thread_set_tls`). Le noyau ne prépare aucun bloc pour
  `init` et refuse un `init` à `PT_TLS`.
- Projections paresseuses (0.35.0) : 1 Gio au plus par projection
  (`MAX_LAZY_MAP_PAGES`), ses tables de pages payées à `memory_map` ; la
  page de l'horloge prend encore sa table à la première lecture.
- Arrêter au clavier un programme `no_std` attaché au terminal : rien ne
  le permet encore (noté dans [docs/design/README.md](docs/design/README.md),
  section 7, sans code).
- La mémoire rendue revient au quota par pas (une mémoire à la fois, sa
  fin servie au battement suivant) : un processus qui crée et détruit
  vite peut voir `QuotaExceeded` un moment (conception, « Restitution
  progressive au quota »).
- Tuyaux : aucun objet du noyau ; une `std` les fait d'un anneau en
  mémoire partagée et de notifications (conception).
- Vérifié sous QEMU et OVMF seulement dans ce dépôt. Sur un portable,
  seule machine réelle essayée, un premier démarrage s'était arrêté après
  la dernière ligne du chargeur, cause non établie ici ; depuis,
  l'assemblage rapporte le démarrage jusqu'au bureau et l'arrêt par
  `system_power` avec le noyau 0.7.16. Rien de plus récent n'y a tourné :
  ni le redémarrage, ni `system_info`, ni la copie des tables SMBIOS.
  Galet n'est pas signé, ce qui exclut le démarrage avec Secure Boot
  activé.
- Plusieurs cœurs (0.16.0) : le noyau est servi sous un verrou unique,
  les fils d'`init` ne quittent pas le cœur 0, les interruptions de
  périphérique vont toutes au cœur 0 et aucune affinité n'est offerte.
  L'accord des horloges entre cœurs suppose des TSC synchronisés (écart
  mesuré au démarrage, panique au-delà de 100 µs). Rien de cela n'a
  tourné sur une machine réelle.
  Le noyau dessine sa console de démarrage,
  puis cède l'écran à `init`. L'archive ne contient aucun pilote de clavier.
- Construction d'essai `trial-deadline` (0.42.0) : la machine redémarre à 240 s
  tant qu'un cœur bat ou attend un verrou. Restent un appui long : un blocage
  avant la minuterie, tous les cœurs figés à la fois hors d'une attente de
  verrou (un seul suffit sur une machine à un cœur, ou pendant une panique, qui
  arrête les autres), et une remise à
  zéro que la machine ignorerait. Une interruption non masquable tirée des
  compteurs du processeur couvrirait le deuxième cas : pas faite.
- Construction d'essai `trial-quiet-screen` (0.41.0) : une panique n'y laisse
  rien à l'écran, seulement au journal.
- Écran du micrologiciel sous l'IOMMU (0.40.0) : carte graphique Intel
  intégrée en 00:02.0 seulement, essayé sous QEMU seulement.
- **Donner 00:02.0 à un pilote, c'est lui donner la lecture de l'écran**
  (0.40.0), même sans capacité sur le tampon d'écran ; un travail laissé dans
  la carte peut encore le lire après son pilote, et sa mémoire interne passe au
  suivant. Le noyau ne remet pas la carte à zéro entre deux pilotes : cela
  éteindrait l'écran du micrologiciel, et rien ne le rallumerait. C'est au
  superviseur de ne pas confier la carte à un second pilote sans cette remise à
  zéro, qu'aucun appel n'offre encore.
- Pilote graphique qui écrit : une panique ne rend pas l'écran du micrologiciel,
  donc ne se voit pas quand le pilote affiche sa propre image (demande 3 de
  Quartz, pas faite). La table d'adresses et la mémoire volée lues dans les
  registres de la carte (0.44.0) ne sont essayées que sur l'hôte et sous QEMU,
  avec les valeurs relevées ou des plages simulées. Rien n'est effacé entre deux
  titulaires : la mémoire volée garde ce qu'on y a laissé, la table ses entrées,
  qu'une carte encore au travail suivrait avec les mémoires du pilote suivant.
  L'IOMMU n'autorise pas la carte à écrire dans sa mémoire volée, mais il n'est
  pas vérifié qu'une vraie carte y passe pour cette mémoire. La table s'atteint aussi par la seconde moitié du
  premier BAR, que le noyau donne comme tout BAR : au gestionnaire de
  périphériques de ne pas la prêter.
- IOMMU (0.18.0) : Intel VT-d seulement (rien sur AMD-Vi), segment PCI 0,
  portées d'un seul pas (un périphérique derrière un pont n'est pas
  nommé) ; une fonction jamais attachée voit les plages réservées de toutes
  les cartes, l'image du micrologiciel exceptée (une fonction dont le domaine
  est rendu, depuis 0.33.0, ne voit plus rien, la carte graphique exceptée) ;
  un domaine appartient à un seul compte (`Busy` pour une mémoire payée
  par un autre) ; jamais essayé sur machine réelle.
- Interruptions remappées (0.21.0) : source non vérifiée (un périphérique
  peut lever le vecteur d'un autre pilote, jamais un vecteur hors de 33 à
  239) ; toutes vers le cœur 0 ; identifiant APIC du cœur 0 sur 8 bits
  (sinon rien n'est remappé). Le refus du format compatible n'est pas
  prouvé sous QEMU, qui le laisse passer ; une unité réelle le refuse.
- Blocs DMA (0.19.0) : 4 Mio contigus au plus par bloc, arrondis à la
  puissance de deux (trois pages en coûtent quatre) ; un bloc ne se
  dérive pas et se projette par tranches de 512 pages ; la mémoire
  fragmentée peut refuser un grand bloc (`OutOfMemory`) sous le quota.
- Mémoire prêtée par un processus mort (0.10.2) : sa part de quota ne
  revient au superviseur qu'une fois l'emprunteur dessaisi (poignée
  fermée, projection retirée). Un emprunteur qui garde la poignée sans
  s'en servir la garde débitée au mort ; rien ne l'en prévient avant son
  prochain appel sur elle.
- Pagination à 5 niveaux et processeur sans NX refusés par Galet
  (`boot: error: unsupported paging mode`, `boot: error: unsupported CPU:
  no NX`).
- Hôtes exercés : la machine de développement, sous Arch Linux (Intel) ;
  Ubuntu 24.04 par l'intégration continue de la version 0.1.0, en
  émulation (sans KVM) ; depuis 0.5.14, un conteneur Arch Linux sur les
  machines d'intégration continue de GitHub (processeur AMD, KVM
  imbriqué) pour les scénarios QEMU.
- Intégration continue (`.github/workflows/ci.yml`, dépôt public depuis
  0.5.23, sobre) : lints, tests de l'hôte et scénarios QEMU à chaque poussée
  sur `main`, à chaque demande de fusion, aux tags `v*` et à la demande
  (`workflow_dispatch`) ; la matrice Miri seulement aux tags `v*` et à la
  demande. Miri tourne en local à chaque commit, dans `cargo xtask check`.
  De 0.5.16 à 0.5.22, scénarios QEMU et `dist` étaient sautés (Galet
  privé, injoignable) ; depuis 0.5.23, ils tournent (voir
  [Galet, le chargeur](#galet-le-chargeur)).

## Documentation

- [Manuel HTML](docs/manual/index.html) : guides de l'utilisateur, de
  l'administrateur et du développeur, référence des appels système,
  messages, commandes et variables ; il s'ouvre dans un navigateur, sans
  ressource externe.
- [Conception d'ensemble](docs/design/2026-12-07-silex-os-design.md) :
  architecture de Silex, objectifs, feuille de route et décisions, avec
  la conception détaillée de l'étape 1 (le noyau) ;
  [index de la conception](docs/design/README.md). Les conceptions des
  étapes 2 à 7 et la charte du bureau sont dans le dépôt Silex,
  `docs/design/`.
- Plans des jalons, tâche par tâche :
  [1.1](docs/plans/2026-12-07-silex-jalon-1.1-demarrage.md),
  [1.2](docs/plans/2026-12-07-silex-jalon-1.2-memoire.md),
  [1.3](docs/plans/2026-12-07-silex-jalon-1.3-interruptions.md),
  [1.4](docs/plans/2026-12-08-silex-jalon-1.4-objets-capacites.md),
  [1.5](docs/plans/2026-12-08-silex-jalon-1.5-processus-ordonnanceur.md),
  [1.6](docs/plans/2026-12-08-silex-jalon-1.6-messages.md),
  [1.7](docs/plans/2026-12-08-silex-jalon-1.7-init.md),
  [1.8](docs/plans/2026-12-08-silex-jalon-1.8-plusieurs-coeurs.md),
  [1.9](docs/plans/2026-12-12-basalte-jalon-1.9-pilotes.md).
- [Journal des versions](CHANGELOG.md).

## Licence

Double licence, au choix : [MIT](LICENSE-MIT) ou
[Apache-2.0](LICENSE-APACHE). Mentions dans le fichier `NOTICE`.
