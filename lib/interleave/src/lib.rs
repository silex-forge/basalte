//! Explorateur exhaustif d'entrelacements (jalon 1.6), pour prouver des
//! protocoles concurrents écrits comme modèles en pas atomiques : chaque fil
//! est une machine à états qui annonce sa prochaine opération sur une
//! mémoire partagée de mots ; l'explorateur parcourt en profondeur **tous**
//! les ordres possibles de ces opérations (états déjà vus sautés), vérifie
//! un invariant à chaque état, détecte les interblocages (aucun pas possible,
//! un fil bloqué que le modèle n'autorise pas à finir ainsi) et contrôle une
//! condition de fin.
//!
//! Deux modèles de mémoire : cohérence séquentielle ([`Memory::Sc`]) et
//! **x86-TSO** ([`Memory::Tso`]) : un tampon d'écritures FIFO par fil, vidé
//! d'un mot à tout pas, lu d'abord par son propre fil, vidé d'office avant
//! une opération verrouillée ou `mfence`. Le modèle faible de C11 (et donc
//! d'aarch64) n'est pas exploré : un portage devra refaire ces preuves.
//!
//! Dépendance de développement seulement ; pas de `loom` (aucune dépendance
//! tierce dans l'arbre), pas d'`unsafe`.
#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::fmt::Debug;
use std::hash::Hash;

/// Prochaine opération d'un fil.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    /// Lecture du mot (rend sa valeur vue par le fil).
    Load(usize),
    /// Écriture (rend 0). En TSO : dans le tampon du fil.
    Store(usize, u64),
    /// Échange verrouillé (rend l'ancienne valeur).
    Swap(usize, u64),
    /// `fetch_or` verrouillé (rend l'ancienne valeur).
    FetchOr(usize, u64),
    /// `fetch_add` verrouillé, modulo 2⁶⁴ (rend l'ancienne valeur).
    FetchAdd(usize, u64),
    /// Compare-échange verrouillé `(mot, attendu, nouveau)` : écrit si la
    /// valeur est l'attendue ; rend l'ancienne valeur.
    Cas(usize, u64, u64),
    /// `mfence` (rend 0).
    Fence,
    /// Attente : le pas n'est possible que si le mot vu est non nul (un fil
    /// endormi que seul un autre fil réveille) ; rend sa valeur.
    AwaitNonZero(usize),
    /// Le fil a fini : plus aucun pas.
    Done,
}

/// Modèle de mémoire exploré.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Memory {
    /// Cohérence séquentielle : chaque écriture est vue de tous aussitôt.
    Sc,
    /// x86-TSO : tampon d'écritures FIFO par fil.
    Tso,
}

/// Un protocole concurrent, fil par fil.
pub trait Model {
    /// État local d'un fil (compteur de programme et valeurs lues).
    type Local: Clone + Eq + Hash + Debug;

    /// Nombre de fils.
    fn threads(&self) -> usize;
    /// Mémoire partagée au départ.
    fn memory(&self) -> Vec<u64>;
    /// État local du fil `thread` au départ.
    fn start(&self, thread: usize) -> Self::Local;
    /// Prochaine opération du fil `thread` dans l'état `local`.
    fn op(&self, thread: usize, local: &Self::Local) -> Op;
    /// Le fil `thread` a fait son opération, qui a rendu `value`.
    fn advance(&self, thread: usize, local: &mut Self::Local, value: u64);
    /// Invariant vérifié à chaque état atteint (mémoire globale, tampons
    /// non compris).
    fn invariant(&self, _memory: &[u64], _locals: &[Self::Local]) -> Result<(), String> {
        Ok(())
    }
    /// Le fil `thread`, bloqué dans `local` quand plus rien ne peut avancer,
    /// a-t-il le droit de finir ainsi (serveur qui attend toujours) ? Sinon
    /// c'est un interblocage, ou un réveil perdu.
    fn may_rest(&self, _thread: usize, _local: &Self::Local) -> bool {
        false
    }
    /// Condition de fin, contrôlée dans chaque état où plus aucun pas n'est
    /// possible (tampons vides).
    fn at_end(&self, _memory: &[u64], _locals: &[Self::Local]) -> Result<(), String> {
        Ok(())
    }
}

/// Un pas d'une trace : un fil fait son opération, ou vide le plus ancien
/// mot de son tampon (TSO).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Run(usize, Op),
    Flush(usize),
}

/// Ce qui a été trouvé faux, avec la trace qui y mène depuis le départ.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub what: Fault,
    pub trace: Vec<Step>,
}

/// Nature d'un échec.
#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    /// L'invariant est faux.
    Invariant(String),
    /// Plus aucun pas possible, des fils bloqués sans droit de finir ainsi.
    Deadlock(Vec<usize>),
    /// La condition de fin est fausse.
    End(String),
    /// Plus d'états que la borne donnée : exploration non conclue.
    TooManyStates(usize),
}

/// Bilan d'une exploration réussie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// États distincts atteints.
    pub states: usize,
    /// États de fin (aucun pas possible) atteints.
    pub ends: usize,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct State<L> {
    memory: Vec<u64>,
    locals: Vec<L>,
    buffers: Vec<VecDeque<(usize, u64)>>,
}

impl<L> State<L> {
    /// Valeur du mot `at` vue par le fil `thread` : son écriture la plus
    /// récente encore en tampon, sinon la mémoire.
    fn seen(&self, thread: usize, at: usize) -> u64 {
        self.buffers[thread]
            .iter()
            .rev()
            .find(|&&(a, _)| a == at)
            .map_or(self.memory[at], |&(_, v)| v)
    }
}

/// Explore tous les entrelacements de `model` dans le modèle de mémoire
/// `memory`, au plus `limit` états distincts.
pub fn explore<M: Model>(model: &M, memory: Memory, limit: usize) -> Result<Stats, Failure> {
    let n = model.threads();
    let start = State {
        memory: model.memory(),
        locals: (0..n).map(|i| model.start(i)).collect(),
        buffers: vec![VecDeque::new(); n],
    };
    // États vus : indice, et (parent, pas) pour refaire la trace.
    let mut seen: HashMap<State<M::Local>, usize> = HashMap::new();
    let mut parents: Vec<Option<(usize, Step)>> = Vec::new();
    let trace = |parents: &[Option<(usize, Step)>], mut at: usize| {
        let mut steps = Vec::new();
        while let Some((p, s)) = parents[at] {
            steps.push(s);
            at = p;
        }
        steps.reverse();
        steps
    };
    let fail = |parents: &[Option<(usize, Step)>], at, what| Failure {
        what,
        trace: trace(parents, at),
    };
    if let Err(e) = model.invariant(&start.memory, &start.locals) {
        return Err(Failure {
            what: Fault::Invariant(e),
            trace: Vec::new(),
        });
    }
    seen.insert(start.clone(), 0);
    parents.push(None);
    let mut stack = vec![(start, 0usize)];
    let mut ends = 0;
    while let Some((state, at)) = stack.pop() {
        let mut moved = false;
        for (step, next) in successors(model, memory, &state) {
            moved = true;
            if seen.contains_key(&next) {
                continue;
            }
            let id = parents.len();
            if id >= limit {
                return Err(fail(&parents, at, Fault::TooManyStates(limit)));
            }
            parents.push(Some((at, step)));
            if let Err(e) = model.invariant(&next.memory, &next.locals) {
                return Err(fail(&parents, id, Fault::Invariant(e)));
            }
            seen.insert(next.clone(), id);
            stack.push((next, id));
        }
        if moved {
            continue;
        }
        ends += 1;
        let blocked: Vec<usize> = (0..n)
            .filter(|&i| {
                model.op(i, &state.locals[i]) != Op::Done && !model.may_rest(i, &state.locals[i])
            })
            .collect();
        if !blocked.is_empty() {
            return Err(fail(&parents, at, Fault::Deadlock(blocked)));
        }
        if let Err(e) = model.at_end(&state.memory, &state.locals) {
            return Err(fail(&parents, at, Fault::End(e)));
        }
    }
    Ok(Stats {
        states: parents.len(),
        ends,
    })
}

/// Pas possibles depuis `s` et l'état atteint par chacun.
fn successors<M: Model>(
    model: &M,
    memory: Memory,
    s: &State<M::Local>,
) -> Vec<(Step, State<M::Local>)> {
    let mut out = Vec::new();
    for i in 0..s.locals.len() {
        let op = model.op(i, &s.locals[i]);
        let empty = s.buffers[i].is_empty();
        let mut next = s.clone();
        let value = match op {
            Op::Done => continue,
            Op::Load(a) => s.seen(i, a),
            Op::AwaitNonZero(a) => match s.seen(i, a) {
                0 => continue,
                v => v,
            },
            Op::Store(a, v) => {
                match memory {
                    Memory::Sc => next.memory[a] = v,
                    Memory::Tso => next.buffers[i].push_back((a, v)),
                }
                0
            }
            // Opérations verrouillées et `mfence` : le tampon du fil doit
            // être vide (les pas `Flush` qui le vident d'abord sont explorés).
            _ if !empty => continue,
            Op::Fence => 0,
            Op::Swap(a, v) => std::mem::replace(&mut next.memory[a], v),
            Op::FetchOr(a, v) => {
                let old = next.memory[a];
                next.memory[a] = old | v;
                old
            }
            Op::FetchAdd(a, v) => {
                let old = next.memory[a];
                next.memory[a] = old.wrapping_add(v);
                old
            }
            Op::Cas(a, expected, new) => {
                let old = next.memory[a];
                if old == expected {
                    next.memory[a] = new;
                }
                old
            }
        };
        model.advance(i, &mut next.locals[i], value);
        out.push((Step::Run(i, op), next));
    }
    for i in 0..s.buffers.len() {
        if let Some(&(a, v)) = s.buffers[i].front() {
            let mut next = s.clone();
            next.buffers[i].pop_front();
            next.memory[a] = v;
            out.push((Step::Flush(i), next));
        }
    }
    out
}

#[cfg(test)]
mod tests;
