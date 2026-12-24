//! Messages (jalon 1.6) : `call`, `receive`, `reply`, `reply_receive` sur
//! une `Endpoint`, et le transfert de poignées qu'ils portent. La logique
//! sans état (mot `info`, files, emplacement de réponse, plan du transfert)
//! est celle de `basalte-msg` ; ce module la range dans les objets du noyau.
//!
//! **Où vit un message.** Nulle part dans le noyau : les quatre mots sont
//! dans les registres de l'émetteur (le cadre de son fil tant qu'il attend
//! en file), les octets et les poignées à envoyer dans son tampon de
//! messages. La livraison copie les octets du tampon de l'émetteur vers
//! celui du receveur par la projection physique (trames prises à la
//! déclaration du tampon), déplace les poignées d'une table à l'autre et
//! écrit les registres du receveur : dans son cadre s'il attendait, en
//! valeurs rendues au répartiteur s'il est le fil courant.
//!
//! **Qui tient quoi.** Un fil en file d'une `Endpoint` (appelant ou
//! receveur) la tient (une référence) et la file tient le fil (sa
//! référence de fil courant y passe). Un appelant livré attend sa réponse :
//! l'emplacement de réponse du fil receveur (`T_REPLY`) tient alors sa
//! référence, et l'appelant désigne ce fil (`T_SERVER`). Chaque fil n'est
//! que dans une liste à la fois (files d'exécution, d'une notification,
//! d'une adresse, d'une `Endpoint`) : liens `T_NEXT` et `T_WAIT_PREV`.
//!
//! **Sorties.** Toute attente d'un échange finit par un seul chemin par
//! cas : livraison ou réponse ([`Kernel::wake_with`]), échéance, mort du
//! fil ou de son processus ([`Kernel::unwait`] puis la fin du fil),
//! destruction de l'`Endpoint` (révocation par pas), fin du fil qui tenait
//! l'appel (`PeerClosed`, [`Kernel::thread_finished`]).
//!
//! **Chemin rapide.** Le dernier réveil d'un `call` livré, et celui d'un
//! `reply_receive` qui va attendre, passe par `Kernel::wake_direct` : le
//! fil réveillé est désigné pour le passage direct quand l'élection qui
//! suivrait l'élirait de toute façon ; sinon il entre en file. Tous les
//! contrôles sont faits avant, par le même code.

use basalte_abi::{
    BUFFER_ACCEPT, BUFFER_DEADLINE, BUFFER_HANDLES, BUFFER_RUNTIME, Error, MAX_HANDLE_INDEX,
    MESSAGE_MAX_BYTES, MESSAGE_MAX_HANDLES, ObjectType, PROCESS_CREATED, PROCESS_DYING, Rights,
    SUCCESS,
};
use basalte_msg::{Info, Outgoing, Pending, Queue, QueueLinks, Queues, ReplySlot, Source};

use crate::layout::*;
use crate::{Blocker, Kernel, Machine, ProcessRef, ThreadRef};

/// Un message tel que les registres le portent : `info`, puis `mr0` à
/// `mr3`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub info: u64,
    pub words: [u64; 4],
}

/// Issue de `receive` et de `reply_receive`.
#[derive(Debug, PartialEq, Eq)]
pub enum Received {
    /// Un appel livré au fil courant : étiquette de la poignée `SEND` de
    /// l'appelant (`rdi`), mot `info` livré (`rsi`) et ses quatre mots
    /// (`rdx`, `r10`, `r8`, `r9`).
    Message { label: u64, message: Message },
    /// Rien à recevoir : le fil doit attendre ([`Kernel::block_current`]).
    Block(Blocker),
    /// L'appelant le plus ancien n'a pas pu être livré (son transfert a
    /// échoué, il est réveillé avec l'erreur) : l'appel est à refaire
    /// tel quel, pour l'appelant suivant ou l'attente. Une seule tentative
    /// de livraison par appel (travail borné) ; le répartiteur fait
    /// reprendre le fil sur son instruction `syscall`.
    Again,
    /// Les bits de la notification liée (rendus et effacés), servis avant
    /// tout appel en file : `info` = `NOTIFICATION` seul (`rsi`), les bits
    /// dans `rdi`, mots à zéro (jalon 1.6).
    Notification(u64),
}

/// Destinataire d'une livraison : le fil courant (registres rendus par
/// l'appel) ou un fil qui attend (registres écrits dans son cadre).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Recipient {
    Current,
    Waiting,
}

/// Un message qui part : mot `info` validé et ses quatre mots.
#[derive(Clone, Copy)]
struct Outbound {
    info: Info,
    words: [u64; 4],
}

impl<M: Machine> Kernel<M> {
    /// `call(ep, info, mr0…mr3)` (42) par le fil courant `t` : `SEND` sur
    /// `ep`, mot `info` valide, tampon de messages déclaré (`BadState`
    /// sinon). Depuis 0.30.0, `info.DEADLINE` donne une échéance à tout
    /// l'appel, lue à l'octet 280 du tampon (absolue, en ns monotones,
    /// [`crate::NO_DEADLINE`] : aucune) : en file comme en attente de la
    /// réponse, l'appelant en sort à l'échéance avec `TimedOut` ; un appel
    /// en file n'est alors jamais livré, et le serveur qui tenait l'appel
    /// voit sa réponse refusée (`BadState`, comme pour un appelant mort).
    /// Un
    /// receveur attend : le message lui est livré (tout ou rien : un échec
    /// du transfert est rendu à l'appelant, le receveur continue
    /// d'attendre sans rien voir), il est mis en file du cœur `cpu`, et
    /// l'appelant attend sa réponse ; sinon l'appelant attend en file, son
    /// message dans ses registres et son tampon, ou, si plus personne ne
    /// tient `RECEIVE`, l'appel échoue aussitôt (`PeerClosed`, cas (b)).
    /// Rend l'attente à faire.
    pub fn sys_call(
        &mut self,
        caller: &ProcessRef,
        cpu: usize,
        t: &ThreadRef,
        ep: u64,
        m: Message,
    ) -> Result<Blocker, Error> {
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, ep, ObjectType::Endpoint, Rights::SEND)?;
        // Appels reçus par ce cœur (0.32.0, `stats_read`).
        self.calls[cpu] += 1;
        let info = Info::parse(m.info)?;
        let frame = self.message_frame(t.0)?;
        // Battement de l'échéance (0 : aucune) ; sans `DEADLINE`, le
        // chemin rapide ne lit rien de plus.
        let tick = if info.deadline {
            crate::notify::deadline_tick(self.r(frame + BUFFER_DEADLINE))
        } else {
            0
        };
        let ep = cap.object;
        let r = self.queues_of(ep).receivers.head;
        if r == 0 {
            if self.r(ep + E_RECEIVERS) == 0 {
                // Plus aucun détenteur de `RECEIVE`, ni receveur en file :
                // personne ne recevra jamais (cas (b) de `PeerClosed`).
                return Err(Error::PeerClosed);
            }
            // Le message attend avec l'appelant : ses registres, rangés dans
            // son cadre (déjà là depuis l'entrée de l'appel ; écrits ici
            // pour ne dépendre que de ce qui a été validé).
            let f = t.0 + T_FRAME;
            self.w(f + FRAME_RSI, m.info);
            self.w(f + FRAME_RDX, m.words[0]);
            self.w(f + FRAME_R10, m.words[1]);
            self.w(f + FRAME_R8, m.words[2]);
            self.w(f + FRAME_R9, m.words[3]);
            return Ok(Blocker::call(ep, cap.tag, cap.rights, tick));
        }
        let out = Outbound {
            info,
            words: m.words,
        };
        // L'appelant va attendre sa réponse dans la liste de `ep`, qu'il
        // doit tenir. Sa référence est prise ici, tant que sa poignée
        // garantit l'objet : la livraison peut la déplacer vers un
        // receveur mourant, qui la ferme, et `leave_endpoint` relâche
        // alors la dernière référence — l'enregistrement serait rendu au
        // slab avant que le fil n'attende (relecture de 0.6.2 à 0.6.9, C1).
        // Elle voyage dans l'attente rendue, que `block_current` consomme.
        self.hold(ep);
        if let Err(e) = self.deliver(t.0, r, out, Recipient::Waiting) {
            self.release(ep);
            return Err(e);
        }
        self.leave_endpoint(r);
        self.hold_call(cpu, r, t.0);
        // Dernier réveil de l'appel : l'appelant attend aussitôt après.
        self.wake_direct(cpu, r, SUCCESS, cap.tag);
        Ok(Blocker::reply(r, ep, cap.tag, cap.rights, tick))
    }

    /// `receive(ep, échéance)` (43) par le fil courant `t` : `RECEIVE` sur
    /// `ep`, tampon déclaré. L'appel le plus ancien en file est livré ;
    /// sinon `WouldBlock` si l'échéance est 0, ou l'attente à faire
    /// (échéance absolue en ns monotones, [`crate::NO_DEADLINE`] : aucune).
    /// Livrer ou attendre libère l'appelant précédent du fil, qui ne recevra
    /// jamais de réponse (`PeerClosed`, N19).
    pub fn sys_receive(
        &mut self,
        caller: &ProcessRef,
        cpu: usize,
        t: &ThreadRef,
        ep: u64,
        deadline: u64,
    ) -> Result<Received, Error> {
        let caller = self.live(caller)?;
        let ep = self
            .find_as(caller, ep, ObjectType::Endpoint, Rights::RECEIVE)?
            .object;
        self.message_frame(t.0)?;
        self.receive_on(cpu, t.0, ep, deadline)
    }

    /// `reply(info, mr0…mr3)` (44) par le fil courant `t` : au dernier appel
    /// qu'il a reçu (`BadState` s'il n'en tient aucun) ; mot `info` valide
    /// (`DEADLINE` refusé), tampon déclaré. Tout ou rien : un échec du
    /// transfert laisse l'appel tenu, l'appelant attend toujours. Sinon
    /// l'appelant reçoit la réponse et entre en file du cœur `cpu`.
    pub fn sys_reply(
        &mut self,
        caller: &ProcessRef,
        cpu: usize,
        t: &ThreadRef,
        m: Message,
    ) -> Result<(), Error> {
        self.live(caller)?;
        let info = Info::parse(m.info)?;
        if info.deadline {
            return Err(Error::InvalidArgument);
        }
        self.message_frame(t.0)?;
        let c = self.r(t.0 + T_REPLY);
        if c == 0 {
            return Err(Error::BadState);
        }
        self.answer(t.0, c, info, m.words)?;
        self.wake_with(cpu, c, SUCCESS, 0);
        Ok(())
    }

    /// `reply_receive(ep, info, mr0…mr3)` (45) par le fil courant `t` :
    /// `RECEIVE` sur `ep` vérifié avant tout effet ; la réponse part comme
    /// `reply` si le fil tient un appel (sinon elle est sautée : rien à qui
    /// répondre, premier tour d'un serveur ou appelant mort), puis la
    /// réception comme `receive`, d'échéance lue à l'octet 280 du tampon si
    /// `info.DEADLINE`, sans échéance sinon. Une réponse qui déplace la
    /// poignée `ep` elle-même laisse la réception sans poignée
    /// (`InvalidHandle`, réponse partie).
    pub fn sys_reply_receive(
        &mut self,
        caller: &ProcessRef,
        cpu: usize,
        t: &ThreadRef,
        ep: u64,
        m: Message,
    ) -> Result<Received, Error> {
        let p = self.live(caller)?;
        self.find_as(p, ep, ObjectType::Endpoint, Rights::RECEIVE)?;
        let info = Info::parse(m.info)?;
        let frame = self.message_frame(t.0)?;
        let deadline = if info.deadline {
            self.r(frame + BUFFER_DEADLINE)
        } else {
            crate::NO_DEADLINE
        };
        let c = self.r(t.0 + T_REPLY);
        if c != 0 {
            self.answer(t.0, c, info, m.words)?;
        }
        let found = self.find_as(p, ep, ObjectType::Endpoint, Rights::RECEIVE);
        if c != 0 {
            // La réception attendra (aucun appel en file, échéance non
            // nulle) : l'appelant servi est le dernier réveil de l'appel,
            // passage direct possible. Sinon il entre en file avant tout
            // autre réveil de la réception, comme par `reply`.
            let blocks = deadline != 0
                && found.as_ref().is_ok_and(|cap| {
                    self.queues_of(cap.object).callers.head == 0 && self.bound_bits(cap.object) == 0
                });
            if blocks {
                self.wake_direct(cpu, c, SUCCESS, 0);
            } else {
                self.wake_with(cpu, c, SUCCESS, 0);
            }
        }
        self.receive_on(cpu, t.0, found?.object, deadline)
    }

    /// Trame du tampon de messages du fil `t` ; `BadState` s'il n'en a pas.
    fn message_frame(&self, t: u64) -> Result<u64, Error> {
        match self.r(t + T_MSG_FRAME) {
            0 => Err(Error::BadState),
            frame => Ok(frame),
        }
    }

    /// `endpoint_revoke(ep, masque, valeur)` (41, `MANAGE` ; depuis 0.14.0,
    /// aussi `RECEIVE` quand masque et valeur portent `SERVER_TAG`) : coupe de
    /// l'`Endpoint` tout client dont la poignée porte `SEND` sans `RECEIVE`
    /// ni `MANAGE` et `étiquette & masque == valeur`
    /// (`basalte_msg::revoked`) : ses poignées, dans toutes les tables, sont
    /// vidées ; ses appels en file et ses appels livrés qui attendent une
    /// réponse sont annulés (appelant réveillé avec `InvalidHandle` ; la
    /// réponse d'un serveur à un appel annulé rend `BadState`, comme à un
    /// appelant mort). Dès le premier appel (`FLAG_REVOKE_TAG`, filtre posé
    /// sur l'`Endpoint`), aucune poignée visée n'est plus trouvée ni créée
    /// (`Busy`, [`Kernel::revoke_admits`]) et aucun appel visé n'est plus
    /// livré. Chaque appel examine au plus [`DESTROY_STEP`] entrées, dans
    /// l'ordre : liste des poignées, file des appelants, liste des réponses
    /// en attente ; il rend `(coupées, à reprendre)`, `coupées` comptant
    /// poignées vidées et appels annulés. Quand il rend `false`, plus rien
    /// de visé ne vit (relecture du jalon 1.6, I1 et I2).
    ///
    /// La révocation en cours appartient à l'`Endpoint`, pas à qui l'a
    /// commencée (relecture du jalon 1.6, M2) : un appel avec un autre
    /// filtre la fait avancer d'un pas et rend `à reprendre` ; il commencera
    /// la sienne quand elle sera finie. Un révocateur arrêté en route ne
    /// bloque donc personne : tout détenteur de `MANAGE` l'achève.
    ///
    /// [`DESTROY_STEP`]: crate::DESTROY_STEP
    pub fn sys_endpoint_revoke(
        &mut self,
        caller: &ProcessRef,
        ep: u64,
        mask: u64,
        value: u64,
    ) -> Result<(u64, bool), Error> {
        let caller = self.live(caller)?;
        // `MANAGE`, ou (0.14.0) `RECEIVE` avec un filtre confiné aux
        // étiquettes du serveur : le bit `SERVER_TAG` dans le masque et
        // dans la valeur, qu'`init` ne pose jamais.
        let confined = mask & value & basalte_abi::SERVER_TAG != 0;
        let cap = match self.find_as(caller, ep, ObjectType::Endpoint, Rights::MANAGE) {
            Err(Error::AccessDenied) if confined => {
                self.find_as(caller, ep, ObjectType::Endpoint, Rights::RECEIVE)?
            }
            found => found?,
        };
        let obj = cap.object;
        let mine = if self.flags(obj) & FLAG_REVOKE_TAG != 0 {
            (self.r(obj + E_REVOKE_MASK), self.r(obj + E_REVOKE_VALUE)) == (mask, value)
        } else {
            self.w(obj + E_REVOKE_MASK, mask);
            self.w(obj + E_REVOKE_VALUE, value);
            self.w(obj + E_REVOKE_CURSOR, self.r(obj + HANDLES));
            self.set_flag(obj, FLAG_REVOKE_TAG, true);
            true
        };
        let (cut, done) = self.revoke_tag_step(obj, crate::DESTROY_STEP);
        Ok((cut, !(done && mine)))
    }

    /// Au plus `budget` entrées examinées de la révocation par étiquette en
    /// cours de `ep`, depuis son curseur, phase après phase (poignées,
    /// appelants en file, réponses en attente ; un changement de phase ne
    /// coûte rien, il y en a deux). Rend le nombre d'entrées coupées et
    /// vrai si la révocation est finie (drapeaux retirés).
    ///
    /// Pourquoi la fin est exacte : dans chaque liste, rien de visé n'entre
    /// plus après le début (aucune poignée visée n'est créée, aucun appel
    /// visé n'entre en file ni n'est livré) ; ce qui entre est posé en tête
    /// ou en queue, sans visée ; ce qui sort fait passer le curseur au
    /// suivant (`remove_slot`, `leave_endpoint`, `end_reply_wait`). Un
    /// curseur à 0 dit donc que toutes les entrées présentes au début de la
    /// phase ont été examinées.
    fn revoke_tag_step(&mut self, ep: u64, budget: u64) -> (u64, bool) {
        let mut cut = 0;
        let mut examined = 0;
        loop {
            let cursor = self.r(ep + E_REVOKE_CURSOR);
            let flags = self.flags(ep);
            if cursor == 0 {
                if flags & FLAG_REVOKE_REPLIES != 0 {
                    self.set_flag(ep, FLAG_REVOKE_REPLIES, false);
                    self.set_flag(ep, FLAG_REVOKE_TAG, false);
                    return (cut, true);
                } else if flags & FLAG_REVOKE_CALLERS != 0 {
                    self.set_flag(ep, FLAG_REVOKE_CALLERS, false);
                    self.set_flag(ep, FLAG_REVOKE_REPLIES, true);
                    self.w(ep + E_REVOKE_CURSOR, self.r(ep + E_REPLY_WAIT));
                } else {
                    self.set_flag(ep, FLAG_REVOKE_CALLERS, true);
                    self.w(ep + E_REVOKE_CURSOR, self.queues_of(ep).callers.head);
                }
                continue;
            }
            if examined == budget {
                return (cut, false);
            }
            examined += 1;
            if flags & FLAG_REVOKE_REPLIES != 0 {
                if self.call_revoked(ep, cursor) {
                    // `end_reply_wait` avance le curseur. Révocation servie
                    // par le cœur 0 (un seul cœur jusqu'au jalon 1.8).
                    self.leave_reply_wait(cursor);
                    self.wake_with(0, cursor, Error::InvalidHandle.code(), 0);
                    cut += 1;
                } else {
                    self.w(ep + E_REVOKE_CURSOR, self.r(cursor + T_NEXT));
                }
            } else if flags & FLAG_REVOKE_CALLERS != 0 {
                if self.call_revoked(ep, cursor) {
                    // `leave_endpoint` avance le curseur.
                    self.leave_endpoint(cursor);
                    self.wake_with(0, cursor, Error::InvalidHandle.code(), 0);
                    cut += 1;
                } else {
                    self.w(ep + E_REVOKE_CURSOR, self.r(cursor + T_NEXT));
                }
            } else if self.revoke_targets(ep, cursor) {
                // `remove_slot` avance le curseur.
                self.remove_slot(cursor);
                cut += 1;
            } else {
                self.w(ep + E_REVOKE_CURSOR, self.r(cursor + S_NEXT));
            }
        }
    }

    /// `notification_bind(notif, ep)` (51) : `RECEIVE` sur les deux ; une
    /// notification liée à une seule `Endpoint` et réciproquement (`Busy`),
    /// et qu'aucun fil n'attend par `wait` (`Busy` : liée sous eux, un seul
    /// serait réveillé quand elle devient orpheline).
    /// Ses bits sont dès lors reçus par `receive` sur `ep`, avant tout appel
    /// (`wait` sur elle : `BadState`). La fin de l'une délie l'autre.
    pub fn sys_notification_bind(
        &mut self,
        caller: &ProcessRef,
        notif: u64,
        ep: u64,
    ) -> Result<(), Error> {
        let caller = self.live(caller)?;
        let n = self
            .find_as(caller, notif, ObjectType::Notification, Rights::RECEIVE)?
            .object;
        let e = self
            .find_as(caller, ep, ObjectType::Endpoint, Rights::RECEIVE)?
            .object;
        if self.r(n + N_BOUND) != 0 || self.r(e + E_NOTIF) != 0 || self.r(n + N_HEAD) != 0 {
            return Err(Error::Busy);
        }
        // Orpheline : plus rien ne viendrait par la liaison (0.35.0, P1).
        if self.orphaned(n) {
            return Err(Error::BadState);
        }
        self.w(n + N_BOUND, e);
        self.w(e + E_NOTIF, n);
        Ok(())
    }

    /// La case `slot` de l'`Endpoint` `ep` est-elle visée par sa
    /// révocation par étiquette (filtre posé) ?
    pub(crate) fn revoke_targets(&self, ep: u64, slot: u64) -> bool {
        let held = self.r(slot + S_RIGHTS);
        let Some(rights) = Rights::from_bits(held & 0xFFFF) else {
            return false;
        };
        basalte_msg::revoked(
            rights,
            self.r(slot + S_TAG),
            self.r(ep + E_REVOKE_MASK),
            self.r(ep + E_REVOKE_VALUE),
        )
    }

    /// Bits présents dans la notification liée à `ep` (0 sans liaison).
    fn bound_bits(&self, ep: u64) -> u64 {
        match self.r(ep + E_NOTIF) {
            0 => 0,
            n => self.r(n + N_BITS),
        }
    }

    /// `obj`, `Endpoint` ou notification, meurt : l'autre côté de sa
    /// liaison est délié.
    pub(crate) fn unbind(&mut self, obj: u64) {
        let (mine, theirs) = if self.otype(obj) == ObjectType::Endpoint as u64 {
            (E_NOTIF, N_BOUND)
        } else {
            (N_BOUND, E_NOTIF)
        };
        let other = self.r(obj + mine);
        if other != 0 {
            self.w(other + theirs, 0);
        }
    }

    /// Le fil `r`, receveur en file de l'`Endpoint` liée à une notification
    /// signalée, reçoit ses bits : hors de la file, `info` = `NOTIFICATION`,
    /// mots à zéro, bits dans `rdi`, en file du cœur `cpu`.
    pub(crate) fn notify_receiver(&mut self, cpu: usize, r: u64, bits: u64) {
        self.leave_endpoint(r);
        let f = r + T_FRAME;
        self.w(f + FRAME_RSI, basalte_msg::NOTIFICATION_INFO);
        for o in [FRAME_RDX, FRAME_R10, FRAME_R8, FRAME_R9] {
            self.w(f + o, 0);
        }
        self.wake_with(cpu, r, SUCCESS, bits);
    }

    /// Réception par le fil `t` sur `ep` (droits et tampon vérifiés) : les
    /// bits de la notification liée d'abord, puis l'appel le plus ancien
    /// (`basalte_msg::pending`). Toute réception libère l'appel que `t`
    /// tenait encore (N19).
    fn receive_on(
        &mut self,
        cpu: usize,
        t: u64,
        ep: u64,
        deadline: u64,
    ) -> Result<Received, Error> {
        let c = self.queues_of(ep).callers.head;
        match basalte_msg::pending(self.bound_bits(ep), c != 0) {
            Pending::Notification(bits) => {
                let n = self.r(ep + E_NOTIF);
                self.w(n + N_BITS, 0);
                self.release_call(cpu, t);
                return Ok(Received::Notification(bits));
            }
            Pending::Nothing if deadline == 0 => return Err(Error::WouldBlock),
            Pending::Nothing => {
                self.release_call(cpu, t);
                return Ok(Received::Block(Blocker::receive(ep, deadline)));
            }
            Pending::Call => {}
        }
        // Un appel fait par une poignée que vise la révocation par étiquette
        // en cours n'est plus livré (relecture du jalon 1.6, I1) : son
        // appelant sort avec `InvalidHandle`, la réception est à refaire.
        if self.call_revoked(ep, c) {
            self.leave_endpoint(c);
            self.wake_with(cpu, c, Error::InvalidHandle.code(), 0);
            return Ok(Received::Again);
        }
        // L'appel d'un processus tué, dont le démontage n'a pas encore
        // atteint les fils, n'est plus livré (audit 0.28.0, D1) : un
        // processus mort n'agit plus, ni son message ni ses poignées
        // n'atteignent le serveur.
        if self.state(self.r(c + T_PROCESS)) >= PROCESS_DYING {
            self.leave_endpoint(c);
            self.wake_with(cpu, c, Error::PeerClosed.code(), 0);
            return Ok(Received::Again);
        }
        // L'appel que `t` tenait encore est libéré (`PeerClosed`) par
        // `hold_call` à la livraison ; un échec le laisse tenu jusqu'à la
        // réception refaite.
        // Message de l'appelant en file : ses registres, rangés dans son
        // cadre (mémoire du noyau) à son appel, validés alors.
        let f = c + T_FRAME;
        let words = [
            self.r(f + FRAME_RDX),
            self.r(f + FRAME_R10),
            self.r(f + FRAME_R8),
            self.r(f + FRAME_R9),
        ];
        let label = self.r(c + T_LABEL);
        let delivered = Info::parse(self.r(f + FRAME_RSI)).and_then(|info| {
            let out = Outbound { info, words };
            self.deliver(c, t, out, Recipient::Current).map(|()| info)
        });
        // Échéance de l'appel (0.30.0) : elle court encore pendant
        // l'attente de la réponse.
        let tick = self.r(c + T_DEADLINE);
        self.leave_endpoint(c);
        match delivered {
            Ok(info) => {
                // L'appelant attend désormais la réponse de `t`, dans la
                // liste des réponses en attente de `ep`.
                self.w(c + T_STATE, TS_WAITING);
                self.hold_call(cpu, t, c);
                self.w(c + T_SERVER, t);
                self.enter_reply_list(c, ep);
                if tick != 0 {
                    let mut wheel = core::mem::take(&mut self.wheel);
                    wheel.insert(self, c, tick);
                    self.wheel = wheel;
                }
                Ok(Received::Message {
                    label,
                    message: Message {
                        info: info.delivered(),
                        words,
                    },
                })
            }
            Err(e) => {
                self.wake_with(cpu, c, e.code(), 0);
                Ok(Received::Again)
            }
        }
    }

    /// Réponse du fil `t` à l'appelant `c` qu'il tient : livrée (tout ou
    /// rien) et l'emplacement vidé ; `c` reste à réveiller.
    fn answer(&mut self, t: u64, c: u64, info: Info, words: [u64; 4]) -> Result<(), Error> {
        let out = Outbound { info, words };
        self.deliver(t, c, out, Recipient::Waiting)?;
        self.w(t + T_REPLY, 0);
        self.end_reply_wait(c);
        Ok(())
    }

    /// Le fil `t` tient désormais l'appel de `c` (N19). L'appel qu'il
    /// tenait encore (seconde réception sans réponse) est libéré avec
    /// `PeerClosed`.
    fn hold_call(&mut self, cpu: usize, t: u64, c: u64) {
        let mut slot = ReplySlot(self.r(t + T_REPLY));
        let previous = slot.deliver(c);
        self.w(t + T_REPLY, slot.0);
        if let Some(previous) = previous {
            self.end_reply_wait(previous);
            self.wake_with(cpu, previous, Error::PeerClosed.code(), 0);
        }
    }

    /// Le fil `t` ne répondra pas à l'appel qu'il tient : son appelant est
    /// réveillé avec `PeerClosed` dans la file du cœur `cpu`.
    pub(crate) fn release_call(&mut self, cpu: usize, t: u64) {
        let c = self.r(t + T_REPLY);
        if c != 0 {
            self.w(t + T_REPLY, 0);
            self.end_reply_wait(c);
            self.wake_with(cpu, c, Error::PeerClosed.code(), 0);
        }
    }

    /// Le fil `t`, sorti de son attente, reprend avec `rax` = `code` et
    /// `rdi` = `value` (posés à son élection) : hors de la roue, en file du
    /// cœur `cpu` (ou mis de côté, ou garé, selon [`Kernel::thread_ready`]).
    pub(crate) fn wake_with(&mut self, cpu: usize, t: u64, code: u64, value: u64) {
        self.leave_wheel(t);
        self.w(t + T_RESULT, code + 1);
        self.w(t + T_VALUE, value);
        self.thread_ready(cpu, ThreadRef(t));
    }

    /// Files de l'`Endpoint` `ep`.
    pub(crate) fn queues_of(&self, ep: u64) -> Queues {
        Queues {
            callers: Queue {
                head: self.r(ep + E_CALLERS),
                tail: self.r(ep + E_CALLERS + 8),
            },
            receivers: Queue {
                head: self.r(ep + E_RECEIVING),
                tail: self.r(ep + E_RECEIVING + 8),
            },
        }
    }

    fn set_queues(&mut self, ep: u64, q: Queues) {
        debug_assert!(q.consistent(), "msg: callers and receivers both queued");
        self.w(ep + E_CALLERS, q.callers.head);
        self.w(ep + E_CALLERS + 8, q.callers.tail);
        self.w(ep + E_RECEIVING, q.receivers.head);
        self.w(ep + E_RECEIVING + 8, q.receivers.tail);
    }

    /// Le fil `t` attend dans une file de `ep` (appelant d'étiquette
    /// `label` si `calling`) : `ep` tenue, fil en queue.
    pub(crate) fn enqueue(&mut self, t: u64, ep: u64, calling: bool, label: u64, rights: Rights) {
        self.hold(ep);
        self.w(t + T_EP_WAIT, ep);
        self.w(t + T_EP_CALLING, u64::from(calling));
        self.w(t + T_LABEL, label);
        self.w(t + T_CALL_RIGHTS, u64::from(rights.bits()));
        let mut q = self.queues_of(ep);
        if calling {
            q.callers.push(self, t);
        } else {
            q.receivers.push(self, t);
        }
        self.set_queues(ep, q);
    }

    /// Le fil `t` sort de la file de l'`Endpoint` où il attend (relâchée),
    /// et de la roue du cœur `cpu` ; sa référence revient à l'appelant.
    pub(crate) fn leave_endpoint(&mut self, t: u64) {
        let ep = self.r(t + T_EP_WAIT);
        let mut q = self.queues_of(ep);
        if self.r(t + T_EP_CALLING) != 0 {
            // Le curseur d'une révocation, dans sa phase des appelants,
            // passe au suivant.
            if self.flags(ep) & FLAG_REVOKE_CALLERS != 0 && self.r(ep + E_REVOKE_CURSOR) == t {
                self.w(ep + E_REVOKE_CURSOR, self.r(t + T_NEXT));
            }
            q.callers.remove(self, t);
        } else {
            q.receivers.remove(self, t);
        }
        self.set_queues(ep, q);
        self.w(t + T_EP_WAIT, 0);
        self.w(t + T_EP_CALLING, 0);
        self.leave_wheel(t);
        self.release(ep);
    }

    /// Le fil `t`, qui attendait la réponse de `T_SERVER`, n'y est plus :
    /// l'emplacement du fil serveur est vidé (sa réponse rendra `BadState`),
    /// et le fil sort de la roue s'il attendait à échéance (0.30.0).
    pub(crate) fn leave_reply_wait(&mut self, t: u64) {
        let server = self.r(t + T_SERVER);
        let mut slot = ReplySlot(self.r(server + T_REPLY));
        slot.forget(t);
        self.w(server + T_REPLY, slot.0);
        self.end_reply_wait(t);
        self.leave_wheel(t);
    }

    /// L'appelant `c` n'attend plus de réponse : `T_SERVER` effacé, hors de
    /// la liste des réponses en attente de son `Endpoint` (relâchée), le
    /// curseur d'une révocation qui le désignait passé au suivant. Seul
    /// chemin de sortie de cette liste (réponse, `PeerClosed`, mort de
    /// l'appelant, révocation).
    fn end_reply_wait(&mut self, c: u64) {
        self.w(c + T_SERVER, 0);
        let ep = self.r(c + T_REPLY_EP);
        if ep == 0 {
            return;
        }
        let (prev, next) = (self.r(c + T_WAIT_PREV), self.r(c + T_NEXT));
        if self.flags(ep) & FLAG_REVOKE_REPLIES != 0 && self.r(ep + E_REVOKE_CURSOR) == c {
            self.w(ep + E_REVOKE_CURSOR, next);
        }
        if prev == 0 {
            self.w(ep + E_REPLY_WAIT, next);
        } else {
            self.w(prev + T_NEXT, next);
        }
        if next != 0 {
            self.w(next + T_WAIT_PREV, prev);
        }
        self.w(c + T_NEXT, 0);
        self.w(c + T_WAIT_PREV, 0);
        self.w(c + T_REPLY_EP, 0);
        self.release(ep);
    }

    /// L'appelant `c`, livré sur `ep`, attend sa réponse : en tête de la
    /// liste des réponses en attente de `ep`, qu'il tient. La tête est
    /// derrière le curseur d'une révocation en cours : sûr, car un appel
    /// qu'elle vise n'est plus livré (`call_revoked`) et la poignée qui
    /// l'aurait fait n'est plus trouvée.
    pub(crate) fn enter_reply_list(&mut self, c: u64, ep: u64) {
        self.hold(ep);
        self.enter_reply_list_held(c, ep);
    }

    /// Comme [`Kernel::enter_reply_list`], avec une référence à `ep` déjà
    /// prise pour `c` (par `sys_call`, avant sa livraison).
    pub(crate) fn enter_reply_list_held(&mut self, c: u64, ep: u64) {
        debug_assert_eq!(self.r(c + T_REPLY_EP), 0);
        let head = self.r(ep + E_REPLY_WAIT);
        self.w(c + T_WAIT_PREV, 0);
        self.w(c + T_NEXT, head);
        if head != 0 {
            self.w(head + T_WAIT_PREV, c);
        }
        self.w(ep + E_REPLY_WAIT, c);
        self.w(c + T_REPLY_EP, ep);
    }

    /// L'appel du fil `c` (en file de `ep` ou en attente de sa réponse)
    /// a-t-il été fait par une poignée que vise la révocation par étiquette
    /// en cours de `ep` ?
    pub(crate) fn call_revoked(&self, ep: u64, c: u64) -> bool {
        if self.flags(ep) & FLAG_REVOKE_TAG == 0 {
            return false;
        }
        let Some(rights) = Rights::from_bits(self.r(c + T_CALL_RIGHTS)) else {
            return false;
        };
        basalte_msg::revoked(
            rights,
            self.r(c + T_LABEL),
            self.r(ep + E_REVOKE_MASK),
            self.r(ep + E_REVOKE_VALUE),
        )
    }

    /// `ep`, détruite, a-t-elle encore des fils en file ?
    pub(crate) fn endpoint_waiters(&self, ep: u64) -> bool {
        let q = self.queues_of(ep);
        !q.callers.is_empty() || !q.receivers.is_empty()
    }

    /// `ep` n'a plus de détenteur de `RECEIVE` (le compte ne remonte jamais :
    /// un droit ne s'obtient que d'une poignée qui le porte) : ses appelants
    /// en file, s'il y en a, seront congédiés avec `PeerClosed` par pas de
    /// la liste de travail du cœur 0 (un seul cœur jusqu'au jalon 1.8), qui
    /// tient `ep` jusqu'au dernier. Aucun appelant n'y entre plus
    /// ([`Kernel::sys_call`]). Les receveurs en file attendent toujours.
    pub(crate) fn close_endpoint(&mut self, ep: u64) {
        if self.queues_of(ep).callers.is_empty() {
            return;
        }
        self.hold(ep);
        self.w(ep + E_CLOSE_NEXT, 0);
        let tail = self.closing_tail;
        if tail == 0 {
            self.closing = ep;
        } else {
            self.w(tail + E_CLOSE_NEXT, ep);
        }
        self.closing_tail = ep;
    }

    /// Un pas du congé du cœur `cpu` : l'appelant le plus ancien de la
    /// première `Endpoint` de la liste reçoit `PeerClosed` ; sans appelant
    /// de plus (ou déjà tous sortis, par la destruction), elle quitte la
    /// liste, relâchée.
    pub(crate) fn close_step(&mut self, cpu: usize) {
        let ep = self.closing;
        let c = self.queues_of(ep).callers.head;
        if c != 0 {
            self.leave_endpoint(c);
            self.wake_with(cpu, c, Error::PeerClosed.code(), 0);
        }
        if self.queues_of(ep).callers.is_empty() {
            let next = self.r(ep + E_CLOSE_NEXT);
            self.closing = next;
            if next == 0 {
                self.closing_tail = 0;
            }
            self.w(ep + E_CLOSE_NEXT, 0);
            self.release(ep);
        }
    }

    /// Un fil de plus sorti de la file de `ep`, détruite : un appelant avec
    /// `PeerClosed`, un receveur avec `InvalidHandle` ; faux si aucun.
    pub(crate) fn dismiss_one(&mut self, ep: u64) -> bool {
        let q = self.queues_of(ep);
        let (t, code) = if q.callers.head != 0 {
            (q.callers.head, Error::PeerClosed.code())
        } else if q.receivers.head != 0 {
            (q.receivers.head, Error::InvalidHandle.code())
        } else {
            return false;
        };
        // Révocation servie par le cœur 0 (un seul cœur jusqu'au jalon 1.8).
        self.leave_endpoint(t);
        self.wake_with(0, t, code, 0);
        true
    }

    // ---- Livraison ----

    /// Livre `out` du fil `from` au fil `to` : plan du transfert vérifié
    /// entier (poignées de l'émetteur, puis place et quota du receveur),
    /// page de table prise si une manque, puis seulement les poignées
    /// déplacées, les octets copiés, les poignées installées inscrites dans
    /// le tampon de `to` et ses registres écrits (`Waiting`). Un échec ne
    /// change rien. Un destinataire dont le processus meurt (pas encore
    /// atteint par son démontage) ne reçoit rien : les poignées quittent
    /// l'émetteur et sont fermées, comme s'il avait reçu puis était mort.
    fn deliver(
        &mut self,
        from: u64,
        to: u64,
        out: Outbound,
        recipient: Recipient,
    ) -> Result<(), Error> {
        let (src, dst) = (self.r(from + T_PROCESS), self.r(to + T_PROCESS));
        let (src_buf, dst_buf) = (self.r(from + T_MSG_FRAME), self.r(to + T_MSG_FRAME));
        // Nombre de poignées et longueur masqués après leur contrôle par
        // `Info::parse` (Spectre v1), comme tout indice venu d'un processus.
        let count = self
            .machine
            .clamp(out.info.handles, MESSAGE_MAX_HANDLES as usize + 1)
            .unwrap_or(0);
        let len = self
            .machine
            .clamp(out.info.len, MESSAGE_MAX_BYTES as usize + 1)
            .unwrap_or(0);
        let outgoing = Outgoing::read(&self.buffer_tail(src_buf));
        let dying = self.state(dst) >= PROCESS_DYING;
        // Poignées que le receveur accepte dans ce message (M3), lues une
        // fois dans son tampon, sous le verrou : un mourant n'installe rien, il n'a rien
        // à refuser.
        let accept = self.r(dst_buf + BUFFER_ACCEPT);
        let plan = basalte_msg::plan_transfer(
            &outgoing,
            count,
            |h| self.message_source(src, dst, h),
            |n| {
                if dying {
                    Ok(())
                } else if !basalte_msg::accepts(accept, n) {
                    Err(Error::AccessDenied)
                } else {
                    self.slot_room(dst, n).map(|_| ())
                }
            },
        )?;
        // Aucune poignée visée par une révocation par étiquette en cours
        // n'est installée, même réduite par son masque (relecture du jalon
        // 1.6, I2) : vérifié pour tout le plan avant tout effet.
        for mv in plan.moves() {
            let cap = self.find(src, u64::from(mv.handle))?;
            self.revoke_admits(cap.object, cap.otype, mv.rights, cap.tag)?;
        }
        if !dying && plan.count > 0 {
            self.take_slot_pages(dst, plan.count)?;
        }
        let mut installed = [0u32; 4];
        for (i, mv) in plan.moves().iter().enumerate() {
            // Trouvée par le plan, sous le même verrou : toujours là.
            let Ok(cap) = self.find(src, u64::from(mv.handle)) else {
                continue;
            };
            if !dying {
                // Place prise par `take_slot_pages`, objet hors de sa borne
                // de poignées (`message_source`) : l'insertion réussit.
                if let Ok(h) = self.insert(dst, cap.object, cap.otype, mv.rights, cap.tag) {
                    installed[i] = h.raw();
                }
            }
            self.remove_slot(cap.slot);
        }
        if dying {
            return Ok(());
        }
        self.copy_message(src_buf, dst_buf, len);
        let mut tail = [0u8; BUFFER_RUNTIME as usize];
        basalte_msg::write_installed(&mut tail, &installed[..plan.count]);
        for i in 0..2 {
            let at = (BUFFER_HANDLES + 8 * i) as usize;
            let mut word = [0u8; 8];
            word.copy_from_slice(&tail[at..at + 8]);
            self.w(dst_buf + BUFFER_HANDLES + 8 * i, u64::from_le_bytes(word));
        }
        // Le mot vaut pour ce message seulement (relecture de 0.6.2 à
        // 0.6.9, m1) : consommé par toute livraison, avec ou sans poignée.
        // Un serveur ouvert pour un appel ne le reste pas pour les
        // réponses à ses propres `call` ; un message refusé le laisse.
        self.w(dst_buf + BUFFER_ACCEPT, 0);
        if recipient == Recipient::Waiting {
            let f = to + T_FRAME;
            self.w(f + FRAME_RSI, out.info.delivered());
            self.w(f + FRAME_RDX, out.words[0]);
            self.w(f + FRAME_R10, out.words[1]);
            self.w(f + FRAME_R8, out.words[2]);
            self.w(f + FRAME_R9, out.words[3]);
        }
        Ok(())
    }

    /// Octets 0 à 287 du tampon de trame `frame` (zones des poignées, des
    /// masques et de l'échéance remplies ; données laissées à 0), copiés
    /// une fois : le plan se fait sur la copie, jamais sur le tampon que
    /// d'autres fils de l'émetteur peuvent modifier.
    fn buffer_tail(&self, frame: u64) -> [u8; BUFFER_RUNTIME as usize] {
        let mut tail = [0u8; BUFFER_RUNTIME as usize];
        let mut at = BUFFER_HANDLES;
        while at < BUFFER_RUNTIME {
            let word = self.r(frame + at).to_le_bytes();
            tail[at as usize..at as usize + 8].copy_from_slice(&word);
            at += 8;
        }
        tail
    }

    /// Copie les `len` premiers octets du tampon `src` vers le tampon `dst`
    /// (trames), par mots ; le dernier mot partiel garde les octets de
    /// `dst` au-delà de `len`.
    fn copy_message(&mut self, src: u64, dst: u64, len: usize) {
        let (words, rest) = ((len / 8) as u64, len % 8);
        for i in 0..words {
            self.w(dst + 8 * i, self.r(src + 8 * i));
        }
        if rest != 0 {
            let mask = (1u64 << (8 * rest)) - 1;
            let at = 8 * words;
            let kept = self.r(dst + at) & !mask;
            self.w(dst + at, kept | (self.r(src + at) & mask));
        }
    }

    /// Poignée `h` de l'émetteur `src` à envoyer au processus `dst` : comme
    /// `find` ; `BadState` si elle désigne un autre processus encore
    /// `Created` (même règle que `process_grant`, relecture du jalon 1.5,
    /// processus, M6) ; `TableFull` si son objet a déjà le plus grand
    /// nombre de poignées (le déplacement l'insère chez `dst` avant de la
    /// retirer chez `src`).
    fn message_source(&self, src: u64, dst: u64, h: u32) -> Result<Source, Error> {
        let cap = self.usable(self.find(src, u64::from(h))?)?;
        if cap.otype == ObjectType::Process
            && cap.object != dst
            && self.state(cap.object) == PROCESS_CREATED
        {
            return Err(Error::BadState);
        }
        if cap.object != dst && self.count(cap.object) == u64::from(u32::MAX) {
            return Err(Error::TableFull);
        }
        Ok(Source { rights: cap.rights })
    }

    /// Place pour `n` poignées de plus dans la table de `p` : cases libres
    /// d'abord, puis cases neuves (`TableFull` au-delà du dernier indice) ;
    /// rend les pages de cases à prendre pour elles (`QuotaExceeded` si le
    /// compte de `p` ne peut pas les payer) et le nombre de cases neuves.
    /// Ne change rien. Travail borné : au plus `n` (≤ 4) cases libres
    /// parcourues.
    fn slot_room(&self, p: u64, n: usize) -> Result<(u64, u64), Error> {
        let mut free = 0;
        let mut s = self.r(p + P_FREE_SLOT);
        while s != 0 && free < n {
            free += 1;
            s = self.r(s + S_FREE);
        }
        let fresh = (n - free) as u64;
        if fresh == 0 {
            return Ok((0, 0));
        }
        let next = self.r(p + P_NEXT_INDEX);
        if next + fresh - 1 > u64::from(MAX_HANDLE_INDEX) {
            return Err(Error::TableFull);
        }
        let dir = self.r(p + P_DIR);
        let (first, last) = (next / SLOTS_PER_PAGE, (next + fresh - 1) / SLOTS_PER_PAGE);
        let pages = (first..=last).filter(|i| self.r(dir + 8 * i) == 0).count() as u64;
        let mut a = self.account_of(p);
        a.charge(pages)?;
        Ok((pages, fresh))
    }

    /// Prend les pages de cases que `n` poignées de plus demandent à la
    /// table de `p` (plan vérifié par [`Kernel::slot_room`]) : après, `n`
    /// insertions ne manquent jamais de place. `OutOfMemory` seulement si
    /// l'allocateur manque d'une trame déjà débitable (invariant global) ;
    /// rien n'a encore changé pour le message.
    fn take_slot_pages(&mut self, p: u64, n: usize) -> Result<(), Error> {
        let (pages, fresh) = self.slot_room(p, n)?;
        if pages == 0 {
            return Ok(());
        }
        let next = self.r(p + P_NEXT_INDEX);
        let dir = self.r(p + P_DIR);
        // Exactement les pages que `slot_room` a comptées et débitées : celles
        // des `fresh` cases neuves à partir de `next` (relecture du jalon
        // 1.6, M7 : parcourir `n` cases pouvait, en principe, viser une page
        // non débitée).
        for i in next / SLOTS_PER_PAGE..=(next + fresh - 1) / SLOTS_PER_PAGE {
            if self.r(dir + 8 * i) == 0 {
                let page = self.take_frame(p)?;
                self.w(dir + 8 * i, page);
            }
        }
        Ok(())
    }
}

/// Liens des fils dans les files d'une `Endpoint` : les mêmes mots que la
/// file d'exécution et les listes d'attente (un fil n'est que dans une).
impl<M: Machine> QueueLinks for Kernel<M> {
    fn next(&self, t: u64) -> u64 {
        self.r(t + T_NEXT)
    }
    fn set_next(&mut self, t: u64, next: u64) {
        self.w(t + T_NEXT, next);
    }
    fn prev(&self, t: u64) -> u64 {
        self.r(t + T_WAIT_PREV)
    }
    fn set_prev(&mut self, t: u64, prev: u64) {
        self.w(t + T_WAIT_PREV, prev);
    }
}
