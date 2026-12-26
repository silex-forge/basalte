//! Tests de l'hôte (et de Miri) de `basalte-msg`.

extern crate std;

use std::collections::VecDeque;
use std::vec::Vec;

use super::*;

// ---- Mot `info` ----

#[test]
fn info_refuses_unknown_bits_long_data_and_five_handles() {
    for bit in [13, 14, 15, 48, 55, 63] {
        assert_eq!(
            Info::parse(1 << bit),
            Err(Error::InvalidArgument),
            "bit {bit}"
        );
    }
    assert_eq!(Info::parse(257), Err(Error::InvalidArgument));
    assert_eq!(Info::parse(0x1FF), Err(Error::InvalidArgument));
    for handles in 5..=7u64 {
        assert_eq!(Info::parse(handles << 9), Err(Error::InvalidArgument));
    }
}

#[test]
fn info_reads_every_field_at_its_bound() {
    let word = basalte_abi::message_info(256, 4, u32::MAX, true);
    let info = Info::parse(word).unwrap();
    assert_eq!(
        info,
        Info {
            len: 256,
            handles: 4,
            deadline: true,
            label: u32::MAX
        }
    );
    // Rendu au receveur : sans `DEADLINE`, le reste intact.
    assert_eq!(info.delivered(), word & !INFO_DEADLINE);
    assert!(!Info::parse(info.delivered()).unwrap().deadline);
    assert_eq!(
        Info::parse(0).unwrap(),
        Info {
            len: 0,
            handles: 0,
            deadline: false,
            label: 0
        }
    );
    assert_eq!(NOTIFICATION_INFO, INFO_NOTIFICATION);
    assert_eq!(Info::parse(NOTIFICATION_INFO), Err(Error::InvalidArgument));
}

// ---- Tampon ----

#[test]
fn buffer_zones_are_read_and_written_at_their_frozen_offsets() {
    let mut page = [0xEEu8; 4096];
    for (i, h) in [7u32, 0x1234_5678, 0, u32::MAX].into_iter().enumerate() {
        page[256 + 4 * i..260 + 4 * i].copy_from_slice(&h.to_le_bytes());
    }
    for (i, m) in [0u16, 0x30, 0xFFFF, 1].into_iter().enumerate() {
        page[272 + 2 * i..274 + 2 * i].copy_from_slice(&m.to_le_bytes());
    }
    page[280..288].copy_from_slice(&0x0102_0304_0506_0708u64.to_le_bytes());
    let out = Outgoing::read(&page);
    assert_eq!(out.handles, [7, 0x1234_5678, 0, u32::MAX]);
    assert_eq!(out.masks, [0, 0x30, 0xFFFF, 1]);
    write_installed(&mut page, &[9, 10]);
    assert_eq!(Outgoing::read(&page).handles, [9, 10, 0, 0]);
    // Rien d'autre n'est touché : ni les données, ni les masques, ni
    // l'échéance de `reply_receive` (lue par le noyau à l'octet 280).
    assert_eq!(Outgoing::read(&page).masks, [0, 0x30, 0xFFFF, 1]);
    assert_eq!(page[280..288], 0x0102_0304_0506_0708u64.to_le_bytes());
    assert!(page[..256].iter().all(|&b| b == 0xEE));
    assert!(page[288..].iter().all(|&b| b == 0xEE));
}

// ---- Files ----

/// Liens simulés : un tableau indexé par l'identifiant du fil.
struct Links {
    next: Vec<u64>,
    prev: Vec<u64>,
}

impl Links {
    fn new(n: usize) -> Self {
        Self {
            next: std::vec![0; n + 1],
            prev: std::vec![0; n + 1],
        }
    }
}

impl QueueLinks for Links {
    fn next(&self, t: u64) -> u64 {
        self.next[t as usize]
    }
    fn set_next(&mut self, t: u64, next: u64) {
        self.next[t as usize] = next;
    }
    fn prev(&self, t: u64) -> u64 {
        self.prev[t as usize]
    }
    fn set_prev(&mut self, t: u64, prev: u64) {
        self.prev[t as usize] = prev;
    }
}

/// Parcours de `q` : liens avant et arrière cohérents, queue juste.
fn walk(l: &Links, q: &Queue) -> Vec<u64> {
    let (mut t, mut prev, mut seen) = (q.head, 0, Vec::new());
    while t != 0 {
        assert_eq!(l.prev(t), prev, "lien arrière de {t}");
        seen.push(t);
        prev = t;
        t = l.next(t);
    }
    assert_eq!(q.tail, prev, "queue");
    seen
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Appels, réceptions (avec ou sans attente) et départs (mort, échéance)
/// tirés au hasard sur une `Endpoint`, comparés à deux files de référence :
/// l'invariant tient après chaque pas, chaque côté est servi dans l'ordre
/// d'arrivée (N19), un départ ne laisse aucun lien.
#[test]
fn queues_meet_in_arrival_order_and_never_hold_both_sides() {
    let (seeds, steps): (u64, usize) = if cfg!(miri) { (2, 300) } else { (64, 3000) };
    const THREADS: usize = 24;
    for seed in 1..=seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut l = Links::new(THREADS);
        let mut q = Queues::default();
        let (mut callers, mut receivers) = (VecDeque::new(), VecDeque::new());
        let mut met = 0;
        for _ in 0..steps {
            let r = rng.next();
            let t = 1 + (r >> 8) % THREADS as u64;
            let queued = callers.contains(&t) || receivers.contains(&t);
            match r % 4 {
                0 if !queued => match q.call(&mut l, t) {
                    Meet::Peer(p) => {
                        assert_eq!(Some(p), receivers.pop_front(), "receveur servi");
                        met += 1;
                    }
                    Meet::Queued => {
                        assert!(receivers.is_empty());
                        callers.push_back(t);
                    }
                },
                1 | 2 if !queued => match q.receive(&mut l, t, r & 16 == 0) {
                    Meet::Peer(p) => {
                        assert_eq!(Some(p), callers.pop_front(), "appelant servi");
                        met += 1;
                    }
                    Meet::Queued => {
                        assert!(callers.is_empty());
                        if r & 16 == 0 {
                            receivers.push_back(t);
                        }
                    }
                },
                _ if queued => {
                    // Départ : mort, échéance ou appelant libéré.
                    if let Some(i) = callers.iter().position(|&c| c == t) {
                        callers.remove(i);
                        q.callers.remove(&mut l, t);
                    } else {
                        let i = receivers.iter().position(|&c| c == t).unwrap();
                        receivers.remove(i);
                        q.receivers.remove(&mut l, t);
                    }
                    assert_eq!((l.next(t), l.prev(t)), (0, 0), "liens d'un sorti");
                }
                _ => {}
            }
            assert!(q.consistent(), "les deux files non vides");
            assert_eq!(walk(&l, &q.callers), Vec::from(callers.clone()));
            assert_eq!(walk(&l, &q.receivers), Vec::from(receivers.clone()));
        }
        assert!(met > steps / 20, "trop peu de rencontres : {met}");
    }
}

// ---- Emplacement de réponse ----

#[test]
fn a_second_reception_without_reply_releases_the_previous_caller() {
    let mut slot = ReplySlot::default();
    assert_eq!(slot.take(), Err(Error::BadState));
    assert_eq!(slot.deliver(5), None);
    // Seconde réception sans réponse : l'appelant 5 recevra `PeerClosed`.
    assert_eq!(slot.deliver(6), Some(5));
    assert_eq!(slot.take(), Ok(6));
    assert_eq!(slot.take(), Err(Error::BadState));
    assert_eq!(slot.deliver(7), None);
    assert!(!slot.forget(6));
    assert!(slot.forget(7));
    assert_eq!(slot.take(), Err(Error::BadState));
    assert!(!ReplySlot::default().forget(0));
}

// ---- Transfert ----

/// Table de poignées simulée : `(poignée, droits)` par case ; `limit` cases
/// au plus, `quota` cases de plus payables.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Table {
    slots: Vec<Option<(u32, Rights, bool)>>,
    limit: usize,
    quota: usize,
}

impl Table {
    fn new(limit: usize, quota: usize) -> Self {
        Self {
            slots: Vec::new(),
            limit,
            quota,
        }
    }

    fn add(&mut self, rights: Rights, created: bool) -> u32 {
        let h = self.slots.len() as u32 + 1;
        self.slots.push(Some((h, rights, created)));
        h
    }

    fn find(&self, h: u32) -> Result<Source, Error> {
        match self.slots.get((h as usize).wrapping_sub(1)) {
            Some(Some((_, _, true))) => Err(Error::BadState),
            Some(Some((_, rights, false))) => Ok(Source { rights: *rights }),
            _ => Err(Error::InvalidHandle),
        }
    }

    fn used(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }
}

/// Transfert de `count` poignées de `from` vers `to`, appliqué seulement
/// si le plan tient : rend les poignées installées.
fn transfer(
    from: &mut Table,
    to: &mut Table,
    out: &Outgoing,
    count: usize,
) -> Result<Vec<u32>, Error> {
    let free = to.limit - to.used();
    let quota = to.quota;
    let plan = plan_transfer(
        out,
        count,
        |h| from.find(h),
        |n| {
            if n > free {
                Err(Error::TableFull)
            } else if n > quota {
                Err(Error::QuotaExceeded)
            } else {
                Ok(())
            }
        },
    )?;
    let mut installed = Vec::new();
    for m in plan.moves() {
        from.slots[m.handle as usize - 1] = None;
        installed.push(to.add(m.rights, false));
        to.quota -= 1;
    }
    Ok(installed)
}

fn out(handles: &[u32], masks: &[u16]) -> Outgoing {
    let mut o = Outgoing::default();
    o.handles[..handles.len()].copy_from_slice(handles);
    o.masks[..masks.len()].copy_from_slice(masks);
    o
}

const MOVABLE: Rights = Rights::from_bits(0x1F0).unwrap(); // SEND RECEIVE DUPLICATE TRANSFER MANAGE

#[test]
fn every_failed_transfer_leaves_both_tables_identical() {
    let setup = || {
        let mut from = Table::new(16, 16);
        for _ in 0..3 {
            from.add(MOVABLE, false);
        }
        from.add(Rights::SEND, false); // 4 : sans TRANSFER
        from.add(MOVABLE, true); // 5 : processus jamais démarré
        (from, Table::new(8, 8))
    };
    let cases: [(Outgoing, usize, Error, (usize, usize)); 8] = [
        (out(&[1, 2, 9], &[]), 3, Error::InvalidHandle, (8, 8)),
        (out(&[1, 2, 0], &[]), 3, Error::InvalidHandle, (8, 8)),
        (out(&[1, 1], &[]), 2, Error::InvalidArgument, (8, 8)),
        (out(&[1, 4], &[]), 2, Error::AccessDenied, (8, 8)),
        (
            out(&[1, 2], &[0, Rights::DMA.bits()]),
            2,
            Error::AccessDenied,
            (8, 8),
        ),
        (out(&[1, 2], &[0, 0x800]), 2, Error::InvalidArgument, (8, 8)),
        (out(&[1, 5], &[]), 2, Error::BadState, (8, 8)),
        (out(&[1, 2, 3], &[]), 3, Error::TableFull, (2, 8)),
    ];
    for (o, count, err, (limit, quota)) in cases {
        let (mut from, _) = setup();
        let mut to = Table::new(limit, quota);
        let (from0, to0) = (from.clone(), to.clone());
        assert_eq!(transfer(&mut from, &mut to, &o, count), Err(err));
        assert_eq!((&from, &to), (&from0, &to0), "{err:?}");
    }
    let (mut from, _) = setup();
    let mut to = Table::new(8, 2);
    let (from0, to0) = (from.clone(), to.clone());
    assert_eq!(
        transfer(&mut from, &mut to, &out(&[1, 2, 3], &[]), 3),
        Err(Error::QuotaExceeded)
    );
    assert_eq!((&from, &to), (&from0, &to0));
}

#[test]
fn a_transfer_moves_every_handle_with_rights_reduced_by_its_mask() {
    let mut from = Table::new(16, 16);
    let hs: Vec<u32> = (0..4).map(|_| from.add(MOVABLE, false)).collect();
    let mut to = Table::new(8, 8);
    to.add(Rights::READ, false);
    let send = Rights::SEND.union(Rights::TRANSFER);
    let installed = transfer(
        &mut from,
        &mut to,
        &out(&hs, &[0, send.bits(), Rights::SEND.bits(), MOVABLE.bits()]),
        4,
    )
    .unwrap();
    assert_eq!(installed, [2, 3, 4, 5]);
    assert_eq!(from.used(), 0, "déplacées, jamais copiées");
    let rights: Vec<Rights> = to.slots[1..].iter().map(|s| s.unwrap().1).collect();
    assert_eq!(rights, [MOVABLE, send, Rights::SEND, MOVABLE]);
    // Aucune poignée : rien à vérifier chez le receveur.
    let plan = plan_transfer(
        &out(&[], &[]),
        0,
        |_| Err(Error::InvalidHandle),
        |_| Err(Error::TableFull),
    );
    assert_eq!(plan.map(|p| p.count), Ok(0));
}

/// Tout est vérifié chez l'émetteur avant la place chez le receveur : une
/// poignée invalide en dernière case l'emporte sur une table pleine.
#[test]
fn the_sender_is_checked_before_the_receiver_room() {
    let mut from = Table::new(16, 16);
    from.add(MOVABLE, false);
    from.add(MOVABLE, false);
    let mut asked = false;
    let r = plan_transfer(
        &out(&[1, 2, 3], &[]),
        3,
        |h| from.find(h),
        |_| {
            asked = true;
            Err(Error::TableFull)
        },
    );
    assert_eq!(r, Err(Error::InvalidHandle));
    assert!(!asked);
}

#[test]
fn a_mask_can_only_remove_rights() {
    let r = Rights::SEND.union(Rights::TRANSFER);
    assert_eq!(reduced(r, 0), Ok(r));
    assert_eq!(reduced(r, Rights::SEND.bits()), Ok(Rights::SEND));
    assert_eq!(reduced(r, r.bits()), Ok(r));
    assert_eq!(
        reduced(r, Rights::SEND.union(Rights::RECEIVE).bits()),
        Err(Error::AccessDenied)
    );
    assert_eq!(reduced(r, 0x8000), Err(Error::InvalidArgument));
}

// ---- Révocation ----

#[test]
fn revocation_never_touches_a_server_handle() {
    let client = Rights::TAGGED;
    assert!(revoked(client, 0x1234, 0xFF00, 0x1200));
    assert!(!revoked(client, 0x1334, 0xFF00, 0x1200));
    assert!(
        revoked(client, 7, 0, 0),
        "masque nul : toutes les poignées de client"
    );
    for server in [
        client.union(Rights::RECEIVE),
        client.union(Rights::MANAGE),
        Rights::ALL,
    ] {
        assert!(!revoked(server, 0, 0, 0), "{server:?}");
    }
    assert!(
        !revoked(Rights::DUPLICATE.union(Rights::TRANSFER), 0, 0, 0),
        "sans SEND"
    );
}

// ---- Ordre de réception ----

#[test]
fn a_bound_notification_comes_before_queued_calls() {
    assert_eq!(pending(0b101, true), Pending::Notification(0b101));
    assert_eq!(pending(0b1, false), Pending::Notification(0b1));
    assert_eq!(pending(0, true), Pending::Call);
    assert_eq!(pending(0, false), Pending::Nothing);
}

// ---- Interruptions : porte d'un vecteur ----

#[test]
fn an_armed_gate_signals_once_then_keeps_one_interrupt_pending() {
    assert_eq!(gate_fire(GATE_ARMED), (GATE_SIGNALED, true));
    assert_eq!(gate_fire(GATE_SIGNALED), (GATE_PENDING, false));
    assert_eq!(gate_fire(GATE_PENDING), (GATE_PENDING, false));
}

#[test]
fn an_ack_rearms_or_signals_the_pending_interrupt_at_once() {
    assert_eq!(gate_ack(GATE_SIGNALED), (GATE_ARMED, false));
    assert_eq!(gate_ack(GATE_PENDING), (GATE_SIGNALED, true));
    // Acquittement sans signal reçu : rien ne change.
    assert_eq!(gate_ack(GATE_ARMED), (GATE_ARMED, false));
}

#[test]
fn a_free_gate_never_signals_and_stays_free() {
    assert_eq!(gate_fire(GATE_FREE), (GATE_FREE, false));
    assert_eq!(gate_ack(GATE_FREE), (GATE_FREE, false));
}

#[test]
fn gates_follow_their_transitions_vector_by_vector() {
    let gates = Gates::new();
    // Vecteur sans objet lié : parasite, rien à signaler.
    assert_eq!(gates.fire(7), Fired::Stray);
    assert_eq!(gates.fire(7), Fired::Stray);
    gates.reset(7);
    gates.reset(255);
    let first = gates.generation(7);
    assert_eq!(gates.fire(7), Fired::Signal(first));
    assert_eq!(gates.fire(7), Fired::Held);
    assert_eq!(gates.fire(7), Fired::Held);
    // Un autre vecteur ne voit rien de celui-ci.
    assert_eq!(gates.fire(255), Fired::Signal(gates.generation(255)));
    assert!(gates.ack(7));
    assert!(!gates.ack(7));
    assert_eq!(gates.fire(7), Fired::Signal(first));
    // Une porte remise à neuf (vecteur repris par un autre objet) est
    // armée, d'une génération nouvelle (D2).
    gates.reset(7);
    assert!(gates.generation(7) > first);
    assert_eq!(gates.fire(7), Fired::Signal(gates.generation(7)));
    // Vecteur rendu à la réserve : de nouveau parasite, même en attente.
    assert_eq!(gates.fire(7), Fired::Held);
    gates.free(7);
    assert_eq!(gates.fire(7), Fired::Stray);
    assert!(!gates.ack(7));
    assert_eq!(gates.fire(255), Fired::Held);
}

#[test]
fn served_vectors_are_taken_once_each() {
    let (gates, served) = (Gates::new(), Served::new());
    assert_eq!(served.take(&gates), [0; 4]);
    for v in [0, 63, 64, 200, 255, 64] {
        gates.reset(v);
    }
    for v in [0, 63, 64, 200, 255, 64] {
        served.mark(v, gates.generation(v));
    }
    assert_eq!(served.take(&gates), [1 | 1 << 63, 1, 0, 1 << 8 | 1 << 63]);
    assert_eq!(served.take(&gates), [0; 4]);
}

/// D2 (audit 0.28.0) : entre la porte et la marque d'un gestionnaire, un
/// autre cœur ferme l'`Interrupt` et un troisième lie le même vecteur ;
/// la marque tardive de l'ancienne liaison n'atteint pas la nouvelle. Une
/// interruption de la nouvelle liaison passe, même si la marque ancienne
/// arrive après la sienne.
#[test]
fn a_signal_of_the_old_binding_never_reaches_the_new_one() {
    let (gates, served) = (Gates::new(), Served::new());
    gates.reset(9);
    let Fired::Signal(old) = gates.fire(9) else {
        panic!("armed gate did not signal")
    };
    gates.free(9);
    served.discard(9);
    gates.reset(9);
    served.mark(9, old);
    assert_eq!(served.take(&gates), [0; 4], "old signal delivered");
    let Fired::Signal(new) = gates.fire(9) else {
        panic!("rebound gate did not signal")
    };
    assert!(new > old);
    served.mark(9, new);
    served.mark(9, old);
    assert_eq!(served.take(&gates), [1 << 9, 0, 0, 0], "new signal lost");
    // Fermé sans être lié de nouveau : rien n'est livré.
    gates.free(9);
    served.mark(9, new);
    assert_eq!(served.take(&gates), [0; 4]);
}

/// M3 : un tampon neuf n'accepte aucune poignée ; au-delà de 4, 4.
#[test]
fn a_receiver_accepts_what_its_buffer_declares_and_none_by_default() {
    assert!(accepts(0, 0));
    assert!(!accepts(0, 1));
    assert!(accepts(2, 2));
    assert!(!accepts(2, 3));
    assert!(accepts(4, 4));
    assert!(accepts(u64::MAX, 4));
    assert!(!accepts(u64::MAX, 5));
}

// ---- Étranglement (relecture de 0.6.2 à 0.6.9, m5) ----

#[test]
fn the_task_priority_retains_the_class_of_the_vector_and_those_below() {
    assert_eq!(task_priority(None), 0);
    assert_eq!(task_priority(Some(33)), 0x20);
    assert_eq!(task_priority(Some(0x4F)), 0x40);
    assert_eq!(task_priority(Some(239)), 0xE0);
    // Aucun vecteur étranglable ne retient la classe de la minuterie.
    for v in 0..240u8 {
        assert!(task_priority(Some(v)) >> 4 < TIMER_CLASS, "vecteur {v}");
    }
}

#[test]
fn a_throttled_vector_is_retained_until_its_ack_or_the_next_tick() {
    let t = Throttle::new();
    assert_eq!(t.priority(), 0);
    assert!(!t.clear(), "rien à lever");
    assert_eq!(t.hold(0x51), 0x50);
    assert!(t.held(0x51));
    // Un vecteur d'une classe plus basse n'abaisse rien ; plus haute, relève.
    assert_eq!(t.hold(0x33), 0x50);
    assert_eq!(t.hold(0xA0), 0xA0);
    // Acquittement du plus haut : la priorité retombe au suivant.
    assert_eq!(t.release(0xA0), 0x50);
    assert_eq!(t.release(0x51), 0x30);
    assert!(!t.held(0x51) && t.held(0x33));
    // Relâcher un vecteur qui n'est pas étranglé ne change rien.
    assert_eq!(t.release(0x99), 0x30);
    // Battement : tout est levé.
    assert!(t.clear());
    assert_eq!(t.priority(), 0);
    assert!(!t.held(0x33));
    assert!(!t.clear());
}

/// Relecture de la 0.36.0 (mineur 3) : des messages égarés sur un cœur
/// étranger n'y retiennent rien tant qu'ils sont peu nombreux ; au-delà, le
/// vecteur est étranglé jusqu'au battement, qui remet le compte à zéro.
#[test]
fn a_few_stray_messages_hold_nothing_back_but_a_flood_does() {
    let t = Throttle::new();
    for tick in 0..3 {
        for n in 0..STRAYS_PER_TICK {
            assert_eq!(t.stray(0x51), None, "battement {tick}, message {n}");
            assert_eq!(t.priority(), 0);
        }
        assert_eq!(t.stray(0x51), Some(0x50));
        assert!(t.held(0x51));
        // Le compte est celui du cœur : un autre vecteur, aussitôt.
        assert_eq!(t.stray(0x71), Some(0x70));
        // La classe de la minuterie n'est jamais retenue.
        assert_eq!(t.stray(0xF3), None);
        t.clear();
        assert_eq!(t.priority(), 0);
    }
}

#[test]
fn every_vector_below_the_timer_class_is_throttled_alone() {
    let t = Throttle::new();
    for v in 16..240u8 {
        assert_eq!(t.hold(v), v & 0xF0, "vecteur {v}");
        assert!(t.held(v));
        for other in [v.wrapping_sub(1), v.wrapping_add(1), v ^ 64, v ^ 128] {
            assert!(!t.held(other), "vecteur {v}, voisin {other}");
        }
        assert_eq!(t.release(v), 0, "vecteur {v}");
        assert!(!t.held(v));
    }
}

#[test]
fn a_vector_of_the_timer_class_is_never_throttled() {
    let t = Throttle::new();
    for v in 240..=255u8 {
        assert_eq!(t.hold(v), 0, "vecteur {v}");
        assert!(!t.held(v));
    }
    assert_eq!(t.hold(239), 0xE0);
    assert_eq!(t.hold(254), 0xE0, "la priorité posée ne bouge pas");
    assert!(!t.held(254));
}
