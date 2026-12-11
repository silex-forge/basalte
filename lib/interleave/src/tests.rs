//! Tests de l'explorateur sur des modèles classiques : Peterson (juste en
//! cohérence séquentielle, faux en TSO, juste en TSO avec `mfence`), les
//! tests décisifs « tampon d'écritures » et « passage de message »,
//! interblocage, borne d'états.

use super::*;

/// Peterson à deux fils : `flag[i] = 1 ; turn = j ; attendre !flag[j] ||
/// turn != j ; section critique ; flag[i] = 0`. Mots : 0 et 1 les drapeaux,
/// 2 le tour. Avec `fence`, un `mfence` après les deux écritures (avant
/// les lectures).
struct Peterson {
    fence: bool,
}

/// Compteur de programme d'un fil de Peterson.
const CRITICAL: u8 = 5;

impl Model for Peterson {
    type Local = u8;
    fn threads(&self) -> usize {
        2
    }
    fn memory(&self) -> Vec<u64> {
        vec![0, 0, 0]
    }
    fn start(&self, _: usize) -> u8 {
        0
    }
    fn op(&self, i: usize, pc: &u8) -> Op {
        let j = 1 - i;
        match *pc {
            0 => Op::Store(i, 1),
            1 => Op::Store(2, j as u64),
            2 if self.fence => Op::Fence,
            // Sans barrière : un pas sans effet (lecture du tour).
            2 => Op::Load(2),
            3 => Op::Load(j),
            4 => Op::Load(2),
            CRITICAL => Op::Store(i, 0),
            _ => Op::Done,
        }
    }
    fn advance(&self, i: usize, pc: &mut u8, value: u64) {
        let j = (1 - i) as u64;
        *pc = match *pc {
            3 if value == 0 => CRITICAL,
            4 if value != j => CRITICAL,
            4 => 3,
            p => p + 1,
        };
    }
    fn invariant(&self, _: &[u64], locals: &[u8]) -> Result<(), String> {
        if locals.iter().all(|&pc| pc == CRITICAL) {
            return Err("both threads in the critical section".into());
        }
        Ok(())
    }
}

#[test]
fn peterson_is_correct_under_sequential_consistency() {
    let stats = explore(&Peterson { fence: false }, Memory::Sc, 10_000).unwrap();
    assert!(stats.states > 10 && stats.ends > 0, "{stats:?}");
}

#[test]
fn peterson_breaks_under_tso_and_the_trace_shows_it() {
    let err = explore(&Peterson { fence: false }, Memory::Tso, 100_000).unwrap_err();
    assert!(matches!(err.what, Fault::Invariant(_)), "{err:?}");
    // La trace mène de l'état de départ à l'état fautif : les deux fils
    // ont levé leur drapeau.
    assert!(err.trace.contains(&Step::Run(0, Op::Store(0, 1))));
    assert!(err.trace.contains(&Step::Run(1, Op::Store(1, 1))));
}

#[test]
fn peterson_with_a_fence_is_correct_under_tso() {
    explore(&Peterson { fence: true }, Memory::Tso, 100_000).unwrap();
}

/// Test décisif « tampon d'écritures » : `x = 1 ; r0 = y` contre `y = 1 ;
/// r1 = x`. En cohérence séquentielle, jamais `r0 == r1 == 0`.
struct StoreBuffering;

impl Model for StoreBuffering {
    /// (compteur de programme, valeur lue).
    type Local = (u8, u64);
    fn threads(&self) -> usize {
        2
    }
    fn memory(&self) -> Vec<u64> {
        vec![0, 0]
    }
    fn start(&self, _: usize) -> (u8, u64) {
        (0, 9)
    }
    fn op(&self, i: usize, l: &(u8, u64)) -> Op {
        match l.0 {
            0 => Op::Store(i, 1),
            1 => Op::Load(1 - i),
            _ => Op::Done,
        }
    }
    fn advance(&self, _: usize, l: &mut (u8, u64), value: u64) {
        if l.0 == 1 {
            l.1 = value;
        }
        l.0 += 1;
    }
    fn at_end(&self, _: &[u64], locals: &[(u8, u64)]) -> Result<(), String> {
        if locals[0].1 == 0 && locals[1].1 == 0 {
            return Err("r0 == r1 == 0".into());
        }
        Ok(())
    }
}

#[test]
fn store_buffering_is_seen_only_under_tso() {
    explore(&StoreBuffering, Memory::Sc, 1_000).unwrap();
    let err = explore(&StoreBuffering, Memory::Tso, 1_000).unwrap_err();
    assert_eq!(err.what, Fault::End("r0 == r1 == 0".into()));
}

/// Passage de message : `data = 1 ; flag = 1` contre `attendre flag ; r =
/// data`. TSO garde l'ordre des écritures : `r == 1` dans les deux modèles.
/// Avec `swapped`, le producteur écrit le drapeau d'abord : faux partout.
struct MessagePassing {
    swapped: bool,
}

impl Model for MessagePassing {
    type Local = (u8, u64);
    fn threads(&self) -> usize {
        2
    }
    fn memory(&self) -> Vec<u64> {
        vec![0, 0]
    }
    fn start(&self, _: usize) -> (u8, u64) {
        (0, 9)
    }
    fn op(&self, i: usize, l: &(u8, u64)) -> Op {
        let (data, flag) = if self.swapped { (1, 0) } else { (0, 1) };
        match (i, l.0) {
            (0, 0) => Op::Store(data, 1),
            (0, 1) => Op::Store(flag, 1),
            (1, 0) => Op::AwaitNonZero(1),
            (1, 1) => Op::Load(0),
            _ => Op::Done,
        }
    }
    fn advance(&self, i: usize, l: &mut (u8, u64), value: u64) {
        if i == 1 && l.0 == 1 {
            l.1 = value;
        }
        l.0 += 1;
    }
    fn at_end(&self, _: &[u64], locals: &[(u8, u64)]) -> Result<(), String> {
        if locals[1].1 != 1 {
            return Err("message seen before its data".into());
        }
        Ok(())
    }
}

#[test]
fn message_passing_keeps_the_store_order_under_tso() {
    for memory in [Memory::Sc, Memory::Tso] {
        explore(&MessagePassing { swapped: false }, memory, 1_000).unwrap();
        let err = explore(&MessagePassing { swapped: true }, memory, 1_000).unwrap_err();
        assert!(matches!(err.what, Fault::End(_)), "{memory:?} {err:?}");
    }
}

/// Deux fils qui s'attendent l'un l'autre avant de lever leur mot.
struct Deadlock;

impl Model for Deadlock {
    type Local = u8;
    fn threads(&self) -> usize {
        2
    }
    fn memory(&self) -> Vec<u64> {
        vec![0, 0]
    }
    fn start(&self, _: usize) -> u8 {
        0
    }
    fn op(&self, i: usize, pc: &u8) -> Op {
        match *pc {
            0 => Op::AwaitNonZero(1 - i),
            1 => Op::Store(i, 1),
            _ => Op::Done,
        }
    }
    fn advance(&self, _: usize, pc: &mut u8, _: u64) {
        *pc += 1;
    }
}

#[test]
fn a_deadlock_is_found_with_every_blocked_thread() {
    let err = explore(&Deadlock, Memory::Sc, 100).unwrap_err();
    assert_eq!(err.what, Fault::Deadlock(vec![0, 1]));
    assert!(err.trace.is_empty());
}

/// Un fil qui attend un mot que personne ne lève, mais qui en a le droit :
/// pas d'interblocage.
struct Resting;

impl Model for Resting {
    type Local = u8;
    fn threads(&self) -> usize {
        1
    }
    fn memory(&self) -> Vec<u64> {
        vec![0]
    }
    fn start(&self, _: usize) -> u8 {
        0
    }
    fn op(&self, _: usize, _: &u8) -> Op {
        Op::AwaitNonZero(0)
    }
    fn advance(&self, _: usize, _: &mut u8, _: u64) {}
    fn may_rest(&self, _: usize, _: &u8) -> bool {
        true
    }
}

#[test]
fn a_thread_allowed_to_rest_is_no_deadlock() {
    assert_eq!(
        explore(&Resting, Memory::Tso, 10),
        Ok(Stats { states: 1, ends: 1 })
    );
}

#[test]
fn the_state_bound_stops_an_exploration() {
    let err = explore(&Peterson { fence: true }, Memory::Tso, 5).unwrap_err();
    assert_eq!(err.what, Fault::TooManyStates(5));
}

/// Opérations verrouillées : chacune rend l'ancienne valeur, écrit la
/// nouvelle, et vide d'abord le tampon du fil (sinon `Load` du second fil
/// pourrait voir 0 après le `Swap`).
struct Locked;

impl Model for Locked {
    type Local = (u8, u64);
    fn threads(&self) -> usize {
        2
    }
    fn memory(&self) -> Vec<u64> {
        vec![0, 0]
    }
    fn start(&self, _: usize) -> (u8, u64) {
        (0, 0)
    }
    fn op(&self, i: usize, l: &(u8, u64)) -> Op {
        match (i, l.0) {
            (0, 0) => Op::Store(0, 7),
            (0, 1) => Op::Swap(1, 1),
            (0, 2) => Op::FetchOr(1, 2),
            (0, 3) => Op::FetchAdd(1, 4),
            (0, 4) => Op::Cas(1, 7, 8),
            (0, 5) => Op::Cas(1, 0, 9),
            (1, 0) => Op::AwaitNonZero(1),
            (1, 1) => Op::Load(0),
            _ => Op::Done,
        }
    }
    fn advance(&self, i: usize, l: &mut (u8, u64), value: u64) {
        // Fil 0 : somme pondérée des anciennes valeurs ; fil 1 : valeur lue.
        if i == 0 {
            l.1 = l.1 * 16 + value;
        } else if l.0 == 1 {
            l.1 = value;
        }
        l.0 += 1;
    }
    fn at_end(&self, memory: &[u64], locals: &[(u8, u64)]) -> Result<(), String> {
        // Anciennes valeurs : 0 (store), 0 (swap), 1 (or), 3 (add), 7 (cas
        // réussi), 8 (cas manqué) ; mot final 8.
        if locals[0].1 != 0x1378 || memory[1] != 8 || locals[1].1 != 7 {
            return Err(format!("{locals:?} {memory:?}"));
        }
        Ok(())
    }
}

#[test]
fn locked_operations_return_the_old_value_and_drain_the_buffer() {
    for memory in [Memory::Sc, Memory::Tso] {
        explore(&Locked, memory, 1_000).unwrap();
    }
}

/// Un fil écrit 1 puis 2 dans le mot 0 et le relit ; un second fil écrit
/// 7 dans le mot 1 (d'autres entrelacements). La lecture voit toujours la
/// dernière écriture du fil, même encore en tampon (transmission du
/// tampon, la plus récente d'abord) : local = (compteur, valeur lue).
struct OwnStores;

impl Model for OwnStores {
    type Local = (u8, u64);
    fn threads(&self) -> usize {
        2
    }
    fn memory(&self) -> Vec<u64> {
        vec![0, 0]
    }
    fn start(&self, _: usize) -> (u8, u64) {
        (0, 0)
    }
    fn op(&self, i: usize, l: &(u8, u64)) -> Op {
        match (i, l.0) {
            (0, 0) => Op::Store(0, 1),
            (0, 1) => Op::Store(0, 2),
            (0, 2) => Op::Load(0),
            (1, 0) => Op::Store(1, 7),
            _ => Op::Done,
        }
    }
    fn advance(&self, i: usize, l: &mut (u8, u64), value: u64) {
        if (i, l.0) == (0, 2) {
            l.1 = value;
        }
        l.0 += 1;
    }
    fn invariant(&self, _: &[u64], locals: &[(u8, u64)]) -> Result<(), String> {
        match locals[0] {
            (3, v) if v != 2 => Err(format!("own store not seen: read {v}")),
            _ => Ok(()),
        }
    }
}

#[test]
fn a_thread_reads_its_own_latest_store_even_while_buffered() {
    for memory in [Memory::Sc, Memory::Tso] {
        let stats = explore(&OwnStores, memory, 10_000).unwrap();
        assert!(stats.ends >= 1);
    }
}
