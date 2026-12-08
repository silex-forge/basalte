//! Répartition des entrées depuis l'anneau 3 (jalon 1.5) : chaque entrée
//! (`syscall`, exception, interruption) arrive ici avec la `TrapFrame`
//! complète du fil courant, sur la pile du cœur, interruptions masquées,
//! et finit par une sortie vers l'anneau 3 (`entry::exit_to_user`) ou
//! vers le code du noyau qui a lancé le fil (`entry::return_to_kernel`).
//!
//! Une interruption est servie comme depuis l'anneau 0, puis le fil
//! reprend. Sans fil courant, l'entrée est celle de l'autotest de l'anneau
//! 3 ([`usertest`]). Avec un fil : un appel système est servi au nom de
//! son processus (la `ProcessRef` est prise à l'entrée et rendue avant la
//! sortie) ; une exception le termine (cause `Fault`).
//!
//! Numéro d'appel (Spectre v1) : masqué contre la taille de la table
//! (`SYSCALL_SLOTS`) par `usercopy::Clamp` avant tout aiguillage.

use silex_abi::{Error, IndexClamp, SUCCESS, Syscall};
use silex_cap::ThreadRef;
use silex_trap::TrapFrame;

use crate::entry::{self, SYSCALL_VECTOR};
use crate::sync::SpinLock;
use crate::{cpu, objects, trap, usercopy, usertest};

/// Taille de la table des appels : tout numéro venu de `rax` est ramené
/// dans `[0, SYSCALL_SLOTS)` avant l'aiguillage.
pub const SYSCALL_SLOTS: usize = 80;
const _: () = assert!((Syscall::ALL[Syscall::ALL.len() - 1] as usize) < SYSCALL_SLOTS);

/// Vecteur de la faute de page.
const PAGE_FAULT: u64 = 14;

/// Fil courant du cœur 0 (les autres cœurs : jalon 1.8) ; `None` hors
/// d'un fil (l'autotest de l'anneau 3 n'a pas d'objet `Thread`).
static CURRENT: SpinLock<Option<ThreadRef>> = SpinLock::new(None);

/// Fin d'un fil lancé par `entry::run_user`, rendue au code qui l'a lancé.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// `process_exit(code)`.
    Code(u64),
    /// Exception venue de l'anneau 3 : vecteur, code d'erreur, adresse
    /// (`CR2` d'une faute de page, `rip` sinon).
    Fault {
        vector: u64,
        error: u64,
        address: u64,
    },
}

static EXIT: SpinLock<Option<Exit>> = SpinLock::new(None);

/// Fait de `t` le fil courant ; rend l'ancien.
pub fn set_current(t: Option<ThreadRef>) -> Option<ThreadRef> {
    core::mem::replace(&mut *CURRENT.lock(), t)
}

/// Fin notée du dernier fil terminé, retirée.
pub fn take_exit() -> Option<Exit> {
    EXIT.lock().take()
}

/// Entrée depuis l'anneau 3 : `frame` est la `TrapFrame` du fil courant.
pub fn user_entry(frame: *mut TrapFrame) -> ! {
    // SAFETY: `frame` est la `TrapFrame` que `entry::set_frame` a désignée
    // avant la sortie vers l'anneau 3, vivante tant que le fil l'est ;
    // le chemin d'entrée vient de la remplir, et rien d'autre ne la
    // désigne pendant cette entrée (un cœur, interruptions masquées).
    let f = unsafe { &mut *frame };
    let interrupted = f.vector < 256 && trap::interrupt(trap::kind_of(f.vector as u8));
    if CURRENT.lock().is_none() {
        usertest::entered(f, interrupted)
    }
    if interrupted {
        resume(f)
    }
    if f.vector == SYSCALL_VECTOR {
        syscall(f)
    }
    if f.vector < 32 {
        let address = if f.vector == PAGE_FAULT {
            cpu::cr2()
        } else {
            f.rip
        };
        finish(Exit::Fault {
            vector: f.vector,
            error: f.error_code,
            address,
        })
    }
    // Seul le matériel envoie un vecteur d'interruption depuis l'anneau 3
    // (`int n` d'un vecteur du noyau faute en `#GP`, portes de niveau 0) :
    // un vecteur que personne ne sert est un défaut du noyau.
    panic!("entry: unexpected vector {} from ring 3", f.vector);
}

/// Reprend le fil courant avec le cadre `f`.
fn resume(f: &mut TrapFrame) -> ! {
    // SAFETY: `f` est le cadre du fil courant, rempli par l'entrée (`rip`,
    // sélecteurs venus du processeur) ou modifié par l'appel système dans
    // ses seuls registres de retour ; son espace est actif.
    unsafe { entry::exit_to_user(f) }
}

/// Termine le fil courant et rend la main au code qui l'a lancé.
fn finish(exit: Exit) -> ! {
    *EXIT.lock() = Some(exit);
    entry::return_to_kernel(0)
}

/// Sert l'appel système de `f` au nom du processus du fil courant.
fn syscall(f: &mut TrapFrame) -> ! {
    let number = usercopy::Clamp.clamp(f.rax as usize, SYSCALL_SLOTS);
    let call = number.and_then(|n| Syscall::from_number(n as u64));
    let current = CURRENT.lock();
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let t = current.as_ref().expect("entry: no current thread");
    let caller = k.thread_process(t);
    let result = match call {
        Some(Syscall::ProcessExit) => {
            k.put(caller);
            drop(guard);
            drop(current);
            finish(Exit::Code(f.rdi))
        }
        #[cfg(feature = "debug-syscalls")]
        Some(Syscall::DebugWrite) => debug_write(f.rdi, f.rsi),
        #[cfg(not(feature = "debug-syscalls"))]
        Some(Syscall::DebugWrite) => Err(Error::UnknownSyscall),
        Some(_) => Err(Error::NotSupported),
        None => Err(Error::UnknownSyscall),
    };
    k.put(caller);
    drop(guard);
    drop(current);
    // Résultat dans `rdi` (conception, 4.4 : les résultats dans `rdi`,
    // `rsi`, `rdx`, `r10`, `r8`, `r9`).
    (f.rax, f.rdi) = match result {
        Ok(value) => (SUCCESS, value),
        Err(e) => (e.code(), 0),
    };
    resume(f)
}

/// Plus long texte accepté par un `debug_write` : borne le travail d'un
/// appel.
#[cfg(feature = "debug-syscalls")]
const DEBUG_WRITE_MAX: u64 = 4096;

/// `debug_write(adresse, longueur)` (72, fonctionnalité `debug-syscalls`) :
/// le texte est copié par morceaux et écrit sur la console, chaque octet
/// hors de l'ASCII imprimable (saut de ligne excepté) remplacé par `?`.
#[cfg(feature = "debug-syscalls")]
fn debug_write(src: u64, len: u64) -> Result<u64, Error> {
    if len > DEBUG_WRITE_MAX {
        return Err(Error::InvalidArgument);
    }
    silex_uspace::user_range(src, len).ok_or(Error::BadAddress)?;
    let mut chunk = [0u8; 128];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(chunk.len() as u64) as usize;
        usercopy::copy_from_user(&mut chunk[..n], src + done)?;
        for b in &mut chunk[..n] {
            if !(b.is_ascii_graphic() || *b == b' ' || *b == b'\n') {
                *b = b'?';
            }
        }
        // Que de l'ASCII : la conversion ne peut pas échouer.
        let text = core::str::from_utf8(&chunk[..n]).unwrap_or("?");
        crate::console::print(format_args!("{text}"));
        done += n as u64;
    }
    Ok(0)
}

/// Marque d'un noyau aux appels de développement (`xtask`,
/// `TEST_BUILD_MARKER`) : `dist` refuse tout binaire qui la porte.
#[cfg(feature = "debug-syscalls")]
#[used]
static DEBUG_BUILD: [u8; 32] = *b"SILEX-TEST-BUILD: debug syscalls";
