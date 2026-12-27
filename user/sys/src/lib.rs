//! Bibliothèque minimale des programmes lancés par Basalte (jalon 1.5) : point
//! d'entrée `_start`, enveloppes des appels système en `asm!`, panique
//! terminée par `process_exit(EXIT_PANIC)`.
//!
//! Convention d'appel (conception, 4.4) : numéro dans `rax`, arguments
//! dans `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9` ; `syscall` détruit `rcx`
//! et `r11` ; retour dans `rax` (0 ou code d'erreur), résultats dans
//! `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9`.
//!
//! Un programme définit `basalte_main(arg: u64, messages: u64) -> !` (le
//! second mot : `rsi`, adresse du tampon de messages du fil initial
//! d'`init`, 0 ailleurs), appelé par `_start` avec les mots reçus du
//! noyau ; `init` peut déclarer aussi les troisième et cinquième (`rdx`,
//! `r8` : géométrie du tampon GOP, E4), le quatrième (`rcx`) valant 0.
//!
//! Fonctionnalité `alloc` : le module [`heap`], un tas borné prêt à
//! déclarer `#[global_allocator]`. Fonctionnalité `start` : le module
//! [`start`], le bloc de départ d'un service (capacités reçues et leurs
//! poignées).
#![no_std]

#[cfg(feature = "alloc")]
pub mod heap;
#[cfg(feature = "spawn")]
pub mod spawn;
#[cfg(feature = "start")]
pub mod start;

use core::arch::asm;
#[cfg(not(feature = "rustc-dep-of-std"))]
use core::arch::global_asm;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub use basalte_abi::{
    ABI_REVISION, ACCESS_EXECUTE, ACCESS_READ, ACCESS_REVOCABLE, ACCESS_WRITE, BUFFER_ACCEPT,
    BUFFER_DEADLINE, BUFFER_HANDLES, CACHE_DEFAULT, CACHE_UNCACHED, CACHE_WRITE_COMBINING,
    CAUSE_EXITED, CAUSE_FAULT, CAUSE_KILLED, CLOCK_INVARIANT, CLOCK_PAGE, CLOCK_TSC, CLOCK_UTC,
    CLOCK_WORDS, DMA_BLOCK_PAGES_MAX, DUPLICATE_SET_TAG, EXIT_FAILURE, EXIT_KILLED, EXIT_PANIC,
    Error, FUTEX_AGAIN, FUTEX_STEP, INFO_CACHE_MASK, INFO_CACHE_SHIFT, INFO_CACHE_UNCACHED,
    INFO_CACHE_WRITE_BACK, INFO_CACHE_WRITE_COMBINING, INFO_DEADLINE, INFO_NOTIFICATION,
    INIT_ACPI_TABLES, INIT_BOOT_IMAGE, INIT_CLOCK, INIT_DEVICE_ROOT, INIT_DMA_ARENA,
    INIT_FRAMEBUFFER, INIT_INTERRUPT_ROOT, INIT_IOPORTS_ROOT, INIT_KERNEL_LOG, INIT_LOG_ROOT,
    INIT_POWER, INIT_SELF, INIT_SMBIOS_TABLES, INIT_STATS, LOG_BURST_BYTES, LOG_BYTES_PER_SECOND,
    LOG_LINE_COST, LOG_LINE_MAX, LOG_NAME_MAX, LOG_RATE_MAX, MAX_MAP_PAGES, ObjectType,
    PIN_PAGES_MAX, POWER_OFF, POWER_REBOOT, PROCESS_CREATED, PROCESS_DEAD, PROCESS_DYING,
    PROCESS_NAME_MAX, PROCESS_RUNNING, PROCESS_SUPERVISOR, Rights, SERVER_TAG, STATS_CPU,
    STATS_CPU_WORDS, STATS_KERNEL, STATS_KERNEL_WORDS, STATS_MEMORY, STATS_MEMORY_WORDS,
    STATS_NEXT, STATS_PROCESS_BYTES, STATS_PROCESSES, STATS_PROCESSES_PER_READ, STATS_REWIND,
    STATS_VERSION, Syscall, THREAD_SPEC_VERSION, ThreadSpec, USER_END, info_word, message_info,
};

#[cfg(not(feature = "rustc-dep-of-std"))]
global_asm!(
    ".pushsection .text._start,\"ax\",@progbits",
    ".globl _start",
    "_start:",
    // Pile alignée sur 16 octets par le noyau ; `call` en pousse 8, comme
    // l'attend l'ABI System V à l'entrée d'une fonction.
    "xor ebp, ebp",
    "call basalte_main",
    "ud2",
    ".popsection",
);

/// Résultat brut d'un appel : `rax`, `rdi`, puis `rsi`, `rdx`, `r10`,
/// `r8`, `r9`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raw {
    pub rax: u64,
    pub rdi: u64,
    pub more: [u64; 5],
}

impl Raw {
    /// `Ok(rdi)` si `rax` vaut 0, l'erreur sinon (code inconnu :
    /// `InvalidArgument`).
    pub fn result(self) -> Result<u64, Error> {
        if self.rax == basalte_abi::SUCCESS {
            Ok(self.rdi)
        } else {
            Err(Error::from_code(self.rax).unwrap_or(Error::InvalidArgument))
        }
    }
}

/// Appel système `call` avec six arguments (les absents à zéro).
#[inline]
pub fn syscall(call: Syscall, args: [u64; 6]) -> Raw {
    #[cfg(feature = "test-hooks")]
    if let Some(count) = SYSCALL_COUNTS.get(call.number() as usize) {
        count.fetch_add(1, Ordering::Relaxed);
    }
    let (rax, rdi): (u64, u64);
    let mut more = [0u64; 5];
    // SAFETY: `syscall` entre dans le noyau, qui ne touche que les
    // registres de la convention (`rcx`, `r11` détruits, `rax` et les
    // registres des résultats rendus) et la mémoire que les arguments
    // désignent selon l'appel ; la pile n'est pas utilisée par
    // l'instruction.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") call.number() => rax,
            inlateout("rdi") args[0] => rdi,
            inlateout("rsi") args[1] => more[0],
            inlateout("rdx") args[2] => more[1],
            inlateout("r10") args[3] => more[2],
            inlateout("r8") args[4] => more[3],
            inlateout("r9") args[5] => more[4],
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    Raw { rax, rdi, more }
}

/// Appels au noyau faits par ce processus, par numéro (fonctionnalité
/// `test-hooks`, 0.33.1).
#[cfg(feature = "test-hooks")]
static SYSCALL_COUNTS: [AtomicU64; 128] = [const { AtomicU64::new(0) }; 128];

/// Appels `call` faits par ce processus jusqu'ici, tous fils compris
/// (fonctionnalité `test-hooks`).
#[cfg(feature = "test-hooks")]
pub fn syscall_count(call: Syscall) -> u64 {
    SYSCALL_COUNTS
        .get(call.number() as usize)
        .map_or(0, |c| c.load(Ordering::Relaxed))
}

/// Tous les appels `call` faits par ce processus jusqu'ici, tous numéros
/// et tous fils compris (fonctionnalité `test-hooks`).
#[cfg(feature = "test-hooks")]
pub fn syscall_total() -> u64 {
    SYSCALL_COUNTS
        .iter()
        .map(|c| c.load(Ordering::Relaxed))
        .sum()
}

/// Termine le processus avec le code `code`.
pub fn process_exit(code: u64) -> ! {
    syscall(Syscall::ProcessExit, [code, 0, 0, 0, 0, 0]);
    // Le noyau ne revient jamais d'un `process_exit` réussi.
    loop {
        core::hint::spin_loop();
    }
}

/// Écrit `bytes` sur la console de débogage du noyau (appel de
/// développement).
pub fn debug_write(bytes: &[u8]) -> Result<(), Error> {
    syscall(
        Syscall::DebugWrite,
        [bytes.as_ptr() as u64, bytes.len() as u64, 0, 0, 0, 0],
    )
    .result()
    .map(|_| ())
}

/// `memory_create(pages, 0, 0)` : `Memory` anonyme au compte de
/// l'appelant.
pub fn memory_create(pages: u64) -> Result<u64, Error> {
    syscall(Syscall::MemoryCreate, [pages, 0, 0, 0, 0, 0]).result()
}

/// `memory_create(pages, 0, compte)` : `Memory` anonyme débitée au compte
/// du processus `account` (poignée avec `MANAGE`), qui la possède : elle
/// meurt avec lui. C'est ainsi qu'`init` charge un service sans payer pour
/// lui.
pub fn memory_create_for(pages: u64, account: u64) -> Result<u64, Error> {
    syscall(Syscall::MemoryCreate, [pages, 0, account, 0, 0, 0]).result()
}

/// `memory_map(proc, mem, adresse, décalage, pages, accès)`.
pub fn memory_map(
    proc: u64,
    mem: u64,
    va: u64,
    offset: u64,
    pages: u64,
    access: u64,
) -> Result<(), Error> {
    syscall(Syscall::MemoryMap, [proc, mem, va, offset, pages, access])
        .result()
        .map(|_| ())
}

/// `memory_unmap(proc, adresse, pages)` → pages traitées par cet appel
/// (travail borné : l'appelant reprend à la suite tant qu'il en reste).
pub fn memory_unmap(proc: u64, va: u64, pages: u64) -> Result<u64, Error> {
    syscall(Syscall::MemoryUnmap, [proc, va, pages, 0, 0, 0]).result()
}

/// `memory_revoke(h)` (0.38.0) : reprend la mémoire `h`, dérivée avec
/// [`Rights::REVOKE`]. Au retour, plus aucune projection d'elle ni de ses
/// dérivées n'existe, nulle part, et toutes leurs poignées, `h` comprise,
/// sont mortes. [`Error::InvalidHandle`] : c'était déjà fait.
///
/// Seuls les processeurs sont arrêtés. Un périphérique qui atteint la place
/// par un attachement ou une épingle de la source, ou sans IOMMU, y écrit
/// encore : après cet appel, la retirer des tables de la carte ou arrêter
/// celle-ci, et attendre sa confirmation, avant de la réemployer.
pub fn memory_revoke(h: u64) -> Result<(), Error> {
    syscall(Syscall::MemoryRevoke, [h, 0, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `memory_protect(proc, adresse, pages, accès)` → pages traitées par cet
/// appel (comme [`memory_unmap`]).
pub fn memory_protect(proc: u64, va: u64, pages: u64, access: u64) -> Result<u64, Error> {
    syscall(Syscall::MemoryProtect, [proc, va, pages, access, 0, 0]).result()
}

/// Essais de `rdrand` avant de renoncer (recommandation d'Intel : dix).
const RDRAND_TRIES: u32 = 10;

/// Un mot du générateur matériel (`rdrand`) ; `None` si le processeur ne
/// l'annonce pas (`CPUID.01H:ECX` bit 30) ou s'il ne rend rien en
/// [`RDRAND_TRIES`] essais. L'appelant décide du repli et le dit.
pub fn hardware_random() -> Option<u64> {
    if core::arch::x86_64::__cpuid(1).ecx & 1 << 30 == 0 {
        return None;
    }
    for _ in 0..RDRAND_TRIES {
        let (value, ok): (u64, u8);
        // SAFETY: `rdrand` annoncé par `CPUID` à l'instant ; l'instruction
        // ne touche que son registre de sortie et les drapeaux (`CF` = 1 :
        // valeur valide, SDM vol. 2B).
        unsafe {
            asm!("rdrand {v}", "setc {ok}", v = out(reg) value, ok = out(reg_byte) ok, options(nomem, nostack));
        }
        if ok == 1 {
            return Some(value);
        }
    }
    None
}

/// Compteur de cycles (`rdtsc`), repli d'un placement sans `rdrand` : pas
/// une source d'aléa.
pub fn cycle_counter() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: `rdtsc` ne touche que `eax` et `edx` ; le noyau le laisse à
    // l'anneau 3 (`CR4.TSD` à 0).
    unsafe {
        asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack));
    }
    u64::from(hi) << 32 | u64::from(lo)
}

/// `process_create(quota, bande, notification, bits)` : rend la poignée
/// de l'enfant (état `Created`) ; la notification (0 : aucune) reçoit
/// `bits` à sa mort. Ajouter [`PROCESS_SUPERVISOR`] à la bande pour
/// que sa mort, même spontanée, entraîne celle de ses descendants.
pub fn process_create(quota: u64, band: u64, notification: u64, bits: u64) -> Result<u64, Error> {
    syscall(
        Syscall::ProcessCreate,
        [quota, band, notification, bits, 0, 0],
    )
    .result()
}

/// `process_grant(proc, h, droits)` : rend l'indice chez l'enfant.
pub fn process_grant(proc: u64, h: u64, rights: u64) -> Result<u64, Error> {
    syscall(Syscall::ProcessGrant, [proc, h, rights, 0, 0, 0]).result()
}

/// `process_start(proc)` : le noyau rend prêts au plus 64 fils garés par
/// appel et rend `WouldBlock` tant qu'il en reste ; on recommence.
pub fn process_start(proc: u64) -> Result<(), Error> {
    loop {
        match syscall(Syscall::ProcessStart, [proc, 0, 0, 0, 0, 0]).result() {
            Err(Error::WouldBlock) => continue,
            r => return r.map(|_| ()),
        }
    }
}

/// `process_set_budget(proc, temps_ns, période_ns)` : `proc` (pas encore
/// démarré) porte un groupe de budget neuf, pour lui et ses futurs
/// descendants.
pub fn process_set_budget(proc: u64, time_ns: u64, period_ns: u64) -> Result<(), Error> {
    syscall(
        Syscall::ProcessSetBudget,
        [proc, time_ns, period_ns, 0, 0, 0],
    )
    .result()
    .map(|_| ())
}

/// `process_kill(proc)` : le processus, puis ses descendants au fil de son
/// démontage.
pub fn process_kill(proc: u64) -> Result<(), Error> {
    syscall(Syscall::ProcessKill, [proc, 0, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// Ce que rend `process_status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// État (bits 0 à 7), cause (8 à 15), vecteur d'une faute (16 à 23).
    pub state: u64,
    /// Code de sortie, ou adresse de la faute.
    pub code: u64,
    pub used: u64,
    pub limit: u64,
    /// Temps de processeur, en nanosecondes.
    pub cpu_ns: u64,
    pub budget_waits: u64,
}

/// `process_status(proc)`.
pub fn process_status(proc: u64) -> Result<Status, Error> {
    let page = basalte_abi::PROCESS_STATUS_ACCOUNT;
    let raw = syscall(Syscall::ProcessStatus, [proc, page, 0, 0, 0, 0]);
    raw.result().map(|state| Status {
        state,
        code: raw.more[0],
        used: raw.more[1],
        limit: raw.more[2],
        cpu_ns: raw.more[3],
        budget_waits: raw.more[4],
    })
}

/// Ce que rend [`process_fault`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    /// État (bits 0 à 7), cause (8 à 15), vecteur (16 à 23), octet bas du
    /// code d'erreur (24 à 31).
    pub state: u64,
    /// Adresse de la faute (`CR2` d'une faute de page, l'instruction
    /// sinon).
    pub address: u64,
    /// Adresse de l'instruction fautive (0 sans faute).
    pub rip: u64,
}

/// `process_status(proc, PROCESS_STATUS_FAULT)` : la faute dont un
/// processus est mort (depuis 0.6.33).
pub fn process_fault(proc: u64) -> Result<Fault, Error> {
    let page = basalte_abi::PROCESS_STATUS_FAULT;
    let raw = syscall(Syscall::ProcessStatus, [proc, page, 0, 0, 0, 0]);
    raw.result().map(|state| Fault {
        state,
        address: raw.more[0],
        rip: raw.more[1],
    })
}

/// Ce que rend [`process_quota`], en pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quota {
    /// Débitées au compte du processus.
    pub used: u64,
    /// Réservées aux processus qu'il a créés.
    pub reserved: u64,
    pub limit: u64,
}

impl Quota {
    /// Ce que le processus peut encore débiter ou donner à un enfant.
    pub const fn free(&self) -> u64 {
        self.limit.saturating_sub(self.used + self.reserved)
    }
}

/// `process_status(proc, PROCESS_STATUS_QUOTA)` (depuis 0.37.0) : le quota
/// de `proc`, lu en un seul appel, donc au même instant.
pub fn process_quota(proc: u64) -> Result<Quota, Error> {
    let page = basalte_abi::PROCESS_STATUS_QUOTA;
    let raw = syscall(Syscall::ProcessStatus, [proc, page, 0, 0, 0, 0]);
    raw.result().map(|_| Quota {
        used: raw.more[0],
        reserved: raw.more[1],
        limit: raw.more[2],
    })
}

/// `process_status(proc, PROCESS_STATUS_ID)` : l'identifiant du processus
/// (depuis 0.12.0), donné par le noyau, jamais réutilisé. `proc` =
/// [`INIT_SELF`] : le sien, qu'aucun lanceur ne peut forger.
pub fn process_id(proc: u64) -> Result<u64, Error> {
    let page = basalte_abi::PROCESS_STATUS_ID;
    let raw = syscall(Syscall::ProcessStatus, [proc, page, 0, 0, 0, 0]);
    raw.result().map(|_| raw.more[0])
}

/// Entrée d'un fil, telle que `ThreadSpec::entry` la veut : un tremplin
/// fait par [`thread_entry!`].
pub type ThreadEntry = unsafe extern "C" fn();

/// Tremplin d'entrée d'un fil (0.33.1) : `thread_entry!(nom => main)`
/// définit le symbole `nom`, à donner à `ThreadSpec::entry`, qui appelle
/// `main(arg)` (`extern "C" fn(u64) -> !`).
///
/// Le noyau pose `rsp` sur le sommet donné, aligné sur 16 ; une fonction
/// `extern "C"` suppose à son entrée `rsp + 8` aligné, comme après un
/// `call`. Entrer directement dans `main` la laisse décalée de 8 :
/// variables alignées sur 16 mal placées, `movaps` en faute. Le tremplin
/// fait ce `call`.
#[macro_export]
macro_rules! thread_entry {
    ($entry:ident => $main:path) => {
        ::core::arch::global_asm!(
            concat!(".globl ", stringify!($entry)),
            concat!(stringify!($entry), ":"),
            "call {main}",
            "ud2",
            main = sym $main,
        );
        unsafe extern "C" {
            fn $entry();
        }
    };
}

/// `thread_create(proc, spec)` : rend la poignée du fil.
pub fn thread_create(proc: u64, spec: &ThreadSpec) -> Result<u64, Error> {
    let at = core::ptr::from_ref(spec) as u64;
    syscall(Syscall::ThreadCreate, [proc, at, 0, 0, 0, 0]).result()
}

/// `thread_set_fault_handler(entrée, pile)` (depuis 0.12.0) : à sa
/// prochaine exception (faute de page, `#GP`, `#UD`…), le fil appelant
/// reprend une fois à `entry` sur la pile `stack` au lieu que son processus
/// meure, avec `rdi` l'adresse fautive (`CR2`, ou l'instruction), `rsi`
/// l'instruction fautive, `rdx` le vecteur, `rcx` le code d'erreur :
/// `extern "C" fn(adresse, rip, vecteur, code) -> !`. Le relais ne sert
/// qu'une fois (une faute dans le relais tue le processus) ; `entry` nul
/// le retire. C'est ce dont `std` a besoin pour écrire « has overflowed
/// its stack » (pile de secours propre à chaque fil).
pub fn thread_set_fault_handler(entry: u64, stack: u64) -> Result<(), Error> {
    syscall(Syscall::ThreadSetFaultHandler, [entry, stack, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `thread_set_tls(base)` : base de `FS` du fil appelant.
pub fn thread_set_tls(base: u64) -> Result<(), Error> {
    syscall(Syscall::ThreadSetTls, [base, 0, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `thread_yield` : cède le cœur.
pub fn thread_yield() {
    syscall(Syscall::ThreadYield, [0; 6]);
}

/// `thread_exit` : termine le fil appelant.
pub fn thread_exit() -> ! {
    syscall(Syscall::ThreadExit, [0; 6]);
    loop {
        core::hint::spin_loop();
    }
}

/// `clock_now(genre)` : 0 `Monotonic`, 1 `Utc` ; nanosecondes.
pub fn clock_now(kind: u64) -> Result<u64, Error> {
    syscall(Syscall::ClockNow, [kind, 0, 0, 0, 0, 0]).result()
}

/// Horloge monotone lue sans appel au noyau (0.15.0, demande A24) : la
/// page de l'horloge (`CLOCK_PAGE`), projetée en lecture seule par le
/// noyau à sa première lecture, donne exactement `clock_now(0)` au même
/// instant (même origine, même conversion du TSC). Si la page ne la donne
/// pas (`CLOCK_TSC` absent), l'appel `clock_now(0)` ; 0 s'il échoue
/// aussi. Exige un noyau 0.15.0 ou plus : avant, l'adresse n'est pas
/// projetée et sa lecture est une faute.
pub fn clock_monotonic() -> u64 {
    basalte_abi::clock_read(clock_word, ordered_cycle_counter)
        .unwrap_or_else(|| clock_now(0).unwrap_or(0))
}

/// Heure murale (UTC, ns depuis 1970) lue sans appel ni capacité (0.20.0,
/// demande K4) : horloge monotone de la page plus l'origine UTC que le
/// noyau y publie ; sans elle (`CLOCK_UTC` absent), l'appel
/// `clock_now(1)`, qui rend `NotSupported` si le noyau n'a pas l'heure.
pub fn clock_utc() -> Result<u64, Error> {
    match basalte_abi::clock_read_utc(clock_word, ordered_cycle_counter) {
        Some(ns) => Ok(ns),
        None => clock_now(1),
    }
}

/// `clock_set(capacité, utc_ns)` (0.20.0) : règle l'heure murale ; la
/// capacité de l'heure avec `MANAGE` est exigée (manifeste : `clock`).
pub fn clock_set(h: u64, utc_ns: u64) -> Result<(), Error> {
    syscall(Syscall::ClockSet, [h, utc_ns, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// Mot `i` de la page de l'horloge.
fn clock_word(i: usize) -> u64 {
    debug_assert!(i < CLOCK_WORDS);
    let page = CLOCK_PAGE as *const AtomicU64;
    // SAFETY: depuis 0.15.0, le noyau projette dans tout espace la page de
    // l'horloge en lecture seule, à sa première lecture, et ne la retire
    // jamais ; `i` < `CLOCK_WORDS` (mots alignés de la page). Le noyau
    // seul y écrit (séquence, `basalte_abi::clock_read`).
    unsafe { (*page.add(i)).load(Ordering::Acquire) }
}

/// `lfence; rdtsc` : le compteur lu après les chargements qui précèdent,
/// comme le noyau pour `clock_now`.
fn ordered_cycle_counter() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: `lfence` et `rdtsc` ne touchent que `eax` et `edx` ; le noyau
    // laisse `rdtsc` à l'anneau 3 (`CR4.TSD` à 0).
    unsafe {
        asm!("lfence", "rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack));
    }
    u64::from(hi) << 32 | u64::from(lo)
}

/// Durée maximale d'un appel à [`spin_delay`], en nanosecondes.
pub const MAX_SPIN_NS: u64 = 2_000_000;

/// Attend au moins `ns` nanosecondes à l'horloge monotone. Pour les
/// délais courts d'un contrôleur seulement : le fil reste préemptible
/// et consomme son budget, une préemption peut prolonger l'attente.
/// Au-delà de 2 ms, rend `InvalidArgument` sans attendre.
pub fn spin_delay(ns: u64) -> Result<(), Error> {
    if ns > MAX_SPIN_NS {
        return Err(Error::InvalidArgument);
    }
    let deadline = clock_now(0)?
        .checked_add(ns)
        .ok_or(Error::InvalidArgument)?;
    // Un appel par tour, et non l'horloge de la page (`clock_monotonic`) :
    // la première lecture de la page peut demander une table de pages au
    // compte du processus, et un pilote au compte épuisé fauterait au lieu
    // d'attendre. Borné à 2 ms, pour les délais courts d'un contrôleur.
    while clock_now(0)? < deadline {
        core::hint::spin_loop();
    }
    Ok(())
}

/// `notification_create()` : rend la poignée (tous les droits).
pub fn notification_create() -> Result<u64, Error> {
    syscall(Syscall::NotificationCreate, [0; 6]).result()
}

/// `notify(notif, bits)`.
pub fn notify(notification: u64, bits: u64) -> Result<(), Error> {
    syscall(Syscall::Notify, [notification, bits, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `wait(notif, échéance)` : bits reçus ; échéance absolue en ns
/// monotones, 0 ne pas attendre, `u64::MAX` aucune. `NOTIFY_ORPHANED`
/// (bit 63) : plus personne ne peut la signaler, et chaque appel le rend
/// aussitôt ; une boucle doit alors s'arrêter.
pub fn wait(notification: u64, deadline: u64) -> Result<u64, Error> {
    syscall(Syscall::Wait, [notification, deadline, 0, 0, 0, 0]).result()
}

/// `futex_wait(adresse, valeur, échéance)` : attend sur le mot `word` tant
/// qu'il vaut `value`, jusqu'à un `futex_wake` (`Ok`) ou l'échéance
/// (`TimedOut` ; absolue en ns monotones, `u64::MAX` aucune) ; `WouldBlock`
/// si le mot diffère ou si l'échéance est 0. Un parcours des clés pas fini
/// ([`FUTEX_AGAIN`]) est recommencé.
pub fn futex_wait(word: &AtomicU32, value: u32, deadline: u64) -> Result<(), Error> {
    let addr = word.as_ptr() as u64;
    loop {
        match syscall(Syscall::FutexWait, [addr, value.into(), deadline, 0, 0, 0]).result() {
            Ok(FUTEX_AGAIN) => continue,
            r => return r.map(|_| ()),
        }
    }
}

/// `futex_wake(adresse, n)` : réveille au plus `n` fils qui attendent sur
/// `word`, dans l'ordre d'arrivée, et rend leur nombre. Le noyau en réveille
/// au plus [`FUTEX_STEP`] par appel, et rend un parcours des clés pas fini
/// (`rsi` = 1) sans rien réveiller : l'enveloppe recommence.
pub fn futex_wake(word: &AtomicU32, n: u64) -> Result<u64, Error> {
    let addr = word.as_ptr() as u64;
    let mut woken = 0;
    while woken < n {
        let raw = syscall(Syscall::FutexWake, [addr, n - woken, 0, 0, 0, 0]);
        let partial = raw.more[0] != 0;
        let got = raw.result()?;
        woken += got;
        if !partial && got < FUTEX_STEP {
            break;
        }
    }
    Ok(woken)
}

/// Ce que rend `system_stats`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    /// Trames libres et totales.
    pub free: u64,
    pub total: u64,
    /// Temps de repos du cœur, en nanosecondes.
    pub idle_ns: u64,
    /// Cœurs en service.
    pub cpus: u64,
    /// Repos finis par un battement de la minuterie (depuis 0.4.44).
    pub idle_timer_wakes: u64,
    /// Pas de démontage servis par le cœur (depuis 0.4.44).
    pub reap_steps: u64,
}

/// `system_stats(racine, cœur)`.
pub fn system_stats(root: u64, cpu: u64) -> Result<Stats, Error> {
    let raw = syscall(Syscall::SystemStats, [root, cpu, 0, 0, 0, 0]);
    raw.result().map(|free| Stats {
        free,
        total: raw.more[0],
        idle_ns: raw.more[1],
        cpus: raw.more[2],
        idle_timer_wakes: raw.more[3],
        reap_steps: raw.more[4],
    })
}

/// `system_stats(racine, cœur, SYSTEM_STATS_SCHED)` : passages directs
/// faits par le cœur (chemin rapide, depuis 0.6.3).
pub fn system_direct_switches(root: u64, cpu: u64) -> Result<u64, Error> {
    syscall(
        Syscall::SystemStats,
        [root, cpu, basalte_abi::SYSTEM_STATS_SCHED, 0, 0, 0],
    )
    .result()
}

/// `system_stats(racine, cœur, SYSTEM_STATS_SCHED)` : interruptions de
/// périphérique et battements de la minuterie reçus par le cœur (depuis
/// 0.6.6 ; les interruptions sont celles du cœur depuis 0.26.0, toutes
/// avant).
pub fn system_interrupt_counts(root: u64, cpu: u64) -> Result<(u64, u64), Error> {
    let r = syscall(
        Syscall::SystemStats,
        [root, cpu, basalte_abi::SYSTEM_STATS_SCHED, 0, 0, 0],
    );
    let (device, ticks) = (r.more[0], r.more[1]);
    r.result().map(|_| (device, ticks))
}

/// `system_stats(racine, cœur, SYSTEM_STATS_SCHED)` : interruptions
/// parasites (vecteur sans objet lié ou étranger), sur un vecteur étranger
/// (16 à 32, 255), et mises en étranglement (depuis 0.6.13).
pub fn system_interrupt_strays(root: u64, cpu: u64) -> Result<(u64, u64, u64), Error> {
    let r = syscall(
        Syscall::SystemStats,
        [root, cpu, basalte_abi::SYSTEM_STATS_SCHED, 0, 0, 0],
    );
    let (stray, foreign, throttled) = (r.more[2], r.more[3], r.more[4]);
    r.result().map(|_| (stray, foreign, throttled))
}

/// `interrupt_trigger(irq, 3, vecteur)` (noyau de test) : le périphérique
/// simulé lève `vector` (16 à 255) au lieu du vecteur de `irq`.
pub fn interrupt_trigger_vector(irq: u64, vector: u64) -> Result<(), Error> {
    syscall(Syscall::InterruptTrigger, [irq, 3, vector, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `interrupt_trigger(irq, 2, battements)` (noyau de test) : ligne coincée
/// sur le vecteur pendant `ticks` battements (S1).
pub fn interrupt_trigger_stuck(irq: u64, ticks: u64) -> Result<(), Error> {
    syscall(Syscall::InterruptTrigger, [irq, 2, ticks, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `handle_close(h)`.
pub fn handle_close(h: u64) -> Result<(), Error> {
    syscall(Syscall::HandleClose, [h, 0, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `handle_duplicate(h, droits, étiquette, drapeaux)` → nouvelle poignée.
pub fn handle_duplicate(h: u64, rights: u64, tag: u64, flags: u64) -> Result<u64, Error> {
    syscall(Syscall::HandleDuplicate, [h, rights, tag, flags, 0, 0]).result()
}

/// Ce que rend `handle_info` : mot (type, droits, drapeaux), taille en
/// octets d'une `Memory`, étiquette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub word: u64,
    pub bytes: u64,
    pub tag: u64,
}

/// `handle_info(h, preuve)`.
pub fn handle_info(h: u64, proof: u64) -> Result<Info, Error> {
    let raw = syscall(Syscall::HandleInfo, [h, proof, 0, 0, 0, 0]);
    raw.result().map(|word| Info {
        word,
        bytes: raw.more[0],
        tag: raw.more[1],
    })
}

/// `object_destroy(h)`.
pub fn object_destroy(h: u64) -> Result<(), Error> {
    syscall(Syscall::ObjectDestroy, [h, 0, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `memory_derive(h, décalage, pages, droits, cache)` → poignée.
pub fn memory_derive(
    h: u64,
    offset: u64,
    pages: u64,
    rights: u64,
    cache: u64,
) -> Result<u64, Error> {
    syscall(Syscall::MemoryDerive, [h, offset, pages, rights, cache, 0]).result()
}

/// `memory_physical(h)` → adresse physique de base.
pub fn memory_physical(h: u64) -> Result<u64, Error> {
    syscall(Syscall::MemoryPhysical, [h, 0, 0, 0, 0, 0]).result()
}

/// `dma_confined(périphérique)` (0.43.0) : vrai si les requêtes DMA de la
/// fonction PCI dont `device` est la page de configuration (droit `READ`)
/// sont traduites par une IOMMU en marche : en mémoire vive, elles
/// n'atteignent que ce qu'on lui attache et ce que le noyau lui garde.
/// Toujours faux hors du bus 0 (0.44.1) : derrière un pont, des cartes
/// peuvent s'écrire sans passer par l'IOMMU.
pub fn dma_confined(device: u64) -> Result<bool, Error> {
    syscall(Syscall::DmaConfined, [device, 0, 0, 0, 0, 0])
        .result()
        .map(|told| told == 1)
}

/// `memory_attach(mémoire, périphérique)` (0.18.0) : ouvre la mémoire DMA
/// `h` (droit `DMA`) à la seule fonction PCI dont `device` est la page de
/// configuration (droit `WRITE`), dans son domaine de l'IOMMU ; sa fin
/// l'en retire. Sans IOMMU : réussit sans effet.
pub fn memory_attach(h: u64, device: u64) -> Result<(), Error> {
    syscall(Syscall::MemoryAttach, [h, device, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `memory_create_dma(autorité, pages)` (0.19.0) → poignée vers un bloc
/// DMA contigu, aligné et mis à zéro, pris hors de l'arène : `autorité`
/// est une poignée de l'arène avec `DMA` ; `pages` de 1 à
/// `DMA_BLOCK_PAGES_MAX`, arrondies à la puissance de deux supérieure et
/// débitées au compte de l'appelant.
pub fn memory_create_dma(authority: u64, pages: u64) -> Result<u64, Error> {
    syscall(Syscall::MemoryCreateDma, [authority, pages, 0, 0, 0, 0]).result()
}

/// `memory_pin(autorité, source)` (0.22.0, demande K3) → épingle de la
/// mémoire vive `source` (`READ`, qui peut venir d'un autre processus),
/// autorité : l'arène avec `DMA`. Les pages de la source sont tenues tant
/// que l'épingle vit ; leurs adresses par [`memory_pin_page`] ; elle
/// s'attache à une fonction par [`memory_attach`].
pub fn memory_pin(authority: u64, source: u64) -> Result<u64, Error> {
    syscall(Syscall::MemoryPin, [authority, source, 0, 0, 0, 0]).result()
}

/// `memory_pin_page(épingle, page)` (0.22.0) → adresse physique de la
/// page `page` de l'épingle.
pub fn memory_pin_page(pin: u64, page: u64) -> Result<u64, Error> {
    syscall(Syscall::MemoryPinPage, [pin, page, 0, 0, 0, 0]).result()
}

/// `endpoint_create()` → poignée.
pub fn endpoint_create() -> Result<u64, Error> {
    syscall(Syscall::EndpointCreate, [0; 6]).result()
}

/// Dérive de la racine une plage contiguë de `count` ports à partir de `first`.
pub fn ioports_derive(root: u64, first: u64, count: u64) -> Result<u64, Error> {
    syscall(Syscall::IoPortsDerive, [root, first, count, 0, 0, 0]).result()
}

/// Mémoire de la machine, figée au démarrage (`system_info`, page
/// `SYSTEM_INFO_MEMORY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryInfo {
    /// Octets que le noyau distribue.
    pub usable: u64,
    /// Octets de mémoire vive de la carte du micrologiciel (`usable`
    /// compris) ; moins que la mémoire installée.
    pub ram: u64,
}

/// `system_info(SYSTEM_INFO_MEMORY)` : aucune capacité n'est demandée.
pub fn system_memory() -> Result<MemoryInfo, Error> {
    let raw = system_info(basalte_abi::SYSTEM_INFO_MEMORY);
    raw.result().map(|usable| MemoryInfo {
        usable,
        ram: raw.more[0],
    })
}

/// `system_info(SYSTEM_INFO_CPUS)` (depuis 0.12.0) : cœurs qui servent des fils,
/// sans capacité.
pub fn cpu_count() -> Result<u64, Error> {
    system_info(basalte_abi::SYSTEM_INFO_CPUS).result()
}

/// `system_info(page)` brut : `InvalidArgument` hors des pages connues.
pub fn system_info(page: u64) -> Raw {
    syscall(Syscall::SystemInfo, [page, 0, 0, 0, 0, 0])
}

/// `system_power(capacité, demande)` : éteint (`POWER_OFF`) ou redémarre
/// (`POWER_REBOOT`) la machine. `power` est la capacité d'arrêt (`MANAGE`),
/// que le manifeste donne par `caps = [power]` ; sans elle, `InvalidHandle`,
/// `WrongType` ou `AccessDenied`, et rien n'est fait. Ne revient pas si la
/// machine s'éteint ou redémarre. Revient avec `NotSupported` si la machine
/// ne décrit pas d'arrêt par l'ACPI (rien n'a été tenté) et `TimedOut` si
/// l'arrêt écrit n'a pas eu d'effet : le système continue. Le redémarrage
/// ne revient jamais (son dernier moyen est une triple faute).
pub fn system_power(power: u64, request: u64) -> Error {
    match syscall(Syscall::SystemPower, [power, request, 0, 0, 0, 0]).result() {
        Err(e) => e,
        // Le noyau ne rend jamais un succès : la machine est éteinte.
        Ok(_) => Error::BadState,
    }
}

/// `log_create(racine, nom)` : journal de service au nom `name` (15 octets
/// au plus : minuscules, chiffres, tirets), tiré de la racine
/// (`INIT_LOG_ROOT`, `MANAGE`). C'est `init` qui s'en sert, pour la
/// capacité `log` d'un manifeste.
pub fn log_create(root: u64, name: &[u8]) -> Result<u64, Error> {
    log_create_rate(root, name, 0)
}

/// `log_create(racine, nom, débit)` (0.14.0, A23) : journal au débit
/// `rate` octets par seconde, de `LOG_BYTES_PER_SECOND` (0 : ce défaut) à
/// `LOG_RATE_MAX` ; `InvalidArgument` hors de là. Pour la capacité
/// `log:rate=…` d'un manifeste.
pub fn log_create_rate(root: u64, name: &[u8], rate: u64) -> Result<u64, Error> {
    syscall(
        Syscall::LogCreate,
        [root, name.as_ptr() as u64, name.len() as u64, rate, 0, 0],
    )
    .result()
}

/// `log_write(journal, texte)` : une ligne du journal du noyau, écrite
/// `nom: texte`, dans tout noyau (`WRITE`). `LOG_LINE_MAX` octets au plus,
/// sans fin de ligne (une seule en fin de texte est retirée ; tout autre
/// octet hors de l'ASCII imprimable devient `?`). `Busy` quand le débit du
/// journal est épuisé (`LOG_BURST_BYTES`, puis `LOG_BYTES_PER_SECOND`) :
/// la ligne est perdue, et la prochaine acceptée est précédée de
/// `nom: N lines dropped`.
pub fn log_write(log: u64, text: &[u8]) -> Result<(), Error> {
    syscall(
        Syscall::LogWrite,
        [log, text.as_ptr() as u64, text.len() as u64, 0, 0, 0],
    )
    .result()
    .map(|_| ())
}

/// Ce que rend [`log_read`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogRead {
    /// Octets copiés au début du tampon de messages du fil (256 au plus) ;
    /// 0 : rien de neuf depuis le curseur.
    pub len: u64,
    /// Curseur de la lecture suivante.
    pub next: u64,
    /// Octets recouverts avant d'être lus, sautés (le journal tient
    /// 64 Kio).
    pub lost: u64,
}

/// `log_read(racine, curseur)` (0.31.0) : relit le journal du noyau à
/// partir de `cursor` (octets écrits depuis le démarrage ; 0 : le plus
/// ancien gardé), par la capacité `log-read`. Les octets arrivent au
/// début du tampon de messages du fil. Jamais bloquant : pour attendre la
/// suite, rappeler plus tard.
pub fn log_read(h: u64, cursor: u64) -> Result<LogRead, Error> {
    let raw = syscall(Syscall::LogRead, [h, cursor, 0, 0, 0, 0]);
    raw.result().map(|len| LogRead {
        len,
        next: raw.more[0],
        lost: raw.more[1],
    })
}

/// `stats_read(stats, page, argument)` (0.32.0) : une page des
/// statistiques du système (`STATS_CPU`, `STATS_MEMORY`,
/// `STATS_PROCESSES`, `STATS_KERNEL`), écrite au début du tampon de messages du fil, par
/// la capacité `stats`. Rend (mots ou fiches écrits, s'il en reste).
/// Jamais bloquant.
pub fn stats_read(h: u64, page: u64, arg: u64) -> Result<(u64, bool), Error> {
    let raw = syscall(Syscall::StatsRead, [h, page, arg, 0, 0, 0]);
    raw.result().map(|n| (n, raw.more[0] != 0))
}

/// `process_name(processus, nom)` (0.32.0) : nomme un processus dont on
/// tient `MANAGE` (minuscules, chiffres, tirets, 15 octets au plus), nom
/// que lit `stats_read`.
pub fn process_name(proc: u64, name: &[u8]) -> Result<(), Error> {
    syscall(
        Syscall::ProcessName,
        [proc, name.as_ptr() as u64, name.len() as u64, 0, 0, 0],
    )
    .result()
    .map(|_| ())
}

/// Lit un octet du port absolu `port` (`READ`).
pub fn ioports_read(ports: u64, port: u64) -> Result<u8, Error> {
    syscall(Syscall::IoPortsRead, [ports, port, 0, 0, 0, 0])
        .result()
        .map(|value| value as u8)
}

/// Écrit un octet sur le port absolu `port` (`WRITE`).
pub fn ioports_write(ports: u64, port: u64, value: u8) -> Result<(), Error> {
    syscall(
        Syscall::IoPortsWrite,
        [ports, port, u64::from(value), 0, 0, 0],
    )
    .result()
    .map(|_| ())
}

/// `interrupt_create(racine, cœur)` → poignée. Depuis 0.26.0, tout cœur
/// qui sert des fils : le vecteur lui est dirigé (message MSI rendu par
/// [`interrupt_msi_message`]).
pub fn interrupt_create(root: u64, cpu: u64) -> Result<u64, Error> {
    syscall(Syscall::InterruptCreate, [root, cpu, 0, 0, 0, 0]).result()
}

/// Réserve une interruption ISA. La broche reste masquée jusqu'à
/// [`interrupt_bind`]. Une ligne de niveau l'est ensuite de chaque
/// livraison à [`interrupt_ack`] ; une ligne sur front (clavier, souris)
/// ne l'est jamais : le front reçu avant l'acquittement est retenu et
/// signalé par [`interrupt_ack`], une fois. Vider le périphérique après
/// la liaison (une ligne déjà levée ne produit aucun front), puis à
/// chaque signal avant d'acquitter.
pub fn interrupt_create_line(root: u64, irq: u64) -> Result<u64, Error> {
    syscall(Syscall::InterruptCreateLine, [root, irq, 0, 0, 0, 0]).result()
}

/// `interrupt_bind(irq, notif, bits)` : chaque interruption du vecteur
/// signale `bits` à la notification, jusqu'à l'acquittement.
pub fn interrupt_bind(irq: u64, notification: u64, bits: u64) -> Result<(), Error> {
    syscall(Syscall::InterruptBind, [irq, notification, bits, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `interrupt_ack(irq)` : le vecteur peut signaler de nouveau (aussitôt si
/// une interruption attendait).
pub fn interrupt_ack(irq: u64) -> Result<(), Error> {
    syscall(Syscall::InterruptAck, [irq, 0, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `interrupt_trigger(irq)` (noyau de test, `debug-syscalls`) : interruption
/// du vecteur envoyée par logiciel.
pub fn interrupt_trigger(irq: u64) -> Result<(), Error> {
    syscall(Syscall::InterruptTrigger, [irq, 0, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `interrupt_trigger(irq, 1)` (noyau de test) : l'interruption part au
/// prochain repos du cœur, reçue dans l'anneau 0.
pub fn interrupt_trigger_at_rest(irq: u64) -> Result<(), Error> {
    syscall(Syscall::InterruptTrigger, [irq, 1, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `notification_bind(notif, ep)` : les bits de la notification sont reçus
/// par `receive` sur `ep` (`info` = `NOTIFICATION`, bits dans `label`).
pub fn notification_bind(notification: u64, ep: u64) -> Result<(), Error> {
    syscall(Syscall::NotificationBind, [notification, ep, 0, 0, 0, 0])
        .result()
        .map(|_| ())
}

/// `endpoint_revoke(ep, masque, valeur)` (`MANAGE`) : nombre de poignées
/// `SEND` (sans `RECEIVE` ni `MANAGE`) vidées dont `étiquette & masque ==
/// valeur` ; les appels bornés sont repris jusqu'à la fin.
pub fn endpoint_revoke(ep: u64, mask: u64, value: u64) -> Result<u64, Error> {
    let mut total = 0;
    loop {
        let raw = syscall(Syscall::EndpointRevoke, [ep, mask, value, 0, 0, 0]);
        let more = raw.more[0] != 0;
        total += raw.result()?;
        if !more {
            return Ok(total);
        }
    }
}

/// `interrupt_msi_message(irq)` → (adresse, donnée).
pub fn interrupt_msi_message(irq: u64) -> Result<(u64, u64), Error> {
    let raw = syscall(Syscall::InterruptMsiMessage, [irq, 0, 0, 0, 0, 0]);
    raw.result().map(|address| (address, raw.more[0]))
}

/// Message reçu : étiquette de la poignée `SEND` de l'appelant (`rdi` ; 0
/// pour une réponse), mot `info` livré (`rsi`) et quatre mots (`rdx`,
/// `r10`, `r8`, `r9`). Octets et poignées installées : dans le tampon de
/// messages du fil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message {
    pub label: u64,
    pub info: u64,
    pub words: [u64; 4],
}

impl Message {
    fn from_raw(raw: Raw) -> Result<Self, Error> {
        let [info, w0, w1, w2, w3] = raw.more;
        raw.result().map(|label| Self {
            label,
            info,
            words: [w0, w1, w2, w3],
        })
    }
}

/// `call(ep, info, mr0…mr3)` : envoie le message (octets et poignées dans
/// le tampon de messages du fil) et attend la réponse.
pub fn call(ep: u64, info: u64, words: [u64; 4]) -> Result<Message, Error> {
    let [w0, w1, w2, w3] = words;
    Message::from_raw(syscall(Syscall::Call, [ep, info, w0, w1, w2, w3]))
}

/// `call` à échéance (0.30.0) : écrit `deadline` (absolue, en ns
/// monotones, comme `clock_now`) à l'octet 280 du tampon de messages
/// `buffer` du fil, puis appelle avec `DEADLINE`. `Err(TimedOut)` si la
/// réponse n'est pas venue à l'échéance, que l'appel soit resté en file
/// (jamais livré) ou que le serveur le tienne encore (sa réponse lui sera
/// refusée). Le reste comme [`call`].
///
/// # Safety
///
/// `buffer` est l'adresse du tampon de messages du fil appelant (une page
/// projetée en écriture).
pub unsafe fn call_until(
    buffer: u64,
    ep: u64,
    info: u64,
    words: [u64; 4],
    deadline: u64,
) -> Result<Message, Error> {
    // SAFETY: tampon de messages du fil, page projetée en écriture
    // (contrat de l'appelant) ; mot aligné à l'octet 280.
    unsafe { ((buffer + BUFFER_DEADLINE) as *mut u64).write_volatile(deadline) };
    call(ep, info | INFO_DEADLINE, words)
}

/// `receive(ep, échéance)` : appel le plus ancien en file, ou attente
/// (échéance absolue en ns monotones, `u64::MAX` aucune, 0 : `WouldBlock`).
pub fn receive(ep: u64, deadline: u64) -> Result<Message, Error> {
    Message::from_raw(syscall(Syscall::Receive, [ep, deadline, 0, 0, 0, 0]))
}

/// `reply(info, mr0…mr3)` : répond au dernier appel reçu par le fil.
pub fn reply(info: u64, words: [u64; 4]) -> Result<(), Error> {
    let [w0, w1, w2, w3] = words;
    syscall(Syscall::Reply, [info, w0, w1, w2, w3, 0])
        .result()
        .map(|_| ())
}

/// `reply_receive(ep, info, mr0…mr3)` : répond (s'il tient un appel), puis
/// reçoit ; échéance à l'octet 280 du tampon si `info` porte `DEADLINE`.
pub fn reply_receive(ep: u64, info: u64, words: [u64; 4]) -> Result<Message, Error> {
    let [w0, w1, w2, w3] = words;
    Message::from_raw(syscall(Syscall::ReplyReceive, [ep, info, w0, w1, w2, w3]))
}

#[cfg(not(any(test, feature = "rustc-dep-of-std")))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    process_exit(EXIT_PANIC)
}
