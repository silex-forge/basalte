//! Mémoires révocables (0.38.0, demande OB-6 d'Opale) : celui qui a dérivé
//! une mémoire avec `REVOKE` la reprend à tous ceux qui la tiennent,
//! projections comprises (`memory_revoke`), et sa mort la reprend pour lui.
//! Note de conception : `docs/design/2026-12-26-revocation-des-projections.md`.
//!
//! **Suivies.** Une dérivée révocable, et toute dérivée d'une suivie, est
//! *suivie* : son enregistrement porte les champs `V_*` (parent, enfants,
//! projections), et celui de chacune de ses projections deux liens. Une
//! mémoire ordinaire n'a rien de tout cela et garde sa taille. Un enfant
//! tient son parent : la chaîne reste entière quand un maillon n'a plus ni
//! poignée ni projection.
//!
//! **Invariants.** (1) Dès la première passe la tête porte
//! `FLAG_RECALLED` : ni elle ni aucune descendante n'est plus trouvée
//! ([`Kernel::find`]), n'a de page prise à la faute, ni ne change d'accès ;
//! l'ensemble de ce qui reste à défaire ne fait donc que décroître. (2)
//! Une passe défait une feuille de l'arbre à la fois : enfants, puis
//! projections, puis poignées ; une poignée morte et vidée n'a donc plus
//! aucune projection derrière elle. (3) Celle de l'auteur est la dernière :
//! l'appel se refait avec elle, sans autre état. (4) Le verrou du noyau
//! n'est rendu qu'une fois toute traduction retirée perdue par tous les
//! cœurs (`smp::tlb_complete`) : au retour, il n'en reste aucune.

use basalte_abi::{ObjectType, Rights};
use basalte_memobj::Kind;

use crate::layout::*;
use crate::{Error, Kernel, Machine, PAGE, ProcessRef};

/// Mémoires suivies d'une chaîne de dérivations, au plus : borne la
/// remontée de [`Kernel::recalled`] et la descente d'une passe.
pub const MAX_DERIVE_DEPTH: u64 = 8;

/// Travail d'une passe de `memory_revoke` : une poignée coûte 1, un morceau
/// de projection [`PROJECTION_COST`] plus un huitième de ses pages. Au plus
/// 64 poignées, ou 8 projections, ou un parcours de tables
/// (`WALK_BUDGET`) après elles. Une dérivée de l'arène qui finit compte en
/// plus un huitième de ses pages : chacune se rend une à une.
const RECALL_STEP: u64 = 64;
const PROJECTION_COST: u64 = 8;

/// Pages d'une projection défaites par une unité du démontage.
const REAP_PAGES: u64 = 64;

impl<M: Machine> Kernel<M> {
    /// `mem` est-elle suivie (révocable, ou dérivée d'une suivie) ?
    pub(crate) fn tracked(&self, mem: u64) -> bool {
        self.flags(mem) & FLAG_TRACKED != 0
    }

    /// Une révocation a-t-elle commencé pour `mem` ou une de celles dont
    /// elle vient ? Un seul mot lu pour une mémoire ordinaire.
    pub(crate) fn recalled(&self, mem: u64) -> bool {
        let mut m = mem;
        while m != 0 {
            let flags = self.flags(m);
            if flags & FLAG_RECALLED != 0 {
                return true;
            }
            if flags & FLAG_TRACKED == 0 {
                return false;
            }
            m = self.r(m + V_PARENT);
        }
        false
    }

    /// Objet neuf d'une dérivée de `src`, payé par `caller` son auteur ;
    /// suivi si `revocable` ou si `src` l'est. `Exhausted` à
    /// [`MAX_DERIVE_DEPTH`] suivies de suite : rien n'est pris.
    pub(crate) fn new_derived(
        &mut self,
        caller: u64,
        src: u64,
        kind: Kind,
        revocable: bool,
    ) -> Result<u64, Error> {
        let inherited = self.tracked(src);
        if !inherited && !revocable {
            return self.new_object(caller, M_SIZE, ObjectType::Memory, kind as u64);
        }
        let depth = if inherited {
            self.r(src + V_DEPTH) + 1
        } else {
            0
        };
        if depth >= MAX_DERIVE_DEPTH {
            return Err(Error::Exhausted);
        }
        let obj = self.new_object(caller, M_TRACKED_SIZE, ObjectType::Memory, kind as u64)?;
        self.set_flag(obj, FLAG_TRACKED, true);
        self.w(obj + V_DEPTH, depth);
        if inherited {
            self.hold(src);
            self.w(obj + V_PARENT, src);
            self.push(src + V_CHILD, obj, V_PREV, V_NEXT);
        }
        if revocable {
            self.set_flag(obj, FLAG_REVOCABLE, true);
            self.push(caller + P_REVOCABLE, obj, V_AUTHOR_PREV, V_AUTHOR_NEXT);
        }
        Ok(obj)
    }

    /// Fin de la suivie `obj` : sortie de l'arbre et de la liste de son
    /// auteur, son parent relâché.
    pub(crate) fn untrack(&mut self, obj: u64) {
        debug_assert_eq!((self.r(obj + V_CHILD), self.r(obj + V_MAPS)), (0, 0));
        if self.flags(obj) & FLAG_REVOCABLE != 0 {
            let author = self.r(obj + OWNER);
            self.unlink(author + P_REVOCABLE, obj, V_AUTHOR_PREV, V_AUTHOR_NEXT);
        }
        self.set_flag(obj, FLAG_TRACKED | FLAG_REVOCABLE | FLAG_RECALLED, false);
        let parent = self.r(obj + V_PARENT);
        if parent != 0 {
            self.unlink(parent + V_CHILD, obj, V_PREV, V_NEXT);
            self.release(parent);
        }
    }

    /// Taille de l'enregistrement d'une projection de `mem`.
    pub(crate) fn map_record_size(&self, mem: u64) -> u64 {
        if self.tracked(mem) {
            MAP_TRACKED_SIZE
        } else {
            MAP_SIZE
        }
    }

    /// La projection `rec` de `mem` entre dans la liste de celle-ci, si
    /// elle est suivie.
    pub(crate) fn track_mapping(&mut self, mem: u64, rec: u64) {
        if self.tracked(mem) {
            self.push(mem + V_MAPS, rec, MAP_PREV, MAP_NEXT);
        }
    }

    /// La projection `rec` de `mem` finit.
    pub(crate) fn untrack_mapping(&mut self, mem: u64, rec: u64) {
        if self.tracked(mem) {
            self.unlink(mem + V_MAPS, rec, MAP_PREV, MAP_NEXT);
        }
    }

    /// `item` en tête de la liste du mot `head`, chaînée aux décalages
    /// `prev` et `next`.
    fn push(&mut self, head: u64, item: u64, prev: u64, next: u64) {
        let first = self.r(head);
        self.w(item + prev, 0);
        self.w(item + next, first);
        if first != 0 {
            self.w(first + prev, item);
        }
        self.w(head, item);
    }

    /// `item` hors de la liste du mot `head`.
    fn unlink(&mut self, head: u64, item: u64, prev: u64, next: u64) {
        let (before, after) = (self.r(item + prev), self.r(item + next));
        self.w(if before == 0 { head } else { before + next }, after);
        if after != 0 {
            self.w(after + prev, before);
        }
    }

    /// `memory_revoke(h)` (5) : `h` porte `REVOKE`, donc désigne une mémoire
    /// que l'appelant a dérivée. Au succès, plus aucun cœur ne lit ni
    /// n'écrit par une projection de cette mémoire ou d'une de ses
    /// descendantes, dans aucun processus (l'appelant compris) ; toutes
    /// leurs poignées sont mortes, `h` la dernière ; une plage de l'arène a
    /// quitté le domaine de sa fonction PCI. La source n'est pas touchée.
    /// `AccessDenied` sans `REVOKE`. `InvalidHandle` avec la poignée de
    /// l'auteur : c'est déjà fait.
    ///
    /// Travail borné ([`RECALL_STEP`]) : `WouldBlock` tant qu'il en reste,
    /// et le même appel reprend ; le répartiteur le refait lui-même, le
    /// processus ne voit jamais cette erreur. Le nombre de passes est borné
    /// par ce que les comptes des clients ont payé, et rien ne s'ajoute dès
    /// la première.
    pub fn sys_memory_revoke(&mut self, caller: &ProcessRef, h: u64) -> Result<(), Error> {
        // Un battement déjà servi peut laisser la liste d'attente garnie.
        self.drain();
        let caller = self.live(caller)?;
        // Pas `find` : la poignée de l'auteur sert encore à finir une
        // révocation commencée. Ni `usable` : un prêteur mort n'empêche pas
        // de reprendre.
        let cap = self.find_any(caller, h)?;
        if cap.otype != ObjectType::Memory {
            return Err(Error::WrongType);
        }
        if !cap.rights.contains(Rights::REVOKE) {
            // Même si une révocation est en cours : `InvalidHandle` se
            // lirait « déjà fait » alors qu'il en reste.
            return Err(Error::AccessDenied);
        }
        if self.recall_pass(cap.object, RECALL_STEP, u64::MAX) {
            Ok(())
        } else {
            Err(Error::WouldBlock)
        }
    }

    /// Une unité du démontage de `p` pour ses révocables ; vrai s'il n'en a
    /// plus. Avant ses poignées : sa fin n'est signalée qu'après.
    pub(crate) fn reap_revocable(&mut self, p: u64) -> bool {
        // Avant de lire la tête : elle est peut-être elle-même en attente de
        // sa fin, et son enregistrement serait rendu sous la passe.
        self.drain();
        let first = self.r(p + P_REVOCABLE);
        if first != 0 {
            self.recall_pass(first, 1, REAP_PAGES);
        }
        first == 0
    }

    /// Une passe de la révocation de `top` : au plus `budget` unités, au
    /// plus `pages` pages par projection touchée. Vrai si tout est défait :
    /// `top` elle-même est alors finie. La liste d'attente est vide à
    /// l'entrée (l'appelant l'a vidée avant de trouver `top`).
    fn recall_pass(&mut self, top: u64, budget: u64, pages: u64) -> bool {
        debug_assert_eq!(self.pending, 0);
        self.set_flag(top, FLAG_RECALLED, true);
        // Tenue pendant la passe : la fin de son dernier enfant peut être
        // la sienne.
        self.hold(top);
        let (mut left, mut done) = (budget, false);
        while left > 0 && !done {
            let mut node = top;
            loop {
                match self.r(node + V_CHILD) {
                    0 => break,
                    child => node = child,
                }
            }
            let rec = self.r(node + V_MAPS);
            let slot = self.recallable_slot(top, node);
            if rec != 0 {
                let p = self.r(rec + OWNER);
                let start = self.r(rec + MAP_START);
                let count = self.r(rec + MAP_PAGES).min(pages);
                let stop = self.unmap_range(p, start, start + count * PAGE);
                left = left.saturating_sub(PROJECTION_COST + (stop - start) / PAGE / 8);
            } else if slot != 0 {
                self.remove_slot(slot);
                left -= 1;
            } else {
                // Une descendante vidée finit dans le `drain` ci-dessous :
                // rien d'autre ne tient une suivie (ni tampon de messages,
                // ni épingle, ni révocation d'`object_destroy`).
                assert_eq!(node, top, "cap: a revoked memory outlives its handles");
                let last = self.r(top + HANDLES);
                if last != 0 {
                    self.remove_slot(last);
                }
                done = true;
            }
            if self.mem_kind(node) == Kind::Arena
                && self.count(node) == 0
                && self.r(node + REFS) == 0
            {
                left = left.saturating_sub(self.r(node + M_PAGES) / 8);
            }
            self.drain();
        }
        self.release(top);
        self.drain();
        done
    }

    /// Prochaine poignée de `node` à vider (0 : aucune) ; celle de l'auteur
    /// de `top`, avec laquelle l'appel se refait, est gardée pour la fin.
    fn recallable_slot(&self, top: u64, node: u64) -> u64 {
        let slot = self.r(node + HANDLES);
        let revoker = u64::from(Rights::REVOKE.bits());
        if node == top && slot != 0 && self.r(slot + S_RIGHTS) & revoker != 0 {
            return self.r(slot + S_NEXT);
        }
        slot
    }
}
