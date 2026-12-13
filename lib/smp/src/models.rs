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

struct Lock(bool);
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Client {
    step: u8,
    ticket: u64,
    order: u64,
}

impl Model for Lock {
    type Local = Client;
    fn threads(&self) -> usize {
        2
    }
    fn memory(&self) -> Vec<u64> {
        vec![0; 3]
    }
    fn start(&self, _: usize) -> Client {
        Client::default()
    }
    fn op(&self, _: usize, c: &Client) -> Op {
        match c.step {
            0 if self.0 => Op::FetchAdd(0, 1),
            0 => Op::Load(0),
            1 => Op::Store(0, c.ticket + 1),
            2 => Op::Load(1),
            3 => Op::FetchAdd(2, 1),
            4 => Op::Store(1, c.ticket + 1),
            _ => Op::Done,
        }
    }
    fn advance(&self, _: usize, c: &mut Client, v: u64) {
        match c.step {
            0 => {
                c.ticket = v;
                c.step = u8::from(self.0);
            }
            2 if v != c.ticket => return,
            3 => c.order = v,
            _ => {}
        }
        c.step += 1;
    }
    fn invariant(&self, _: &[u64], locals: &[Client]) -> Result<(), String> {
        if locals.iter().filter(|c| matches!(c.step, 3 | 4)).count() > 1 {
            return Err("double entrée".into());
        }
        if locals.iter().any(|c| c.step >= 4 && c.order != c.ticket) {
            return Err("ordre des tickets inversé".into());
        }
        Ok(())
    }
    fn at_end(&self, m: &[u64], _: &[Client]) -> Result<(), String> {
        if m != [2, 2, 2] {
            return Err("ticket perdu".into());
        }
        Ok(())
    }
}

#[test]
fn tickets_admit_one_core_at_a_time_in_fifo_order() {
    prove(Lock(true), Lock(false), [(23, 2), (29, 2)]);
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
