//! Contexte d'un fil hors de sa `TrapFrame` (jalon 1.5) : état étendu
//! (x87, SSE, AVX : zone XSAVE du fil), base de `FS` et base de `GS` de
//! l'utilisateur. Le noyau, compilé sans SSE, ne touche jamais ces
//! registres : l'état du dernier fil reste dans le cœur pendant les
//! entrées, et n'est rangé qu'au passage à un autre fil.
//!
//! - [`switch_to`] : avant la sortie vers un fil qui n'est pas celui dont
//!   l'état est chargé, `XSAVEOPT` (ou `XSAVE`) range l'état chargé dans la
//!   zone de son fil, puis `XRSTOR` charge celle du suivant (tous les
//!   composants de `XCR0` : rien du fil précédent ne reste) ; `FS_BASE`
//!   reçoit la base du fil, `KERNEL_GS_BASE` (la base de `GS` que `swapgs`
//!   rendra à l'utilisateur) 0.
//! - [`forget`] : le fil chargé est fini ; son état n'est rangé nulle part.
//! - [`forget_area`] : la zone d'un fil fini va être rendue ; si c'est celle
//!   de l'état chargé, il est oublié. `basalte-cap` l'appelle à la fin de
//!   chaque fil, quel que soit le chemin (le fil courant, le démontage d'un
//!   ancêtre, l'élection d'un fil de processus mourant) : l'état chargé ne
//!   désigne jamais une zone rendue.
//!
//! MSR : `IA32_FS_BASE` 0xC000_0100, `IA32_GS_BASE` 0xC000_0101,
//! `IA32_KERNEL_GS_BASE` 0xC000_0102
//! (Linux, `arch/x86/include/asm/msr-index.h`).

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

use basalte_boot_info::PHYS_OFFSET;
use basalte_smp::MAX_CPUS;

use crate::{cpu, features};

const MSR_FS_BASE: u32 = 0xC000_0100;
const MSR_KERNEL_GS_BASE: u32 = 0xC000_0102;
const MSR_GS_BASE: u32 = 0xC000_0101;

/// Décalage de `XSTATE_BV` dans l'en-tête XSAVE (SDM vol. 1, 13.4.2).
const XSTATE_BV: usize = 512;

/// Zone XSAVE (adresse physique) dont l'état est dans les registres de
/// chaque cœur ; 0 : aucune, l'état chargé n'appartient à aucun fil vivant
/// (démarrage, autotest de l'anneau 3, fil fini). Un fil qui quitte son
/// cœur pour une file ou une attente voit son état rangé avant que le
/// verrou du noyau ne soit rendu ([`park`], par le répartiteur, 0.16.0) :
/// un autre cœur qui l'élit ne trouve jamais son état dans les registres
/// d'un autre.
static LOADED: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// État chargé de ce cœur.
fn loaded() -> &'static AtomicU64 {
    &LOADED[crate::entry::current_cpu()]
}

/// Remplit la zone XSAVE neuve `area` (adresse physique, alignée sur 64
/// octets, `xsave_size` octets, à personne d'autre) d'après le gabarit,
/// `XSTATE_BV` à zéro : `XRSTOR` mettra chaque composant dans son état
/// initial (`MXCSR` vient de la zone : 0x1F80), rien du démarrage n'y
/// passe.
pub fn init_area(area: u64) {
    let size = features::get().xsave_size as usize;
    // SAFETY: contrat ci-dessus : la zone est dans la projection physique,
    // à personne d'autre, de `size` octets ; le gabarit en fait au moins
    // autant (`features::init`) et ne se recouvre pas avec elle.
    unsafe {
        let dst = (PHYS_OFFSET + area) as *mut u8;
        core::ptr::copy_nonoverlapping(features::xsave_template(), dst, size);
        dst.add(XSTATE_BV).cast::<u64>().write(0);
    }
}

/// Passe au fil de zone XSAVE `area` (adresse physique, 0 : l'autotest de
/// l'anneau 3, sans objet `Thread`, qui reçoit le gabarit) et de base de
/// `FS` `fs_base` (canonique). Avant la sortie vers ce fil, interruptions
/// masquées ou non.
pub fn switch_to(area: u64, fs_base: u64) {
    let loaded = loaded().load(Ordering::Relaxed);
    if area == 0 || loaded != area {
        if loaded != 0 {
            save(loaded);
        }
        if area == 0 {
            restore(features::xsave_template() as u64);
        } else {
            restore(PHYS_OFFSET + area);
        }
        self::loaded().store(area, Ordering::Relaxed);
    }
    trace_mark!(Xstate);
    clear_data_selectors();
    trace_mark!(Selectors);
    set_bases(fs_base);
}

/// `FS_BASE` reçoit `fs_base` (canonique), `KERNEL_GS_BASE` 0. Chaque MSR
/// n'est écrit que s'il diffère de la valeur voulue, lue dans le cœur
/// lui-même (partie C du jalon 1.6 : `rdmsr` coûte moitié moins que
/// `wrmsr`, et deux fils qui se répondent ont souvent la même base) : quoi
/// qu'ait fait le fil précédent (chargement d'un sélecteur), l'état à la
/// sortie est celui de l'écriture inconditionnelle ([`self_test`]).
fn set_bases(fs_base: u64) {
    // SAFETY: MSR d'architecture en mode long ; `fs_base` est canonique
    // (contrat), 0 l'est : `wrmsr` ne faute pas.
    unsafe {
        if cpu::rdmsr(MSR_FS_BASE) != fs_base {
            cpu::wrmsr(MSR_FS_BASE, fs_base);
        }
    }
    trace_mark!(FsBase);
    // SAFETY: comme ci-dessus ; 0 est canonique.
    unsafe {
        if cpu::rdmsr(MSR_KERNEL_GS_BASE) != 0 {
            cpu::wrmsr(MSR_KERNEL_GS_BASE, 0);
        }
    }
    trace_mark!(GsBase);
}

/// Autotest du démarrage (avant le premier fil) : bases quelconques dans
/// les deux MSR, puis [`set_bases`] ; chacune doit valoir la valeur voulue,
/// que l'ancienne diffère ou non. Panique sinon. Rend `FS_BASE` et
/// `KERNEL_GS_BASE` à 0.
pub fn self_test() {
    const ODD: u64 = 0x0000_7F00_DEAD_B000;
    for (fs_before, kgs_before, fs_wanted) in [(ODD, ODD, 0x1000), (0x1000, 0, 0x1000), (0, ODD, 0)]
    {
        // SAFETY: MSR d'architecture, valeurs canoniques ; aucun fil ne
        // tourne encore, le noyau n'adresse rien par `FS` ni par la base
        // de `GS` de l'utilisateur.
        let (fs, kgs) = unsafe {
            cpu::wrmsr(MSR_FS_BASE, fs_before);
            cpu::wrmsr(MSR_KERNEL_GS_BASE, kgs_before);
            set_bases(fs_wanted);
            (cpu::rdmsr(MSR_FS_BASE), cpu::rdmsr(MSR_KERNEL_GS_BASE))
        };
        assert!(
            fs == fs_wanted && kgs == 0,
            "context: bases not set (fs {fs:#x}, kernel gs {kgs:#x})"
        );
    }
    set_bases(0);
}

/// Sélecteurs `DS`, `ES`, `FS` et `GS` remis à zéro (relecture du jalon
/// 1.5, noyau, M4) : ils ne sont pas rangés par fil, et ceux qu'un fil a
/// chargés passeraient au suivant, d'un autre processus (canal caché).
/// Rien à faire s'ils sont déjà nuls (cas courant). Charger `GS` peut
/// changer sa base (celle du bloc du cœur, sous `swapgs`) : elle est
/// relue avant et réécrite après ; la base de `FS` est réécrite ensuite
/// par `switch_to`.
fn clear_data_selectors() {
    let (ds, es, fs, gs): (u16, u16, u16, u16);
    // SAFETY: lecture des registres de segment, sans effet.
    unsafe {
        asm!(
            "mov {0:x}, ds",
            "mov {1:x}, es",
            "mov {2:x}, fs",
            "mov {3:x}, gs",
            out(reg) ds,
            out(reg) es,
            out(reg) fs,
            out(reg) gs,
            options(nomem, nostack, preserves_flags),
        );
    }
    if ds | es | fs | gs == 0 {
        return;
    }
    // SAFETY: le sélecteur nul se charge dans `DS`, `ES`, `FS` et `GS` en
    // mode 64 bits sans faute ; interruptions masquées (répartiteur), la
    // base de `GS` est rendue avant tout accès par `GS`. MSR
    // d'architecture, valeur relue : `wrmsr` ne faute pas.
    unsafe {
        let base = cpu::rdmsr(MSR_GS_BASE);
        asm!(
            "mov ds, {0:x}",
            "mov es, {0:x}",
            "mov fs, {0:x}",
            "mov gs, {0:x}",
            in(reg) 0u16,
            options(nostack, preserves_flags),
        );
        cpu::wrmsr(MSR_GS_BASE, base);
    }
}

/// Base de `FS` du fil courant changée (`thread_set_tls`) : prend effet
/// à sa reprise. `base` est dans la moitié basse canonique (validée).
pub fn set_fs_base(base: u64) {
    // SAFETY: MSR d'architecture en mode long ; `base` canonique : `wrmsr`
    // ne faute pas.
    unsafe { cpu::wrmsr(MSR_FS_BASE, base) };
}

/// Le fil dont l'état est chargé est fini : son état n'est rangé nulle
/// part, et sa zone peut être rendue.
pub fn forget() {
    loaded().store(0, Ordering::Relaxed);
}

/// La zone XSAVE `area` (adresse physique) d'un fil fini va être rendue :
/// si l'état chargé est le sien, il est oublié (rangé nulle part).
pub fn forget_area(area: u64) {
    for loaded in &LOADED {
        let _ = loaded.compare_exchange(area, 0, Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// Contrôle d'une trame rendue à l'allocateur (`frame`, adresse physique
/// de 4 Kio) : l'état chargé n'y est pas rangé. Sinon, le prochain
/// `XSAVEOPT` écrirait dans une trame qui peut déjà servir ailleurs : défaut
/// du noyau, panique.
pub fn check_not_loaded_in(frame: u64) {
    for loaded in &LOADED {
        let loaded = loaded.load(Ordering::Relaxed);
        if loaded != 0 && loaded & !0xFFF == frame {
            panic!("context: extended state of a finished thread at {loaded:#x}, frame returned");
        }
    }
}

/// Range l'état chargé dans la zone de son fil, qui n'est plus chargé
/// (repos du cœur : ce fil peut finir avant d'être repris).
pub fn park() {
    let loaded = loaded().swap(0, Ordering::Relaxed);
    if loaded != 0 {
        save(loaded);
    }
}

/// Range l'état chargé dans la zone `area` (adresse physique).
fn save(area: u64) {
    let at = PHYS_OFFSET + area;
    // SAFETY: `area` est la zone du fil chargé, vivant (`forget` est appelé
    // avant qu'une zone ne soit rendue), alignée sur 64 octets, de
    // `xsave_size` octets ; `XCR0` est posé, `CR4.OSXSAVE` levé. Masque
    // tout à 1 : `XCR0` borne les composants rangés.
    unsafe {
        if features::get().xsaveopt {
            asm!("xsaveopt64 [{a}]", a = in(reg) at, in("eax") u32::MAX, in("edx") u32::MAX, options(nostack));
        } else {
            asm!("xsave64 [{a}]", a = in(reg) at, in("eax") u32::MAX, in("edx") u32::MAX, options(nostack));
        }
    }
}

/// Charge l'état de la zone à l'adresse virtuelle `at`.
fn restore(at: u64) {
    // SAFETY: `at` est le gabarit ou une zone de fil (projection physique),
    // alignée sur 64 octets, écrite par `XSAVE`/`XSAVEOPT` ou par
    // `init_area` : en-tête valide, `MXCSR` sans bit réservé ; aucun
    // programme ne l'écrit (pages du noyau). Masque tout à 1 : `XCR0` borne
    // les composants chargés, tous (pas de reste du fil précédent).
    unsafe {
        asm!("xrstor64 [{a}]", a = in(reg) at, in("eax") u32::MAX, in("edx") u32::MAX, options(nostack, readonly));
    }
}

/// `xmm0` (64 bits bas) : contrôle de l'autotest de l'anneau 3.
pub fn xmm0_low() -> u64 {
    let value: u64;
    // SAFETY: lecture d'un registre ; `CR4.OSFXSR` levé.
    unsafe {
        asm!("movq {v}, xmm0", v = out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}
