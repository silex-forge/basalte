//! Modèles des interruptions livrées (jalon 1.6), explorés par
//! `basalte-interleave` dans tous leurs entrelacements, en cohérence
//! séquentielle et en x86-TSO. Chaque modèle suit pas à pas le code qu'il
//! prouve : la porte d'un vecteur ([`Gates::fire`], [`Gates::ack`] : lecture
//! puis compare-échange refait avec la valeur vue, transitions
//! [`gate_fire`] et [`gate_ack`] elles-mêmes), le masque des vecteurs servis
//! ([`Served`]), le réveil différé et l'attente sous le verrou du noyau
//! (`basalte-cap` : `signal`, `sys_wait`, `receive_on`, qui suivent le même
//! chemin pour `wait` et pour `receive` sur une `Endpoint` liée). Chaque
//! modèle a ses variantes volontairement fausses, que l'explorateur doit
//! rejeter : preuve qu'il voit l'erreur.
//!
//! Plusieurs cœurs sont supposés (le gestionnaire tourne en même temps que
//! le reste) : sur un seul cœur, le noyau tourne interruptions masquées et
//! ces entrelacements se réduisent à l'arrivée d'une interruption dans
//! `sti; hlt` ; les modèles valent aussi pour le jalon 1.8.

extern crate std;

use std::format;
use std::string::String;
use std::vec;
use std::vec::Vec;

use basalte_interleave::{Fault, Memory, Model, Op, explore};

use super::*;

/// Interruptions envoyées par le périphérique de chaque modèle : deux sous
/// Miri, le moins qui fasse encore perdre une interruption au protocole à
/// deux atomiques du plan (avec une seule, il passe).
const INTERRUPTS: u8 = if cfg!(miri) { 2 } else { 3 };
/// Borne des états explorés.
const LIMIT: usize = 2_000_000;

/// État local d'un fil : compteur de programme, valeur vue, interruptions
/// restantes (périphérique) ou faute vue (serveur).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Local {
    pc: u8,
    seen: u64,
    left: u8,
    bad: bool,
}

// ---- Modèle 1 : gestionnaire contre `interrupt_ack` ----

/// Mots du modèle 1.
const GATE: usize = 0;
const SIGNALS: usize = 1;
const ARMED: usize = 2;
const PENDING: usize = 3;

/// Protocole de la porte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protocol {
    /// Un mot à trois états, par compare-échange (`Gates`).
    OneWord,
    /// Le protocole à deux atomiques du plan : le gestionnaire baisse
    /// « armé » et signale s'il était levé, sinon lève « en attente » ;
    /// l'acquittement relève « armé », puis signale si « en attente » était
    /// levé.
    TwoAtomics,
    /// Le même, l'acquittement lisant « en attente » avant de relever
    /// « armé » (ordre inversé).
    TwoAtomicsInverted,
}

/// Périphérique (fil 0) et serveur (fil 1) : le serveur attend un signal
/// (compté dans `SIGNALS`, qui doit valoir 1 quand il le prend : jamais deux
/// signaux sans acquittement entre eux), puis acquitte.
struct HandlerAck(Protocol);

impl Model for HandlerAck {
    type Local = Local;
    fn threads(&self) -> usize {
        2
    }
    fn memory(&self) -> Vec<u64> {
        vec![GATE_ARMED, 0, 1, 0]
    }
    fn start(&self, i: usize) -> Local {
        Local {
            pc: 0,
            seen: 0,
            left: if i == 0 { INTERRUPTS } else { 0 },
            bad: false,
        }
    }
    fn op(&self, i: usize, l: &Local) -> Op {
        let two = self.0 != Protocol::OneWord;
        match (i, l.pc) {
            (0, 0) if l.left == 0 => Op::Done,
            (0, 0) if two => Op::Swap(ARMED, 0),
            (0, 0) => Op::Load(GATE),
            (0, 1) => Op::Cas(GATE, l.seen, gate_fire(l.seen).0),
            (0, 2) => Op::FetchAdd(SIGNALS, 1),
            (0, 3) => Op::Store(PENDING, 1),
            (1, 0) => Op::AwaitNonZero(SIGNALS),
            (1, 1) => Op::Swap(SIGNALS, 0),
            (1, 2) => match self.0 {
                Protocol::OneWord => Op::Load(GATE),
                Protocol::TwoAtomics => Op::Store(ARMED, 1),
                Protocol::TwoAtomicsInverted => Op::Swap(PENDING, 0),
            },
            (1, 3) => match self.0 {
                Protocol::OneWord => Op::Cas(GATE, l.seen, gate_ack(l.seen).0),
                Protocol::TwoAtomics => Op::Swap(PENDING, 0),
                Protocol::TwoAtomicsInverted => Op::Store(ARMED, 1),
            },
            (1, 4) => Op::FetchAdd(SIGNALS, 1),
            _ => Op::Done,
        }
    }
    fn advance(&self, i: usize, l: &mut Local, value: u64) {
        let two = self.0 != Protocol::OneWord;
        l.pc = match (i, l.pc) {
            // Gestionnaire.
            (0, 0) if two => {
                if value == 1 {
                    2
                } else {
                    3
                }
            }
            (0, 0) => {
                l.seen = value;
                1
            }
            (0, 1) if value != l.seen => {
                l.seen = value;
                1
            }
            (0, 1) if gate_fire(l.seen).1 => 2,
            (0, 1..=3) => {
                l.left -= 1;
                0
            }
            // Serveur.
            (1, 0) => 1,
            (1, 1) => {
                l.bad |= value != 1;
                2
            }
            (1, 2) => {
                l.seen = value;
                3
            }
            (1, 3) => match self.0 {
                Protocol::OneWord if value != l.seen => {
                    l.seen = value;
                    3
                }
                Protocol::OneWord if gate_ack(l.seen).1 => 4,
                Protocol::TwoAtomics if value == 1 => 4,
                Protocol::TwoAtomicsInverted if l.seen == 1 => 4,
                _ => 0,
            },
            // (1, 4) : signal refait par l'acquittement, attendre le suivant.
            _ => 0,
        };
    }
    fn invariant(&self, m: &[u64], locals: &[Local]) -> Result<(), String> {
        if m[SIGNALS] > 1 || locals[1].bad {
            return Err("two signals without an ack between them".into());
        }
        Ok(())
    }
    fn may_rest(&self, i: usize, l: &Local) -> bool {
        i == 1 && l.pc == 0
    }
    fn at_end(&self, m: &[u64], _: &[Local]) -> Result<(), String> {
        let quiet = match self.0 {
            Protocol::OneWord => m[GATE] == GATE_ARMED,
            _ => m[ARMED] == 1 && m[PENDING] == 0,
        };
        if !quiet || m[SIGNALS] != 0 {
            return Err(format!("interrupt lost: {m:?}"));
        }
        Ok(())
    }
}

/// Nombre exact d'états atteints et d'états de fin, figés (relecture
/// finale du jalon 1.6, M5) : un modèle qui s'appauvrirait (un pas
/// manquant, une interruption de moins) change ces nombres et est vu.
/// Sous Miri, deux interruptions au lieu de trois.
fn expect_stats(stats: basalte_interleave::Stats, host: (usize, usize), miri: (usize, usize)) {
    let want = if cfg!(miri) { miri } else { host };
    assert_eq!((stats.states, stats.ends), want, "{stats:?}");
}

/// Porte d'un mot : aucune interruption perdue, un signal par
/// acquittement (`at_end`, `invariant`), dans tous les entrelacements.
/// L'exploration en x86-TSO est gardée comme preuve qu'elle n'ajoute rien
/// ici : le modèle 1 n'a que des compare-échanges (verrouillés, ils
/// vident le tampon d'écriture), et TSO atteint exactement les mêmes
/// états que SC ; elle tomberait en défaut si une écriture simple y
/// entrait.
#[test]
fn the_one_word_gate_loses_no_interrupt_and_signals_once_per_ack() {
    for memory in [Memory::Sc, Memory::Tso] {
        let stats = explore(&HandlerAck(Protocol::OneWord), memory, LIMIT)
            .unwrap_or_else(|f| panic!("{memory:?} {f:?}"));
        expect_stats(stats, (84, 3), (31, 2));
    }
}

#[test]
fn the_two_atomics_of_the_plan_are_rejected_in_both_orders() {
    for memory in [Memory::Sc, Memory::Tso] {
        for p in [Protocol::TwoAtomics, Protocol::TwoAtomicsInverted] {
            let err = explore(&HandlerAck(p), memory, LIMIT).unwrap_err();
            assert!(
                !matches!(err.what, Fault::TooManyStates(_)),
                "{memory:?} {p:?} {err:?}"
            );
        }
    }
}

// ---- Modèle 2 : réveil différé contre l'attente ----

/// Mots du modèle 2.
const SERVED: usize = 1;
const LOCK: usize = 2;
const WAITING: usize = 3;
const WOKEN: usize = 4;
const BITS: usize = 5;

/// Variantes du modèle 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    /// Le code du noyau.
    Kernel,
    /// Le gestionnaire marque le vecteur servi avant de passer la porte
    /// (ordre des deux atomiques inversé) : signal sans porte.
    MarkFirst,
    /// L'attente rend le verrou avant de se déclarer endormie : une
    /// interruption entre le contrôle et le sommeil est perdue.
    SleepUnlocked,
}

/// Gestionnaire (fil 0 : porte, puis masque des vecteurs servis), réveil
/// différé (fil 1 : à la sortie de l'interruption, sous le verrou, signale
/// la notification — réveille le fil qui attend, ou ajoute aux bits) et
/// serveur (fil 2 : sous le verrou, prend les bits ou s'endort ; après un
/// signal, aucun autre ne doit être là avant son acquittement ; puis
/// acquitte, et un acquittement qui signale marque le vecteur servi).
/// Bits comptés (`fetch_add`) pour voir deux signaux qu'un `fetch_or`
/// fondrait.
struct DeferredWake(Wake);

impl Model for DeferredWake {
    type Local = Local;
    fn threads(&self) -> usize {
        3
    }
    fn memory(&self) -> Vec<u64> {
        vec![GATE_ARMED, 0, 0, 0, 0, 0]
    }
    fn start(&self, i: usize) -> Local {
        Local {
            pc: 0,
            seen: 0,
            left: if i == 0 { INTERRUPTS } else { 0 },
            bad: false,
        }
    }
    fn op(&self, i: usize, l: &Local) -> Op {
        let first = self.0 == Wake::MarkFirst;
        let unlocked = self.0 == Wake::SleepUnlocked;
        match (i, l.pc) {
            // Gestionnaire.
            (0, 0) if l.left == 0 => Op::Done,
            (0, 0) if first => Op::FetchOr(SERVED, 1),
            (0, 0) => Op::Load(GATE),
            (0, 1) => Op::Load(GATE),
            (0, 2) => Op::Cas(GATE, l.seen, gate_fire(l.seen).0),
            (0, 3) => Op::FetchOr(SERVED, 1),
            // Réveil différé.
            (1, 0) => Op::AwaitNonZero(SERVED),
            (1, 1) => Op::Cas(LOCK, 0, 1),
            (1, 2) => Op::Swap(SERVED, 0),
            (1, 3) => Op::Load(WAITING),
            (1, 4) => Op::Store(WAITING, 0),
            (1, 5) => Op::FetchAdd(WOKEN, 1),
            (1, 6) => Op::FetchAdd(BITS, 1),
            (1, 7) => Op::Store(LOCK, 0),
            // Serveur.
            (2, 0 | 8) => Op::Cas(LOCK, 0, 1),
            (2, 1 | 9) => Op::Swap(BITS, 0),
            (2, 2) if unlocked => Op::Store(LOCK, 0),
            (2, 2) => Op::Store(WAITING, 1),
            (2, 3) if unlocked => Op::Store(WAITING, 1),
            (2, 3) | (2, 10) => Op::Store(LOCK, 0),
            (2, 4) => Op::AwaitNonZero(WOKEN),
            (2, 5) => Op::Swap(WOKEN, 0),
            (2, 11) => Op::Load(GATE),
            (2, 12) => Op::Cas(GATE, l.seen, gate_ack(l.seen).0),
            (2, 13) => Op::FetchOr(SERVED, 1),
            _ => Op::Done,
        }
    }
    fn advance(&self, i: usize, l: &mut Local, value: u64) {
        let first = self.0 == Wake::MarkFirst;
        l.pc = match (i, l.pc) {
            (0, 0) if first => 1,
            (0, 0 | 1) => {
                l.seen = value;
                2
            }
            (0, 2) if value != l.seen => {
                l.seen = value;
                2
            }
            (0, 2) if gate_fire(l.seen).1 && !first => 3,
            (0, 2 | 3) => {
                l.left -= 1;
                0
            }
            (1, 1) if value != 0 => 1,
            (1, 2) if value == 0 => 7,
            (1, 3) if value == 0 => 6,
            (1, 5 | 6) => 7,
            (1, 7) => 0,
            (2, 0 | 8) if value != 0 => l.pc,
            (2, 1) if value != 0 => {
                // Bits pris sous le verrou : un signal, un seul.
                l.bad |= value != 1;
                10
            }
            (2, 5) => {
                l.bad |= value != 1;
                8
            }
            (2, 9) => {
                // Après un signal et avant l'acquittement : rien de plus.
                l.bad |= value != 0;
                10
            }
            (2, 10) => 11,
            (2, 11) => {
                l.seen = value;
                12
            }
            (2, 12) if value != l.seen => {
                l.seen = value;
                12
            }
            (2, 12) if gate_ack(l.seen).1 => 13,
            (2, 12 | 13) => 0,
            (_, pc) => pc + 1,
        };
    }
    fn invariant(&self, _: &[u64], locals: &[Local]) -> Result<(), String> {
        if locals[2].bad {
            return Err("two signals without an ack between them".into());
        }
        Ok(())
    }
    fn may_rest(&self, i: usize, l: &Local) -> bool {
        (i == 1 && l.pc == 0) || (i == 2 && l.pc == 4)
    }
    fn at_end(&self, m: &[u64], _: &[Local]) -> Result<(), String> {
        if m[GATE] != GATE_ARMED || m[SERVED] != 0 || m[BITS] != 0 || m[WOKEN] != 0 {
            return Err(format!("wake-up lost: {m:?}"));
        }
        Ok(())
    }
}

#[test]
fn the_deferred_wake_loses_no_wake_up_and_signals_once_per_ack() {
    for memory in [Memory::Sc, Memory::Tso] {
        let stats = explore(&DeferredWake(Wake::Kernel), memory, LIMIT)
            .unwrap_or_else(|f| panic!("{memory:?} {f:?}"));
        // TSO ajoute ici des états (écritures simples sous le verrou).
        match memory {
            Memory::Sc => expect_stats(stats, (538, 3), (197, 2)),
            Memory::Tso => expect_stats(stats, (783, 3), (290, 2)),
        }
    }
}

#[test]
fn marking_before_the_gate_is_rejected() {
    // Le signal part sans la porte : il précède l'état qui l'autorise
    // (porte laissée signalée sans rien à acquitter, ou deux signaux).
    for memory in [Memory::Sc, Memory::Tso] {
        let err = explore(&DeferredWake(Wake::MarkFirst), memory, LIMIT).unwrap_err();
        assert!(
            matches!(err.what, Fault::Invariant(_) | Fault::End(_)),
            "{memory:?} {err:?}"
        );
    }
}

#[test]
fn sleeping_after_the_lock_is_released_loses_a_wake_up_and_is_rejected() {
    for memory in [Memory::Sc, Memory::Tso] {
        let err = explore(&DeferredWake(Wake::SleepUnlocked), memory, LIMIT).unwrap_err();
        assert!(matches!(err.what, Fault::End(_)), "{memory:?} {err:?}");
    }
}
