//! Étage fin des échéances (0.39.0, demande B-BATTEMENT de l'assemblage) :
//! les échéances du battement présent et des deux suivants, par cases de
//! [`FINE_NS`]. La roue ([`crate::Wheel`]) compte en battements et lui
//! passe les siennes [`FINE_AHEAD`] battements d'avance ; la prochaine échéance se lit
//! ici en temps constant, et arme la minuterie.

use crate::{TICK_NS, WheelLinks};

/// Largeur d'une case : 10 µs, l'arrondi (au-dessus) d'une échéance.
pub const FINE_NS: u64 = 10_000;
/// Cases par battement.
pub const FINE_PER_TICK: u64 = TICK_NS / FINE_NS;
/// Battements d'avance de la roue sur l'horloge. Deux : un battement admis
/// un peu tôt, ou pris un peu tard, peut laisser un battement de l'horloge
/// sans aucun service ; le précédent a déjà passé ses échéances.
pub const FINE_AHEAD: u64 = 2;
/// Cases : le battement présent et les suivants.
pub const FINE_SLOTS: u64 = (1 + FINE_AHEAD) * FINE_PER_TICK;
const WORDS: usize = FINE_SLOTS.div_ceil(64) as usize;

/// Première unité de [`FINE_NS`] qui ne précède pas `ns` : une échéance
/// servie quand l'horloge a atteint son unité ne l'est jamais en avance.
pub const fn unit_at_or_after(ns: u64) -> u64 {
    ns.div_ceil(FINE_NS)
}

/// Mots de liaison d'un fil dans l'étage fin : ceux de la roue (il n'est
/// que dans l'un des deux), son échéance en unités, et l'étage lui-même,
/// que tient celui qui tient les fils (24 Kio : jamais déplacé).
pub trait FineLinks: WheelLinks {
    /// Échéance en unités de [`FINE_NS`].
    fn due(&self, t: u64) -> u64;
    fn set_due(&mut self, t: u64, unit: u64);
    fn fine(&mut self) -> &mut Fine;
}

/// Têtes des cases, et table des cases garnies.
///
/// Invariant : toute échéance inscrite est dans `now + 1 ..= now +
/// FINE_SLOTS` ; une case ne porte donc qu'une unité.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fine {
    heads: [u64; FINE_SLOTS as usize],
    full: [u64; WORDS],
    /// Dernière unité servie.
    now: u64,
}

impl Default for Fine {
    fn default() -> Self {
        Self::new()
    }
}

const fn slot(unit: u64) -> usize {
    (unit % FINE_SLOTS) as usize
}

impl Fine {
    pub const fn new() -> Self {
        Self {
            heads: [0; FINE_SLOTS as usize],
            full: [0; WORDS],
            now: 0,
        }
    }

    /// Dernière unité servie.
    pub const fn now(&self) -> u64 {
        self.now
    }

    /// Premier fil de chaque case, 0 si vide (essais d'invariants).
    pub fn heads(&self) -> impl Iterator<Item = u64> {
        self.heads.iter().copied()
    }

    /// Aucun fil inscrit.
    pub fn is_empty(&self) -> bool {
        self.full.iter().all(|&w| w == 0)
    }

    /// Unité de la prochaine échéance inscrite : au plus un tour de la
    /// table des cases.
    pub fn first(&self) -> Option<u64> {
        let from = slot(self.now + 1);
        let (word, bit) = (from / 64, from % 64);
        for i in 0..=WORDS {
            let w = (word + i) % WORDS;
            let mask = match i {
                0 => !0 << bit,
                WORDS => !(!0 << bit),
                _ => !0,
            };
            let bits = self.full[w] & mask;
            if bits != 0 {
                let at = 64 * w + bits.trailing_zeros() as usize;
                let ahead = (at + FINE_SLOTS as usize - from) % FINE_SLOTS as usize;
                return Some(self.now + 1 + ahead as u64);
            }
        }
        None
    }

    fn set_head(&mut self, at: usize, t: u64) {
        self.heads[at] = t;
        if t == 0 {
            self.full[at / 64] &= !(1 << (at % 64));
        } else {
            self.full[at / 64] |= 1 << (at % 64);
        }
    }

    /// Avance l'horloge à `unit` ; rien ne doit être dû jusque-là.
    fn pass(&mut self, unit: u64) {
        self.now = self.now.max(unit);
    }
}

/// Inscrit `t` (nulle part) pour l'unité `unit` ; déjà servie, elle le sera
/// au prochain service.
pub fn fine_insert(l: &mut impl FineLinks, t: u64, unit: u64) {
    let now = l.fine().now;
    let unit = unit.max(now + 1);
    debug_assert!(unit - now <= FINE_SLOTS);
    let at = slot(unit);
    let head = l.fine().heads[at];
    l.set_due(t, unit);
    l.set_wheel_prev(t, 0);
    l.set_wheel_next(t, head);
    if head != 0 {
        l.set_wheel_prev(head, t);
    }
    l.fine().set_head(at, t);
}

/// Retire `t`, inscrit par [`fine_insert`].
pub fn fine_remove(l: &mut impl FineLinks, t: u64) {
    let (prev, next) = (l.wheel_prev(t), l.wheel_next(t));
    if prev == 0 {
        let at = slot(l.due(t));
        l.fine().set_head(at, next);
    } else {
        l.set_wheel_next(prev, next);
    }
    if next != 0 {
        l.set_wheel_prev(next, prev);
    }
    l.set_wheel_prev(t, 0);
    l.set_wheel_next(t, 0);
}

/// Sert les échéances jusqu'à l'unité `unit` comprise, dans l'ordre des
/// unités : chaque fil échu est retiré puis passé à `expired`, au plus
/// `limit`. Vrai si cette borne a arrêté le service (le reste au suivant).
pub fn fine_advance<L: FineLinks>(
    l: &mut L,
    unit: u64,
    limit: u64,
    mut expired: impl FnMut(&mut L, u64),
) -> bool {
    let mut served = 0;
    while let Some(due) = l.fine().first().filter(|&due| due <= unit) {
        // Les cases d'avant sont vides.
        l.fine().pass(due - 1);
        loop {
            let t = l.fine().heads[slot(due)];
            if t == 0 {
                break;
            }
            if served == limit {
                return true;
            }
            fine_remove(l, t);
            expired(l, t);
            served += 1;
        }
    }
    l.fine().pass(unit);
    false
}

/// Repos le plus court entre deux interruptions d'échéance sur un cœur
/// qui exécute un fil : 50 µs.
pub const EVENT_FLOOR_NS: u64 = 50_000;

/// Repos le plus long : 300 µs. Un service plus long que son tiers n'est
/// pas du travail (il est borné) mais un cœur que l'hôte a suspendu : le
/// tripler retardait les échéances de plusieurs millisecondes.
pub const EVENT_REST_MAX_NS: u64 = 300_000;

/// Temps laissé au fil interrompu après une interruption d'échéance dont
/// le service a pris `took` ns : [`EVENT_FLOOR_NS`], et trois fois ce
/// service (il n'en coûte alors pas plus d'un quart au fil), sans dépasser
/// [`EVENT_REST_MAX_NS`].
pub const fn event_rest(took: u64) -> u64 {
    let rest = took.saturating_mul(3);
    if rest < EVENT_FLOOR_NS {
        EVENT_FLOOR_NS
    } else if rest > EVENT_REST_MAX_NS {
        EVENT_REST_MAX_NS
    } else {
        rest
    }
}

/// Battement d'un cœur (0.39.0), à l'instant `now`, le prochain étant dû à
/// `due`, un tous les `every` (même unité pour les trois). Rend l'instant du
/// suivant si celui-ci est dû, `None` si l'interruption vient trop tôt pour
/// en être un.
///
/// La cadence est celle du premier : un retard ne décale pas les autres, et
/// ceux qu'il a fait manquer sont perdus, comme avec une minuterie
/// périodique. Un 64e d'avance est admis (écart de l'étalonnage). Un
/// battement attendu à plus de deux battements d'ici vient d'une horloge qui
/// a reculé : compté, et la cadence repart d'ici, sinon le cœur n'aurait
/// plus ni tourniquet ni budgets avant qu'elle ait rattrapé.
pub const fn next_tick(now: u64, due: u64, every: u64) -> Option<u64> {
    if due > now.saturating_add(2 * every) {
        return Some(now + every);
    }
    if now + every / 64 < due {
        return None;
    }
    Some(due + (now.saturating_sub(due) / every + 1) * every)
}

/// Un cœur dont l'interruption d'échéance est armée pour `armed`
/// (`u64::MAX` : aucune) se charge-t-il de l'échéance qu'un autre armerait
/// pour `at` ? Oui si elle vient avant, à `slack` près (les deux heures sont
/// tirées de deux lectures de l'horloge). Non si elle est passée depuis plus
/// de `stale` à l'instant `now` : ce cœur est retenu (hôte, micrologiciel).
pub const fn covers(armed: u64, at: u64, now: u64, slack: u64, stale: u64) -> bool {
    armed <= at.saturating_add(slack) && now.saturating_sub(armed) <= stale
}

/// Un cœur explique-t-il qu'une échéance due à `due` ait été servie en
/// retard ? Oui s'il a été retenu alors qu'elle lui revenait : `pending`, sa
/// prochaine interruption, est passée sans qu'il l'ait prise ; ou `armed`, la
/// dernière, armée à temps, a été prise trop tard, ou prise (`taken`) sans
/// que ce cœur ait rien servi depuis (`served`, fin de son dernier service).
/// Aucune comparaison de `taken` à `due` ne vaut pour ce dernier cas : ils
/// diffèrent de l'arrondi d'une case. Tout au TSC ; `margin` : écart admis
/// entre l'heure armée et l'heure due.
pub fn held((armed, taken): (u64, u64), served: u64, pending: u64, due: u64, margin: u64) -> bool {
    let limit = due.saturating_add(margin);
    pending <= limit || armed <= limit && (taken >= due || served < taken)
}

/// Interruption à retenir d'un cœur qui en prend une, armée pour `armed`, à
/// l'instant `now` : (armée, prise). Tant qu'il n'a rien servi (`served`)
/// depuis la précédente `last`, c'est elle qui était à servir : son heure
/// reste, sinon le battement qui suit une échéance en effacerait la trace.
pub fn unserved(last: (u64, u64), served: u64, armed: u64, now: u64) -> (u64, u64) {
    if served < last.1 {
        (last.0.min(armed), now)
    } else {
        (armed, now)
    }
}
