//! Chaque preuve est accompagnée d'un protocole erroné. Une limite
//! d'exploration atteinte ne vaut jamais un contre-exemple.
use std::{string::String, vec, vec::Vec};

use basalte_interleave::{Fault, Memory, Model, Op, explore};

fn prove(good: impl Model, bad: impl Model, counts: [(usize, usize); 2]) {
    for (memory, counts) in [Memory::Sc, Memory::Tso].into_iter().zip(counts) {
        let stats = explore(&good, memory, 20_000).unwrap_or_else(|e| panic!("{memory:?}: {e:?}"));
        assert_eq!((stats.states, stats.ends), counts);
        let err = explore(&bad, memory, 20_000).unwrap_err();
        assert!(!matches!(err.what, Fault::TooManyStates(_)));
    }
}

/// Verrou sans file (0.17.3) : lire jusqu'à le voir libre, puis le
/// prendre par compare-échange ; rendu par une écriture. Le protocole
/// erroné prend par une simple écriture après la lecture.
struct Lock(bool);

impl Model for Lock {
    type Local = u8;
    fn threads(&self) -> usize {
        3
    }
    fn memory(&self) -> Vec<u64> {
        vec![0; 2]
    }
    fn start(&self, _: usize) -> u8 {
        0
    }
    fn op(&self, _: usize, &step: &u8) -> Op {
        match step {
            0 => Op::Load(0),
            1 if self.0 => Op::Cas(0, 0, 1),
            1 => Op::Store(0, 1),
            2 => Op::FetchAdd(1, 1),
            3 => Op::Store(0, 0),
            _ => Op::Done,
        }
    }
    fn advance(&self, _: usize, step: &mut u8, v: u64) {
        *step = match *step {
            // Vu pris : relire ; perdu au compare-échange : recommencer.
            0 | 1 if v != 0 => 0,
            s => s + 1,
        };
    }
    fn invariant(&self, _: &[u64], locals: &[u8]) -> Result<(), String> {
        if locals.iter().filter(|&&s| matches!(s, 2 | 3)).count() > 1 {
            return Err("double entrée".into());
        }
        Ok(())
    }
    fn at_end(&self, m: &[u64], _: &[u8]) -> Result<(), String> {
        if m != [0, 3] {
            return Err("entrée perdue ou verrou gardé".into());
        }
        Ok(())
    }
}

#[test]
fn the_flag_admits_one_core_at_a_time() {
    prove(Lock(true), Lock(false), [(81, 1), (108, 1)]);
}

/// Publication dans des cases distinctes avant de lever le bit du cœur.
/// Deux annonces simultanées : le dernier ne doit pas écraser le premier.
struct Announce(bool);
impl Model for Announce {
    type Local = (u8, u64);
    fn threads(&self) -> usize {
        2
    }
    fn memory(&self) -> Vec<u64> {
        vec![0; 3]
    }
    fn start(&self, _: usize) -> Self::Local {
        (0, 0)
    }
    fn op(&self, i: usize, &(step, seen): &Self::Local) -> Op {
        match step {
            0 => Op::Store(i, 1),
            1 if self.0 => Op::FetchOr(2, 1 << i),
            1 => Op::Load(2),
            2 => Op::Store(2, seen | (1 << i)),
            _ => Op::Done,
        }
    }
    fn advance(&self, _: usize, l: &mut Self::Local, v: u64) {
        l.0 = if l.0 == 1 && self.0 { 3 } else { l.0 + 1 };
        l.1 = v;
    }
    fn invariant(&self, m: &[u64], _: &[Self::Local]) -> Result<(), String> {
        if (m[0] | m[1] << 1) & m[2] != m[2] {
            return Err("annonce avant préparation".into());
        }
        Ok(())
    }
    fn at_end(&self, m: &[u64], _: &[Self::Local]) -> Result<(), String> {
        if m[2] != 3 {
            return Err("annonce perdue".into());
        }
        Ok(())
    }
}

#[test]
fn all_cores_publish_before_their_online_bit() {
    prove(Announce(true), Announce(false), [(10, 2), (17, 2)]);
}
