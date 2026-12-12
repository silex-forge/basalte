//! Attente par adresse (jalon 1.5, N18). `futex_wait(adresse, valeur,
//! échéance)` met le fil appelant en attente sur la clé exacte (espace
//! d'adressage, adresse) si le mot de 32 bits lu à cette adresse vaut
//! `valeur` ; `futex_wake(adresse, n)` réveille au plus `min(n, 64)` fils de
//! la clé, dans l'ordre d'arrivée, et rend leur nombre. Un processus est un
//! espace : rien n'est partagé entre processus.
//!
//! **Rangement.** Une page de 512 seaux par processus, prise au premier
//! `futex_wait` qui doit attendre, débitée à son compte et rendue à son
//! démontage (`P_FUTEX`). Chaque seau est une liste circulaire doublement
//! chaînée de clés, rangées par adresse croissante à partir d'un point
//! quelconque (la tête du seau tourne). Une clé n'est pas un enregistrement à part : c'est le
//! premier fil en attente sur elle (`T_KEY_PREV`, `T_KEY_NEXT` non nuls),
//! suivi des autres dans une liste circulaire (`T_NEXT`, `T_WAIT_PREV`)
//! dans l'ordre d'arrivée ; quand il sort, le suivant prend sa place dans
//! le seau. Attendre ne prend aucune mémoire de plus que la page des seaux,
//! et chaque fil en attente tient sa propre référence (celle de fil courant
//! passe à la liste).
//!
//! **Travail borné.** Le parcours d'un seau examine au plus
//! [`FUTEX_STEP`] clés par appel. L'anneau étant trié, chaque pas décide
//! seul : la clé est là, ou l'adresse tombe entre la clé examinée et sa
//! suivante (absente, et c'est là qu'une clé neuve s'insère), ou il faut
//! avancer. Après 64 pas sans décision, la tête du seau passe à la première
//! clé non examinée et l'appel rend un résultat partiel ([`FUTEX_AGAIN`]
//! pour `futex_wait`, drapeau `partial` pour `futex_wake`) que l'enveloppe
//! de `basalte-sys` recommence ; aucun état n'est gardé entre deux appels, si
//! bien qu'une rotation faite entre-temps par un autre fil (la tête ne fait
//! qu'avancer) ne peut rien fausser : seul compte l'endroit de l'anneau où
//! la décision est prise. Sans autre parcours concurrent, une décision est
//! prise en au plus `⌈clés / 64⌉` appels. `futex_wake` réveille au plus
//! [`FUTEX_STEP`] fils par appel.
//!
//! **Pas de réveil perdu.** La lecture du mot et la mise en attente se font
//! dans le même appel, sous le verrou du noyau (`KERNEL`), que tout réveil
//! prend aussi : aucun `futex_wake` ne peut passer entre les deux. Un seul
//! cœur jusqu'au jalon 1.8, où `futex_wake` prendra le même verrou.

pub use basalte_abi::{FUTEX_AGAIN, FUTEX_STEP};

use crate::layout::*;
use crate::notify::{Blocker, Waited};
use crate::{Error, Kernel, Machine, ProcessRef};

/// Seaux de la page d'un processus (un mot chacun : la clé de tête).
pub const FUTEX_BUCKETS: u64 = 512;

/// Seau de l'adresse `addr` (alignée sur 4) : multiplication de Fibonacci,
/// les 9 bits du haut.
pub(crate) fn bucket_index(addr: u64) -> u64 {
    (addr >> 2).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - 9)
}

/// Ce que rend `futex_wake`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FutexWake {
    /// Fils réveillés (au plus [`FUTEX_STEP`]).
    pub woken: u64,
    /// Parcours du seau pas fini : rien n'a été réveillé, l'appel est à
    /// refaire.
    pub partial: bool,
}

/// Issue de la recherche d'une clé dans un seau.
enum Found {
    /// Clé présente : son fil de tête.
    Key(u64),
    /// Clé absente : une clé neuve s'insère après cette clé de tête (0 :
    /// seau vide).
    Absent(u64),
    /// [`FUTEX_STEP`] clés examinées sans décision : le seau a tourné.
    Partial,
}

impl<M: Machine> Kernel<M> {
    /// Adresse et accès validés : alignée sur 4 (`InvalidArgument`), le mot
    /// entier dans l'espace utilisateur (`BadAddress`).
    fn futex_address(addr: u64) -> Result<(), Error> {
        if !addr.is_multiple_of(4) {
            return Err(Error::InvalidArgument);
        }
        basalte_uspace::user_range(addr, 4).ok_or(Error::BadAddress)?;
        Ok(())
    }

    /// `futex_wait(adresse, valeur, échéance)` (55). Adresse validée
    /// ([`Kernel::futex_address`]), `valeur` sur 32 bits (`InvalidArgument`),
    /// puis le mot lu par `read` (copie gardée du noyau : une faute rend son
    /// erreur) ; il diffère de `valeur`, ou l'échéance est 0 :
    /// `WouldBlock`. Sinon le parcours du seau : partiel, l'appel rend
    /// [`FUTEX_AGAIN`] sans attendre ; fini, l'attente à faire
    /// ([`Kernel::block_current`]), la page des seaux prise au besoin
    /// (`QuotaExceeded`, `OutOfMemory`). Un fil réveillé par `futex_wake`
    /// rend 0, un fil échu `TimedOut`.
    pub fn sys_futex_wait(
        &mut self,
        caller: &ProcessRef,
        addr: u64,
        value: u64,
        deadline: u64,
        read: impl FnOnce(&mut Self) -> Result<u32, Error>,
    ) -> Result<Waited, Error> {
        let p = self.live(caller)?;
        Self::futex_address(addr)?;
        let value = u32::try_from(value).map_err(|_| Error::InvalidArgument)?;
        if read(self)? != value || deadline == 0 {
            return Err(Error::WouldBlock);
        }
        let mut page = self.r(p + P_FUTEX);
        if page == 0 {
            page = self.take_frame(p)?;
            self.w(p + P_FUTEX, page);
        }
        let bucket = page + 8 * bucket_index(addr);
        let (key, after) = match self.futex_find(bucket, addr) {
            Found::Key(k) => (k, 0),
            Found::Absent(after) => (0, after),
            Found::Partial => return Ok(Waited::Bits(FUTEX_AGAIN)),
        };
        Ok(Waited::Block(Blocker::futex(
            addr, bucket, key, after, deadline,
        )))
    }

    /// `futex_wake(adresse, n)` (56) : adresse validée
    /// ([`Kernel::futex_address`]) ; au plus `min(n, 64)` fils de la clé
    /// réveillés (résultat 0, dans la file du cœur `cpu`) dans l'ordre
    /// d'arrivée ; parcours du seau partiel : aucun, `partial`.
    pub fn sys_futex_wake(
        &mut self,
        caller: &ProcessRef,
        cpu: usize,
        addr: u64,
        n: u64,
    ) -> Result<FutexWake, Error> {
        let p = self.live(caller)?;
        Self::futex_address(addr)?;
        let mut done = FutexWake {
            woken: 0,
            partial: false,
        };
        let page = self.r(p + P_FUTEX);
        if page == 0 || n == 0 {
            return Ok(done);
        }
        let mut t = match self.futex_find(page + 8 * bucket_index(addr), addr) {
            Found::Key(k) => k,
            Found::Absent(_) => return Ok(done),
            Found::Partial => {
                done.partial = true;
                return Ok(done);
            }
        };
        while done.woken < n.min(FUTEX_STEP) {
            let next = self.r(t + T_NEXT);
            // Sa sortie met `next` en tête de la clé.
            self.end_wait(cpu, t, basalte_abi::SUCCESS, 0);
            done.woken += 1;
            if next == t {
                break;
            }
            t = next;
        }
        Ok(done)
    }

    /// Clé `addr` dans l'anneau trié du seau `bucket`, au plus
    /// [`FUTEX_STEP`] clés examinées depuis sa tête ; sans décision, la tête
    /// passe à la première non examinée.
    fn futex_find(&mut self, bucket: u64, addr: u64) -> Found {
        let mut k = self.r(bucket);
        if k == 0 {
            return Found::Absent(0);
        }
        for _ in 0..FUTEX_STEP {
            let here = self.r(k + T_FUTEX);
            if here == addr {
                return Found::Key(k);
            }
            let next = self.r(k + T_KEY_NEXT);
            let there = self.r(next + T_FUTEX);
            // Entre `here` et `there` dans l'ordre circulaire : seule clé,
            // intervalle croissant, ou passage du plus grand au plus petit.
            let between = if here < there {
                here < addr && addr < there
            } else {
                addr > here || addr < there
            };
            if next == k || between {
                return Found::Absent(k);
            }
            k = next;
        }
        self.w(bucket, k);
        Found::Partial
    }

    /// Le fil `t` attend sur l'adresse `addr` du seau `bucket` : derrière
    /// les fils de la clé de tête `key`, ou seul en tête d'une clé neuve
    /// (`key` = 0) insérée après la clé `after` (0 : seau vide), ce qui
    /// garde l'anneau trié.
    pub(crate) fn futex_enqueue(&mut self, t: u64, addr: u64, bucket: u64, key: u64, after: u64) {
        self.w(t + T_FUTEX, addr);
        if key != 0 {
            let tail = self.r(key + T_WAIT_PREV);
            self.w(t + T_WAIT_PREV, tail);
            self.w(t + T_NEXT, key);
            self.w(tail + T_NEXT, t);
            self.w(key + T_WAIT_PREV, t);
            return;
        }
        self.w(t + T_NEXT, t);
        self.w(t + T_WAIT_PREV, t);
        if after == 0 {
            self.w(t + T_KEY_PREV, t);
            self.w(t + T_KEY_NEXT, t);
            self.w(bucket, t);
        } else {
            let next = self.r(after + T_KEY_NEXT);
            self.w(t + T_KEY_PREV, after);
            self.w(t + T_KEY_NEXT, next);
            self.w(after + T_KEY_NEXT, t);
            self.w(next + T_KEY_PREV, t);
        }
    }

    /// Le fil `t` quitte sa clé : le suivant de la clé prend sa place de
    /// tête dans le seau, ou la clé sort du seau s'il était seul. Ses liens
    /// sont remis à zéro.
    pub(crate) fn futex_unlink(&mut self, t: u64) {
        let addr = self.r(t + T_FUTEX);
        let page = self.r(self.r(t + T_PROCESS) + P_FUTEX);
        let bucket = page + 8 * bucket_index(addr);
        let (next, prev) = (self.r(t + T_NEXT), self.r(t + T_WAIT_PREV));
        let in_bucket = self.r(t + T_KEY_NEXT) != 0;
        if next == t {
            self.key_replace(bucket, t, 0);
        } else {
            self.w(prev + T_NEXT, next);
            self.w(next + T_WAIT_PREV, prev);
            if in_bucket {
                self.key_replace(bucket, t, next);
            }
        }
        for field in [T_FUTEX, T_NEXT, T_WAIT_PREV, T_KEY_PREV, T_KEY_NEXT] {
            self.w(t + field, 0);
        }
    }

    /// Dans le seau `bucket`, la clé de tête `t` est remplacée par `by` (0 :
    /// retirée).
    fn key_replace(&mut self, bucket: u64, t: u64, by: u64) {
        let (prev, next) = (self.r(t + T_KEY_PREV), self.r(t + T_KEY_NEXT));
        let alone = next == t;
        if by == 0 {
            if !alone {
                self.w(prev + T_KEY_NEXT, next);
                self.w(next + T_KEY_PREV, prev);
            }
        } else if alone {
            self.w(by + T_KEY_PREV, by);
            self.w(by + T_KEY_NEXT, by);
        } else {
            self.w(by + T_KEY_PREV, prev);
            self.w(by + T_KEY_NEXT, next);
            self.w(prev + T_KEY_NEXT, by);
            self.w(next + T_KEY_PREV, by);
        }
        if self.r(bucket) == t {
            let head = match (by, alone) {
                (0, true) => 0,
                (0, false) => next,
                _ => by,
            };
            self.w(bucket, head);
        }
    }

    /// Page des seaux de `p` rendue à son compte (démontage, plus aucun fil
    /// en attente).
    pub(crate) fn futex_release(&mut self, p: u64) {
        let page = self.r(p + P_FUTEX);
        if page != 0 {
            self.w(p + P_FUTEX, 0);
            self.give_frame(p, page);
        }
    }
}
