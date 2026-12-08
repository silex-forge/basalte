//! Fils (jalon 1.5) : l'objet `Thread`, payé par le compte de son
//! processus, qui tient ce processus et porte la `TrapFrame` que chaque
//! entrée depuis l'anneau 3 remplit, la base de `FS` et l'adresse de sa
//! zone XSAVE. La zone est une case de slab à part, payée par le même
//! compte, où rien du noyau n'est rangé (`XSAVE` l'écrit entière) : elle est
//! rendue au compte noté dans le fil. Le noyau désigne le fil courant de
//! chaque cœur par une [`ThreadRef`].

use crate::layout::{OWNER, P_SLAB, T_FRAME, T_FS_BASE, T_PROCESS, T_SIZE, T_XSAVE};
use crate::{Error, Kernel, Machine, ObjectType, ProcessRef};

/// Taille de la `TrapFrame` d'un fil (`silex-trap`, 22 mots).
pub const THREAD_FRAME_BYTES: u64 = 176;

/// Un fil tel que le noyau le tient (le fil courant d'un cœur). Comme
/// [`ProcessRef`] : seule `silex-cap` en fabrique, elle tient son objet
/// (une référence interne), n'est ni copiable ni clonable et se rend par
/// [`Kernel::put_thread`].
#[derive(Debug, PartialEq, Eq)]
#[must_use = "une référence de fil se rend par Kernel::put_thread"]
pub struct ThreadRef(pub(crate) u64);

impl<M: Machine> Kernel<M> {
    /// Fil neuf du processus vivant `p`, payé par son compte, avec une zone
    /// XSAVE de `xsave_bytes` octets (1 à 2048, alignée sur 64 octets, mise
    /// à zéro : le noyau y copie son gabarit) ; cadre et base de `FS` à zéro
    /// (le noyau écrit `rip`, `rsp`, les sélecteurs et `rflags` avant la
    /// première sortie). Rend une référence tenue.
    pub fn thread_new(&mut self, p: &ProcessRef, xsave_bytes: u64) -> Result<ThreadRef, Error> {
        let p = self.live(p)?;
        if xsave_bytes == 0 || xsave_bytes > 2048 {
            return Err(Error::InvalidArgument);
        }
        let mut a = self.account_of(p);
        let area = silex_slab::alloc(&mut self.machine, p + P_SLAB, &mut a, xsave_bytes);
        self.set_account(p, a);
        let area = area?;
        let t = match self.new_object(p, T_SIZE, ObjectType::Thread, 0) {
            Ok(t) => t,
            Err(e) => {
                self.free_paid(p, area);
                return Err(e);
            }
        };
        self.w(t + T_XSAVE, area);
        self.w(t + T_PROCESS, p);
        self.hold(p);
        self.hold(t);
        self.outstanding += 1;
        Ok(ThreadRef(t))
    }

    /// Adresse physique de la `TrapFrame` du fil `t`, dans son
    /// enregistrement (aligné sur 8 octets).
    pub fn thread_frame(&self, t: &ThreadRef) -> u64 {
        t.0 + T_FRAME
    }

    /// Adresse physique de la zone XSAVE du fil `t` (alignée sur 64
    /// octets).
    pub fn thread_xsave(&self, t: &ThreadRef) -> u64 {
        self.r(t.0 + T_XSAVE)
    }

    /// Base de `FS` du fil `t`, posée à chaque passage à ce fil.
    pub fn thread_fs_base(&self, t: &ThreadRef) -> u64 {
        self.r(t.0 + T_FS_BASE)
    }

    /// Processus du fil `t` (une référence tenue, à rendre par
    /// [`Kernel::put`]) : l'appelant d'un appel système.
    pub fn thread_process(&mut self, t: &ThreadRef) -> ProcessRef {
        self.reference(self.r(t.0 + T_PROCESS))
    }

    /// Rend la référence `t` ; un fil qui n'est plus tenu par rien finit
    /// ici : son enregistrement est rendu au compte de son processus, puis
    /// le processus est relâché.
    pub fn put_thread(&mut self, t: ThreadRef) {
        self.outstanding -= 1;
        self.release(t.0);
        self.drain();
    }

    /// Fin d'un fil : zone XSAVE et enregistrement rendus au compte qui
    /// les a payés (son processus, noté à `T_PROCESS` et `OWNER`), processus
    /// relâché.
    pub(crate) fn end_thread(&mut self, t: u64) {
        let p = self.r(t + T_PROCESS);
        debug_assert_eq!(self.r(t + OWNER), p);
        self.free_paid(p, self.r(t + T_XSAVE));
        self.free_record(t);
        self.release(p);
    }
}
