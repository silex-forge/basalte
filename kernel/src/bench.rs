//! Mesures de démarrage (fonctionnalité `bench`, jalon 1.5) : coût des
//! primitives des protections spéculatives, chacune répétée [`ROUNDS`]
//! fois et rendue en ns par le TSC. Ligne
//! `spec: cost ibpb <n> ns, verw <n> ns, cr3 <n> ns, ibrs <n> ns` (`absent`
//! pour une primitive que ce processeur n'offre pas ou que le noyau
//! n'emploie pas). L'aller-retour d'un appel nul et les changements de
//! fil et de processus sont mesurés par l'`init` de test (`rdi` = 2).

use core::arch::asm;
use core::fmt;

use basalte_cpufeat::V2;
use basalte_trap::KERNEL_DATA_SELECTOR;

use crate::{cpu, features, println};

/// Répétitions de chaque primitive.
const ROUNDS: u64 = 1000;

/// Cycles du TSC passés à attendre l'horloge au démarrage (étalonnage et
/// contrôles de la minuterie, départ des autres cœurs), ôtés du travail
/// du démarrage (0.24.0).
static CLOCK_WAITS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Retient les cycles d'attente de l'horloge du démarrage.
pub fn set_clock_waits(cycles: u64) {
    CLOCK_WAITS.store(cycles, core::sync::atomic::Ordering::Relaxed);
}

/// Écrit `bench: boot work <n> us outside the clock waits` : `elapsed`
/// cycles du TSC depuis l'entrée du noyau, moins les attentes de
/// l'horloge. `xtask` le rapporte au travail de référence (0.24.0) : les
/// attentes, réglées sur l'horloge, ne disent rien du noyau.
pub fn boot_work(elapsed: u64, tsc_hz: u64) {
    let waits = CLOCK_WAITS.load(core::sync::atomic::Ordering::Relaxed);
    let us = elapsed.saturating_sub(waits) * 1_000_000 / tsc_hz.max(1);
    println!("bench: boot work {us} us outside the clock waits");
}

/// Pas du travail de référence ([`basalte_abi::reference`]) qu'ajoute
/// le noyau `bench-regression` au démarrage : une régression de ×1,5 du
/// démarrage relevé (44 ms hors attentes de l'horloge, 113 700 tours de
/// référence, `BENCH_NOMINALS` de `xtask`). Dans le noyau, au démarrage,
/// un tour coûte 10 % de moins que dans `init` (relevé : 56 850 tours
/// ajoutaient 20 ms) : 62 500 tours.
#[cfg(feature = "bench-regression")]
pub const BOOT_REGRESSION_STEPS: u32 = 62_500 * basalte_abi::reference::REFERENCE_STEPS;

/// Pas ajoutés à chaque changement d'espace par le noyau
/// `bench-regression` : la moitié d'un changement de processus relevé
/// (4 321 ‰ du tour de référence), une régression de ×1,5.
#[cfg(feature = "bench-regression")]
pub const SWITCH_REGRESSION_STEPS: u32 = 2_160 * basalte_abi::reference::REFERENCE_STEPS / 1000;

/// Régression injectée (noyau `bench-regression`, 0.24.0) : `steps` pas
/// du travail de référence, un coût en cycles du cœur comme celui d'un
/// vrai code ajouté.
#[cfg(feature = "bench-regression")]
pub fn injected_regression(steps: u32) {
    basalte_abi::reference::reference_steps(1, steps);
}

const MSR_SPEC_CTRL: u32 = 0x48;
const MSR_PRED_CMD: u32 = 0x49;

/// Coût d'une primitive : ns par répétition, ou absente.
struct Cost(Option<u64>);

impl fmt::Display for Cost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(ns) => write!(f, "{ns} ns"),
            None => f.write_str("absent"),
        }
    }
}

/// Durée moyenne de `step` en ns (TSC à `tsc_hz`).
fn measure(tsc_hz: u64, mut step: impl FnMut()) -> Cost {
    let start = cpu::rdtsc();
    for _ in 0..ROUNDS {
        step();
    }
    let cycles = cpu::rdtsc().wrapping_sub(start);
    Cost(Some(basalte_sched::elapsed_ns(0, cycles, tsc_hz) / ROUNDS))
}

/// Écrit `spec: cost …`. Interruptions indifférentes ; un seul cœur.
pub fn spec_cost(tsc_hz: u64) {
    let spec = features::get().spec;
    let ibpb = if spec.ibpb {
        // SAFETY: `IA32_PRED_CMD` existe (`ibpb on`) ; IBPB n'a d'autre
        // effet que de vider les prédicteurs.
        measure(tsc_hz, || unsafe { cpu::wrmsr(MSR_PRED_CMD, 1) })
    } else {
        Cost(None)
    };
    let verw = if spec.verw() {
        let selector = KERNEL_DATA_SELECTOR;
        measure(tsc_hz, || {
            // SAFETY: `verw` lit un sélecteur valide du noyau et ne change
            // que `ZF`.
            unsafe { asm!("verw word ptr [{}]", in(reg) &selector, options(nostack, readonly)) }
        })
    } else {
        Cost(None)
    };
    let cr3 = measure(tsc_hz, || {
        // SAFETY: recharge la racine active telle quelle (vide les
        // traductions non globales de son PCID, rien d'autre).
        unsafe {
            asm!(
                "mov {t}, cr3",
                "mov cr3, {t}",
                t = out(reg) _,
                options(nostack, preserves_flags)
            )
        }
    });
    // IBRS : un passage lève puis rend `SPEC_CTRL.IBRS` (deux `wrmsr`, ce
    // que l'IBRS classique paie à chaque appel) ; valeur d'origine rendue.
    let ibrs = if matches!(spec.v2, V2::Eibrs | V2::Ibrs) {
        // SAFETY: `IA32_SPEC_CTRL` existe (IBRS offert) ; sa valeur
        // d'origine est remise après chaque passage.
        let original = unsafe { cpu::rdmsr(MSR_SPEC_CTRL) };
        measure(tsc_hz, || {
            // SAFETY: comme ci-dessus ; IBRS levé puis la valeur d'origine
            // remise.
            unsafe {
                cpu::wrmsr(MSR_SPEC_CTRL, original | 1);
                cpu::wrmsr(MSR_SPEC_CTRL, original);
            }
        })
    } else {
        Cost(None)
    };
    println!("spec: cost ibpb {ibpb}, verw {verw}, cr3 {cr3}, ibrs {ibrs}");
}

/// Décomposition du coût d'un passage dans le noyau (fonctionnalité
/// `bench-trace`, partie C du jalon 1.6) : des marques TSC posées le long
/// du chemin d'un appel système cumulent, par genre d'appel suivi (appel
/// nul, `call`, `reply_receive`), le temps écoulé depuis la marque
/// précédente dans le segment qu'elles ferment. Le passage commence à
/// l'entrée dans `dispatch::user_entry` et finit à la fin de la barrière de
/// sortie (`entry::barrier_on_space_change`) : le code d'entrée et de
/// sortie en assembleur n'y est pas, il se lit par différence avec l'appel
/// nul mesuré par `init`. Chaque marque coûte un `lfence; rdtsc` : les
/// chiffres de ce noyau ne valent que par leurs proportions, ceux de
/// `bench:` se lisent sur un noyau sans `bench-trace`.
#[cfg(feature = "bench-trace")]
pub mod trace {
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    use basalte_abi::Syscall;

    use crate::{cpu, println};

    /// Segments du chemin, chacun fermé par la marque de même nom.
    #[derive(Clone, Copy)]
    pub enum Seg {
        /// De l'entrée dans `user_entry` au début de `syscall` (fil
        /// courant vivant).
        Entry,
        /// Verrou du noyau, temps compté, processus de l'appelant.
        Lock,
        /// Service de l'appel (`sys_call`, `sys_reply_receive`…).
        Service,
        /// Appel nul : résultat rangé, décision d'après l'appel.
        After,
        /// Mise en attente et passage direct (`block`).
        Block,
        /// Élection (chemin lent seulement).
        Elect,
        /// Préparatifs de la bascule (cadre, résultat, espace, fil courant).
        Switch,
        /// Case du cache de PCID et contrôle des PCID périmés, si l'espace
        /// change.
        Pcid,
        /// Écriture de `CR3` (vue du noyau), si l'espace change.
        Cr3,
        /// État étendu rangé et chargé (`XSAVEOPT`/`XRSTOR`).
        Xstate,
        /// Sélecteurs de données remis à zéro (lus seulement s'ils le sont).
        Selectors,
        /// `wrmsr` de `FS_BASE`.
        FsBase,
        /// `wrmsr` de `KERNEL_GS_BASE`.
        GsBase,
        /// Cadre désigné, `CR3` des deux vues dans le bloc d'entrée.
        Views,
        /// Contrôle du changement d'espace et IBPB.
        Ibpb,
        /// Remplissage du RSB.
        Rsb,
    }

    const SEGS: usize = 16;
    const NAMES: [&str; SEGS] = [
        "entry",
        "lock",
        "service",
        "after",
        "block",
        "elect",
        "switch",
        "pcid",
        "cr3",
        "xstate",
        "selectors",
        "fs_base",
        "gs_base",
        "views",
        "ibpb",
        "rsb",
    ];
    /// Genres suivis : aucun (0), appel nul, `call`, `reply_receive`.
    const KINDS: usize = 4;
    const KIND_NAMES: [&str; KINDS] = ["", "null", "call", "reply_receive"];

    static KIND: AtomicUsize = AtomicUsize::new(0);
    static LAST: AtomicU64 = AtomicU64::new(0);
    static SUM: [[AtomicU64; SEGS]; KINDS] = [const { [const { AtomicU64::new(0) }; SEGS] }; KINDS];
    static PASSES: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static SLOW: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

    /// Entrée depuis l'anneau 3 : un passage commence si c'est un appel
    /// suivi (numéro `rax` d'un `syscall`), sinon rien n'est compté jusqu'à
    /// la prochaine entrée.
    pub fn begin(syscall: bool, rax: u64) {
        let kind = match Syscall::from_number(rax) {
            _ if !syscall => 0,
            Some(Syscall::ProcessSetCpus) => 1,
            Some(Syscall::Call) => 2,
            Some(Syscall::ReplyReceive) => 3,
            _ => 0,
        };
        KIND.store(kind, Ordering::Relaxed);
        if kind != 0 {
            PASSES[kind].fetch_add(1, Ordering::Relaxed);
            LAST.store(cpu::rdtsc(), Ordering::Relaxed);
        }
    }

    /// Ferme le segment `seg` du passage en cours.
    pub fn mark(seg: Seg) {
        let kind = KIND.load(Ordering::Relaxed);
        if kind == 0 {
            return;
        }
        let now = cpu::rdtsc();
        let spent = now.wrapping_sub(LAST.swap(now, Ordering::Relaxed));
        SUM[kind][seg as usize].fetch_add(spent, Ordering::Relaxed);
    }

    /// Ferme `seg` et finit le passage.
    pub fn end(seg: Seg) {
        mark(seg);
        KIND.store(0, Ordering::Relaxed);
    }

    /// Le passage en cours passe par l'élection (chemin lent).
    pub fn slow() {
        let kind = KIND.load(Ordering::Relaxed);
        if kind != 0 {
            SLOW[kind].fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Dixièmes de ns de `cycles` répartis sur `passes`.
    fn tenths(cycles: u64, passes: u64, tsc_hz: u64) -> u64 {
        basalte_sched::elapsed_ns(0, cycles.saturating_mul(10), tsc_hz) / passes.max(1)
    }

    /// Écrit, par genre suivi qui a eu des passages, la ligne
    /// `trace: <genre> <n> passes (<m> slow): <segment> <x.y> ns, …, total
    /// <x.y> ns` (moyennes par passage ; segments jamais parcourus omis).
    pub fn report(tsc_hz: u64) {
        // Prix d'une marque : le même travail que `mark`, 1 000 fois.
        let calibration = AtomicU64::new(0);
        let start = cpu::rdtsc();
        LAST.store(start, Ordering::Relaxed);
        for _ in 0..1000 {
            let now = cpu::rdtsc();
            let spent = now.wrapping_sub(LAST.swap(now, Ordering::Relaxed));
            calibration.fetch_add(spent, Ordering::Relaxed);
        }
        let t = tenths(calibration.load(Ordering::Relaxed), 1000, tsc_hz);
        println!(
            "trace: mark {}.{} ns (included in each segment)",
            t / 10,
            t % 10
        );
        primitives(tsc_hz);
        for kind in 1..KINDS {
            let passes = PASSES[kind].load(Ordering::Relaxed);
            if passes == 0 {
                continue;
            }
            let slow = SLOW[kind].load(Ordering::Relaxed);
            let mut line = heapless_line();
            let mut total = 0;
            for (seg, name) in NAMES.iter().enumerate() {
                let cycles = SUM[kind][seg].load(Ordering::Relaxed);
                if cycles == 0 {
                    continue;
                }
                total += cycles;
                let t = tenths(cycles, passes, tsc_hz);
                line.push(format_args!(" {name} {}.{} ns,", t / 10, t % 10));
            }
            let t = tenths(total, passes, tsc_hz);
            println!(
                "trace: {} {passes} passes ({slow} slow):{} total {}.{} ns",
                KIND_NAMES[kind],
                line.as_str(),
                t / 10,
                t % 10
            );
        }
    }

    /// Moyenne en dixièmes de ns de 1 000 passages de `step`.
    fn per_step(tsc_hz: u64, mut step: impl FnMut()) -> u64 {
        let start = cpu::rdtsc();
        for _ in 0..1000 {
            step();
        }
        tenths(cpu::rdtsc().wrapping_sub(start), 1000, tsc_hz)
    }

    /// Ligne `trace: cost …` : prix des primitives du chemin d'un passage
    /// que `spec: cost` ne donne pas.
    fn primitives(tsc_hz: u64) {
        const FS: u32 = 0xC000_0100;
        const KGS: u32 = 0xC000_0102;
        // SAFETY: MSR d'architecture en mode long ; chaque valeur écrite
        // est celle qui vient d'être lue (rien ne change).
        let (fs, kgs) = unsafe { (cpu::rdmsr(FS), cpu::rdmsr(KGS)) };
        let costs = [
            (
                "rdtsc",
                per_step(tsc_hz, || {
                    core::hint::black_box(cpu::rdtsc_unordered());
                }),
            ),
            (
                "lfence+rdtsc",
                per_step(tsc_hz, || {
                    core::hint::black_box(cpu::rdtsc());
                }),
            ),
            (
                "rdmsr fs",
                per_step(tsc_hz, || {
                    // SAFETY: lecture d'un MSR d'architecture.
                    core::hint::black_box(unsafe { cpu::rdmsr(FS) });
                }),
            ),
            (
                "wrmsr fs",
                per_step(tsc_hz, || {
                    // SAFETY: valeur relue, canonique.
                    unsafe { cpu::wrmsr(FS, fs) }
                }),
            ),
            (
                "rdmsr kgs",
                per_step(tsc_hz, || {
                    // SAFETY: lecture d'un MSR d'architecture.
                    core::hint::black_box(unsafe { cpu::rdmsr(KGS) });
                }),
            ),
            (
                "wrmsr kgs",
                per_step(tsc_hz, || {
                    // SAFETY: valeur relue, canonique.
                    unsafe { cpu::wrmsr(KGS, kgs) }
                }),
            ),
        ];
        let mut line = heapless_line();
        for (name, t) in costs {
            line.push(format_args!(" {name} {}.{} ns,", t / 10, t % 10));
        }
        println!("trace: cost{}", line.as_str().trim_end_matches(','));
    }

    /// Ligne bornée écrite sans allocation.
    struct Line {
        bytes: [u8; 512],
        len: usize,
    }

    fn heapless_line() -> Line {
        Line {
            bytes: [0; 512],
            len: 0,
        }
    }

    impl Line {
        fn push(&mut self, args: core::fmt::Arguments<'_>) {
            let _ = core::fmt::write(self, args);
        }

        fn as_str(&self) -> &str {
            core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("?")
        }
    }

    impl core::fmt::Write for Line {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let end = self.len + s.len();
            if end > self.bytes.len() {
                return Err(core::fmt::Error);
            }
            self.bytes[self.len..end].copy_from_slice(s.as_bytes());
            self.len = end;
            Ok(())
        }
    }
}
