# Silex — étape 7 : réseau et pare-feu intégré (architecture)

Date : 2026-12-07 · Statut : approuvé le 2026-12-08 (architecture ; une conception
détaillée ouvrira l'étape) · Conception d'ensemble :
[`2026-12-07-silex-os-design.md`](2026-12-07-silex-os-design.md) ·
Index et décisions transversales : [README des spécifications](README.md) · S'appuie sur :
étape 2 (modèle de pilote, protocoles), étape 3 (13.7 : `NetPolicy`,
courtier, quotas ; 14 : localisation), étape 6 (9.9 : pare-feu, invites,
Réglages)

## 1. Intention

Donner le réseau à Silex sans donner le réseau à tout le monde. Le
pare-feu n'est pas un filtre de paquets ajouté par-dessus : **aucun
processus n'atteint la pile réseau autrement que par une capacité, et
chaque capacité porte sa politique** (direction, protocoles, ports,
portée, débit). Une règle n'est pas « jeter les paquets du processus x »,
mais « cette application n'a jamais reçu l'autorité ». Une couche de
politique du système couvre ce que les capacités ne peuvent pas dire.
SSH (client et serveur) vient ensuite dans la même étape.

## 2. Objectifs, non-objectifs, anti-objectifs

### Objectifs

- Pilote `virtio-net` (modèle de l'étape 2, classe `net` du registre).
- Service réseau `netsvc` : pile TCP/IP en Rust pur, IPv4 d'abord, IPv6
  ensuite dans l'étape ; DHCPv4 ; ICMP écho.
- Prises (*sockets*) obtenues seulement par des capacités qui portent une
  `NetPolicy` ; application de la politique à la création, au `bind`, au
  `connect`, à chaque envoi et à chaque arrivée.
- Service `fwd` (étape 6, 9.9) relié à la vraie pile : politique du
  système, journal, limites de taux.
- Résolution de noms dans un service séparé, `dnsd`, pour que des règles
  par nom d'hôte soient possibles.
- SSH : client puis serveur.

### Non-objectifs

- Routage, NAT, pont, VPN, Wi-Fi, plusieurs cartes réelles (le modèle par
  interface est prêt, une seule carte est éprouvée).
- TLS dans le système (une bibliothèque pour les applications viendra
  avec un besoin réel ; les crates candidates seront choisies alors).
- Filtrage par contenu, inspection profonde.

### Anti-objectifs

- Une API de prises ouverte à tout processus, filtrée après coup.
- Une règle de pare-feu qui désigne un numéro de processus.
- Une application qui fait sa propre résolution DNS vers n'importe quel
  serveur pour contourner les règles par nom (elle ne le peut que si on
  lui a accordé `udp 53` vers cette portée, ce que l'invite dit en clair).
- De la cryptographie écrite maison (SSH : crates auditées).

## 3. Architecture

```
   devmgr ──▶ virtio-net (DMA, MSI-X ; étape 2)
                  ▲ trames (anneaux)
                  │
            ┌───────────┐  politique (appel, cache)  ┌──────────┐
            │  netsvc   │───────────────────────────▶│   fwd    │──▶ fs (ses
            │ pile TCP/ │◀── révocation (notif.) ────│ règles,  │    3 dossiers)
            │ IP, prises│─── journal ───────────────▶│ journal  │
            └───▲───▲───┘                            └────▲─────┘
     prise      │   │ (app, nom → adresses, TTL)          │ register /
     (étiquette │   │                                     │ revoke
     autorisation,  │                              ┌──────┴─────┐
     application)   │                              │   permd    │ MANAGE sur
                │ ┌─┴──────┐   capacité « dns »    │ (invites : │ l'Endpoint
                │ │  dnsd  │◀──────────────────────│ compositeur)│ de netsvc
                │ └────────┘                       └──────┬─────┘
                │                                         │ poignée marquée
         ┌──────┴──────────┐◀─────────────────────────────┘
         │  application    │
         └─────────────────┘
```

Couches (règle d'attente vers le bas) : pilote < `fs` < `fwd` < `netsvc`
< `dnsd` < `permd` < applications. `netsvc` appelle `fwd` ; `dnsd`
appelle `netsvc` (il est lui-même un client réseau, avec sa propre
politique : `udp 53` et `tcp 53` vers les serveurs DNS configurés) et lui
signale ses résolutions ; `permd` appelle `fwd` et fabrique les poignées.

## 4. Pile : candidats, licence, audit

| Candidat | Licence | `no_std` | Avis |
|---|---|---|---|
| **`smoltcp`** | 0BSD (à vérifier, 13) | oui, conçue pour (à vérifier pour la version retenue) | **retenue** : pile sans IO, sans allocation imposée, éprouvée dans l'embarqué ; IPv4, IPv6, TCP, UDP, ICMP, DHCPv4 |
| pile écrite par nous (sans IO) | — | — | écartée pour l'instant : TCP correct est long à écrire ; reste le repli |
| `embassy-net` | MIT / Apache-2.0 | oui | écartée : enveloppe asynchrone de `smoltcp`, inutile sans `async` (étape 3, 4.1) |

Politique : celle de l'étape 6 (7.6) — espace utilisateur seulement, Rust
pur, licence permissive, version figée, transitives listées dans
`docs/dependencies.md`, `unsafe` relu, et pour une pile réseau en plus :
tests de l'hôte qui lui passent des trames aléatoires et malformées
(générateur déterministe) sans panique. `smoltcp` est enveloppée derrière
une interface à nous dans `netsvc` : la remplacer ne touche pas au
protocole des prises.

## 5. Capacités de prise et politique

### 5.1 Obtenir une capacité réseau

Par le courtier seulement (étape 3, 13.7 ; étape 6, 9.9) : `request
(network, NetPolicy)` → invite → `permd` enregistre la politique chez
`fwd` sous le numéro d'autorisation, fabrique une poignée `SEND` vers
`netsvc` étiquetée `{autorisation 16 bits, numéro d'application 32 bits,
réservé 16 bits}`. Les services du système reçoivent la leur d'`init`
d'après la section `[network]` de leur manifeste, sans invite.

### 5.2 Structure de la politique (rappel, figée à l'étape 3)

```
NetPolicy {
  direction : connect | listen | both,
  protocols : {tcp, udp, icmp},
  ports     : ≤ 8 plages [début, fin]   # distantes (connect), locales (listen)
  scope     : loopback | local | hosts[≤ 8 noms] | ranges[≤ 8 CIDR] | internet,
  rate      : octets/s (seau à jetons), nouvelles connexions/s
}
```

`local` = sous-réseaux des interfaces et adresses de lien local ;
`internet` = tout sauf `loopback` et `local` ; `hosts` = adresses obtenues
**par `dnsd` pour cette application** pour ces noms, pendant leur TTL.

### 5.3 Protocole `silex-proto-net` (version 1.0)

| Méthode | Contrôle |
|---|---|
| `socket(protocole)` | protocole ∈ `protocols` |
| `connect(prise, adresse, port)` | `direction` permet `connect`, port dans les plages, adresse dans la portée, taux de nouvelles connexions |
| `bind(prise, port)` / `listen(prise)` | `direction` permet `listen`, port local dans les plages, port libre ; portée = d'où l'on accepte |
| `accept(prise)` | l'adresse distante doit être dans la portée, sinon la connexion est refusée et journalisée |
| `send_to(prise, adresse, port)` (UDP) | comme `connect`, à chaque datagramme |
| `close(prise)` | — |
| `info` | adresses, interfaces (sans révéler la politique des autres) |

`std::net` (étape 4) passe par ce protocole : `TcpStream::connect` utilise la capacité nommée `net` du processus (poignée obtenue par `request(network, …)`, 5.1 ; choix entre plusieurs autorisations : à préciser par la conception détaillée) ; un refus de politique rend `PermissionDenied`.

Données : deux anneaux d'octets par prise en `Memory` partagée
(`silex-ring`), notifications « données prêtes » / « place libre » ;
le seau à jetons de la politique règle la vitesse à laquelle `netsvc`
vide l'anneau d'envoi (l'application voit l'anneau se remplir :
`WouldBlock`). Toute prise est attachée au numéro d'autorisation sous
lequel elle a été créée.

**Quota de débit par application** (exigence du propriétaire ; étape 3,
13.8) : en plus du seau de chaque politique, `netsvc` tient **un seau à
jetons par numéro d'application** (champ de 32 bits de l'étiquette), réglé
sur le quota « débit réseau » de l'application (Réglages, étape 6, 9.7) ;
une application qui détient plusieurs autorisations ne dépasse pas son
quota en les cumulant. Envoi et réception sont comptés.

### 5.4 Politique du système (`fwd`)

Ce que les capacités ne disent pas, tenu dans `config` de `fwd`,
modifiable par Réglages (étiquette d'administration, avec confirmation) :

- **entrant par défaut : jeté sans réponse** (pas de `RST`, pas d'ICMP),
  sauf vers un port qu'une capacité `listen` détient et depuis sa portée ;
- règles des services du système (leur manifeste) ;
- règles par interface (`lo` toujours ouverte au seul `loopback` ; carte
  `eth0` : « réseau de confiance » ou non, qui décide de ce que `local`
  couvre) ;
- limites de taux des nouvelles connexions, globales et par application ;
- **journal des refus** et des connexions (sortantes et entrantes :
  identité, direction, protocole, adresse et port distants, nom DNS connu,
  octets, durée) dans `cache` de `fwd`, en anneau borné (1 Mio) ; lu par
  Réglages (`recent`, `summary`).

### 5.5 Révocation

N15 ferme les poignées ; `fwd` prévient `netsvc` (notification), qui
ferme toutes les prises créées sous ce numéro : `RST` pour TCP, fermeture
pour UDP, arrêt d'un `listen`. L'application voit `Revoked` sur ses
opérations suivantes, jamais une faute.

### 5.6 DNS

`dnsd` résout pour les applications qui détiennent une capacité `dns`
(donnée avec toute politique dont la portée est `hosts`, ou demandée).
Il interroge les serveurs reçus par DHCP (ou configurés), garde un cache,
et signale à `netsvc` `(application, nom, adresses, TTL)` : c'est ce qui
permet une règle `tcp 22 hosts(git.exemple.org)`. Résolveur à nous, sans
IO (A, AAAA, CNAME ; UDP, repli TCP), testé sur l'hôte ; DNSSEC hors de
cette étape.

## 6. Modèle d'exécution

Règle transversale (README) : multi-fil partout où c'est possible, sauf
là où l'ordre est l'argument de correction ou de sécurité.

| Composant | Fils | État partagé et protection | Volontairement séquentiel | Mise à l'échelle ; sur un cœur | Tests de concurrence |
|---|---|---|---|---|---|
| `virtio-net` | **une paire de files (réception, émission) par fil**, `n = min(paires offertes, réserve du pilote)` ; file de contrôle tenue par le fil 0 | aucun entre fils : chaque fil possède ses files et son vecteur MSI-X dirigé vers son processeur ; anneaux de trames vers `netsvc` à un producteur et un consommateur par fil | — | multi-file `VIRTIO_NET_F_MQ` (à vérifier) ; sans elle, une paire, un fil ; un cœur : un fil | `loom` sur les anneaux ; scénario `net-parallel` sous `-smp 4` |
| `netsvc` : fils de bord | **un fil de bord par paire de files** : validation des trames (longueur, sommes de contrôle), recyclage des tampons, copie entre les anneaux des prises et ceux des applications, contrôle de politique d'un envoi UDP (lecture de l'instantané de politique de `fwd`, en cache) | instantané de politique immuable par numéro d'autorisation, publié par échange atomique de pointeur ; anneaux SPSC vers le fil de protocole | — | débit de copie et de validation proportionnel aux cœurs | `loom`, trames aléatoires sur l'hôte avec plusieurs fils |
| `netsvc` : fil de protocole | **un seul fil propriétaire de la pile `smoltcp`** (IP, ARP, voisins, état TCP de toutes les connexions), minuteries comprises | aucun : l'état de la pile n'appartient qu'à lui | **toute la pile** : `smoltcp` est conçue pour un seul propriétaire ; découper l'état TCP par connexion entre fils exigerait une pile à nous. **La sécurité l'emporte sur la performance** : une pile éprouvée, sans état partagé, est une surface d'attaque plus petite | cible de débit (10) tenue par un fil ; si une mesure montre le fil saturé, on répartit par **éclats de connexions** (hachage du quadruplet), chacun avec sa pile, derrière la même interface — décision sur mesure seulement | trames aléatoires et malformées sous plusieurs fils de bord |
| `fwd` | comme à l'étape 6 (3.4) : un fil de décision, lecteurs sur instantané, journal MPSC | — | règles, révocation | — | — |
| `dnsd` | `n` fils de résolution (requêtes indépendantes) | cache sous éclats (16 `Mutex`) | signalement à `netsvc` d'une résolution : par le fil qui l'a faite, dans l'ordre | requêtes parallèles ; un cœur : identique | `loom` sur le cache |
| SSH (client, serveur) | 1 fil par connexion + réserve pour la cryptographie des gros transferts | aucun entre connexions | l'échange de clés d'une connexion | connexions parallèles | scénarios `ssh-*` avec 4 connexions |

**Sécurité** : `netsvc` copie l'en-tête d'une requête d'application
avant de la valider ; les données des anneaux d'application ne sont
jamais relues après validation.

## 7. Ce que cette étape demande au noyau

Rien de nouveau : pilote sur N1 à N3, échéances N4 (retransmissions TCP à
10 ms près, suffisant ; une minuterie ponctuelle si la mesure l'exige),
révocation N15, quotas N11, N13, N14, fils N17 à N19.

## 8. Sécurité

| Composant compromis | Peut | Ne peut pas |
|---|---|---|
| `virtio-net` | DMA sur toute la mémoire (limite connue sans IOMMU) ; voir et forger toutes les trames | à travers le noyau, rien d'autre que son périphérique |
| `netsvc` | ignorer toute politique, lire toutes les connexions | lire les fichiers, l'écran, accorder une autorisation |
| `fwd` | changer toute la politique | ouvrir une prise |
| `dnsd` | mentir sur les noms (donc élargir une règle par nom) | ouvrir une prise hors de sa propre politique |
| application | ce que sa politique permet, à son débit | joindre un port, une portée ou un protocole non accordés ; écouter un autre port ; recevoir sur un port qu'elle ne détient pas ; contourner les règles par nom (DNS hors `dnsd` exige une autorisation visible) |

Ce qu'une application peut encore faire : saturer sa propre part de débit
et de taux ; exfiltrer par ce qu'on lui a accordé (une politique
`internet` sur 443 permet d'envoyer des données à n'importe quel serveur
HTTPS : l'invite l'affiche comme « internet », pas comme un nom) ; canaux
cachés par la temporisation. Contre la fatigue des invites : un nouveau
port ou une nouvelle portée redemande, mais une politique accordée
« Toujours » couvre les reconnexions.

Localisation : invites et Réglages du pare-feu sont localisés (étape 3,
14) ; le journal garde des codes stables (`net.refused.port`,
`net.refused.scope`) que Réglages traduit à l'affichage.

## 9. Banc d'essai QEMU

`xtask` ajoute `-netdev user` (réseau en mode utilisateur de QEMU) et
`virtio-net-pci` (moderne seulement) ; il ouvre sur l'hôte des
serveurs d'écho et associe des ports de l'invité à des ports de l'hôte
(redirections `hostfwd` vers l'invité, `guestfwd` vers l'hôte : syntaxe
et comportement à vérifier dans la version épinglée de QEMU). Les ports
« 80 » et « 443 » des scénarios sont des adresses virtuelles redirigées
vers des ports non privilégiés de l'hôte.

## 10. Cibles

| Mesure | Cible |
|---|---|
| Démarrage → adresse DHCP obtenue | < 300 ms après le pilote prêt |
| Aller-retour TCP local (application ↔ hôte par QEMU) | dominé par QEMU ; mesuré et consigné |
| Débit TCP vers l'hôte | > 100 Mo/s sous KVM |
| Coût du contrôle de politique par `connect` | < 5 µs (politique en cache) |
| Mémoire : `netsvc` + `fwd` + `dnsd` + pilote | < 8 Mio |

## 11. Jalons

L'étape 6 (bureau) finit à 0.41.0 ; le jalon 7.N donne 0.(41+N).0.

| Jalon | Version | Contenu | Preuve (scénario QEMU automatique) |
|---|---|---|---|
| 7.1 | 0.42.0 | `virtio-net`, protocole de trames | scénario `net-driver` : trames ARP émises et reçues (compteurs sur la série) |
| 7.2 | 0.43.0 | `netsvc` (`smoltcp`), DHCPv4, ICMP écho, prises sans politique pour les seuls tests (construction de test seulement, absente de toute image livrée ; retirée en 7.3) | scénario `net-dhcp` : `netsvc: 10.0.2.15/24 via dhcp` ; écho TCP avec l'hôte |
| 7.3 | 0.44.0 | Capacités de prise avec `NetPolicy`, `fwd` relié à la vraie pile, journal, politique entrante | scénario `fw-connect` : une application autorisée `connect tcp 443 internet` réussit sur 443, est refusée sur 80 (`net-test: port 80 refused`) et le refus est journalisé (`fwd: refused org.silex.nettest tcp 80 [net.refused.port]`) ; scénario `fw-listen` : un service autorisé `listen tcp 8080 local` ne peut pas lier 8081 (`PermissionDenied`) ; scénario `fw-inbound` : l'hôte se connecte à un port de l'invité que personne ne détient → aucune réponse (délai côté hôte), ligne `fwd: dropped inbound tcp 7777` ; scénario `fw-revoke` : révocation → connexion ouverte réinitialisée, `net-test: revoked` |
| 7.4 | 0.45.0 | `dnsd`, règles par nom | scénario `fw-hosts` : politique `tcp 7000 hosts(echo.test)` ; connexion à l'adresse résolue réussie, à une autre adresse sur le même port refusée ; DNS direct vers un autre serveur refusé sans autorisation `udp 53` |
| 7.5 | 0.46.0 | Invites et Réglages sur la vraie pile, débit et taux | scénario `fw-gui` : invite « … veut se connecter à internet, TCP, port 443 », accord, connexion ; Réglages montre la connexion récente ; scénario `fw-rate` : application limitée à 256 Kio/s mesurée entre 230 et 280 Kio/s, une autre non ralentie ; scénario `fw-quota` : une application à quota de débit de 256 Kio/s qui envoie par deux autorisations reste entre 230 et 280 Kio/s au total |
| 7.6 | 0.47.0 | IPv6 (lien local, SLAAC — prise en charge par `smoltcp` à vérifier) avec les mêmes politiques | scénario `net-ipv6` : écho sur IPv6 ; une politique `local` couvre le lien local |
| 7.7 | 0.48.0 | Client SSH (crates de cryptographie auditées, licence permissive, listées dans `docs/dependencies.md`, choisies par sa conception détaillée) | scénario `ssh-client` : connexion à un serveur SSH de test sur l'hôte, commande exécutée |
| 7.8 | 0.49.0 | Serveur SSH (service système, `listen tcp 22 local`, session `term`) | scénario `ssh-server` : `ssh` depuis l'hôte, `ls` dans le shell de Silex |

À la fin de l'étape : on se connecte en SSH depuis l'hôte, et chaque
octet réseau est passé par une capacité.

## 12. Risques

| Risque | Parade |
|---|---|
| `smoltcp` ne couvre pas un besoin (options TCP, performances) | enveloppe à nous ; repli : pile sans IO écrite par nous, protocole des prises inchangé |
| Les règles par nom sont contournées par le partage d'adresses (CDN) | documenté : une règle par nom autorise les adresses résolues pour cette application pendant leur TTL, pas plus |
| La politique devient trop riche pour `NetPolicy` | elle grandit par mineures de `silex-proto-netpolicy` ; la politique du système couvre le reste |
| Redirections de QEMU différentes de ce qui est supposé | vérifiées au début de 7.2 |

## 13. Points à vérifier

- `VIRTIO_NET_F_MQ` et la propriété multi-file de `virtio-net-pci` dans QEMU (`mq=on`, nombre de vecteurs).

- `smoltcp` : licence (0BSD), `no_std` sans allocation, versions, couverture IPv6 et DHCPv4.
- Syntaxe et comportement de `hostfwd` et `guestfwd` du réseau en mode utilisateur de QEMU, et adresses par défaut (`10.0.2.0/24`, passerelle `10.0.2.2`, DNS `10.0.2.3` supposés).
- Propriété `disable-legacy=on` de `virtio-net-pci` et fonctionnalités offertes par QEMU.
- Choix des crates de cryptographie pour SSH (RustCrypto ou autres) et leur état d'audit — décision de la conception détaillée de SSH.
