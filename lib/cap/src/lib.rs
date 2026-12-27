//! Objets du noyau Basalte et capacités : tables de poignées, droits
//! décroissants, étiquettes, liste des poignées de chaque objet, comptes
//! de pages des processus, et les fonctions d'appel système qui les
//! manipulent. Conception d'ensemble, 4.2 et 4.4 ; décisions du jalon 1.4
//! en 6.3.
//!
//! Le noyau tient un seul [`Kernel`] derrière son verrou ; chaque appel
//! système est une méthode `sys_*` qui rend `Result<_, Error>` et ne
//! panique jamais sur une valeur venue d'un processus. La mémoire physique
//! n'est vue que par mots ([`PhysMem`]) : la crate reste sans `unsafe`, et
//! les tests de l'hôte comme Miri l'exécutent sur la machine simulée de
//! `basalte-slab`.
//!
//! **Durée de vie.** Chaque objet tient la liste doublement chaînée de ses
//! poignées (toutes tables confondues) et leur nombre, plus un compte de
//! références internes (projections, dérivées, objets tenus par le noyau).
//! Un objet meurt quand les deux sont nuls ; aucune poignée ne lui survit.
//! La mort passe par une liste d'objets en attente vidée en boucle
//! ([`Kernel::drain`]) : détruire un processus qui tient le dernier accès
//! à un autre ne s'appelle jamais récursivement, quelle que soit la
//! profondeur de l'arbre.
#![no_std]
#![forbid(unsafe_code)]

pub use basalte_abi::{Error, Handle, IndexClamp, ObjectType, Rights};
pub use basalte_quota::Account;
pub use basalte_slab::{FrameSource, PAGE, PhysMem};

use basalte_memobj::Exclusions;

use basalte_abi::{
    DUPLICATE_SET_TAG, MAX_GENERATION, MAX_HANDLE_INDEX, PROCESS_DYING, PROCESS_RUNNING, info_word,
};

mod aspace;
mod budget;
mod clock;
pub mod futex;
mod interrupt;
mod ioports;
mod log;
mod power;
pub use interrupt::{FIRST_DEVICE_VECTOR, LAST_DEVICE_VECTOR};
mod maps;
mod memory;
mod message;
mod notify;
mod process;
mod revocable;
mod sys;
mod thread;

pub use aspace::Status;
pub use futex::FutexWake;
pub use log::LogLine;
pub use message::{Message, Received};
pub use notify::{Blocker, NO_DEADLINE, SIGNAL_SKIP, WAKE_STEP, Waited};
pub use power::PowerRequest;
/// Pages de l'arène DMA au plus.
pub const ARENA_MAX_PAGES: u64 = 4096;

pub use process::{DESTROY_STEP, End, FrameCounts, MAX_TREE_DEPTH, REAP_STEP, START_STEP};
pub use thread::{AfterCall, PICK_STEP, REFILL_STEP, THREAD_FRAME_BYTES, ThreadRef};

/// Lot de pages éparses d'une épingle, ouvert ou fermé dans l'IOMMU d'un
/// seul geste ; `last` : le dernier de l'opération, celui qui invalide
/// (0.36.0, constat D-5 de l'audit).
#[derive(Clone, Copy, Debug)]
pub struct DmaBatch<'a> {
    pub frames: &'a [u64],
    pub last: bool,
}

/// Ce que le noyau fournit : mémoire physique, trames, l'invalidation de
/// la TLB, et le masquage des indices venus de l'espace utilisateur
/// (Spectre v1 : le noyau le fait en assembleur, l'hôte par
/// l'arithmétique).
pub trait Machine: PhysMem + FrameSource + IndexClamp {
    /// Retire de la TLB la traduction de la page `va` de l'espace de racine
    /// `root` : appelé après chaque entrée retirée ou réduite, avant que la
    /// trame ou l'adresse ne resservent.
    fn invalidate(&mut self, root: u64, va: u64);

    /// L'espace de racine `root` meurt : après cet appel, aucun cœur ne
    /// garde de traduction ni de structure de pagination en cache qui
    /// passe par lui (le cœur courant en sort s'il y est). Appelé avant
    /// qu'aucune de ses tables ni aucune trame qu'il projetait ne soit
    /// rendue. Un seul cœur jusqu'au jalon 1.8, qui l'étendra aux autres.
    fn retire_space(&mut self, root: u64);

    /// Le fil de zone XSAVE `area` est fini et sa zone va être rendue :
    /// après cet appel, aucun cœur ne rangera plus d'état étendu dans
    /// `area` (si son état est encore chargé, il est oublié, pas rangé).
    /// Appelé avant que la zone ne soit rendue, par tout chemin qui finit un
    /// fil (le sien, son démontage, son élection alors que son processus
    /// meurt).
    fn forget_thread_state(&mut self, area: u64);

    /// Cœurs qui servent des fils (0.16.0), bit `i` pour le cœur `i` ; le
    /// cœur 0 en est toujours.
    fn cpus_online(&self) -> u64 {
        1
    }

    /// Cœurs au repos, sans fil courant (0.16.0) : un fil rendu prêt y va
    /// d'abord ([`Kernel::place`]).
    fn cpus_idle(&self) -> u64 {
        0
    }

    /// Un fil de bande `band` vient d'être mis en file du cœur `cpu`, autre
    /// que celui de l'appel (0.16.0) : le noyau le réveille (interruption
    /// de replanification) s'il est au repos ou exécute un fil moins
    /// prioritaire.
    fn kick(&mut self, _cpu: usize, _band: u8) {}

    /// Cœur qui exécute cet appel (0.16.0).
    fn current_cpu(&self) -> usize {
        0
    }

    /// Accès d'un octet, après contrôle des droits et des bornes.
    fn read_port(&mut self, port: u16) -> u8;
    fn write_port(&mut self, port: u16, value: u8);

    /// Programme une broche masquée. En cas d'échec, la machine ne
    /// conserve aucune association et la broche reste masquée.
    fn prepare_line(&mut self, line: basalte_apic::ioapic::Line, vector: u8, apic_id: u32) -> bool;

    /// Le vecteur `vector` revient à la réserve (fin de son `Interrupt`) :
    /// ses interruptions suivantes sont parasites, jamais signalées, jusqu'à
    /// sa prochaine liaison (obligation du jalon 1.6, conception 6.3).
    /// Masquer la source (MSI, MSI-X) avant de fermer revient à son pilote,
    /// seul à tenir la configuration PCI.
    fn free_vector(&mut self, vector: u8);

    /// Identifiant APIC du cœur `cpu` (0.26.0, K6), s'il est connu ; le
    /// cœur 0 a celui que la racine des interruptions a reçu.
    fn apic_id_of(&self, cpu: usize) -> Option<u32>;

    /// Dirige le vecteur de MSI `vector` vers le cœur `cpu`, d'identifiant
    /// `apic_id` (0.26.0, K6) : ce cœur le sert ; interruptions
    /// remappées, l'entrée du vecteur est réécrite et son cache invalidé
    /// (sinon le message porte la destination). Faux si la table ne peut
    /// pas désigner ce cœur : rien n'est changé.
    fn route_vector(&mut self, vector: u8, cpu: usize, apic_id: u32) -> bool;

    /// Entrée 511 de la vue utilisateur de chaque espace (arbre commun des
    /// points d'entrée) si les tables du noyau sont isolées ; `None` sinon.
    /// Isolées, la racine d'un espace est une paire de pages alignée sur
    /// 8 Kio : vue du noyau, puis vue utilisateur.
    fn user_view_top(&self) -> Option<u64>;

    /// Deux trames contiguës mises à zéro, la première alignée sur 8 Kio.
    fn alloc_pair(&mut self) -> Option<u64>;

    /// Rend une paire prise par [`Machine::alloc_pair`].
    fn free_pair(&mut self, first: u64);

    /// La trame `frame`, d'une mémoire anonyme qu'on scelle, devient
    /// exécutable par un processus : son alias dans la projection physique
    /// du noyau passe en lecture seule, invalidé de toute TLB avant la fin
    /// du pas ([`Machine::seal_frames_done`]). Faux si le noyau ne le peut pas (plus de trame pour une
    /// table) : rien n'a changé.
    fn seal_frame(&mut self, frame: u64) -> bool;

    /// Fin d'un pas de sceau (une ou plusieurs [`Machine::seal_frame`]
    /// réussies) : le noyau peut n'invalider qu'ici les traductions que
    /// d'autres espaces gardent, avant de rendre la main à l'anneau 3.
    fn seal_frames_done(&mut self);

    /// Rend inscriptible l'alias de la trame scellée `frame`, que plus
    /// aucune projection n'atteint, avant qu'elle soit mise à zéro et
    /// rendue.
    fn unseal_frame(&mut self, frame: u64);

    /// `memory_attach` (0.18.0) : ouvre les `pages` pages physiques à
    /// `base` à la seule fonction PCI dont l'espace de configuration est
    /// la page `device`, dans son domaine de l'IOMMU. Rend un identifiant
    /// non nul de la fonction, redonné à [`Machine::dma_detach`]. Sans
    /// IOMMU, rien n'est fait et l'appel réussit.
    /// `writable` faux (une épingle de lecture seule, 0.22.0) : le
    /// périphérique ne fait qu'y lire.
    ///
    /// Tables du domaine (0.33.0, audit B3) : un domaine appartient au
    /// compte `owner` de sa création à la sortie de sa dernière page ; une
    /// attache pour un autre compte est refusée (`Busy`). Rend aussi les
    /// tables prises par cet appel, `budget` au plus (au-delà :
    /// `OutOfMemory`), à débiter à `owner` même en cas d'échec : elles
    /// restent au domaine jusqu'à sa fin.
    fn dma_attach(
        &mut self,
        device: u64,
        base: u64,
        pages: u64,
        writable: bool,
        owner: u64,
        budget: u64,
    ) -> (Result<u64, Error>, u64);

    /// Vrai si les requêtes DMA de la fonction PCI dont `device` est la page
    /// de configuration sont traduites par une IOMMU, d'après les registres
    /// des unités au moment de l'appel ; `InvalidArgument` si ce n'est la page
    /// d'aucune fonction.
    fn dma_confined(&mut self, device: u64) -> Result<bool, Error>;

    /// Une mémoire attachée par [`Machine::dma_attach`] meurt : ses pages
    /// sortent du domaine de la fonction `id`, invalidations de l'IOMMU
    /// finies avant le retour (avant que les pages ne resservent). Rend
    /// les tables rendues, à rembourser au compte du domaine : toutes les
    /// siennes quand sa dernière page sort, aucune sinon.
    fn dma_detach(&mut self, id: u64, base: u64, pages: u64) -> u64;

    /// Comme [`Machine::dma_attach`], pour des pages éparses (une épingle,
    /// 0.22.0) : toutes celles du lot ouvertes ou aucune ; une invalidation
    /// au dernier lot, et à tout échec. Une trame déjà ouverte à cette fonction : `Busy` (la fin de
    /// l'autre mémoire la fermerait sous celle-ci).
    fn dma_attach_frames(
        &mut self,
        device: u64,
        lot: DmaBatch,
        writable: bool,
        owner: u64,
        budget: u64,
    ) -> (Result<u64, Error>, u64);

    /// Retire de la fonction `id` les pages du lot ; au dernier, une
    /// invalidation, finie avant le retour, couvre tous les lots (l'appelant
    /// tient leurs trames jusque-là) ; rend les tables rendues, comme
    /// [`Machine::dma_detach`].
    fn dma_detach_frames(&mut self, id: u64, lot: DmaBatch) -> u64;

    /// Interruptions remappées par l'IOMMU (0.21.0) : un message MSI doit
    /// désigner l'entrée de son vecteur dans la table du noyau, le format
    /// compatible est refusé par l'unité.
    fn interrupts_remapped(&self) -> bool;

    /// `2^order` trames contiguës (`order` ≤ 10), alignées sur leur
    /// taille et mises à zéro, pour un bloc DMA (0.19.0) ; `None` sans bloc
    /// libre assez grand.
    fn alloc_block(&mut self, order: u32) -> Option<u64>;

    /// Rend un bloc pris par [`Machine::alloc_block`], sorti de tout
    /// domaine de l'IOMMU et de toute projection : aucun cœur n'en garde
    /// de traduction avant qu'il ne resserve.
    fn free_block(&mut self, base: u64, order: u32);

    /// Met à zéro la trame `frame` (4 Kio). Par défaut mot à mot ; le
    /// noyau le fait d'un bloc.
    fn zero_frame(&mut self, frame: u64) {
        for i in 0..PAGE / 8 {
            self.write(frame + 8 * i, 0);
        }
    }
}

/// Disposition des objets, en octets depuis le début de l'objet. Chaque
/// objet commence par l'en-tête commun.
pub mod layout {
    /// Première case de la liste des poignées de l'objet (0 : aucune).
    pub const HANDLES: u64 = 0;
    /// Nombre de poignées (bits 0 à 31), type (32 à 39), genre (40 à 47),
    /// drapeaux (48 à 63).
    pub const META: u64 = 8;
    /// Processus dont le compte a payé l'objet (sa case de slab).
    pub const OWNER: u64 = 16;
    /// Références internes : projections, dérivées, noyau.
    pub const REFS: u64 = 24;
    /// Lien de la liste des objets en attente de mort.
    pub const PENDING: u64 = 32;
    /// Taille de l'en-tête commun.
    pub const HEADER: u64 = 40;

    /// Drapeau : l'objet est dans la liste d'attente.
    pub const FLAG_PENDING: u64 = 1 << 48;
    /// Drapeau : `object_destroy` révoque les poignées de l'objet, par pas ;
    /// aucune n'est plus trouvée, l'objet est dans la liste de révocation
    /// (chaînée par `PENDING`) et n'entre pas dans la liste d'attente.
    pub const FLAG_REVOKING: u64 = 1 << 49;
    /// Drapeau d'une `Memory` source (anonyme, ou elle-même) : scellée,
    /// plus jamais projetée en écriture.
    pub const FLAG_SEALED: u64 = 1 << 50;
    /// Drapeau d'une `Memory` source anonyme : sceau commencé, pas fini
    /// (`M_SEALED_UPTO` pages scellées) ; plus jamais projetée en écriture.
    pub const FLAG_SEALING: u64 = 1 << 51;
    /// Drapeau d'une `Endpoint` : révocation par étiquette commencée, pas
    /// finie (`endpoint_revoke`, filtre `E_REVOKE_MASK`/`E_REVOKE_VALUE`) ;
    /// les poignées qu'elle vise ne sont plus trouvées, aucune ne peut être
    /// créée, et aucun appel qu'elle vise n'est plus livré.
    pub const FLAG_REVOKE_TAG: u64 = 1 << 52;
    /// Drapeaux d'une `Endpoint` en révocation par étiquette : phase en
    /// cours après celle des poignées (relecture du jalon 1.6, I1). Avec
    /// `FLAG_REVOKE_CALLERS`, le curseur parcourt la file des appelants ;
    /// avec `FLAG_REVOKE_REPLIES`, la liste des appelants qui attendent une
    /// réponse (`E_REPLY_WAIT`).
    pub const FLAG_REVOKE_CALLERS: u64 = 1 << 53;
    pub const FLAG_REVOKE_REPLIES: u64 = 1 << 54;
    /// Drapeau d'une épingle (`Memory` de genre `Lent`, 0.22.0) : sa source
    /// était inscriptible, le périphérique peut y écrire.
    pub const FLAG_LENT_WRITABLE: u64 = 1 << 55;
    /// Drapeau d'une `Notification` (0.35.0, P1) : orpheline, pour
    /// toujours (`N_SENDERS` passé de 1 à 0).
    pub const FLAG_ORPHANED: u64 = 1 << 56;
    /// Drapeau d'un objet posé par le noyau dans la table de la racine
    /// (0.36.0, constat B4 de l'audit) : jamais détruit.
    pub const FLAG_INSTALLED: u64 = 1 << 57;
    /// Drapeaux d'une `Memory` dérivée (0.38.0, `memory_revoke`) : suivie
    /// (révocable, ou dérivée d'une suivie : elle a les champs `V_*`) ;
    /// révocable (dérivée avec `REVOKE`, dans la liste de son auteur) ;
    /// reprise (révocation commencée : elle et ses descendantes ne servent
    /// plus à rien de neuf).
    pub const FLAG_TRACKED: u64 = 1 << 58;
    pub const FLAG_REVOCABLE: u64 = 1 << 59;
    pub const FLAG_RECALLED: u64 = 1 << 60;

    // `Process` : compte, têtes du slab, table de poignées, état.
    pub const P_LIMIT: u64 = 40;
    pub const P_USED: u64 = 48;
    pub const P_RESERVED: u64 = 56;
    pub const P_SLAB: u64 = 64;
    pub const P_DIR: u64 = 112;
    pub const P_FREE_SLOT: u64 = 120;
    pub const P_NEXT_INDEX: u64 = 128;
    pub const P_ASPACE: u64 = 136;
    /// Nombre de projections ; leurs enregistrements, triés par adresse,
    /// sont rangés dans au plus `MAP_INDEX_PAGES` pages de 512 mots
    /// (trames débitées au processus) dont les adresses suivent
    /// `P_MAP_INDEX`.
    pub const P_MAP_COUNT: u64 = 144;
    pub const P_BAND: u64 = 152;
    pub const P_MAP_INDEX: u64 = 160;
    /// Fils vivants (créés, pas encore finis) : la fin du dernier finit le
    /// processus.
    pub const P_THREADS: u64 = P_MAP_INDEX + 8 * MAP_INDEX_PAGES;
    /// État (`PROCESS_CREATED` à `PROCESS_DEAD` de `basalte-abi`, bits 0
    /// à 7) et identifiant du processus (bits 8 à 63, 0.12.0 : donné par
    /// le noyau à la création, croissant, jamais nul ni réutilisé ; 1 pour
    /// la racine). L'enregistrement était plein (512 octets) : l'identifiant
    /// partage le mot de l'état. Depuis 0.32.0 (liste de tous les
    /// processus, nom, poignées), il passe dans la classe de 1 024 octets.
    pub const P_STATE: u64 = P_THREADS + 8;
    /// Cause de la fin (bits 0 à 7) et vecteur d'une faute (8 à 15).
    pub const P_CAUSE: u64 = P_THREADS + 16;
    /// Code de sortie, ou adresse de la faute.
    pub const P_CODE: u64 = P_THREADS + 24;
    /// Arbre des processus : parent (0 : la racine n'en a pas), premier
    /// enfant, frères. Un processus y reste tant que son enregistrement
    /// vit ; ses enfants passent à son parent au début de son démontage.
    pub const P_PARENT: u64 = P_THREADS + 32;
    pub const P_CHILD: u64 = P_THREADS + 40;
    pub const P_SIB_PREV: u64 = P_THREADS + 48;
    pub const P_SIB_NEXT: u64 = P_THREADS + 56;
    /// Premier de la liste de ses fils (enregistrements vivants, finis ou
    /// non), chaînés par `T_PROC_PREV` et `T_PROC_NEXT`.
    pub const P_THREAD_HEAD: u64 = P_THREADS + 64;
    /// Notification de fin (tenue) et ses bits, signalée à `PROCESS_DEAD`.
    pub const P_END_NOTIF: u64 = P_THREADS + 72;
    pub const P_END_BITS: u64 = P_THREADS + 80;
    /// Temps de processeur consommé par ses fils, en cycles du TSC.
    pub const P_CPU: u64 = P_THREADS + 88;
    /// Démontage : suivant dans la file de démontage de son créateur
    /// ([`P_RQ_HEAD`], 0.36.0), étape et curseur dans l'étape. Avant la
    /// mort, le curseur est celui de `process_start` (prochain fil garé à
    /// rendre prêt, 0 : aucun).
    pub const P_REAP_NEXT: u64 = P_THREADS + 96;
    pub const P_REAP_PHASE: u64 = P_THREADS + 104;
    pub const P_REAP_CURSOR: u64 = P_THREADS + 112;
    /// Superviseur ou cible de `process_kill` : son démontage tue ses
    /// enfants avant de les rattacher, quelle que soit sa cause de fin.
    pub const P_KILL_TREE: u64 = P_THREADS + 120;
    /// Groupe de budget (N13) : le processus qui le porte (lui-même s'il
    /// le porte ; 0 : groupe racine, illimité). Hérité du créateur.
    /// L'enregistrement du porteur survit à tout membre : chaque membre est
    /// payé par le compte de son créateur, membre lui aussi, et un compte
    /// qui tient un enregistrement garde son processus en vie.
    pub const P_GROUP: u64 = P_THREADS + 128;
    /// Mises en attente de ses fils pour budget épuisé (N11).
    pub const P_BUDGET_WAITS: u64 = P_THREADS + 136;
    /// Budget du groupe qu'il porte (`basalte_sched::Budget`) : temps par
    /// période (ns), période (battements), temps consommé (ns), fin de la
    /// période (battement).
    pub const P_BUDGET_TIME: u64 = P_THREADS + 144;
    pub const P_BUDGET_PERIOD: u64 = P_THREADS + 152;
    pub const P_BUDGET_USED: u64 = P_THREADS + 160;
    pub const P_BUDGET_END: u64 = P_THREADS + 168;
    /// Groupe dans la roue des groupes de son cœur : voisins et échéance
    /// (0 : hors de la roue). Il y est tant qu'il a des fils mis de côté.
    pub const P_GROUP_WHEEL_PREV: u64 = P_THREADS + 176;
    pub const P_GROUP_WHEEL_NEXT: u64 = P_THREADS + 184;
    pub const P_GROUP_DEADLINE: u64 = P_THREADS + 192;
    /// Fils mis de côté (groupe épuisé) : une liste par bande, têtes puis
    /// queues (`basalte_sched::RunQueues::parts`), chaînées comme une file.
    pub const P_THROTTLED_HEAD: u64 = P_THREADS + 200;
    pub const P_THROTTLED_TAIL: u64 = P_THROTTLED_HEAD + 8 * basalte_sched::BANDS as u64;
    /// Page des 512 seaux de l'attente par adresse (trame débitée au
    /// processus, prise au premier `futex_wait` ; 0 : aucune).
    pub const P_FUTEX: u64 = P_THROTTLED_TAIL + 8 * basalte_sched::BANDS as u64;
    /// Adresse de l'instruction qui a fauté (K4 ; 0 sans faute).
    pub const P_FAULT_RIP: u64 = P_FUTEX + 8;
    /// Fins en cours de ce que ce compte a payé, menées par le noyau seul :
    /// mémoires anonymes en libération (liste de travail des mémoires
    /// mortes) et enfants mourants. Tant qu'il en reste, un mourant démonté
    /// n'est pas encore mort (0.10.2) : sa notification suit la fin de son
    /// sous-arbre tué et sa limite revient entière quand rien d'autre ne
    /// tient ce qu'il a payé.
    pub const P_ENDING: u64 = P_FAULT_RIP + 8;
    /// Liste de tous les processus (0.32.0, `stats_read`), dans l'ordre de
    /// création : précédent et suivant (0 : aucun). Un processus y entre à
    /// sa création et en sort quand son enregistrement est rendu.
    pub const P_ALL_PREV: u64 = P_ENDING + 8;
    pub const P_ALL_NEXT: u64 = P_ALL_PREV + 8;
    /// Nom du processus (0.32.0, `process_name`) : longueur dans l'octet
    /// 0, texte dans les 15 suivants ; vide tant que personne ne l'a nommé.
    pub const P_NAME: u64 = P_ALL_NEXT + 8;
    /// Poignées de la table du processus, poignée de soi comprise (0.32.0).
    pub const P_HANDLES: u64 = P_NAME + 16;
    /// File de démontage du nœud (0.36.0, constat B1 de l'audit) : les
    /// processus qu'il a créés (`OWNER`) qui sont actifs (un démontage ou
    /// une libération en cours dans leur sous-arbre de créateurs), tête et
    /// queue, chaînés par [`P_REAP_PREV`] et [`P_REAP_NEXT`] ; leur
    /// nombre ; servis depuis le dernier service de son travail propre ; 1
    /// s'il est lui-même dans la file de son créateur.
    pub const P_RQ_HEAD: u64 = P_HANDLES + 8;
    pub const P_RQ_TAIL: u64 = P_RQ_HEAD + 8;
    pub const P_REAP_PREV: u64 = P_RQ_TAIL + 8;
    pub const P_RQ_ACTIVE: u64 = P_REAP_PREV + 8;
    pub const P_RQ_SINCE: u64 = P_RQ_ACTIVE + 8;
    pub const P_RQ_QUEUED: u64 = P_RQ_SINCE + 8;
    /// Mémoires anonymes mortes qu'il paie, tête et queue, chaînées par
    /// `M_DYING_NEXT`, libérées par pas : son travail propre avec son
    /// démontage.
    pub const P_MEM_DYING: u64 = P_RQ_QUEUED + 8;
    pub const P_MEM_DYING_TAIL: u64 = P_MEM_DYING + 8;
    /// Profondeur sous la racine dans l'arbre des créateurs, fixée à la
    /// création et exacte : le créateur ne change jamais, même quand le
    /// parent mort laisse la place au grand-parent (au plus
    /// [`crate::MAX_TREE_DEPTH`]).
    pub const P_DEPTH: u64 = P_MEM_DYING_TAIL + 8;
    /// Cases retirées (génération maximale), de la plus ancienne à la plus
    /// récente, chaînées par `S_FREE` (0.36.0, constat B2 de l'audit) :
    /// elles ne resservent que faute de toute autre.
    pub const P_WORN_HEAD: u64 = P_DEPTH + 8;
    pub const P_WORN_TAIL: u64 = P_WORN_HEAD + 8;
    /// Processus qu'il a créés (`OWNER`) dont l'enregistrement vit : le
    /// premier, chaînés par les deux suivants, et le prochain que doit tuer
    /// un `process_kill` reçu après sa mort (0 : aucun ; 0.36.0, constat
    /// B3 de l'audit).
    pub const P_CREATED: u64 = P_WORN_TAIL + 8;
    pub const P_CREATED_PREV: u64 = P_CREATED + 8;
    pub const P_CREATED_NEXT: u64 = P_CREATED_PREV + 8;
    pub const P_KILL_CURSOR: u64 = P_CREATED_NEXT + 8;
    /// Mémoires révocables qu'il a dérivées (0.38.0) : la première,
    /// chaînées par `V_AUTHOR_NEXT`. Son démontage les révoque toutes.
    pub const P_REVOCABLE: u64 = P_KILL_CURSOR + 8;
    pub const P_SIZE: u64 = P_REVOCABLE + 8;
    const _: () = assert!(P_SIZE <= 1024, "enregistrement d'un processus");
    /// Pages de la table triée des projections : `MAX_MAPPINGS` / 512.
    pub const MAP_INDEX_PAGES: u64 = basalte_uspace::MAX_MAPPINGS / MAP_INDEX_ENTRIES;
    /// Enregistrements par page de la table triée.
    pub const MAP_INDEX_ENTRIES: u64 = 512;
    /// Genre du processus racine, jamais détruit.
    pub const KIND_ROOT: u64 = 1;

    // `Memory` : taille, racine de l'arbre des pages (anonyme), hauteur,
    // mode de cache, base physique (arène, périphérique, lecture seule) ou
    // source (fenêtre), décalage dans la source (fenêtre), en pages.
    pub const M_PAGES: u64 = 40;
    pub const M_ROOT: u64 = 48;
    pub const M_HEIGHT: u64 = 56;
    pub const M_CACHE: u64 = 64;
    pub const M_BASE: u64 = 72;
    pub const M_OFFSET: u64 = 80;
    /// Arène et ses dérivées (0.18.0) : identifiant de la fonction PCI à
    /// laquelle la mémoire est attachée (`memory_attach`), 0 : aucune. Le
    /// mot de la racine de l'arbre, inutile à ce genre.
    pub const M_ATTACHED: u64 = M_ROOT;
    /// Source (anonyme, ou la `Memory` elle-même) : projections qui ont au
    /// moins une page inscriptible, dans tout processus. Le sceau exige 0.
    pub const M_WRITERS: u64 = 88;
    /// Source anonyme : pages `[0, M_SEALED_UPTO)` scellées (sceau par pas).
    pub const M_SEALED_UPTO: u64 = 96;
    /// Mémoire anonyme morte : suivante dans la liste de travail de son
    /// cœur, et page où reprend sa libération.
    pub const M_DYING_NEXT: u64 = 104;
    pub const M_DYING_CURSOR: u64 = 112;
    /// Mémoire vivante, anonyme ou fenêtre (0.36.0) : ses pages
    /// `[0, M_BACKED_UPTO)` ont leur trame (`memory_pin` par pas). Mot de la
    /// libération, que la mort remet à zéro.
    pub const M_BACKED_UPTO: u64 = M_DYING_CURSOR;
    /// Source : fils qui l'ont pour tampon de messages. Le noyau écrit ces
    /// trames par la projection physique : le sceau, qui la rend en lecture
    /// seule, exige 0 (`Busy` sinon), comme pour `M_WRITERS`.
    pub const M_BUFFERS: u64 = 120;
    pub const M_SIZE: u64 = 128;

    // Suite d'une `Memory` suivie seulement (`FLAG_TRACKED`, 0.38.0) : une
    // mémoire ordinaire garde sa taille. Parent suivi (tenu ; 0 : tête
    // d'arbre), premier enfant, frères, première projection (chaînées par
    // `MAP_NEXT`), voisines dans la liste de l'auteur (révocable
    // seulement), profondeur (0 pour une tête d'arbre).
    pub const V_PARENT: u64 = M_SIZE;
    pub const V_CHILD: u64 = M_SIZE + 8;
    pub const V_PREV: u64 = M_SIZE + 16;
    pub const V_NEXT: u64 = M_SIZE + 24;
    pub const V_MAPS: u64 = M_SIZE + 32;
    pub const V_AUTHOR_PREV: u64 = M_SIZE + 40;
    pub const V_AUTHOR_NEXT: u64 = M_SIZE + 48;
    pub const V_DEPTH: u64 = M_SIZE + 56;
    pub const M_TRACKED_SIZE: u64 = M_SIZE + 64;

    // Projection (enregistrement de slab, pas un objet) : pages
    // inscriptibles, adresse, payeur (même place que `OWNER`), pages,
    // `Memory` tenue, droits `READ`/`WRITE`/`EXECUTE` de la poignée qui l'a
    // faite (borne de `memory_protect`), première page de la `Memory`
    // projetée, accès de toute la projection (`ACCESS_*`, celui des pages
    // prises à la demande).
    pub const MAP_WPAGES: u64 = 0;
    pub const MAP_START: u64 = 8;
    pub const MAP_PAGES: u64 = 24;
    pub const MAP_MEM: u64 = 32;
    pub const MAP_ALLOWED: u64 = 40;
    pub const MAP_OFFSET: u64 = 48;
    pub const MAP_ACCESS: u64 = 56;
    pub const MAP_SIZE: u64 = 64;
    // Projection d'une mémoire suivie (0.38.0) : voisines dans la liste
    // `V_MAPS` de sa mémoire.
    pub const MAP_PREV: u64 = MAP_SIZE;
    pub const MAP_NEXT: u64 = MAP_SIZE + 8;
    pub const MAP_TRACKED_SIZE: u64 = MAP_SIZE + 16;

    // IoPorts : bornes incluses. Dans la racine, IO_FIRST est le port
    // de réinitialisation de la FADT, ou u64::MAX en son absence.
    pub const IO_FIRST: u64 = 40;
    pub const IO_LAST: u64 = 48;
    pub const IO_SIZE: u64 = 64;
    pub const KIND_IOPORTS_ROOT: u64 = 1;

    // `Log` : nom du service (16 octets, complétés de zéros), puis l'état
    // du débit dans un mot : octets disponibles (bits 0 à 15), lignes
    // refusées depuis la dernière acceptée (16 à 31, saturé), instant du
    // dernier regarnissage en millisecondes (32 à 63, modulo 2³²).
    pub const L_NAME: u64 = 40;
    pub const L_STATE: u64 = 56;
    // Débit accordé, en octets par seconde (0.14.0) ; la rafale vaut deux
    // secondes de débit.
    pub const L_RATE: u64 = 64;
    pub const L_SIZE: u64 = 72;
    pub const KIND_LOG_ROOT: u64 = 1;

    // `Power` : rien que l'en-tête ; l'objet n'a pas d'état.
    pub const PW_SIZE: u64 = 64;

    // `Interrupt` : vecteur (bits 0 à 7), cœur (bits 8 à 15), ligne ISA
    // (bits 16 à 23) et identifiant APIC du cœur (bits 32 à 63, MSI
    // seulement, 0.26.0) d'un vecteur, dans un mot (l'objet tient dans 64
    // octets) ; genre de la racine.
    pub const I_VECTOR: u64 = 40;
    /// Notification liée par `interrupt_bind` (tenue : une référence) et
    /// bits qu'elle reçoit à chaque signal (jalon 1.6).
    pub const I_NOTIF: u64 = 48;
    pub const I_BITS: u64 = 56;
    pub const I_SIZE: u64 = 64;
    pub const KIND_INTERRUPT_ROOT: u64 = 1;
    /// Ligne ISA, numéro d'IRQ aux bits 16 à 23 de I_VECTOR.
    pub const KIND_INTERRUPT_LINE: u64 = 2;

    // `Endpoint` : nombre de détenteurs de `RECEIVE` (jalon 1.6).
    pub const E_RECEIVERS: u64 = 40;
    /// Files d'attente (tête, queue) : appelants, puis receveurs ; jamais
    /// les deux non vides (`basalte_msg::Queues`). Chaque fil en file tient
    /// l'`Endpoint` (une référence).
    pub const E_CALLERS: u64 = 48;
    pub const E_RECEIVING: u64 = 64;
    /// Lien de la liste de congé du cœur (`Kernel::closing`) : `Endpoint`
    /// dont la dernière poignée `RECEIVE` est fermée, appelants en file à
    /// congédier (`PeerClosed`, cas (b)).
    pub const E_CLOSE_NEXT: u64 = 80;
    /// Notification liée (`notification_bind`, jalon 1.6), sans référence :
    /// la fin de l'une délie l'autre.
    pub const E_NOTIF: u64 = 88;
    /// Révocation par étiquette en cours (`FLAG_REVOKE_TAG`) : filtre, et
    /// prochaine entrée à examiner (0 : fin de la phase) : case de la liste
    /// des poignées, puis fil de la file des appelants
    /// (`FLAG_REVOKE_CALLERS`), puis fil de la liste des réponses en
    /// attente (`FLAG_REVOKE_REPLIES`).
    pub const E_REVOKE_MASK: u64 = 96;
    pub const E_REVOKE_VALUE: u64 = 104;
    pub const E_REVOKE_CURSOR: u64 = 112;
    /// Premier des appelants livrés qui attendent une réponse (relecture
    /// du jalon 1.6, I1) : liste doublement chaînée par `T_NEXT` et
    /// `T_WAIT_PREV` (libres pendant cette attente), insertion en tête ;
    /// chacun tient l'`Endpoint` (une référence, `T_REPLY_EP`).
    pub const E_REPLY_WAIT: u64 = 120;
    pub const E_SIZE: u64 = 128;

    // `Thread` : processus tenu, base de `FS`, zone XSAVE (adresse
    // physique, payée par le processus), puis la `TrapFrame` (176 octets)
    // que les entrées depuis l'anneau 3 remplissent.
    pub const T_PROCESS: u64 = 40;
    pub const T_FS_BASE: u64 = 48;
    pub const T_XSAVE: u64 = 56;
    pub const T_FRAME: u64 = 64;
    /// Suivant dans la file d'exécution, voisins et échéance dans la roue
    /// (`basalte_sched::Links`).
    pub const T_NEXT: u64 = T_FRAME + crate::THREAD_FRAME_BYTES;
    pub const T_WHEEL_PREV: u64 = T_NEXT + 8;
    pub const T_WHEEL_NEXT: u64 = T_NEXT + 16;
    pub const T_DEADLINE: u64 = T_NEXT + 24;
    /// `Memory` du tampon de messages (tenue ; 0 : aucun) et sa trame.
    pub const T_MSG_MEM: u64 = T_NEXT + 32;
    pub const T_MSG_FRAME: u64 = T_NEXT + 40;
    /// `Notification` attendue (tenue ; 0 : le fil n'attend pas) ; le fil
    /// est alors dans sa liste d'attente par `T_NEXT` et `T_WAIT_PREV`.
    pub const T_WAIT_ON: u64 = T_NEXT + 48;
    pub const T_WAIT_PREV: u64 = T_NEXT + 56;
    /// Résultat d'une attente finie, posé dans le cadre à la reprise :
    /// `T_RESULT` vaut 1 + le code rendu dans `rax` (0 : aucun), `T_VALUE`
    /// la valeur rendue dans `rdi`.
    pub const T_RESULT: u64 = T_NEXT + 64;
    pub const T_VALUE: u64 = T_NEXT + 72;
    /// Notification de fin du fil (tenue ; 0 : aucune) et ses bits,
    /// signalés quand le fil a fini (il ne touche plus sa pile).
    pub const T_END_NOTIF: u64 = T_NEXT + 80;
    pub const T_END_BITS: u64 = T_NEXT + 88;
    /// Où est le fil (`TS_RUNNING` à `TS_DONE`), et ses voisins dans la
    /// liste des fils de son processus.
    pub const T_STATE: u64 = T_NEXT + 96;
    pub const T_PROC_PREV: u64 = T_NEXT + 104;
    pub const T_PROC_NEXT: u64 = T_NEXT + 112;
    /// Adresse attendue par `futex_wait` (0 : le fil n'attend pas sur une
    /// adresse) ; le fil est alors dans la liste circulaire de sa clé par
    /// `T_NEXT` et `T_WAIT_PREV`. Le premier fil d'une clé est dans la liste
    /// circulaire des clés de son seau par `T_KEY_PREV` et `T_KEY_NEXT`
    /// (0 : pas en tête).
    pub const T_FUTEX: u64 = T_NEXT + 120;
    pub const T_KEY_PREV: u64 = T_NEXT + 128;
    pub const T_KEY_NEXT: u64 = T_NEXT + 136;
    /// `Endpoint` dans une file de laquelle le fil attend (tenue ; 0 :
    /// aucune), par `T_NEXT` et `T_WAIT_PREV` ; 1 s'il y est appelant ;
    /// étiquette de la poignée `SEND` de son appel (rendue au receveur).
    pub const T_EP_WAIT: u64 = T_NEXT + 144;
    pub const T_EP_CALLING: u64 = T_NEXT + 152;
    pub const T_LABEL: u64 = T_NEXT + 160;
    /// Emplacement de réponse : appelant livré que le fil tient (sa
    /// référence y est ; 0 : aucun, N19). `T_SERVER` : fil dont l'appelant
    /// attend la réponse (0 : il n'en attend pas).
    pub const T_REPLY: u64 = T_NEXT + 168;
    pub const T_SERVER: u64 = T_NEXT + 176;
    /// Appelant qui attend une réponse : `Endpoint` de son appel (tenue ;
    /// 0 : hors de toute liste de réponses), dans la liste `E_REPLY_WAIT`
    /// de laquelle il est. `T_CALL_RIGHTS` : droits de la poignée `SEND`
    /// de son appel, avec `T_LABEL` ce qu'examine la révocation par
    /// étiquette (`basalte_msg::revoked`), en file comme en attente de
    /// réponse.
    pub const T_REPLY_EP: u64 = T_NEXT + 184;
    pub const T_CALL_RIGHTS: u64 = T_NEXT + 192;
    /// Relais de faute du fil (0.12.0, `thread_set_fault_handler`) :
    /// entrée (0 : aucun) et sommet de la pile de secours, pris une fois.
    pub const T_FAULT_ENTRY: u64 = T_NEXT + 200;
    pub const T_FAULT_STACK: u64 = T_NEXT + 208;
    /// Cœur du fil, plus un (0 : jamais mis en file) : celui de sa file
    /// quand il est prêt, celui qui l'exécute quand il tourne, le dernier
    /// sinon (0.16.0, plusieurs cœurs).
    pub const T_CPU: u64 = T_NEXT + 216;
    /// Curseur de la liste des processus de `stats_read` (0.32.0) :
    /// prochain processus à lire, tenu (une référence) ; 0 : le premier.
    pub const T_STATS: u64 = T_NEXT + 224;
    /// Échéance de l'attente, en unités de 10 µs (`basalte_sched::FINE_NS`,
    /// 0.39.0 ; 0 : aucune). `T_DEADLINE` est alors son battement si le fil
    /// est dans la roue, 0 s'il est dans l'étage fin.
    pub const T_DUE: u64 = T_NEXT + 232;
    pub const T_SIZE: u64 = T_NEXT + 240;
    /// Décalages dans la `TrapFrame` (ordre de `basalte_trap::TrapFrame`,
    /// vérifié par un test) des registres d'un message.
    pub const FRAME_R10: u64 = 40;
    pub const FRAME_R9: u64 = 48;
    pub const FRAME_R8: u64 = 56;
    pub const FRAME_RSI: u64 = 80;
    pub const FRAME_RDX: u64 = 88;
    /// Fil courant d'un cœur, ou neuf (tenu par qui l'a fabriqué).
    pub const TS_RUNNING: u64 = 0;
    /// En file d'exécution (la file tient sa référence).
    pub const TS_QUEUED: u64 = 1;
    /// En attente d'une notification ou d'une adresse (la liste d'attente
    /// tient sa référence).
    pub const TS_WAITING: u64 = 2;
    /// Dans un processus pas encore démarré : attend `process_start` (sa
    /// liste de fils tient sa référence).
    pub const TS_PARKED: u64 = 3;
    /// Fini : plus jamais élu.
    pub const TS_DONE: u64 = 4;
    /// Mis de côté jusqu'à la période suivante de son groupe de budget
    /// épuisé (la liste du groupe tient sa référence).
    pub const TS_THROTTLED: u64 = 5;

    // `Notification` : mot de bits, tête et queue de la liste des fils en
    // attente (ordre d'arrivée).
    pub const N_BITS: u64 = 40;
    pub const N_HEAD: u64 = 48;
    pub const N_TAIL: u64 = 56;
    /// `Endpoint` liée (`notification_bind`, jalon 1.6), sans référence.
    pub const N_BOUND: u64 = 64;
    /// Ceux qui peuvent la signaler (0.35.0, P1) : poignées avec `SEND`,
    /// et tenues du noyau qui la signaleront (fin d'un processus, d'un
    /// fil, vecteur lié). Passé de 1 à 0, elle est orpheline pour
    /// toujours.
    pub const N_SENDERS: u64 = 72;
    /// Suivante dans la liste des orphelines dont des fils attendent
    /// encore (`Kernel::orphaning`).
    pub const N_ORPHAN_NEXT: u64 = 80;
    pub const N_SIZE: u64 = 88;

    // Case d'une table de poignées (64 octets).
    pub const S_OBJECT: u64 = 0;
    pub const S_TAG: u64 = 8;
    pub const S_PREV: u64 = 16;
    pub const S_NEXT: u64 = 24;
    pub const S_TABLE: u64 = 32;
    /// Génération (bits 0 à 31) et indice (32 à 63).
    pub const S_GEN: u64 = 40;
    /// Droits (bits 0 à 15) et type (16 à 23).
    pub const S_RIGHTS: u64 = 48;
    /// Case libre suivante de la table.
    pub const S_FREE: u64 = 56;
    pub const SLOT: u64 = 64;
    /// Cases par page de la table.
    pub const SLOTS_PER_PAGE: u64 = 64;
}

use layout::*;

/// Dernier indice figé de la table racine (`INIT_SELF` à
/// `INIT_ACPI_TABLES`) : ces cases ne servent qu'à leur capacité.
const LAST_BOOT_INDEX: u64 = basalte_abi::INIT_STATS as u64;

/// Quota minimal d'un processus : répertoire de sa table, première page de
/// poignées, racine de son espace d'adressage (l'objet lui-même est payé
/// par son créateur).
pub const MIN_PROCESS_QUOTA: u64 = 3;

/// Un processus vivant ou mort, tel que le noyau le désigne : l'appelant
/// d'un appel système (le processus du fil courant au jalon 1.5) ou un
/// processus nommé par une poignée ([`Kernel::process_of`]). Seule
/// `basalte-cap` en fabrique : une adresse brute d'objet ne peut pas entrer
/// par l'interface publique. Une référence **tient** son objet (une
/// référence interne, prise à sa fabrication) : l'enregistrement ne peut
/// pas être rendu, donc jamais réutilisé, tant qu'elle existe ; elle n'est
/// ni copiable ni clonable et se rend par [`Kernel::put`], qui seul retire
/// la référence. Un processus mort reste désignable mais tout appel en son
/// nom est refusé (`BadState`, [`Kernel::live`]). Une référence oubliée
/// garde l'enregistrement (fuite, jamais un accès périmé) ;
/// [`Kernel::outstanding`] les compte, et les autotests exigent zéro.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "une référence de processus se rend par Kernel::put"]
pub struct ProcessRef(pub(crate) u64);

impl ProcessRef {
    /// Adresse physique de l'enregistrement du processus, dans une page de
    /// la dalle : l'autotest du noyau vérifie que la racine des
    /// périphériques la refuse.
    pub fn address(&self) -> u64 {
        self.0
    }
}

/// Une poignée trouvée dans une table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cap {
    /// Adresse de la case.
    pub(crate) slot: u64,
    /// Adresse de l'objet.
    pub(crate) object: u64,
    pub otype: ObjectType,
    pub rights: Rights,
    pub tag: u64,
}

/// Le noyau : la machine, le processus racine, les objets en attente, les
/// exclusions de la racine des périphériques, la réserve des vecteurs.
pub struct Kernel<M> {
    pub(crate) machine: M,
    root: u64,
    /// Racine des tables du noyau, dont chaque espace copie la moitié haute.
    kernel_root: u64,
    pending: u64,
    pub(crate) exclusions: Exclusions,
    /// Vecteurs pris ou hors de la réserve.
    pub(crate) vectors: interrupt::Vectors,
    /// Réserve déclarée (`first..=last`) ; vide avant
    /// `install_interrupt_root`.
    pub(crate) vector_range: (u8, u8),
    /// Prochain vecteur essayé : la réserve est parcourue en tournant.
    pub(crate) next_vector: u8,
    /// Objet `Interrupt` lié de chaque vecteur (`interrupt_bind`), 0 sinon :
    /// la livraison différée d'un vecteur servi le trouve sans parcours.
    pub(crate) bound_vectors: [u64; 256],
    /// Une seule allocation par broche physique, alias ISA compris.
    pub(crate) isa_lines: [Option<basalte_apic::ioapic::Line>; 16],
    pub(crate) allocated_lines: u16,
    /// Identifiant APIC du cœur 0 (les autres cœurs : jalon 1.8).
    pub(crate) apic_id: u32,
    /// Plages de ports réservées à l'arrêt de la machine
    /// ([`Kernel::reserve_power_ports`]), refusées à `ioports_derive`.
    pub(crate) power_ports: [(u16, u16); power::POWER_PORT_RANGES],
    /// Objet `Arena` racine (0 : pas d'arène) : une dérivation depuis lui
    /// met sa plage à zéro.
    pub(crate) arena: u64,
    /// Dérivées vivantes qui couvrent chaque page de l'arène, la racine non
    /// comprise (0.36.0, constat D-1 de l'audit) : une page qu'une d'elles
    /// tient ne se tire plus de la racine.
    pub(crate) arena_users: [u16; ARENA_MAX_PAGES as usize],
    /// Références de processus et de fils fabriquées et pas encore rendues.
    outstanding: u64,
    /// Files d'exécution de chaque cœur ; chaque fil en file y est tenu
    /// par une référence.
    pub(crate) queues: [basalte_sched::RunQueues; CPUS],
    /// Roue des échéances (fils en attente avec échéance, tenus par la
    /// liste d'attente de leur notification ou de leur clé). Une pour tous
    /// les cœurs depuis 0.16.0 : un fil peut attendre sur un cœur et être
    /// réveillé par un autre ; chaque cœur la fait avancer à son battement,
    /// sous le verrou du noyau.
    /// Elle a un battement d'avance sur l'horloge depuis 0.39.0 : les
    /// échéances du battement présent et du suivant sont dans `fine`.
    pub(crate) wheel: basalte_sched::Wheel,
    /// Le dernier service des échéances s'est arrêté à sa borne.
    pub(crate) crowd: bool,
    /// Son plus grand retard, en ns ([`Kernel::overdue`]).
    pub(crate) overdue: u64,
    /// Fil dont l'attente vient d'être inscrite, sans qu'aucune minuterie ait
    /// encore pu être armée pour elle ([`Kernel::next_event`]) ; 0 : aucun.
    pub(crate) fresh: u64,
    /// Étage fin des échéances (0.39.0) : cases de 10 µs, d'où se lit la
    /// prochaine ([`Kernel::next_event`]).
    pub(crate) fine: basalte_sched::Fine,
    /// Dernier battement servi ([`Kernel::thread_tick`]) : l'horloge des
    /// budgets. Celle de la roue peut rester en retard quand elle s'arrête
    /// à sa borne (re-relecture du jalon 1.5, N2).
    pub(crate) ticks: u64,
    /// Roue des groupes de budget, une pour tous les cœurs : un groupe qui
    /// a des fils mis de côté y attend la fin de sa période (`P_GROUP_*`).
    pub(crate) group_wheel: basalte_sched::Wheel,
    // Processus mourants et mémoires mortes : rangés dans l'arbre des
    // processus lui-même depuis la 0.36.0 (`P_RQ_*`, `P_MEM_DYING`),
    // servis par le tourniquet de [`Kernel::reap`].
    /// Objets détruits dont des poignées restent à vider (`FLAG_REVOKING`),
    /// chaînés par `PENDING`, révoqués par pas avec le démontage ; et leur
    /// queue.
    pub(crate) revoking: u64,
    pub(crate) revoking_tail: u64,
    /// `Endpoint` sans détenteur de `RECEIVE` dont des appelants attendent
    /// en file, chaînées par `E_CLOSE_NEXT` (chacune tenue par la liste),
    /// congédiés par pas avec le démontage ; et leur queue.
    pub(crate) closing: u64,
    pub(crate) closing_tail: u64,
    /// `Notification` orphelines dont des fils attendent encore, chaînées
    /// par `N_ORPHAN_NEXT` (chacune tenue par la liste), réveillées une par
    /// pas avec le démontage (0.35.0, P1) ; et leur queue.
    pub(crate) orphaning: u64,
    pub(crate) orphaning_tail: u64,
    /// Genre servi par le prochain pas du démontage du cœur : 0 mémoire
    /// morte, 1 processus mourant, 2 révocation, 3 congé, 4 orphelines ;
    /// tour à tour, un genre vide passé.
    pub(crate) reap_turn: u8,
    /// Pas de la liste de travail servis par chaque cœur (appels de
    /// [`Kernel::reap`] qui ont servi au moins une unité), lus par
    /// `system_stats`.
    pub(crate) reap_steps: u64,
    /// Dernier battement dont le pas du démontage a été servi, par cœur
    /// ([`Kernel::serve_tick`] : un pas par battement).
    pub(crate) reap_tick: u64,
    /// Fils mis de côté à leur élection, par cœur
    /// ([`Kernel::thread_late_set_asides`]).
    pub(crate) late_set_asides: [u64; CPUS],
    /// Passages directs faits par chaque cœur ([`Kernel::thread_direct`]),
    /// lus par `system_stats` (page 1) : preuve, sous QEMU, que le chemin
    /// rapide est pris (relecture finale du jalon 1.6, I3).
    pub(crate) direct_switches: [u64; CPUS],
    /// Fins de fil refusées parce que le fil avait déjà fini
    /// ([`Kernel::thread_finished`]) : nul sans défaut du noyau.
    pub(crate) finish_refusals: u64,
    /// Chemin rapide permis ([`Kernel::set_fast_path`]).
    pub(crate) fast_path: bool,
    /// Fils volés par chaque cœur ([`Kernel::thread_steals`], 0.16.0).
    pub(crate) steals: [u64; CPUS],
    /// Dernier identifiant de processus donné (`P_ID`, 0.12.0).
    pub(crate) last_process_id: u64,
    /// Trame de la page de l'horloge (0.15.0, A24 ; 0 : pas encore posée),
    /// gardée par le noyau pour toujours.
    pub(crate) clock_frame: u64,
    /// Fil désigné, par cœur, pour le passage direct qui suit l'appel en
    /// cours (0 : aucun) ; sa référence est tenue ici jusqu'à
    /// [`Kernel::thread_direct`].
    pub(crate) direct: [u64; CPUS],
    /// Instant présent de chaque cœur (ns monotones), lu par le répartiteur
    /// à l'entrée d'un appel qui peut désigner un fil
    /// ([`Kernel::set_present`]) : le passage direct n'est pris que si tout
    /// ce qui est dû à cet instant est servi (relecture du jalon 1.6, M1).
    pub(crate) present: [u64; CPUS],
    /// Appels `call` reçus par chaque cœur (0.32.0, `stats_read`).
    pub(crate) calls: [u64; CPUS],
    /// Liste de tous les processus (0.32.0) : tête, queue, nombre.
    pub(crate) all_head: u64,
    pub(crate) all_tail: u64,
    pub(crate) process_count: u64,
    /// Sommes des pages débitées et réservées de tous les comptes
    /// (0.32.0), tenues à chaque écriture d'un compte.
    pub(crate) total_used: u64,
    pub(crate) total_reserved: u64,
}

/// Cœurs servis (un seul jusqu'au jalon 1.8, qui l'élève sans autre
/// changement : chaque appel désigne son cœur).
pub const CPUS: usize = 16;

impl<M: Machine> Kernel<M> {
    /// Noyau neuf : le processus racine (dans une trame à lui, hors compte)
    /// reçoit toutes les trames libres moins `reserve` ; sa table porte à
    /// l'indice 1 sa propre poignée. `kernel_root` : racine des tables du
    /// noyau, dont les entrées 256 à 511 (figées à la fin du démarrage)
    /// sont copiées dans chaque espace d'adressage.
    pub fn new(
        machine: M,
        reserve: u64,
        kernel_root: u64,
        free_frames: impl Fn(&M) -> u64,
    ) -> Result<Self, Error> {
        let mut k = Self::empty(machine);
        k.start(reserve, kernel_root, free_frames)?;
        Ok(k)
    }

    /// Noyau vide, sans processus racine, évaluable à la compilation
    /// (0.17.2) : le noyau le pose dans un emplacement statique, puis
    /// [`Kernel::start`] le complète sur place. Un `Kernel` ne passe ainsi
    /// jamais par la pile, quelle que soit la taille des cadres du
    /// compilateur (Cranelift : un cadre de 32 Kio pour l'ancien
    /// `Kernel::new`, au-delà de la pile de démarrage avec ses appelants).
    pub const fn empty(machine: M) -> Self {
        Self {
            machine,
            root: 0,
            kernel_root: 0,
            pending: 0,
            exclusions: Exclusions::new(),
            vectors: interrupt::NO_VECTOR,
            vector_range: (1, 0),
            next_vector: 0,
            bound_vectors: [0; 256],
            isa_lines: [None; 16],
            allocated_lines: 0,
            apic_id: 0,
            power_ports: [power::NO_PORTS; power::POWER_PORT_RANGES],
            arena: 0,
            arena_users: [0; ARENA_MAX_PAGES as usize],
            outstanding: 0,
            queues: [const { basalte_sched::RunQueues::new() }; CPUS],
            // Un battement d'avance dès le départ.
            wheel: basalte_sched::Wheel::served_to(basalte_sched::FINE_AHEAD),
            crowd: false,
            overdue: 0,
            fresh: 0,
            fine: basalte_sched::Fine::new(),
            ticks: 0,
            group_wheel: basalte_sched::Wheel::new(),
            revoking: 0,
            revoking_tail: 0,
            closing: 0,
            closing_tail: 0,
            orphaning: 0,
            orphaning_tail: 0,
            reap_turn: 0,
            reap_steps: 0,
            reap_tick: 0,
            late_set_asides: [0; CPUS],
            direct_switches: [0; CPUS],
            finish_refusals: 0,
            fast_path: false,
            last_process_id: 0,
            steals: [0; CPUS],
            clock_frame: 0,
            direct: [0; CPUS],
            present: [0; CPUS],
            calls: [0; CPUS],
            all_head: 0,
            all_tail: 0,
            process_count: 0,
            total_used: 0,
            total_reserved: 0,
        }
    }

    /// Complète sur place un noyau [`Kernel::empty`] : le processus racine
    /// (dans une trame à lui, hors compte) reçoit toutes les trames libres
    /// moins `reserve` ; `kernel_root` : racine des tables du noyau. Une
    /// seule fois.
    pub fn start(
        &mut self,
        reserve: u64,
        kernel_root: u64,
        free_frames: impl Fn(&M) -> u64,
    ) -> Result<(), Error> {
        assert_eq!(self.root, 0, "Kernel::start: already started");
        self.kernel_root = kernel_root;
        let root = self.machine.alloc_frame().ok_or(Error::OutOfMemory)?;
        let limit = basalte_quota::root_limit(free_frames(&self.machine), reserve);
        self.root = root;
        let k = self;
        k.w(
            root + META,
            (ObjectType::Process as u64) << 32 | KIND_ROOT << 40,
        );
        k.set_state(root, PROCESS_RUNNING);
        k.set_account(root, Account::new(limit));
        k.init_process(root, 0)?;
        // Indices figés des capacités de départ : servis tout de suite,
        // vides, hors de la liste des cases libres, pour toujours.
        while k.r(root + P_NEXT_INDEX) <= LAST_BOOT_INDEX {
            k.fresh_slot(root)?;
        }
        Ok(())
    }

    /// Processus racine (une référence tenue, à rendre par [`Kernel::put`]).
    pub fn root(&mut self) -> ProcessRef {
        self.reference(self.root)
    }

    /// Le processus désigné par la poignée `raw` de `caller` (une référence
    /// tenue, à rendre par [`Kernel::put`]).
    pub fn process_of(&mut self, caller: &ProcessRef, raw: u64) -> Result<ProcessRef, Error> {
        let cap = self.find_as(self.live(caller)?, raw, ObjectType::Process, Rights::NONE)?;
        Ok(self.reference(cap.object))
    }

    /// Référence tenue vers le processus `p`.
    fn reference(&mut self, p: u64) -> ProcessRef {
        self.hold(p);
        self.outstanding += 1;
        ProcessRef(p)
    }

    /// Rend la référence `p` : la référence interne qu'elle tenait est
    /// retirée ; un processus qui n'est plus tenu par rien finit ici.
    pub fn put(&mut self, p: ProcessRef) {
        self.outstanding -= 1;
        self.release(p.0);
        self.drain();
    }

    /// Références de processus fabriquées et pas encore rendues.
    pub fn outstanding(&self) -> u64 {
        self.outstanding
    }

    /// Adresse de `p` s'il est vivant ; `BadState` s'il est mort. Toute
    /// entrée publique résout son appelant (et ses processus cibles) par
    /// cette fonction : un processus mort n'a plus de table, plus d'espace,
    /// et son compte ne doit plus rien payer.
    pub(crate) fn live(&self, p: &ProcessRef) -> Result<u64, Error> {
        debug_assert_eq!(self.otype(p.0), ObjectType::Process as u64);
        self.alive(p.0)
    }

    /// Comme [`Kernel::live`], pour une adresse d'objet `Process`.
    pub(crate) fn alive(&self, p: u64) -> Result<u64, Error> {
        if self.state(p) >= PROCESS_DYING {
            return Err(Error::BadState);
        }
        Ok(p)
    }

    /// Processus vivant désigné par la poignée `raw` de `caller`, portant
    /// `needed`.
    pub(crate) fn target(&self, caller: u64, raw: u64, needed: Rights) -> Result<u64, Error> {
        let p = self
            .find_as(caller, raw, ObjectType::Process, needed)?
            .object;
        self.alive(p)
    }

    pub(crate) fn r(&self, addr: u64) -> u64 {
        self.machine.read(addr)
    }

    pub(crate) fn w(&mut self, addr: u64, value: u64) {
        self.machine.write(addr, value);
    }

    // ---- Comptes ----

    /// Compte du processus `p`.
    pub fn account(&self, p: &ProcessRef) -> Account {
        self.account_of(p.0)
    }

    pub(crate) fn account_of(&self, p: u64) -> Account {
        Account {
            limit: self.r(p + P_LIMIT),
            used: self.r(p + P_USED),
            reserved: self.r(p + P_RESERVED),
        }
    }

    fn set_account(&mut self, p: u64, a: Account) {
        self.w(p + P_LIMIT, a.limit);
        self.total_used = self.total_used - self.r(p + P_USED) + a.used;
        self.w(p + P_USED, a.used);
        self.set_reserved(p, a.reserved);
    }

    /// Pose les pages réservées du compte de `p`, la somme de tous les
    /// comptes tenue (0.32.0).
    pub(crate) fn set_reserved(&mut self, p: u64, reserved: u64) {
        self.total_reserved = self.total_reserved - self.r(p + P_RESERVED) + reserved;
        self.w(p + P_RESERVED, reserved);
    }

    /// Débite `pages` au compte de `p` (vivant : un processus mort ne paie
    /// plus rien, `BadState`).
    pub(crate) fn charge(&mut self, p: u64, pages: u64) -> Result<(), Error> {
        self.alive(p)?;
        let mut a = self.account_of(p);
        a.charge(pages)?;
        self.set_account(p, a);
        Ok(())
    }

    /// Rembourse `pages` au compte de `p` ; un processus démonté dont le
    /// compte se vide est mis en attente de sa fin.
    pub(crate) fn refund(&mut self, p: u64, pages: u64) {
        let mut a = self.account_of(p);
        a.refund(pages);
        self.set_account(p, a);
        self.maybe_done(p);
    }

    /// Une trame mise à zéro, débitée à `p`.
    pub(crate) fn take_frame(&mut self, p: u64) -> Result<u64, Error> {
        self.charge(p, 1)?;
        match self.machine.alloc_frame() {
            Some(f) => Ok(f),
            None => {
                self.refund(p, 1);
                Err(Error::OutOfMemory)
            }
        }
    }

    /// Racine d'un espace d'adressage, débitée à `p` : une page, ou une
    /// paire (vue du noyau, vue utilisateur) si les tables sont isolées.
    pub(crate) fn take_root(&mut self, p: u64) -> Result<u64, Error> {
        if self.machine.user_view_top().is_none() {
            return self.take_frame(p);
        }
        self.charge(p, 2)?;
        match self.machine.alloc_pair() {
            Some(f) => Ok(f),
            None => {
                self.refund(p, 2);
                Err(Error::OutOfMemory)
            }
        }
    }

    /// Rend une racine prise par [`Kernel::take_root`].
    pub(crate) fn give_root(&mut self, p: u64, root: u64) {
        if self.machine.user_view_top().is_none() {
            return self.give_frame(p, root);
        }
        self.machine.free_pair(root);
        self.refund(p, 2);
    }

    /// Pages d'un processus neuf : répertoire, première page de poignées,
    /// racine (deux pages si les tables sont isolées).
    pub fn min_process_quota(&self) -> u64 {
        MIN_PROCESS_QUOTA + u64::from(self.machine.user_view_top().is_some())
    }

    /// Écrit l'entrée `i` (sous 256) de la racine `root`, dans les deux
    /// vues si les tables sont isolées : seul point qui connaît les vues.
    pub(crate) fn write_root_entry(&mut self, root: u64, i: u64, value: u64) {
        self.w(root + 8 * i, value);
        if self.machine.user_view_top().is_some() {
            self.w(root + PAGE + 8 * i, value);
        }
    }

    /// Vrai si la vue utilisateur de `p` est celle attendue : entrées 256 à
    /// 510 vides, 511 l'arbre commun, 0 à 255 celles de la vue du noyau
    /// (toujours vrai si les tables ne sont pas isolées).
    pub fn user_view_ok(&self, p: &ProcessRef) -> bool {
        let Some(top) = self.machine.user_view_top() else {
            return true;
        };
        let root = self.r(p.0 + P_ASPACE);
        let view = root + PAGE;
        (0..256).all(|i| self.r(view + 8 * i) == self.r(root + 8 * i))
            && (256..511).all(|i| self.r(view + 8 * i) == 0)
            && self.r(view + 8 * 511) == top
    }

    /// Rend une trame prise par [`Kernel::take_frame`] pour `p`.
    pub(crate) fn give_frame(&mut self, p: u64, frame: u64) {
        self.machine.free_frame(frame);
        self.refund(p, 1);
    }

    // ---- En-tête des objets ----

    pub(crate) fn count(&self, obj: u64) -> u64 {
        self.r(obj + META) & 0xFFFF_FFFF
    }

    fn flags(&self, obj: u64) -> u64 {
        self.r(obj + META) & !((1 << 48) - 1)
    }

    pub(crate) fn set_flag(&mut self, obj: u64, flag: u64, on: bool) {
        let m = self.r(obj + META);
        self.w(obj + META, if on { m | flag } else { m & !flag });
    }

    pub(crate) fn kind(&self, obj: u64) -> u64 {
        (self.r(obj + META) >> 40) & 0xFF
    }

    pub(crate) fn otype(&self, obj: u64) -> u64 {
        (self.r(obj + META) >> 32) & 0xFF
    }

    /// Enregistrement neuf de `size` octets, mis à zéro, payé par le compte
    /// de `p` (noté à la place `OWNER`).
    pub(crate) fn new_record(&mut self, p: u64, size: u64) -> Result<u64, Error> {
        self.alive(p)?;
        let mut a = self.account_of(p);
        let obj = basalte_slab::alloc(&mut self.machine, p + P_SLAB, &mut a, size);
        self.set_account(p, a);
        let obj = obj?;
        self.w(obj + OWNER, p);
        Ok(obj)
    }

    /// Objet neuf de `size` octets, de type `otype` et de genre `kind`,
    /// payé par le compte de `p`.
    pub(crate) fn new_object(
        &mut self,
        p: u64,
        size: u64,
        otype: ObjectType,
        kind: u64,
    ) -> Result<u64, Error> {
        let obj = self.new_record(p, size)?;
        self.w(obj + META, (otype as u64) << 32 | kind << 40);
        Ok(obj)
    }

    /// Rend la case de slab de `obj` au compte qui l'a payée.
    pub(crate) fn free_record(&mut self, obj: u64) {
        let owner = self.r(obj + OWNER);
        self.free_paid(owner, obj);
    }

    /// Rend la case de slab `rec` au compte de `owner`, qui l'a payée.
    pub(crate) fn free_paid(&mut self, owner: u64, rec: u64) {
        let mut a = self.account_of(owner);
        basalte_slab::free_object(&mut self.machine, owner + P_SLAB, &mut a, rec);
        self.set_account(owner, a);
        self.maybe_done(owner);
    }

    /// Ajoute une référence interne à `obj`.
    pub(crate) fn hold(&mut self, obj: u64) {
        self.w(obj + REFS, self.r(obj + REFS) + 1);
    }

    /// Retire une référence interne à `obj`.
    pub(crate) fn release(&mut self, obj: u64) {
        self.w(obj + REFS, self.r(obj + REFS) - 1);
        self.maybe_dead(obj);
    }

    /// Sans poignée, `obj` meurt s'il n'est plus tenu, ou si c'est un
    /// processus pas encore démarré : plus personne ne peut le démarrer, et
    /// ses fils garés, qui le tiennent, ne tourneraient jamais.
    fn maybe_dead(&mut self, obj: u64) {
        if self.count(obj) == 0 && (self.r(obj + REFS) == 0 || self.orphan_created(obj)) {
            self.schedule(obj);
        }
    }

    /// `obj` est-il un processus `Created` sans aucune poignée ?
    pub(crate) fn orphan_created(&self, obj: u64) -> bool {
        self.count(obj) == 0
            && self.otype(obj) == ObjectType::Process as u64
            && self.state(obj) == basalte_abi::PROCESS_CREATED
            && self.kind(obj) != KIND_ROOT
    }

    /// Met `obj` dans la liste d'attente (une seule fois).
    /// Un objet en révocation n'y entre pas : sa fin attend la dernière de
    /// ses poignées ([`Kernel::revoke_step`]), qui l'y met.
    pub(crate) fn schedule(&mut self, obj: u64) {
        if self.flags(obj) & (FLAG_PENDING | FLAG_REVOKING) == 0 {
            self.set_flag(obj, FLAG_PENDING, true);
            self.w(obj + PENDING, self.pending);
            self.pending = obj;
        }
    }

    /// Fait mourir les objets en attente, en boucle : un objet qui meurt
    /// peut en mettre d'autres en attente, jamais par un appel récursif.
    pub(crate) fn drain(&mut self) {
        while self.pending != 0 {
            let obj = self.pending;
            self.pending = self.r(obj + PENDING);
            self.w(obj + PENDING, 0);
            self.set_flag(obj, FLAG_PENDING, false);
            self.end(obj);
        }
    }

    /// Fin de `obj` selon son type, si elle est encore due.
    fn end(&mut self, obj: u64) {
        let unreachable = self.count(obj) == 0 && self.r(obj + REFS) == 0;
        match ObjectType::from_u8(self.otype(obj) as u8) {
            Some(ObjectType::Process) => self.end_process(obj, unreachable),
            Some(ObjectType::Memory) if unreachable => self.end_memory(obj),
            Some(ObjectType::Interrupt) if unreachable => self.end_interrupt(obj),
            Some(ObjectType::Endpoint | ObjectType::Notification) if unreachable => {
                self.unbind(obj);
                self.free_record(obj);
            }
            Some(ObjectType::Thread) if unreachable => self.end_thread(obj),
            Some(_) if unreachable => self.free_record(obj),
            _ => {}
        }
    }

    // ---- Processus ----

    /// Table, poignée de soi et racine de l'espace d'adressage d'un
    /// processus dont le compte est posé.
    fn init_process(&mut self, p: u64, band: u64) -> Result<(), Error> {
        self.last_process_id += 1;
        // En queue de la liste de tous les processus (0.32.0) : l'ordre des
        // identifiants.
        self.w(p + P_ALL_PREV, self.all_tail);
        if self.all_tail == 0 {
            self.all_head = p;
        } else {
            self.w(self.all_tail + P_ALL_NEXT, p);
        }
        self.all_tail = p;
        self.process_count += 1;
        self.w(p + P_STATE, self.last_process_id << 8 | self.state(p));
        let dir = self.take_frame(p)?;
        self.w(p + P_DIR, dir);
        let aspace = self.take_root(p)?;
        self.w(p + P_ASPACE, aspace);
        for i in 256..512 {
            self.w(aspace + 8 * i, self.r(self.kernel_root + 8 * i));
        }
        if let Some(top) = self.machine.user_view_top() {
            self.w(aspace + PAGE + 8 * 511, top);
        }
        // Vue utilisateur contrôlée à la création (conception, n° 26) : une
        // entrée du noyau visible à l'anneau 3 serait un bogue du noyau, pas
        // une valeur d'appelant ; le noyau s'arrête plutôt que de l'exposer.
        if !self.user_view_ok(&ProcessRef(p)) {
            panic!("kpti: kernel page visible in the user view");
        }
        self.w(p + P_NEXT_INDEX, 1);
        self.w(p + P_BAND, band);
        self.insert(p, p, ObjectType::Process, Rights::SELF_PROCESS, 0)?;
        Ok(())
    }

    // ---- Tables de poignées ----

    /// Case d'indice `index` de la table de `p`, si elle a déjà été servie
    /// (indice sous `P_NEXT_INDEX`, masqué après le contrôle : un indice
    /// venu d'un processus ne sert jamais, même spéculativement, à lire
    /// au-delà de la table) et si sa page existe.
    ///
    /// Table vide (`P_NEXT_INDEX` nul, processus mort) : en spéculation,
    /// l'indice masqué vaut 0 et la lecture porte sur `dir[0]`, dans la
    /// page du répertoire de `p`, que `dir != 0` garantit (comme
    /// `array_index_nospec` de Linux) ; rien hors de la table.
    fn slot_of(&self, p: u64, index: u64) -> Option<u64> {
        let dir = self.r(p + P_DIR);
        if dir == 0 {
            return None;
        }
        let next = self.r(p + P_NEXT_INDEX) as usize;
        let index = self.machine.clamp(index as usize, next)? as u64;
        let page = self.r(dir + 8 * (index / SLOTS_PER_PAGE));
        (page != 0).then_some(page + SLOT * (index % SLOTS_PER_PAGE))
    }

    /// Poignée `raw` de la table de `p` (`BadState` si `p` est mort).
    pub fn lookup(&self, p: &ProcessRef, raw: u64) -> Result<Cap, Error> {
        self.find(self.live(p)?, raw)
    }

    /// Poignée `raw` de la table de `p` : `InvalidHandle` pour un indice
    /// nul, hors table, une génération périmée, une case vide, ou une
    /// valeur dont les 32 bits du haut ne sont pas nuls ; ou une mémoire
    /// dont la révocation a commencé (0.38.0, [`Kernel::recalled`]).
    pub(crate) fn find(&self, p: u64, raw: u64) -> Result<Cap, Error> {
        let cap = self.find_any(p, raw)?;
        if cap.otype == ObjectType::Memory && self.recalled(cap.object) {
            return Err(Error::InvalidHandle);
        }
        Ok(cap)
    }

    /// Comme [`Kernel::find`], mémoires en révocation comprises : pour la
    /// révocation elle-même.
    pub(crate) fn find_any(&self, p: u64, raw: u64) -> Result<Cap, Error> {
        let h = Handle::from_register(raw).ok_or(Error::InvalidHandle)?;
        let slot = self
            .slot_of(p, u64::from(h.index()))
            .ok_or(Error::InvalidHandle)?;
        let object = self.r(slot + S_OBJECT);
        if object == 0 || self.r(slot + S_GEN) & 0xFFFF_FFFF != u64::from(h.generation()) {
            return Err(Error::InvalidHandle);
        }
        // Objet détruit dont la révocation n'est pas finie : poignée déjà
        // morte, dans toutes les tables.
        if self.flags(object) & FLAG_REVOKING != 0 {
            return Err(Error::InvalidHandle);
        }
        let rights = self.r(slot + S_RIGHTS);
        // Visée par une révocation par étiquette pas finie : déjà morte.
        if self.flags(object) & FLAG_REVOKE_TAG != 0 && self.revoke_targets(object, slot) {
            return Err(Error::InvalidHandle);
        }
        Ok(Cap {
            slot,
            object,
            otype: ObjectType::from_u8((rights >> 16) as u8).ok_or(Error::InvalidHandle)?,
            rights: Rights::from_bits(rights & 0xFFFF).ok_or(Error::InvalidHandle)?,
            tag: self.r(slot + S_TAG),
        })
    }

    /// Poignée `raw` de type `otype` portant `needed` : `WrongType`, puis
    /// `AccessDenied`.
    pub(crate) fn find_as(
        &self,
        p: u64,
        raw: u64,
        otype: ObjectType,
        needed: Rights,
    ) -> Result<Cap, Error> {
        let cap = self.find(p, raw)?;
        if cap.otype != otype {
            return Err(Error::WrongType);
        }
        if !cap.rights.contains(needed) {
            return Err(Error::AccessDenied);
        }
        self.usable(cap)
    }

    /// `cap` encore utilisable : une `Memory` prêtée par un processus
    /// mourant ou mort ([`Kernel::lender_gone`]) ne sert plus à rien de
    /// neuf (`PeerClosed`) ; la décrire, la fermer et retirer ses
    /// projections restent permis.
    pub(crate) fn usable(&self, cap: Cap) -> Result<Cap, Error> {
        if cap.otype == ObjectType::Memory && self.lender_gone(cap.object) {
            return Err(Error::PeerClosed);
        }
        Ok(cap)
    }

    /// Pose dans la table de `p` (vivant, `BadState` sinon) une poignée
    /// vers `obj` ; `TableFull` à 32 767 poignées, `QuotaExceeded` si une
    /// page de cases manque.
    pub(crate) fn insert(
        &mut self,
        p: u64,
        obj: u64,
        otype: ObjectType,
        rights: Rights,
        tag: u64,
    ) -> Result<Handle, Error> {
        self.alive(p)?;
        self.has_room(p, obj)?;
        self.revoke_admits(obj, otype, rights, tag)?;
        let free = self.r(p + P_FREE_SLOT);
        let slot = if free != 0 {
            self.w(p + P_FREE_SLOT, self.r(free + S_FREE));
            self.w(free + S_FREE, 0);
            free
        } else {
            match self.fresh_slot(p) {
                Ok(slot) => slot,
                // Tous les indices donnés, et seulement alors : un quota
                // épuisé ne fait pas revenir une valeur avant l'heure.
                Err(Error::TableFull) => self.worn_slot(p).ok_or(Error::TableFull)?,
                Err(e) => return Err(e),
            }
        };
        Ok(self.fill(slot, p, obj, otype, rights, tag))
    }

    /// Case jamais servie, à l'indice suivant de la table de `p` (page de
    /// cases prise et débitée si elle manque).
    fn fresh_slot(&mut self, p: u64) -> Result<u64, Error> {
        let index = self.r(p + P_NEXT_INDEX);
        if index > u64::from(MAX_HANDLE_INDEX) {
            return Err(Error::TableFull);
        }
        let dir = self.r(p + P_DIR);
        let entry = dir + 8 * (index / SLOTS_PER_PAGE);
        if self.r(entry) == 0 {
            let page = self.take_frame(p)?;
            self.w(entry, page);
        }
        self.w(p + P_NEXT_INDEX, index + 1);
        let slot = self.r(entry) + SLOT * (index % SLOTS_PER_PAGE);
        self.w(slot + S_GEN, index << 32);
        Ok(slot)
    }

    /// Case de `p` retirée depuis le plus longtemps, remise à la génération
    /// 0 : une valeur de poignée ne revient qu'après l'usure de toute la
    /// table (2¹⁷ fermetures par case).
    fn worn_slot(&mut self, p: u64) -> Option<u64> {
        let slot = self.r(p + P_WORN_HEAD);
        if slot == 0 {
            return None;
        }
        let next = self.r(slot + S_FREE);
        self.w(p + P_WORN_HEAD, next);
        if next == 0 {
            self.w(p + P_WORN_TAIL, 0);
        }
        self.w(slot + S_FREE, 0);
        self.w(slot + S_GEN, self.r(slot + S_GEN) & !0xFFFF_FFFF);
        Some(slot)
    }

    /// Pose dans la table de la racine `p`, à l'indice figé `index` (2 à
    /// 7, réservés à sa création), une poignée vers `obj`, dans n'importe
    /// quel ordre ; `Busy` si la case est occupée, `InvalidArgument` hors
    /// de la réserve ou hors de la racine.
    pub(crate) fn insert_at(
        &mut self,
        p: u64,
        index: u64,
        obj: u64,
        otype: ObjectType,
        rights: Rights,
    ) -> Result<Handle, Error> {
        if p != self.root || !(2..=LAST_BOOT_INDEX).contains(&index) {
            return Err(Error::InvalidArgument);
        }
        let slot = self.slot_of(p, index).ok_or(Error::InvalidArgument)?;
        if self.r(slot + S_OBJECT) != 0 {
            return Err(Error::Busy);
        }
        self.has_room(p, obj)?;
        self.revoke_admits(obj, otype, rights, 0)?;
        self.set_flag(obj, FLAG_INSTALLED, true);
        Ok(self.fill(slot, p, obj, otype, rights, 0))
    }

    /// Remplit la case `slot` de la table de `p` et la chaîne en tête de la
    /// liste des poignées de `obj`.
    fn fill(
        &mut self,
        slot: u64,
        p: u64,
        obj: u64,
        otype: ObjectType,
        rights: Rights,
        tag: u64,
    ) -> Handle {
        self.w(slot + S_OBJECT, obj);
        self.w(slot + S_TAG, tag);
        self.w(slot + S_TABLE, p);
        self.w(
            slot + S_RIGHTS,
            u64::from(rights.bits()) | (otype as u64) << 16,
        );
        self.w(p + P_HANDLES, self.r(p + P_HANDLES) + 1);
        let gen_index = self.r(slot + S_GEN);
        let handle = Handle::new((gen_index >> 32) as u32, (gen_index & 0xFFFF_FFFF) as u32)
            .expect("cap: slot index and generation in range");
        if obj == p {
            // Poignée de soi : hors de la liste et du compte des poignées,
            // elle ne garde pas le processus en vie ; sa table la vide.
            return handle;
        }
        // En tête de la liste des poignées de l'objet. Pendant une
        // révocation par étiquette, la tête est derrière le curseur, jamais
        // examinée : sûr, car aucune poignée visée n'est plus créée
        // ([`Kernel::revoke_admits`], relecture du jalon 1.6, I2).
        debug_assert!(self.revoke_admits(obj, otype, rights, tag).is_ok());
        let next = self.r(obj + HANDLES);
        self.w(slot + S_PREV, 0);
        self.w(slot + S_NEXT, next);
        if next != 0 {
            self.w(next + S_PREV, slot);
        }
        self.w(obj + HANDLES, slot);
        // Jamais de retenue dans le type : `has_room` a refusé à u32::MAX.
        self.w(obj + META, self.r(obj + META) + 1);
        if otype == ObjectType::Endpoint && rights.contains(Rights::RECEIVE) {
            self.w(obj + E_RECEIVERS, self.r(obj + E_RECEIVERS) + 1);
        }
        if otype == ObjectType::Notification && rights.contains(Rights::SEND) {
            self.sender_gained(obj);
        }
        handle
    }

    /// `Busy` si une poignée de droits `rights` et d'étiquette `tag` vers
    /// `obj` serait visée par la révocation par étiquette en cours de `obj`
    /// (une `Endpoint`) : pendant une révocation, aucune poignée visée
    /// n'est créée ni installée (duplication, `process_grant`, transfert
    /// par message, réduction comprise). C'est ce qui rend sa fin exacte :
    /// l'ensemble des poignées visées ne fait que décroître, et le curseur,
    /// parti de la tête, les rencontre toutes (relecture du jalon 1.6, I2).
    /// Une telle poignée serait de toute façon morte dès sa création
    /// ([`Kernel::find`]) : le refus ne retire rien à l'appelant, il le
    /// lui dit.
    pub(crate) fn revoke_admits(
        &self,
        obj: u64,
        otype: ObjectType,
        rights: Rights,
        tag: u64,
    ) -> Result<(), Error> {
        if otype == ObjectType::Endpoint
            && self.flags(obj) & FLAG_REVOKE_TAG != 0
            && basalte_msg::revoked(
                rights,
                tag,
                self.r(obj + E_REVOKE_MASK),
                self.r(obj + E_REVOKE_VALUE),
            )
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    /// `TableFull` si `obj` (autre que `p`, dont la poignée de soi n'est
    /// pas comptée) a déjà `u32::MAX` poignées : le compte, sur les bits 0
    /// à 31 de `META`, ne déborde jamais dans le type.
    fn has_room(&self, p: u64, obj: u64) -> Result<(), Error> {
        if obj != p && self.r(obj + META) & 0xFFFF_FFFF == u64::from(u32::MAX) {
            return Err(Error::TableFull);
        }
        Ok(())
    }

    /// Vide la case `slot` : la retire de la liste de son objet, avance sa
    /// génération (une case à la génération maximale est retirée : elle ne
    /// ressert que faute de toute autre, [`Kernel::worn_slot`]), et met l'objet en attente s'il n'est plus tenu.
    pub(crate) fn remove_slot(&mut self, slot: u64) {
        let obj = self.r(slot + S_OBJECT);
        let p = self.r(slot + S_TABLE);
        self.w(p + P_HANDLES, self.r(p + P_HANDLES) - 1);
        let held = self.r(slot + S_RIGHTS);
        if held >> 16 & 0xFF == ObjectType::Endpoint as u64
            && held & u64::from(Rights::RECEIVE.bits()) != 0
        {
            let receivers = self.r(obj + E_RECEIVERS) - 1;
            self.w(obj + E_RECEIVERS, receivers);
            if receivers == 0 {
                self.close_endpoint(obj);
            }
        }
        if held >> 16 & 0xFF == ObjectType::Notification as u64
            && held & u64::from(Rights::SEND.bits()) != 0
        {
            self.sender_lost(obj);
        }
        if obj != p {
            let prev = self.r(slot + S_PREV);
            let next = self.r(slot + S_NEXT);
            // Le curseur d'une révocation par étiquette passe à la suivante
            // (dans les phases des appelants et des réponses, il désigne un
            // fil, jamais une case : la comparaison échoue).
            if self.flags(obj) & FLAG_REVOKE_TAG != 0 && self.r(obj + E_REVOKE_CURSOR) == slot {
                self.w(obj + E_REVOKE_CURSOR, next);
            }
            if prev == 0 {
                self.w(obj + HANDLES, next);
            } else {
                self.w(prev + S_NEXT, next);
            }
            if next != 0 {
                self.w(next + S_PREV, prev);
            }
            self.w(obj + META, self.r(obj + META) - 1);
        }
        for field in [S_OBJECT, S_TAG, S_PREV, S_NEXT, S_TABLE, S_RIGHTS] {
            self.w(slot + field, 0);
        }
        let gen_index = self.r(slot + S_GEN);
        let generation = (gen_index & 0xFFFF_FFFF) + 1;
        self.w(slot + S_GEN, (gen_index & !0xFFFF_FFFF) | generation);
        let reserved = p == self.root && gen_index >> 32 <= LAST_BOOT_INDEX;
        if self.state(p) < PROCESS_DYING && !reserved {
            if generation <= u64::from(MAX_GENERATION) {
                self.w(slot + S_FREE, self.r(p + P_FREE_SLOT));
                self.w(p + P_FREE_SLOT, slot);
            } else {
                match self.r(p + P_WORN_TAIL) {
                    0 => self.w(p + P_WORN_HEAD, slot),
                    tail => self.w(tail + S_FREE, slot),
                }
                self.w(p + P_WORN_TAIL, slot);
            }
        }
        if obj != p {
            self.maybe_dead(obj);
        }
    }

    /// Vide toutes les poignées de `obj`, dans toutes les tables : pour un
    /// fil seulement, qui n'en a qu'une au plus (`READ`, jamais copiée).
    pub(crate) fn close_all(&mut self, obj: u64) {
        loop {
            let slot = self.r(obj + HANDLES);
            if slot == 0 {
                break;
            }
            self.remove_slot(slot);
        }
    }

    /// Révoque toutes les poignées de `obj`, dans toutes les tables, à
    /// travail borné : aucune n'est plus trouvée dès l'appel
    /// (`FLAG_REVOKING`), au plus [`DESTROY_STEP`] sont vidées ici, le reste
    /// par pas de la liste de travail du démontage du cœur 0 (un seul cœur
    /// jusqu'au jalon 1.8).
    ///
    /// [`DESTROY_STEP`]: crate::DESTROY_STEP
    /// Sans poignée ou déjà en révocation : rien à faire.
    pub(crate) fn revoke(&mut self, obj: u64) {
        if self.r(obj + HANDLES) == 0 || self.flags(obj) & FLAG_REVOKING != 0 {
            return;
        }
        // Le lien `PENDING` sert à la liste de révocation : jamais en même
        // temps que la liste d'attente (un objet tenu n'y est pas ; contrôlé
        // aussi dans le noyau livré depuis 0.36.0, constat B7 de l'audit :
        // deux listes croisées seraient pires qu'un arrêt).
        assert_eq!(
            self.flags(obj) & FLAG_PENDING,
            0,
            "cap: revoked while pending"
        );
        self.set_flag(obj, FLAG_REVOKING, true);
        if !self.revoke_step(obj, crate::DESTROY_STEP) {
            self.w(obj + PENDING, 0);
            let tail = self.revoking_tail;
            if tail == 0 {
                self.revoking = obj;
            } else {
                self.w(tail + PENDING, obj);
            }
            self.revoking_tail = obj;
        }
    }

    /// Vide au plus `budget` poignées de `obj`, en révocation (puis, pour
    /// une `Endpoint`, sort de ses files autant de fils en attente) ; vrai
    /// s'il n'en reste plus : la révocation est finie (lien et drapeau retirés)
    /// et la fin de l'objet entre dans la liste d'attente (`end` ne fait
    /// que ce qui est encore dû : elle tient lieu de `maybe_dead` et de
    /// `maybe_done`, sautés pendant la révocation).
    pub(crate) fn revoke_step(&mut self, obj: u64, budget: u64) -> bool {
        let endpoint = self.otype(obj) == ObjectType::Endpoint as u64;
        for _ in 0..budget {
            let slot = self.r(obj + HANDLES);
            if slot != 0 {
                self.remove_slot(slot);
            } else if !(endpoint && self.dismiss_one(obj)) {
                break;
            }
        }
        // Une `Endpoint` détruite congédie aussi ses fils en file, un par
        // unité de travail : la révocation finit quand il n'en reste aucun.
        if self.r(obj + HANDLES) != 0 || endpoint && self.endpoint_waiters(obj) {
            return false;
        }
        self.w(obj + PENDING, 0);
        self.set_flag(obj, FLAG_REVOKING, false);
        self.schedule(obj);
        true
    }

    /// Copie dans la table de `to` la poignée `raw` de `from`, réduite à
    /// `rights` : `DUPLICATE` exigé, droits inclus dans ceux de la source.
    /// Base de `process_grant` (jalon 1.5) ; employée à ce jalon par le
    /// noyau (autotest) et les tests.
    pub fn copy_handle(
        &mut self,
        from: &ProcessRef,
        raw: u64,
        to: &ProcessRef,
        rights: u64,
    ) -> Result<Handle, Error> {
        let (from, to) = (self.live(from)?, self.live(to)?);
        let cap = self.usable(self.find(from, raw)?)?;
        let rights = checked_rights(cap, rights)?;
        self.insert(to, cap.object, cap.otype, rights, cap.tag)
    }
}

/// Droits `bits` demandés sur la poignée `cap` : `InvalidArgument` hors des
/// droits du type, `AccessDenied` sans `DUPLICATE` ou au-delà des droits de
/// `cap` (jamais une réduction silencieuse), ou avec `REVOKE`, qui reste à
/// l'auteur de la dérivation (0.38.0).
pub(crate) fn checked_rights(cap: Cap, bits: u64) -> Result<Rights, Error> {
    let rights = Rights::from_bits(bits).ok_or(Error::InvalidArgument)?;
    if !rights.is_subset_of(Rights::valid_for(cap.otype)) {
        return Err(Error::InvalidArgument);
    }
    if !cap.rights.contains(Rights::DUPLICATE)
        || !rights.is_subset_of(cap.rights)
        || rights.contains(Rights::REVOKE)
    {
        return Err(Error::AccessDenied);
    }
    Ok(rights)
}

/// Mot `handle_info` d'une poignée.
pub(crate) fn info_of(cap: Cap, tag_hidden: bool) -> u64 {
    info_word(cap.otype, cap.rights, tag_hidden)
}

pub(crate) const SET_TAG: u64 = DUPLICATE_SET_TAG;

#[cfg(test)]
mod tests;
