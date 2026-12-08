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

use silex_abi::{Error, IndexClamp, SUCCESS, Syscall, ThreadSpec};
use silex_boot_info::PHYS_OFFSET;
use silex_cap::{Kernel, ProcessRef, ThreadRef};
use silex_paging::PhysAddr;
use silex_trap::{TIMER_VECTOR, TrapFrame, USER_CODE_SELECTOR, USER_DATA_SELECTOR};

use crate::entry::{self, SYSCALL_VECTOR};
use crate::objects::KernelMachine;
use crate::sync::{SpinLock, SpinLockGuard};
use crate::{context, cpu, features, objects, takeover, trap, usercopy, usertest, wallclock};

/// Taille de la table des appels : tout numéro venu de `rax` est ramené
/// dans `[0, SYSCALL_SLOTS)` avant l'aiguillage.
pub const SYSCALL_SLOTS: usize = 80;
const _: () = assert!((Syscall::ALL[Syscall::ALL.len() - 1] as usize) < SYSCALL_SLOTS);

/// Vecteur de la faute de page.
const PAGE_FAULT: u64 = 14;

/// Cœur de ce répartiteur : ses files sont celles de l'indice `CPU` de
/// `silex-cap`. Un seul jusqu'au jalon 1.8, qui le lira dans le bloc par
/// cœur (sans `GS` dans l'anneau 0).
const CPU: usize = 0;

/// Fil courant du cœur 0 (les autres cœurs : jalon 1.8) ; `None` hors
/// d'un fil (l'autotest de l'anneau 3 n'a pas d'objet `Thread`).
static CURRENT: SpinLock<Option<ThreadRef>> = SpinLock::new(None);

/// Fin du processus racine, rendue au code qui a lancé son premier fil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// `process_exit(code)`, ou fin du dernier fil (code 0).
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

type Guard = SpinLockGuard<'static, Option<Kernel<KernelMachine>>>;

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
        if f.vector == u64::from(TIMER_VECTOR) {
            tick(f)
        }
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
        process_ends(Exit::Fault {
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

/// Rend la main au code qui a lancé le premier fil, avec `exit`.
fn finish(exit: Exit) -> ! {
    *EXIT.lock() = Some(exit);
    entry::return_to_kernel(0)
}

/// Battement venu de l'anneau 3 : le fil courant cède s'il est dû
/// (tourniquet), sinon reprend.
fn tick(f: &mut TrapFrame) -> ! {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let t = CURRENT.lock().take().expect("entry: no current thread");
    if !k.thread_preempt_at_tick(CPU, &t) {
        *CURRENT.lock() = Some(t);
        drop(guard);
        resume(f)
    }
    k.thread_ready(CPU, t);
    run_next(guard)
}

/// Élit le fil suivant du cœur et sort vers lui : son espace chargé (s'il
/// change), son état étendu et sa base de `FS` posés. Aucun fil prêt est
/// un défaut du noyau : la racine a un fil vivant tant qu'elle n'a pas
/// rendu la main, et aucun fil ne bloque à ce jalon.
fn run_next(mut guard: Guard) -> ! {
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let next = k
        .thread_pick(CPU)
        .unwrap_or_else(|| panic!("sched: no thread to run"));
    let frame = (PHYS_OFFSET + k.thread_frame(&next)) as *mut TrapFrame;
    let (area, fs_base) = (k.thread_xsave(&next), k.thread_fs_base(&next));
    let p = k.thread_process(&next);
    let space = k
        .space_root(&p)
        .unwrap_or_else(|e| panic!("sched: space of an elected thread ({e:?})"));
    k.put(p);
    if CURRENT.lock().replace(next).is_some() {
        panic!("sched: a current thread was replaced");
    }
    drop(guard);
    if takeover::active_root().as_u64() != space {
        takeover::load_space(PhysAddr::new(space));
    }
    context::switch_to(area, fs_base);
    // SAFETY: le cadre est dans l'enregistrement du fil élu, que sa
    // référence (celle du fil courant) tient vivant ; rempli par sa
    // dernière entrée ou par `thread_create` (`rip` dans l'espace
    // utilisateur, sélecteurs de l'anneau 3) ; son espace est chargé.
    unsafe { entry::exit_to_user(frame) }
}

/// Le processus du fil courant se termine par `exit` : la racine rend la
/// main ; un autre meurt (ses fils ne sont plus élus), le fil courant est
/// fini, le cœur passe au suivant.
fn process_ends(exit: Exit) -> ! {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let t = CURRENT.lock().take().expect("entry: no current thread");
    if k.thread_in_root(&t) {
        *CURRENT.lock() = Some(t);
        drop(guard);
        finish(exit)
    }
    k.thread_process_dies(&t);
    // L'état étendu chargé est celui de ce fil : rangé nulle part.
    context::forget();
    k.thread_finished(t);
    run_next(guard)
}

/// `thread_exit` (30) : le fil courant est fini. Le dernier fil de la
/// racine rend la main (code 0) ; celui d'un autre processus le termine.
fn thread_exit(mut guard: Guard) -> ! {
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let t = CURRENT.lock().take().expect("entry: no current thread");
    if k.thread_in_root(&t) && k.thread_live_count(&t) == 1 {
        *CURRENT.lock() = Some(t);
        drop(guard);
        finish(Exit::Code(0))
    }
    context::forget();
    k.thread_finished(t);
    run_next(guard)
}

/// `thread_yield` (31) : le fil courant passe en bout de file (résultat
/// déjà posé dans son cadre), le suivant est élu.
fn thread_yield(f: &mut TrapFrame, mut guard: Guard) -> ! {
    (f.rax, f.rdi) = (SUCCESS, 0);
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let t = CURRENT.lock().take().expect("entry: no current thread");
    k.thread_ready(CPU, t);
    run_next(guard)
}

/// Sert l'appel système de `f` au nom du processus du fil courant.
fn syscall(f: &mut TrapFrame) -> ! {
    let number = usercopy::Clamp.clamp(f.rax as usize, SYSCALL_SLOTS);
    let call = number.and_then(|n| Syscall::from_number(n as u64));
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("entry: kernel not initialised");
    let current = CURRENT.lock();
    let t = current.as_ref().expect("entry: no current thread");
    let caller = k.thread_process(t);
    let result = match call {
        Some(Syscall::ProcessExit) => {
            k.put(caller);
            drop(current);
            drop(guard);
            process_ends(Exit::Code(f.rdi))
        }
        Some(Syscall::ThreadExit) => {
            k.put(caller);
            drop(current);
            thread_exit(guard)
        }
        Some(Syscall::ThreadYield) => {
            k.put(caller);
            drop(current);
            thread_yield(f, guard)
        }
        Some(Syscall::ThreadSetTls) => k.thread_set_tls(t, f.rdi).map(|()| {
            // Le fil courant reprend : sa base prend effet maintenant.
            context::set_fs_base(f.rdi);
            0
        }),
        Some(Syscall::ThreadCreate) => thread_create(k, &caller, f.rdi, f.rsi),
        Some(Syscall::MemoryCreate) => k.sys_memory_create(&caller, f.rdi, f.rsi, f.rdx),
        Some(Syscall::MemoryUnmap) => k.sys_memory_unmap(&caller, f.rdi, f.rsi, f.rdx).map(|()| 0),
        Some(Syscall::ProcessCreate) => k.sys_process_create(&caller, f.rdi, f.rsi, f.rdx, f.r10),
        Some(Syscall::MemoryMap) => k
            .sys_memory_map(&caller, f.rdi, f.rsi, f.rdx, f.r10, f.r8, f.r9)
            .map(|()| 0),
        Some(Syscall::ClockNow) => clock_now(f.rdi),
        #[cfg(feature = "debug-syscalls")]
        Some(Syscall::DebugWrite) => debug_write(f.rdi, f.rsi),
        #[cfg(not(feature = "debug-syscalls"))]
        Some(Syscall::DebugWrite) => Err(Error::UnknownSyscall),
        Some(_) => Err(Error::NotSupported),
        None => Err(Error::UnknownSyscall),
    };
    k.put(caller);
    drop(current);
    drop(guard);
    // Résultat dans `rdi` (conception, 4.4 : les résultats dans `rdi`,
    // `rsi`, `rdx`, `r10`, `r8`, `r9`).
    (f.rax, f.rdi) = match result {
        Ok(value) => (SUCCESS, value),
        Err(e) => (e.code(), 0),
    };
    resume(f)
}

/// `thread_create(proc, spec)` (28) : la `ThreadSpec` est copiée de
/// l'appelant, validée par `silex-cap` ; le cadre du fil reçoit `entry`,
/// `stack`, `arg` dans `rdi` et les sélecteurs de l'anneau 3, sa zone
/// XSAVE l'état initial ; il entre en file. Rend sa poignée.
fn thread_create(
    k: &mut Kernel<KernelMachine>,
    caller: &ProcessRef,
    proc: u64,
    spec: u64,
) -> Result<u64, Error> {
    let mut bytes = [0u8; ThreadSpec::BYTES];
    usercopy::copy_from_user(&mut bytes, spec)?;
    let spec = ThreadSpec::from_bytes(&bytes);
    let xsave = u64::from(features::get().xsave_size);
    let (h, t) = k.sys_thread_create(caller, proc, &spec, xsave)?;
    let frame = (PHYS_OFFSET + k.thread_frame(&t)) as *mut TrapFrame;
    // SAFETY: le cadre est dans l'enregistrement du fil neuf, aligné sur 8
    // octets, dans la projection physique, que la référence `t` tient
    // vivant ; le fil n'a jamais tourné : personne d'autre ne le lit.
    // `entry` et `stack` ont été validés dans l'espace utilisateur.
    unsafe {
        frame.write(TrapFrame {
            rip: spec.entry,
            cs: u64::from(USER_CODE_SELECTOR | 3),
            rflags: entry::user_rflags(0),
            rsp: spec.stack,
            ss: u64::from(USER_DATA_SELECTOR | 3),
            rdi: spec.arg,
            ..TrapFrame::default()
        });
    }
    context::init_area(k.thread_xsave(&t));
    k.thread_ready(CPU, t);
    Ok(h)
}

/// `clock_now(genre)` (70) : 0 `Monotonic` (ns depuis l'entrée du noyau),
/// 1 `Utc` (ns depuis 1970 ; `NotSupported` sans heure transmise).
fn clock_now(kind: u64) -> Result<u64, Error> {
    match kind {
        0 => Ok(wallclock::monotonic_ns()),
        1 => wallclock::utc_ns().ok_or(Error::NotSupported),
        _ => Err(Error::InvalidArgument),
    }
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
