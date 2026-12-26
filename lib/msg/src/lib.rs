//! Logique des messages de Basalte, sans matériel (jalon 1.6) : mot `info`,
//! lecture du tampon de messages d'un fil, files d'une `Endpoint`
//! (appelants, receveurs), emplacement de réponse d'un fil, règles du
//! transfert de poignées (tout ou rien), filtre de la révocation par
//! étiquette, ordre de réception (notification liée d'abord).
//!
//! Le noyau (`basalte-cap`) range ses fils dans sa propre mémoire : les
//! files ne tiennent que des identifiants (`u64` non nuls) et passent par
//! [`QueueLinks`] pour lire et écrire les liens de chaque fil.
#![no_std]
#![forbid(unsafe_code)]

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_abi::{
    BUFFER_HANDLES, BUFFER_RIGHTS, Error, INFO_DEADLINE, INFO_NOTIFICATION, MESSAGE_MAX_BYTES,
    MESSAGE_MAX_HANDLES, Rights,
};

// ---- Mot `info` ----

/// Bits du mot `info` qu'un appelant peut lever : longueur (0 à 8), nombre
/// de poignées (9 à 11), `DEADLINE` (12), étiquette du protocole (16 à 47).
/// `NOTIFICATION` (13) n'existe qu'en sortie.
pub const INFO_INPUT_BITS: u64 = 0x1FF | 7 << 9 | INFO_DEADLINE | 0xFFFF_FFFF << 16;

/// Mot `info` d'un message, validé.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// Octets de données (au plus [`MESSAGE_MAX_BYTES`]).
    pub len: usize,
    /// Poignées transférées (au plus [`MESSAGE_MAX_HANDLES`]).
    pub handles: usize,
    /// `reply_receive` lit son échéance dans le tampon.
    pub deadline: bool,
    /// Étiquette du protocole, libre.
    pub label: u32,
}

impl Info {
    /// Mot `info` venu de l'espace utilisateur : tout bit hors de
    /// [`INFO_INPUT_BITS`], une longueur au-delà de 256 octets ou plus de
    /// 4 poignées → `InvalidArgument`.
    pub const fn parse(word: u64) -> Result<Self, Error> {
        if word & !INFO_INPUT_BITS != 0 {
            return Err(Error::InvalidArgument);
        }
        let len = word & 0x1FF;
        let handles = word >> 9 & 7;
        if len > MESSAGE_MAX_BYTES || handles > MESSAGE_MAX_HANDLES {
            return Err(Error::InvalidArgument);
        }
        Ok(Self {
            len: len as usize,
            handles: handles as usize,
            deadline: word & INFO_DEADLINE != 0,
            label: (word >> 16) as u32,
        })
    }

    /// Mot `info` rendu au receveur d'un message : longueur, poignées,
    /// étiquette ; jamais `DEADLINE` (propre à l'envoi).
    pub const fn delivered(self) -> u64 {
        basalte_abi::message_info(self.len as u64, self.handles as u64, self.label, false)
    }
}

/// Mot `info` rendu au receveur réveillé par sa notification liée :
/// `NOTIFICATION` seul (aucune donnée, aucune poignée, étiquette 0).
pub const NOTIFICATION_INFO: u64 = INFO_NOTIFICATION;

// ---- Tampon de messages ----

/// Poignées à envoyer (zone 256 à 271, `[u32; 4]`) et masques de droits
/// (zone 272 à 279, `[u16; 4]`) lus dans le tampon `page` de l'émetteur.
/// À lire une seule fois puis valider la copie (copier puis valider, 4.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outgoing {
    pub handles: [u32; 4],
    pub masks: [u16; 4],
}

impl Outgoing {
    /// Copie des deux zones de `page` (au moins 288 octets).
    pub fn read(page: &[u8]) -> Self {
        let mut out = Self::default();
        for i in 0..4 {
            let h = BUFFER_HANDLES as usize + 4 * i;
            let m = BUFFER_RIGHTS as usize + 2 * i;
            out.handles[i] = u32::from_le_bytes([page[h], page[h + 1], page[h + 2], page[h + 3]]);
            out.masks[i] = u16::from_le_bytes([page[m], page[m + 1]]);
        }
        out
    }
}

/// Inscrit les poignées installées chez le receveur (zone 256 à 271) ;
/// les cases au-delà de `installed.len()` sont mises à 0.
pub fn write_installed(page: &mut [u8], installed: &[u32]) {
    for i in 0..4 {
        let h = BUFFER_HANDLES as usize + 4 * i;
        let v = installed.get(i).copied().unwrap_or(0);
        page[h..h + 4].copy_from_slice(&v.to_le_bytes());
    }
}

// ---- Files d'une `Endpoint` ----

/// Liens d'un fil dans une file (doublement chaînée : un fil qui meurt ou
/// dont l'attente finit en sort en O(1)). 0 : aucun.
pub trait QueueLinks {
    fn next(&self, t: u64) -> u64;
    fn set_next(&mut self, t: u64, next: u64);
    fn prev(&self, t: u64) -> u64;
    fn set_prev(&mut self, t: u64, prev: u64);
}

/// File d'attente dans l'ordre d'arrivée.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Queue {
    pub head: u64,
    pub tail: u64,
}

impl Queue {
    pub const fn is_empty(&self) -> bool {
        self.head == 0
    }

    /// `t` (non nul, hors de toute file) en queue.
    pub fn push(&mut self, l: &mut impl QueueLinks, t: u64) {
        l.set_next(t, 0);
        l.set_prev(t, self.tail);
        if self.tail == 0 {
            self.head = t;
        } else {
            l.set_next(self.tail, t);
        }
        self.tail = t;
    }

    /// Le premier arrivé, sorti de la file.
    pub fn pop(&mut self, l: &mut impl QueueLinks) -> Option<u64> {
        let t = self.head;
        if t == 0 {
            return None;
        }
        self.remove(l, t);
        Some(t)
    }

    /// `t`, qui est dans cette file, en sort ; ses liens remis à 0.
    pub fn remove(&mut self, l: &mut impl QueueLinks, t: u64) {
        let (prev, next) = (l.prev(t), l.next(t));
        if prev == 0 {
            self.head = next;
        } else {
            l.set_next(prev, next);
        }
        if next == 0 {
            self.tail = prev;
        } else {
            l.set_prev(next, prev);
        }
        l.set_next(t, 0);
        l.set_prev(t, 0);
    }
}

/// Files d'une `Endpoint` : appelants en attente et receveurs en attente,
/// chacune dans l'ordre d'arrivée (N19). Invariant : jamais les deux non
/// vides à la fois.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Queues {
    pub callers: Queue,
    pub receivers: Queue,
}

/// Issue d'un appel ou d'une réception sur une `Endpoint`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meet {
    /// Le pair qui attendait le plus longtemps, sorti de sa file : la
    /// livraison a lieu maintenant.
    Peer(u64),
    /// Personne en face : le fil est mis en file.
    Queued,
}

impl Queues {
    /// Invariant des files.
    pub const fn consistent(&self) -> bool {
        self.callers.is_empty() || self.receivers.is_empty()
    }

    /// Appel du fil `caller` : le premier receveur en attente, s'il y en a
    /// un ; sinon l'appelant attend (son message reste dans son tampon).
    pub fn call(&mut self, l: &mut impl QueueLinks, caller: u64) -> Meet {
        match self.receivers.pop(l) {
            Some(r) => Meet::Peer(r),
            None => {
                self.callers.push(l, caller);
                Meet::Queued
            }
        }
    }

    /// Réception par `receiver` : le premier appelant en attente, s'il y en
    /// a un ; sinon, si `block`, le receveur attend.
    pub fn receive(&mut self, l: &mut impl QueueLinks, receiver: u64, block: bool) -> Meet {
        match self.callers.pop(l) {
            Some(c) => Meet::Peer(c),
            None => {
                if block {
                    self.receivers.push(l, receiver);
                }
                Meet::Queued
            }
        }
    }
}

// ---- Emplacement de réponse ----

/// Emplacement de réponse d'un fil (N19) : l'appelant du dernier appel
/// reçu, 0 si aucun.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplySlot(pub u64);

impl ReplySlot {
    /// Un appel de `caller` est livré au fil : rend l'appelant précédent,
    /// qui n'aura jamais de réponse et doit être réveillé avec `PeerClosed`.
    pub fn deliver(&mut self, caller: u64) -> Option<u64> {
        let previous = core::mem::replace(&mut self.0, caller);
        (previous != 0).then_some(previous)
    }

    /// `reply` : l'appelant à qui répondre, l'emplacement vidé ; `BadState`
    /// s'il est vide.
    pub fn take(&mut self) -> Result<u64, Error> {
        match core::mem::take(&mut self.0) {
            0 => Err(Error::BadState),
            c => Ok(c),
        }
    }

    /// L'appelant `caller` disparaît (mort de son processus) : l'emplacement
    /// qui le tenait est vidé ; vrai s'il le tenait.
    pub fn forget(&mut self, caller: u64) -> bool {
        let held = self.0 == caller && caller != 0;
        if held {
            self.0 = 0;
        }
        held
    }
}

// ---- Transfert de poignées ----

/// Une poignée de l'émetteur, telle que trouvée par le noyau.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    /// Droits portés.
    pub rights: Rights,
}

/// Une poignée à installer chez le receveur : indice dans le message,
/// poignée de l'émetteur, droits à installer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Move {
    pub handle: u32,
    pub rights: Rights,
}

/// Plan d'un transfert : les poignées à déplacer, dans l'ordre du message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub moves: [Move; 4],
    pub count: usize,
}

impl Plan {
    pub fn moves(&self) -> &[Move] {
        &self.moves[..self.count]
    }
}

/// Droits installés pour une poignée de droits `rights` et le masque
/// `mask` (0 : garder les droits) : `AccessDenied` si le masque ajoute un
/// droit, `InvalidArgument` s'il lève un bit qui n'est pas un droit.
pub fn reduced(rights: Rights, mask: u16) -> Result<Rights, Error> {
    if mask == 0 {
        return Ok(rights);
    }
    let mask = Rights::from_bits(u64::from(mask)).ok_or(Error::InvalidArgument)?;
    if mask.is_subset_of(rights) {
        Ok(mask)
    } else {
        Err(Error::AccessDenied)
    }
}

/// Plan du transfert des `count` premières poignées de `out` (tout ou
/// rien) : chaque poignée trouvée par `find` (erreur rendue telle quelle :
/// `InvalidHandle`, ou `BadState` pour un processus jamais démarré), aucune
/// deux fois (`InvalidArgument`), chacune portant `TRANSFER`
/// (`AccessDenied`), son masque ne lui ajoutant aucun droit et ne laissant
/// jamais `REVOKE` (`AccessDenied`, 0.38.0 : il reste à l'auteur de la
/// dérivation) ; puis `room`
/// vérifie la place et le quota chez le receveur pour `count` poignées
/// (`TableFull`, `QuotaExceeded`). Rien n'est changé ici : le noyau
/// n'applique le plan qu'une fois tout vérifié.
pub fn plan_transfer(
    out: &Outgoing,
    count: usize,
    mut find: impl FnMut(u32) -> Result<Source, Error>,
    room: impl FnOnce(usize) -> Result<(), Error>,
) -> Result<Plan, Error> {
    let mut plan = Plan::default();
    for i in 0..count.min(4) {
        let handle = out.handles[i];
        if out.handles[..i].contains(&handle) {
            return Err(Error::InvalidArgument);
        }
        let source = find(handle)?;
        if !source.rights.contains(Rights::TRANSFER) {
            return Err(Error::AccessDenied);
        }
        let rights = reduced(source.rights, out.masks[i])?;
        if rights.contains(Rights::REVOKE) {
            return Err(Error::AccessDenied);
        }
        plan.moves[i] = Move { handle, rights };
        plan.count = i + 1;
    }
    if plan.count > 0 {
        room(plan.count)?;
    }
    Ok(plan)
}

/// Le receveur qui a écrit `accept` dans son tampon (`BUFFER_ACCEPT`)
/// prend-il `count` poignées ? `accept` au-delà de 4 vaut 4 ; 0 (tampon
/// neuf) n'en prend aucune (relecture finale du jalon 1.6, M3).
pub const fn accepts(accept: u64, count: usize) -> bool {
    let most = if accept > MESSAGE_MAX_HANDLES {
        MESSAGE_MAX_HANDLES
    } else {
        accept
    };
    count as u64 <= most
}

// ---- Révocation par étiquette ----

/// `endpoint_revoke(ep, masque, valeur)` vide-t-il une poignée de droits
/// `rights` et d'étiquette `tag` ? Seulement une poignée de client :
/// `SEND` sans `RECEIVE` ni `MANAGE` ; les poignées de serveur ne sont
/// jamais touchées.
pub const fn revoked(rights: Rights, tag: u64, mask: u64, value: u64) -> bool {
    rights.contains(Rights::SEND)
        && !rights.contains(Rights::RECEIVE)
        && !rights.contains(Rights::MANAGE)
        && tag & mask == value
}

// ---- Ordre de réception ----

/// Ce que `receive` sert d'abord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    /// Bits de la notification liée (rendus et effacés) : avant tout
    /// message (latence des interruptions).
    Notification(u64),
    /// L'appelant le plus ancien.
    Call,
    /// Rien : attendre, ou `WouldBlock`.
    Nothing,
}

/// Ordre de réception : la notification liée si elle a des bits, puis un
/// appel en file.
pub const fn pending(bound_bits: u64, caller_queued: bool) -> Pending {
    if bound_bits != 0 {
        Pending::Notification(bound_bits)
    } else if caller_queued {
        Pending::Call
    } else {
        Pending::Nothing
    }
}

// ---- Interruptions : porte d'un vecteur ----
//
// Le gestionnaire d'une interruption ne prend ni verrou ni allocation
// (règle du jalon 1.3) : il ne touche qu'à la porte de son vecteur, un mot
// à trois états changé par compare-échange, et au masque des vecteurs
// servis du cœur. Le réveil des fils est différé à la sortie de
// l'interruption, sous le verrou du noyau.
//
// Écart au plan (prouvé par les modèles de `models.rs`) : le protocole à
// deux atomiques (« armé », « en attente ») perd une interruption quand le
// gestionnaire et `interrupt_ack` se croisent sur deux cœurs, même en
// cohérence séquentielle ; un seul mot ne le peut pas.

/// Porte armée : la prochaine interruption est signalée.
pub const GATE_ARMED: u64 = 0;
/// Signal fait, pas encore acquitté.
pub const GATE_SIGNALED: u64 = 1;
/// Signal fait, et au moins une interruption reçue depuis : signalée dès
/// l'acquittement (les interruptions reçues entre deux acquittements se
/// fondent en une).
pub const GATE_PENDING: u64 = 2;
/// Vecteur sans objet lié (jamais lié, ou rendu à la réserve) : ses
/// interruptions sont parasites, jamais signalées (obligation du jalon 1.6,
/// conception 6.3).
pub const GATE_FREE: u64 = 3;

/// Le mot d'une porte porte l'état dans ses deux bits bas et, au-dessus,
/// la génération de la liaison (0.33.0, audit D2) : chaque fin
/// ([`Gates::free`]) et chaque liaison ([`Gates::reset`]) la font croître.
const GATE_STATE: u64 = 3;

/// État d'un mot de porte (`GATE_ARMED` à `GATE_FREE`).
pub const fn gate_state(word: u64) -> u64 {
    word & GATE_STATE
}

/// Génération d'un mot de porte.
pub const fn gate_generation(word: u64) -> u64 {
    word >> 2
}

/// Mot d'une porte rendue à la réserve : libre, génération suivante.
pub const fn gate_freed(word: u64) -> u64 {
    (gate_generation(word) + 1) << 2 | GATE_FREE
}

/// Mot d'une porte liée à un objet neuf : armée, génération suivante.
pub const fn gate_rebound(word: u64) -> u64 {
    (gate_generation(word) + 1) << 2 | GATE_ARMED
}

/// Ce que le gestionnaire fait d'une interruption reçue ([`Gates::fire`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fired {
    /// Porte armée : à signaler (réveil différé), avec la génération de
    /// la liaison, à donner à [`Served::mark`].
    Signal(u64),
    /// Signal déjà fait : retenue jusqu'à l'acquittement.
    Held,
    /// Vecteur libre : interruption parasite, comptée comme telle.
    Stray,
}

/// Interruption reçue par une porte de mot `word` : nouveau mot (même
/// génération), et vrai s'il faut signaler.
pub const fn gate_fire(word: u64) -> (u64, bool) {
    let (state, signal) = match gate_state(word) {
        GATE_ARMED => (GATE_SIGNALED, true),
        GATE_FREE => (GATE_FREE, false),
        _ => (GATE_PENDING, false),
    };
    (word & !GATE_STATE | state, signal)
}

/// `interrupt_ack` sur une porte de mot `word` : nouveau mot (même
/// génération), et vrai s'il faut signaler aussitôt (une interruption
/// attendait).
pub const fn gate_ack(word: u64) -> (u64, bool) {
    let (state, signal) = match gate_state(word) {
        GATE_PENDING => (GATE_SIGNALED, true),
        GATE_FREE => (GATE_FREE, false),
        _ => (GATE_ARMED, false),
    };
    (word & !GATE_STATE | state, signal)
}

/// Applique `step` au mot `word` par compare-échange ; rend l'état lu et
/// le signal.
fn gate_update(word: &AtomicU64, step: fn(u64) -> (u64, bool)) -> (u64, bool) {
    let mut state = word.load(Ordering::Acquire);
    loop {
        let (next, signal) = step(state);
        match word.compare_exchange_weak(state, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return (state, signal),
            Err(seen) => state = seen,
        }
    }
}

/// Portes des 256 vecteurs.
pub struct Gates([AtomicU64; 256]);

impl Gates {
    /// Toutes libres.
    pub const fn new() -> Self {
        Self([const { AtomicU64::new(GATE_FREE) }; 256])
    }

    /// Interruption du vecteur `v` reçue (gestionnaire).
    pub fn fire(&self, v: u8) -> Fired {
        match gate_update(&self.0[usize::from(v)], gate_fire) {
            (word, _) if gate_state(word) == GATE_FREE => Fired::Stray,
            (word, true) => Fired::Signal(gate_generation(word)),
            (_, false) => Fired::Held,
        }
    }

    /// Génération de la liaison du vecteur `v`.
    pub fn generation(&self, v: u8) -> u64 {
        gate_generation(self.0[usize::from(v)].load(Ordering::Acquire))
    }

    /// `interrupt_ack` du vecteur `v` : vrai s'il faut signaler aussitôt.
    pub fn ack(&self, v: u8) -> bool {
        gate_update(&self.0[usize::from(v)], gate_ack).1
    }

    /// Vecteur `v` rendu à la réserve (fin de son `Interrupt`) : ses
    /// interruptions suivantes sont parasites.
    /// La génération croît : une marque de l'ancienne liaison n'est plus
    /// livrée ([`Served::take`]).
    pub fn free(&self, v: u8) {
        gate_update(&self.0[usize::from(v)], |w| (gate_freed(w), false));
    }

    /// Porte du vecteur `v` remise à neuf, armée, d'une génération
    /// nouvelle (liaison à un objet neuf : rien de son ancien détenteur ne
    /// passe au suivant).
    pub fn reset(&self, v: u8) {
        gate_update(&self.0[usize::from(v)], |w| (gate_rebound(w), false));
    }
}

impl Default for Gates {
    fn default() -> Self {
        Self::new()
    }
}

/// Masque des vecteurs servis d'un cœur : levés par le gestionnaire, pris
/// par le réveil différé ; avec, par vecteur, la plus grande génération
/// marquée (0.33.0, audit D2).
pub struct Served {
    bits: [AtomicU64; 4],
    marks: [AtomicU64; 256],
}

impl Served {
    /// Aucun vecteur servi.
    pub const fn new() -> Self {
        Self {
            bits: [const { AtomicU64::new(0) }; 4],
            marks: [const { AtomicU64::new(0) }; 256],
        }
    }

    /// Le vecteur `v` est à servir, signalé par la liaison de génération
    /// `generation` ([`Fired::Signal`]). La génération est gardée au plus
    /// grand : la marque tardive d'une liaison ancienne n'efface pas celle
    /// de la suivante.
    pub fn mark(&self, v: u8, generation: u64) {
        self.marks[usize::from(v)].fetch_max(generation, Ordering::AcqRel);
        self.bits[usize::from(v / 64)].fetch_or(1 << (v % 64), Ordering::AcqRel);
    }

    /// Le vecteur n'a plus de destinataire. Une livraison différée de
    /// l'ancienne liaison ne doit pas atteindre la suivante.
    pub fn discard(&self, v: u8) {
        self.bits[usize::from(v / 64)].fetch_and(!(1 << (v % 64)), Ordering::AcqRel);
    }

    /// Les vecteurs à servir, retirés du masque : seulement ceux dont la
    /// marque est de la génération de leur porte. Une marque d'une
    /// liaison finie entre la porte et la marque (vecteur rendu, peut-être
    /// lié de nouveau, sur un autre cœur) n'est pas livrée. Appelé sous le
    /// verrou du noyau, qui seul change les générations.
    pub fn take(&self, gates: &Gates) -> [u64; 4] {
        let mut taken = self.bits.each_ref().map(|w| w.swap(0, Ordering::AcqRel));
        for (word, bits) in taken.iter_mut().enumerate() {
            let mut rest = *bits;
            while rest != 0 {
                let bit = rest.trailing_zeros();
                rest &= rest - 1;
                let v = (word * 64) as u8 + bit as u8;
                if self.marks[usize::from(v)].load(Ordering::Acquire) != gates.generation(v) {
                    *bits &= !(1 << bit);
                }
            }
        }
        taken
    }
}

impl Default for Served {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod models;
#[cfg(test)]
mod tests;

// ---- Étranglement d'un vecteur qui se relève sans acquittement ----
//
// La porte retient les signaux (un par acquittement), pas les
// interruptions : une ligne coincée, ou un MSI rejoué sans fin, interrompt
// le cœur à chaque retour vers l'anneau 3 et plus aucun fil n'avance
// (relecture de 0.6.2 à 0.6.9, m5 : « le pilote fautif peut être tué »
// n'était pas vrai). Le noyau masque donc la source : un vecteur qui se
// relève alors que son signal n'est pas acquitté, ou qui n'a pas d'objet
// lié, est étranglé jusqu'à l'acquittement de son pilote, à défaut jusqu'au
// battement suivant. Le seul masque que l'APIC local offre sans connaître
// le périphérique est la priorité de tâche (TPR) : elle retient la classe
// du vecteur (ses quatre bits hauts) et les classes inférieures ; la
// minuterie, seule dans la classe 15, passe toujours.

/// Classe de priorité de la minuterie de l'APIC local, où aucun vecteur
/// de périphérique n'est attribué : étrangler un vecteur de cette classe
/// retiendrait les battements.
pub const TIMER_CLASS: u8 = 15;

/// Priorité de tâche (registre TPR de l'APIC local) qui retient le
/// vecteur `highest` et tous ceux de sa classe et des classes
/// inférieures ; 0 (rien n'est retenu) sans vecteur.
pub const fn task_priority(highest: Option<u8>) -> u8 {
    match highest {
        None => 0,
        Some(v) => v & 0xF0,
    }
}

/// Messages égarés (reçus par un autre cœur que celui de leur vecteur)
/// qu'un cœur sert par battement avant d'étrangler (0.36.0) : la priorité de
/// tâche retient aussi les vecteurs légitimes du cœur, qu'un message isolé
/// ne doit pas retarder.
pub const STRAYS_PER_TICK: u64 = 8;

/// Vecteurs étranglés d'un cœur, un bit par vecteur, et les messages égarés
/// qu'il a reçus depuis son battement. Changé par le gestionnaire
/// d'interruption (sans verrou) et par le répartiteur.
pub struct Throttle([AtomicU64; 4], AtomicU64);

impl Throttle {
    /// Aucun vecteur étranglé.
    pub const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; 4], AtomicU64::new(0))
    }

    /// Le vecteur `v`, d'un autre cœur, est arrivé sur celui-ci. Rend la
    /// priorité de tâche à poser s'il vient d'être étranglé : au-delà de
    /// [`STRAYS_PER_TICK`] messages depuis le battement, et jamais dans la
    /// classe de la minuterie.
    pub fn stray(&self, v: u8) -> Option<u8> {
        let before = self.1.fetch_add(1, Ordering::AcqRel);
        (before >= STRAYS_PER_TICK && v >> 4 < TIMER_CLASS).then(|| self.hold(v))
    }

    /// Le vecteur `v` s'est relevé sans acquittement ([`Fired::Held`]) ou
    /// sans objet lié ([`Fired::Stray`]) : étranglé. Rend la priorité de
    /// tâche à poser. Un vecteur de la classe de la minuterie ne peut pas
    /// l'être (le retenir retiendrait les battements) : aucun n'est
    /// attribué à un périphérique.
    pub fn hold(&self, v: u8) -> u8 {
        if v >> 4 >= TIMER_CLASS {
            return self.priority();
        }
        self.0[usize::from(v / 64)].fetch_or(1 << (v % 64), Ordering::AcqRel);
        self.priority()
    }

    /// Le vecteur `v` est acquitté par son pilote, ou lié à un objet neuf :
    /// il n'est plus étranglé. Rend la priorité de tâche à poser.
    pub fn release(&self, v: u8) -> u8 {
        self.0[usize::from(v / 64)].fetch_and(!(1 << (v % 64)), Ordering::AcqRel);
        self.priority()
    }

    /// Battement : plus aucun vecteur n'est étranglé (un vecteur encore
    /// levé interrompt une fois, puis l'est de nouveau : au plus une
    /// interruption par battement sans acquittement). Vrai si un vecteur
    /// l'était (la priorité de tâche est à remettre à 0). Le compte des
    /// messages égarés repart de zéro.
    pub fn clear(&self) -> bool {
        self.1.store(0, Ordering::Release);
        let mut any = false;
        for word in &self.0 {
            any |= word.swap(0, Ordering::AcqRel) != 0;
        }
        any
    }

    /// Le vecteur `v` est-il étranglé ?
    pub fn held(&self, v: u8) -> bool {
        self.0[usize::from(v / 64)].load(Ordering::Acquire) & 1 << (v % 64) != 0
    }

    /// Priorité de tâche qui retient tous les vecteurs étranglés.
    pub fn priority(&self) -> u8 {
        let highest = (0..4usize).rev().find_map(|i| {
            let word = self.0[i].load(Ordering::Acquire);
            (word != 0).then(|| (i * 64 + 63 - word.leading_zeros() as usize) as u8)
        });
        task_priority(highest)
    }
}

impl Default for Throttle {
    fn default() -> Self {
        Self::new()
    }
}
