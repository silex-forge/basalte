//! Démarrage parallèle des processeurs et échanges sans verrou.
//!
//! Les indices du noyau sont denses au départ, avec le cœur de démarrage
//! en 0. Une absence au démarrage laisse un trou dans le masque en service.
//! Seule la traduction vers l'APIC utilise les identifiants physiques.

use core::arch::global_asm;
use core::hint::spin_loop;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use basalte_acpi::Madt;
use basalte_boot_info::{MemoryRegion, PHYS_OFFSET};
use basalte_cpufeat::{STALE_MDS, V2};
use basalte_smp::{Ipi, LowPages, MAX_CPUS, Topology, trampoline};
use basalte_trap::{RESCHEDULE_VECTOR, SHOOTDOWN_VECTOR};
use basalte_tsc::tsc_cycles;

use crate::{apic, cpu, entry, features, layout, println, takeover, timer, trap, vmm};

static IDS: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(0) }; MAX_CPUS];
static ONLINE: AtomicU64 = AtomicU64::new(1);
static ANNOUNCED: AtomicU64 = AtomicU64::new(1);
static READY: AtomicBool = AtomicBool::new(false);
/// Scénarios `panic-smp4-other` et `stack-overflow-*` (sur 4 cœurs)
/// seulement : le cœur 0 a écrit sa ligne
/// `smp: … cpus online`.
static SAID_ONLINE: AtomicBool = AtomicBool::new(false);
static ROUND: AtomicU32 = AtomicU32::new(0);
static REPLY: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(0) }; MAX_CPUS];
static SAMPLE: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static STIBP: AtomicBool = AtomicBool::new(false);
static WAIT: AtomicU64 = AtomicU64::new(0);
/// Identifiant APIC, plus un, du cœur qui panique (0 : aucun). Le premier
/// qui l'écrit décrit sa panique ; tout autre cœur s'arrête.
static PANICKING: AtomicU64 = AtomicU64::new(0);
/// Cœurs arrêtés par la NMI d'une panique.
static STOPPED: AtomicU32 = AtomicU32::new(0);

pub fn active() -> bool {
    online() != 1
}

pub fn online() -> u64 {
    ONLINE.load(Ordering::Acquire)
}

pub fn waited(ticks: u64) {
    WAIT.fetch_add(ticks, Ordering::Relaxed);
}

/// Sert la boîte aux lettres d'invalidation de ce cœur (0.16.0) : appelé
/// par toute attente d'un verrou, interruptions masquées, pour qu'un cœur
/// qui attend ne retienne jamais le détenteur du verrou du noyau qui
/// attend son acquittement.
pub fn poll() {
    crate::diagnostic::check_trial(true);
    serve_shootdown();
}

/// Comme [`poll`], d'un cœur qui n'attend que lui-même (sa minuterie) :
/// l'échéance d'essai ne nomme alors personne d'autre.
pub fn poll_alone() {
    crate::diagnostic::check_trial(false);
    serve_shootdown();
}

// --- Invalidation de la TLB entre cœurs (0.16.0) ---------------------------
//
// Une projection retirée ou réduite (`Machine::invalidate`), un sceau
// (`seal_frames_done`) ou sa levée (`unseal_frame` : une entrée en lecture
// seule gardée ailleurs ferait fauter l'écriture) : la TLB de ce cœur est traitée sur place, et une
// demande est notée pour les autres ([`tlb_dirty`]). Elle est envoyée et
// attendue avant que la moindre trame ne revienne à l'allocateur
// ([`tlb_complete`], depuis `free_frame`), et avant que le verrou du noyau
// ne soit rendu (sa garde) : aucun cœur ne garde une traduction d'une page
// rendue ou réduite après l'appel qui l'a rendue. Un espace qui meurt
// ([`tlb_retire`]) : chaque autre cœur qui l'a encore dans `CR3` (resté au
// repos après son dernier fil) revient à la racine du noyau avant que ses
// tables ne soient rendues.
//
// Le cœur visé vide toute sa TLB (bascule de `CR4.PGE` : toutes les
// entrées, globales comprises, de tous les PCID, et les caches des
// structures de pagination, SDM vol. 3A, 4.10.4.1) puis acquitte en
// effaçant sa demande. Seul le détenteur du verrou du noyau demande : une
// demande à la fois par cœur.

/// Cœurs qui servent les demandes : le cœur 0, puis chaque autre cœur dès
/// qu'il entre dans sa boucle (IDT chargée, minuterie armée).
static TLB_READY: AtomicU64 = AtomicU64::new(1);
/// Demande en cours pour chaque cœur (0 : aucune), effacée par lui.
static REQUEST: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
/// Racine qu'un cœur doit quitter avec la demande [`LEAVE`].
static LEAVE_ROOT: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
/// Une invalidation a eu lieu depuis la dernière demande envoyée.
static PENDING: AtomicBool = AtomicBool::new(false);

const FLUSH: u64 = 1;
const LEAVE: u64 = 2;

/// Une traduction a été retirée ou réduite : les autres cœurs devront la
/// perdre avant la prochaine trame rendue ou la fin de la tenue du
/// verrou.
pub fn tlb_dirty() {
    if TLB_READY.load(Ordering::Acquire) & !(1 << entry::current_cpu()) != 0 {
        PENDING.store(true, Ordering::Relaxed);
    }
}

/// Envoie la demande notée par [`tlb_dirty`], s'il y en a une, et attend
/// chaque acquittement.
pub fn tlb_complete() {
    if PENDING.swap(false, Ordering::Relaxed) {
        shootdown(0);
    }
}

/// L'espace de racine `root` meurt : chaque autre cœur vide sa TLB et le
/// quitte s'il l'a dans `CR3` ; rend après chaque acquittement.
pub fn tlb_retire(root: u64) {
    PENDING.store(false, Ordering::Relaxed);
    shootdown(root);
}

fn shootdown(root: u64) {
    let me = entry::current_cpu();
    let targets = TLB_READY.load(Ordering::Acquire) & !(1 << me);
    if targets == 0 {
        return;
    }
    let request = if root == 0 { FLUSH } else { FLUSH | LEAVE };
    let mut left = targets;
    while left != 0 {
        let c = left.trailing_zeros() as usize;
        left &= left - 1;
        LEAVE_ROOT[c].store(root, Ordering::Relaxed);
        REQUEST[c].store(request, Ordering::Release);
        // `apic::send` ordonne les écritures ci-dessus avant l'envoi.
        apic::send(IDS[c].load(Ordering::Relaxed), Ipi::Fixed(SHOOTDOWN_VECTOR));
    }
    let mut left = targets;
    while left != 0 {
        let c = left.trailing_zeros() as usize;
        if REQUEST[c].load(Ordering::Acquire) == 0 {
            left &= left - 1;
            continue;
        }
        poll();
        spin_loop();
    }
}

/// Sert la demande de ce cœur, s'il y en a une : TLB vidée, espace quitté
/// si demandé, acquittement. Interruptions masquées (attente d'un verrou,
/// ou gestionnaire du vecteur [`SHOOTDOWN_VECTOR`]).
pub fn serve_shootdown() {
    let me = entry::current_cpu();
    let request = REQUEST[me].load(Ordering::Acquire);
    if request == 0 {
        return;
    }
    if request & LEAVE != 0 {
        let root = LEAVE_ROOT[me].load(Ordering::Relaxed);
        if takeover::active_root().as_u64() == root {
            takeover::load_root(crate::objects::kernel_root());
        }
        entry::forget_space(root);
    }
    takeover::flush_all();
    REQUEST[me].store(0, Ordering::Release);
}

/// Vecteur de périphérique `vector` envoyé au cœur 0, seul à servir les
/// périphériques (tempête simulée lancée d'un autre cœur, 0.16.0).
#[cfg(feature = "debug-syscalls")]
pub fn interrupt_first(vector: u8) {
    apic::send(IDS[0].load(Ordering::Relaxed), Ipi::Fixed(vector));
}

/// Identifiant APIC du cœur `slot` s'il est en service (0.26.0).
pub fn apic_id(slot: usize) -> Option<u32> {
    (slot < MAX_CPUS && online() & 1 << slot != 0).then(|| IDS[slot].load(Ordering::Relaxed))
}

/// Interruption de replanification vers le cœur `slot` (0.16.0).
pub fn reschedule(slot: usize) {
    apic::send(
        IDS[slot].load(Ordering::Relaxed),
        Ipi::Fixed(RESCHEDULE_VECTOR),
    );
}

/// Ce cœur sert désormais les demandes d'invalidation.
fn ready_for_shootdowns(slot: usize) {
    TLB_READY.fetch_or(1 << slot, Ordering::AcqRel);
}

pub fn stibp() -> u64 {
    u64::from(STIBP.load(Ordering::Relaxed)) << 1
}

pub fn stibp_status() -> &'static str {
    if stibp() != 0 {
        "on"
    } else if features::get().spec.v2 == V2::Eibrs {
        "eibrs"
    } else {
        "off"
    }
}

pub struct Plan {
    topology: Topology,
    leaf: u32,
    low: Option<LowPages>,
    reason: &'static str,
}

impl Plan {
    pub fn cpus(&self) -> usize {
        if self.low.is_some() {
            self.topology.ids().len()
        } else {
            1
        }
    }
}

fn cpu_id() -> (u32, u32, u32) {
    let last = cpu::cpuid(0).eax;
    for leaf in [0x1F, 0xB] {
        if leaf <= last {
            let r = cpu::cpuid_sub(leaf, 0);
            if let Some(shift) = basalte_smp::smt_shift(r.eax, r.ebx, r.ecx) {
                return (leaf, r.edx, shift);
            }
        }
    }
    let one = cpu::cpuid(1);
    // Quand la topologie manque, borner la fratrie par le nombre de
    // processeurs logiques du boîtier. Ne jamais supposer deux cœurs
    // indépendants au seul motif qu'ils ont des identifiants distincts.
    let logical = (one.ebx >> 16) & 255;
    let shift = if one.edx & (1 << 28) == 0 {
        0
    } else {
        logical.next_power_of_two().trailing_zeros()
    };
    (1, one.ebx >> 24, shift)
}

pub fn plan(madt: &Madt, regions: &[MemoryRegion]) -> Plan {
    let (leaf, bsp, shift) = cpu_id();
    let x2 = cpu::cpuid(1).ecx & (1 << 21) != 0;
    let c = features::get();
    let stale = c.spec.stale;
    let immune = cfg!(feature = "test-spec-immune");
    let reason = if cfg!(feature = "test-spec-affected")
        || !immune && (stale.exposed | stale.cleared) & STALE_MDS != 0
    {
        "mds"
    } else if !immune && c.l1tf {
        "l1tf"
    } else if !c.stibp && c.spec.v2 != V2::Eibrs {
        "stibp"
    } else {
        ""
    };
    let topology = Topology::select(bsp, madt.apic_ids(), x2, shift, reason.is_empty());
    if madt.excess_processors != 0 {
        println!("smp: {} cpus beyond 64 ignored", madt.excess_processors);
    }
    let low = if cfg!(feature = "selftest-no-low-memory") || topology.ids().len() == 1 {
        None
    } else {
        LowPages::find(regions)
    };
    if low.is_some() && topology.siblings && c.spec.v2 != V2::Eibrs {
        STIBP.store(true, Ordering::Relaxed);
        features::apply_stibp();
    }
    Plan {
        topology,
        leaf,
        low,
        reason,
    }
}

// Cette section ne porte aucune adresse à reloger. Les seules adresses
// absolues sont dans la table écrite par le cœur 0. Jusqu'au choix de la
// pile, aucune écriture en mémoire (descripteurs déjà marqués accédés).
global_asm!(
    r#"
    .pushsection .rodata.basalte_ap,"a",@progbits
    .code16
    .globl basalte_ap_start
basalte_ap_start:
2:
    cli
    cld
    mov ax, cs
    mov ds, ax
    .byte 0x0f, 0x01, 0x16
    .short {gdtr}
    mov eax, cr4
    or eax, 0x620
    mov cr4, eax
    mov eax, dword ptr [{temp}]
    mov cr3, eax
    mov ecx, 0xc0000080
    rdmsr
    or eax, 0x900
    wrmsr
    mov eax, cr0
    and eax, 0x9ffffff3
    or eax, 0x80010023
    mov cr0, eax
    .byte 0x66, 0xff, 0x2e
    .short {jump}
    .org 2b + {long}
    .code64
    mov ax, 16
    mov ds, ax
    mov es, ax
    mov ss, ax
    lea rsi, [rip + 2b]
    mov eax, [rsi + {leaf}]
    mov r8d, eax
    xor ecx, ecx
    cpuid
    cmp r8d, 1
    jne 3f
    mov edx, ebx
    shr edx, 24
3:
    mov edi, 1
4:
    cmp edi, [rsi + {count}]
    jae 5f
    cmp edx, [rsi + rdi*4 + {ids}]
    je 6f
    inc edi
    jmp 4b
5:
    hlt
    jmp 5b
6:
    mov rsp, [rsi + rdi*8 + {stacks}]
    mov r8, [rsi + {root}]
    jmp qword ptr [rsi + {entry}]
    .globl basalte_ap_end
basalte_ap_end:
    .popsection
    .pushsection .text.basalte_ap,"ax",@progbits
    .globl basalte_ap_high
basalte_ap_high:
    mov cr3, r8
    xor ebp, ebp
    call {secondary}
    ud2
    .popsection
    "#,
    gdtr = const trampoline::GDTR, temp = const trampoline::TEMP,
    jump = const trampoline::JUMP, long = const trampoline::LONG,
    leaf = const trampoline::LEAF, count = const trampoline::COUNT,
    ids = const trampoline::IDS, stacks = const trampoline::STACKS,
    root = const trampoline::ROOT, entry = const trampoline::ENTRY,
    secondary = sym secondary,
);

unsafe extern "C" {
    static basalte_ap_start: u8;
    static basalte_ap_end: u8;
    fn basalte_ap_high();
}

fn prepare(low: LowPages, ids: &[u32], leaf: u32) {
    let root = takeover::active_root();
    let start = &raw const basalte_ap_start;
    let len = (&raw const basalte_ap_end as usize) - start as usize;
    assert!(len <= trampoline::ROOT);
    // SAFETY: cinq pages Usable entières, projetées et réservées sous
    // 1 Mio, distinctes. Aucun secondaire n'a encore été sollicité.
    // Les symboles délimitent le code contigu ci-dessus.
    unsafe {
        let page = (PHYS_OFFSET + low.code) as *mut [u8; 4096];
        page.write_bytes(0, 1);
        start.copy_to_nonoverlapping(page.cast(), len);
        trampoline::prepare(
            &mut *page,
            low,
            root.as_u64(),
            basalte_ap_high as *const () as u64,
            leaf,
            ids,
            |slot| layout::stack_top(slot as u64),
        );
        for table in low.tables {
            ((PHYS_OFFSET + table) as *mut u8).write_bytes(0, 4096);
        }
    }
    assert!(vmm::set_alias_writable(low.code, false));
    // SAFETY: mêmes tables réservées. Les seuls chemins publiés sont
    // ceux du noyau et celui de l'identité, désormais en lecture seule.
    unsafe {
        let table = (PHYS_OFFSET + low.tables[0]) as *mut u64;
        for i in 256..512 {
            table.add(i).write_volatile(vmm::root_entry(root, i));
        }
        for (addr, value) in low.identity() {
            ((PHYS_OFFSET + addr) as *mut u64).write_volatile(value);
        }
    }
}

fn clear(low: LowPages) {
    // SAFETY: tous les cœurs ont quitté les tables de transition avant
    // de s'annoncer. L'identité exécutable disparaît en premier.
    unsafe {
        for table in low.tables {
            ((PHYS_OFFSET + table) as *mut u8).write_bytes(0, 4096);
        }
    }
    assert!(vmm::set_alias_writable(low.code, true));
    // SAFETY: même page réservée, rendue inscriptible ci-dessus.
    unsafe { ((PHYS_OFFSET + low.code) as *mut u8).write_bytes(0, 4096) };
}

fn delay(hz: u64, us: u64) {
    let end = cpu::rdtsc() + tsc_cycles(hz, us);
    while cpu::rdtsc() < end {
        spin_loop();
    }
}

/// Borne de chaque attente d'un autre cœur au démarrage : annonce,
/// tour de mesure de l'horloge, contrôle. 1 s depuis 0.17.3 (100 ms
/// avant) : un hôte surchargé suspend un processeur simulé sans KVM plus
/// de 100 ms, et le cœur était compté absent (« did not start »). Un cœur
/// à l'heure ne fait rien attendre de plus.
const PATIENCE_US: u64 = 1_000_000;

fn measure(hz: u64, mut mask: u64) -> (u64, u64) {
    let mut best = [u64::MAX; MAX_CPUS];
    for round in 1..=5 {
        let before = cpu::rdtsc();
        ROUND.store(round, Ordering::Release);
        let deadline = before + tsc_cycles(hz, PATIENCE_US);
        for slot in 1..MAX_CPUS {
            if mask & (1 << slot) == 0 {
                continue;
            }
            while REPLY[slot].load(Ordering::Acquire) != round && cpu::rdtsc() < deadline {
                spin_loop();
            }
            if REPLY[slot].load(Ordering::Acquire) != round {
                mask &= !(1 << slot);
                continue;
            }
            let after = cpu::rdtsc();
            let remote = SAMPLE[slot].load(Ordering::Relaxed);
            let skew = basalte_smp::skew(before, remote, after);
            if skew > tsc_cycles(hz, 100) {
                panic!("smp: tsc skew {} us on cpu {slot}", skew / (hz / 1_000_000));
            }
            best[slot] = best[slot].min(remote.abs_diff(before).max(remote.abs_diff(after)));
        }
    }
    let maximum = best
        .iter()
        .copied()
        .filter(|&t| t != u64::MAX)
        .max()
        .unwrap_or(0);
    (mask, 1 + maximum / (hz / 1_000_000))
}

pub fn start(plan: Plan, hz: u64) {
    let ids = plan.topology.ids();
    assert_eq!(apic::local_id(), ids[0]);
    for (slot, &id) in ids.iter().enumerate() {
        IDS[slot].store(id, Ordering::Relaxed);
    }
    let mut skew = 0;
    if let Some(low) = plan.low {
        prepare(low, ids, plan.leaf);
        for &id in &ids[1..] {
            apic::send(id, Ipi::Init);
        }
        delay(hz, 10_000);
        for pass in 0..2 {
            if pass != 0 {
                delay(hz, 200);
            }
            for (slot, &id) in ids.iter().enumerate().skip(1) {
                if ANNOUNCED.load(Ordering::Acquire) & (1 << slot) == 0 {
                    apic::send(id, Ipi::Startup((low.code / 4096) as u8));
                }
            }
        }
        let expected = u64::MAX >> (MAX_CPUS - ids.len());
        let end = cpu::rdtsc() + tsc_cycles(hz, PATIENCE_US);
        while ANNOUNCED.load(Ordering::Acquire) != expected && cpu::rdtsc() < end {
            spin_loop();
        }
        let arrived = ANNOUNCED.load(Ordering::Acquire);
        let (mask, us) = measure(hz, arrived);
        skew = us;
        for (slot, &id) in ids.iter().enumerate() {
            if mask & (1 << slot) == 0 {
                println!("smp: cpu {id} did not start");
            }
        }
        // Un retardataire peut encore lire les cinq pages. Les garder
        // dans ce cas, sans jamais l'admettre dans l'ordonnanceur.
        if arrived == expected {
            clear(low);
        }
        ONLINE.store(mask, Ordering::Release);
        READY.store(true, Ordering::Release);
    } else if ids.len() > 1 {
        println!("smp: no low memory for the trampoline, staying on 1 cpu");
    }
    let n = online().count_ones();
    if plan.topology.skipped_smt != 0 {
        println!(
            "smp: {n} cpu{} online (smt off: {}), tsc skew < {skew} us",
            if n == 1 { "" } else { "s" },
            plan.reason
        );
    } else if n == 1 {
        println!("smp: 1 cpu online");
    } else {
        println!("smp: {n} cpus online, tsc skew < {skew} us");
    }
    timer::report(online());
    if cfg!(any(
        feature = "selftest-panic-other",
        feature = "selftest-stack-overflow-cpu",
        feature = "selftest-stack-overflow-ist"
    )) {
        SAID_ONLINE.store(true, Ordering::Release);
    }
}

/// Relance la minuterie des cœurs qui ne battent plus
/// ([`timer::silent`]) : leur gestionnaire la réarme. Appelé à chaque
/// battement et à chaque réveil d'un autre cœur ; un cœur seulement retenu par l'hôte prend une
/// interruption de plus.
pub fn revive() {
    let others = online() & !(1 << entry::current_cpu());
    for (slot, id) in IDS.iter().enumerate() {
        if others & (1 << slot) != 0 && timer::silent(slot) {
            // Jamais fatal : occupé, l'envoi se refait au battement suivant.
            let vector = Ipi::Fixed(basalte_trap::TIMER_VECTOR);
            if apic::try_send(id.load(Ordering::Relaxed), vector, 1) {
                timer::set_revived(slot);
            }
        }
    }
}

/// Contrôle du démarrage (`trap::check_other_cores`) avec le premier
/// autre cœur en service ; rien à contrôler sur un seul cœur. Chaque
/// attente est bornée par [`PATIENCE_US`].
pub fn check(hz: u64) {
    let Some(slot) = (1..MAX_CPUS).find(|slot| online() & (1 << slot) != 0) else {
        return;
    };
    let id = IDS[slot].load(Ordering::Relaxed);
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let end = cpu::rdtsc() + tsc_cycles(hz, PATIENCE_US);
        while !done() {
            if cpu::rdtsc() >= end {
                panic!("smp: cpu {id} did not serve {what}");
            }
            spin_loop();
        }
    };
    trap::check_other_cores(
        || {
            // Deux interruptions de la minuterie : la seconde n'est comptée
            // qu'une fois le gestionnaire de la première fini.
            for _ in 0..2 {
                let before = timer::interrupts_of(slot);
                apic::send(id, Ipi::Fixed(basalte_trap::TIMER_VECTOR));
                wait("a tick", &|| timer::interrupts_of(slot) != before);
            }
        },
        |vector| {
            let before = trap::interrupts_elsewhere();
            apic::send(id, Ipi::Fixed(vector));
            wait("a device vector", &|| {
                trap::interrupts_elsewhere() != before
            });
        },
    );
}

/// Début d'une panique, interruptions masquées : arrête les autres
/// cœurs. Rend (arrêtés, autres) si d'autres cœurs sont entrés dans le
/// noyau, `None` sinon ou si ce cœur paniquait déjà (panique imbriquée).
/// Ne rend pas si un autre cœur panique déjà : la première panique est
/// la seule décrite.
///
/// Une NMI passe interruptions masquées ; elle est envoyée cœur par
/// cœur, aux seuls cœurs annoncés, qui ont chargé leur IDT : un cœur
/// encore dans son code d'entrée la prendrait sans table et réinitialiserait
/// la machine. L'attente des arrêts est bornée : la panique finit toujours.
pub fn stop_others() -> Option<(u32, u32)> {
    let announced = ANNOUNCED.load(Ordering::Acquire);
    if announced == 1 {
        return None;
    }
    // Par CPUID : lisible sur un cœur qui n'a pas encore activé son APIC.
    let me = cpu_id().1;
    match PANICKING.compare_exchange(0, u64::from(me) + 1, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {}
        Err(owner) if owner == u64::from(me) + 1 => return None,
        Err(_) => halt(),
    }
    let mut others = 0;
    for (slot, id) in IDS.iter().enumerate() {
        let id = id.load(Ordering::Relaxed);
        if announced & (1 << slot) != 0 && id != me {
            others += 1;
            apic::send(id, Ipi::Nmi);
        }
    }
    for _ in 0..20_000_000u32 {
        if STOPPED.load(Ordering::Acquire) >= others {
            break;
        }
        spin_loop();
    }
    Some((STOPPED.load(Ordering::Acquire).min(others), others))
}

/// NMI reçue (pile de secours, sans `GS`) : si un cœur panique, ce cœur
/// le dit par un compteur et s'arrête pour toujours, sans rien écrire.
/// Rend la main si aucune panique n'est en cours.
pub fn stop_on_nmi() {
    if PANICKING.load(Ordering::Acquire) != 0 {
        STOPPED.fetch_add(1, Ordering::AcqRel);
        halt();
    }
}

extern "sysv64" fn secondary(slot: usize) -> ! {
    trap::load_secondary(slot);
    entry::activate(slot);
    features::init(slot);
    apic::init_secondary();
    apic::enable_write_combining();
    assert_eq!(apic::local_id(), IDS[slot].load(Ordering::Relaxed));
    ANNOUNCED.fetch_or(1 << slot, Ordering::AcqRel);
    let mut last = 0;
    while !READY.load(Ordering::Acquire) {
        let round = ROUND.load(Ordering::Acquire);
        if last != round {
            SAMPLE[slot].store(cpu::rdtsc(), Ordering::Relaxed);
            REPLY[slot].store(round, Ordering::Release);
            last = round;
        }
        spin_loop();
    }
    if online() & (1 << slot) == 0 {
        halt();
    }
    // Avant de vider la TLB : l'essai de la minuterie prend quelques
    // millisecondes, pendant lesquelles nul n'attend encore ce cœur pour
    // une invalidation.
    timer::arm_secondary();
    takeover::flush_tlb();
    ready_for_shootdowns(slot);
    // Scénario `panic-smp4-other` : la panique d'un autre cœur que le
    // cœur 0, pendant que celui-ci poursuit le démarrage.
    // Elle attend la ligne `smp: … cpus online` du cœur 0 : partie dès
    // `READY`, elle la coupait au premier caractère (NMI d'arrêt reçue
    // pendant l'écriture) selon l'avance d'un cœur sur l'autre.
    if cfg!(feature = "selftest-panic-other") && slot == 2 {
        while !SAID_ONLINE.load(Ordering::Acquire) {
            spin_loop();
        }
        panic!("selftest on cpu {slot}");
    }
    #[cfg(any(
        feature = "selftest-stack-overflow-cpu",
        feature = "selftest-stack-overflow-ist"
    ))]
    if slot == 2 {
        while !SAID_ONLINE.load(Ordering::Acquire) {
            spin_loop();
        }
        crate::selftest::stack_overflow_on(slot as u64);
    }
    crate::dispatch::serve_secondary()
}

fn halt() -> ! {
    // SAFETY: abandon définitif du cœur, sans verrou à rendre.
    unsafe { core::arch::asm!("cli", "2: hlt", "jmp 2b", options(noreturn, nostack)) }
}
