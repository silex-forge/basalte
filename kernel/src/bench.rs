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
