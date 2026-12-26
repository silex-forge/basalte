//! Exceptions et interruptions : GDT complète et TSS, piles de secours
//! (IST), IDT de 256 portes, répartition par vecteur des trappes venues de
//! l'anneau 0, autotest du point d'arrêt. Les points d'entrée en
//! assembleur sont dans `entry` (jalon 1.5), avec ceux de l'anneau 3.
//!
//! Chemin d'une trappe venue de l'anneau 0 : le processeur empile `ss`, `rsp`, `rflags`, `cs`,
//! `rip` (et un code d'erreur pour certaines exceptions) sur la pile
//! courante, ou sur une pile de secours si la porte en désigne une, masque
//! les interruptions (porte d'interruption) et saute au point d'entrée du
//! vecteur. Celui-ci empile un code d'erreur nul si le processeur n'en a pas
//! empilé, puis le numéro du vecteur, et rejoint le chemin commun, qui
//! empile les 15 registres généraux : la pile forme alors un [`TrapFrame`],
//! dont l'adresse est passée à [`kernel_trap`]. Au retour, le chemin commun
//! restaure les registres, retire vecteur et code d'erreur, et `iretq`
//! reprend le code interrompu.
//!
//! Règle des gestionnaires (conception, 6.3) : ils n'allouent pas et ne
//! prennent aucun verrou, sauf celui de l'IOMMU pour taire un vecteur
//! inondé (0.36.0 ; jamais un autre sous lui) ; un verrou tenu masque les interruptions, aucune
//! ne peut donc survenir pendant sa tenue sur ce cœur, mais une exception
//! le peut : elle finit en panique, qui n'emploie que l'UART en direct.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::mem::size_of;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use basalte_arch::PAGE_SIZE;
use basalte_boot_info::KERNEL_STACK_GUARD;
use basalte_paging::VirtAddr;
use basalte_trap::{
    BREAKPOINT, DOUBLE_FAULT, FIRST_FREE_VECTOR, GDT_ENTRIES, IST_STACKS, KERNEL_CODE_SELECTOR,
    KERNEL_DATA_SELECTOR, MACHINE_CHECK, NMI, PAGE_FAULT, TSS_SELECTOR, TrapFrame, Tss, VectorKind,
    classify, describe, gdt, interrupt_gate, is_stack_overflow, ist_index,
};

use crate::layout::{IST_REGION_BASE, IST_STACK_PAGES, IST_STRIDE};
use crate::{apic, cpu, entry, frames, physmap, takeover, timer, usercopy, vmm};

/// Donnée statique que le noyau écrit pendant le démarrage et que le
/// processeur lit (GDT, TSS, IDT).
#[repr(C, align(16))]
struct CpuTable<T>(UnsafeCell<T>);

// SAFETY: ces tables ne sont écrites que pendant le démarrage, par le seul
// cœur en marche, interruptions masquées (voir chaque écriture) ; le
// processeur les lit à chaque trappe.
unsafe impl<T> Sync for CpuTable<T> {}

impl<T> CpuTable<T> {
    const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    fn as_ptr(&self) -> *mut T {
        self.0.get()
    }
}

/// GDT du noyau, dans `.data` : `ltr` écrit le bit « occupé » du
/// descripteur du TSS, la table doit donc être inscriptible (SDM vol. 3A,
/// `LTR`).
static GDT: CpuTable<[u64; GDT_ENTRIES]> = CpuTable::new([0; GDT_ENTRIES]);
/// TSS du noyau : piles de secours seulement.
static TSS: CpuTable<Tss> = CpuTable::new(Tss::new([0; 7]));
/// Nombre de vecteurs.
const VECTORS: usize = 256;
/// IDT : une porte d'interruption de 16 octets par vecteur.
static IDT: CpuTable<[[u64; 2]; VECTORS]> = CpuTable::new([[0; 2]; VECTORS]);

/// Opérande de `lgdt` et `lidt` : limite (taille - 1) puis adresse.
#[repr(C, packed)]
struct DescriptorTablePointer {
    limit: u16,
    base: u64,
}

impl DescriptorTablePointer {
    fn new<T>(table: *const T) -> Self {
        const { assert!(size_of::<T>() <= 0x1_0000) };
        Self {
            // Limite = taille - 1, tient sur 16 bits (assertion ci-dessus).
            limit: (size_of::<T>() - 1) as u16,
            base: table as u64,
        }
    }
}

/// Charge la GDT complète (code et données du noyau, données et code
/// utilisateur, TSS), recharge les registres de segment, puis le TSS, et
/// l'IDT dont chaque porte mène à son point d'entrée, sur la pile courante.
/// À appeler en tout premier, interruptions masquées : les tables du
/// micrologiciel vivent dans la moitié basse, bientôt retirée. Dès lors,
/// une exception est décrite au lieu de finir en triple faute.
pub fn load() {
    // SAFETY: démarrage, un seul cœur, interruptions masquées : aucune
    // autre référence à `GDT` ni à `IDT` n'existe, et le processeur
    // n'emploie encore ni l'une ni l'autre (celles du micrologiciel sont
    // actives).
    unsafe {
        GDT.as_ptr().write(gdt(TSS.as_ptr() as u64));
        let idt = &mut *IDT.as_ptr();
        for (vector, gate) in idt.iter_mut().enumerate() {
            *gate = interrupt_gate(entry::vector_entry(vector), KERNEL_CODE_SELECTOR, 0);
        }
    }
    load_gdt();
    load_tss();
    load_idt();
}

fn load_gdt() {
    let pointer = DescriptorTablePointer::new(GDT.as_ptr());
    // SAFETY: `pointer` désigne `GDT`, statique (moitié haute, vit autant
    // que le noyau), dont les descripteurs 1 et 2 sont un code 64 bits et
    // des données de niveau 0. Le retour lointain recharge `CS` avec le
    // code du noyau et reprend juste après, dans le même code ; les
    // registres de données reçoivent les données du noyau. La pile ne sert
    // qu'au retour lointain, qui dépile ce qu'il a empilé.
    //
    // Correct quelle que soit l'attribution des registres : la seule entrée
    // en registre est `pointer`, lue par la première instruction (`lgdt`)
    // et plus jamais ensuite ; les sélecteurs sont des constantes ; `tmp`
    // est déclaré `out` (et non `lateout`), donc jamais attribué au
    // registre d'une entrée.
    unsafe {
        asm!(
            "lgdt [{pointer}]",
            "push {code}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov {tmp:e}, {data}",
            "mov ds, {tmp:x}",
            "mov es, {tmp:x}",
            "mov ss, {tmp:x}",
            "mov fs, {tmp:x}",
            "mov gs, {tmp:x}",
            pointer = in(reg) &raw const pointer,
            code = const KERNEL_CODE_SELECTOR,
            data = const KERNEL_DATA_SELECTOR,
            tmp = out(reg) _,
            options(preserves_flags),
        );
    }
}

fn load_tss() {
    // SAFETY: le descripteur `TSS_SELECTOR` de la GDT chargée désigne `TSS`
    // (statique, 104 octets, limite 103), disponible (type 9) : `ltr` le
    // marque occupé dans la GDT, inscriptible. Chargé une seule fois.
    unsafe {
        asm!("ltr {:x}", in(reg) TSS_SELECTOR, options(nostack, preserves_flags));
    }
}

fn load_idt() {
    let pointer = DescriptorTablePointer::new(IDT.as_ptr());
    // SAFETY: `pointer` désigne `IDT`, statique, dont les 256 portes mènent
    // aux points d'entrée ci-dessus, dans le code du noyau (`CS` de la GDT
    // chargée). `lidt` ne lit que l'opérande, sur la pile.
    unsafe {
        asm!("lidt [{}]", in(reg) &raw const pointer, options(readonly, nostack, preserves_flags));
    }
}

/// Alloue et projette les piles de secours (une page de garde non projetée
/// sous chacune), les inscrit dans le TSS, puis fait passer sur elles les
/// portes de la double faute, de la NMI et de l'erreur machine. Après
/// l'allocateur de trames et `vmm` ; interruptions masquées.
pub fn init_ist_stacks() {
    let tops = ist_stacks(0);
    // SAFETY: interruptions masquées, un seul cœur : la seule lecture
    // concurrente possible est celle du processeur, sur une NMI ou une
    // exception ; aucune porte ne désigne encore une pile de secours, le
    // processeur ne lit donc pas les champs IST pendant leur écriture.
    // `write_volatile` : l'écriture n'est pas supprimée, rien en Rust ne
    // relisant le TSS.
    unsafe { tss_ptr().write_volatile(Tss::new(tops)) };
    for vector in [DOUBLE_FAULT, NMI, MACHINE_CHECK] {
        set_ist(vector, ist_index(vector));
    }
}

fn ist_stacks(slot: u64) -> [u64; 7] {
    let mut tops = [0u64; 7];
    for (i, top) in tops.iter_mut().enumerate().take(IST_STACKS) {
        let guard = IST_REGION_BASE + (slot * IST_STACKS as u64 + i as u64) * IST_STRIDE;
        for page in 1..=IST_STACK_PAGES {
            let frame = frames::alloc_zeroed(0)
                .unwrap_or_else(|| panic!("traps: no frame for the IST stacks"));
            let virt = VirtAddr::new(guard + page * PAGE_SIZE)
                .unwrap_or_else(|_| panic!("traps: non-canonical IST stack"));
            vmm::map(virt, frame, vmm::KERNEL_DATA)
                .unwrap_or_else(|e| panic!("traps: cannot map an IST stack: {e}"));
        }
        if physmap::is_mapped(takeover::active_root(), guard, PAGE_SIZE) {
            panic!("traps: IST guard page mapped at {guard:#x}");
        }
        *top = guard + IST_STRIDE;
    }
    tops
}

/// Le BSP prépare toutes les piles, GDT et TSS avant les SIPI.
pub fn prepare_secondary(slot: u64, alias: u64, top: u64) {
    let tss = crate::layout::cpu_entry(slot) + TSS_OFFSET;
    let mut state = Tss::new(ist_stacks(slot));
    state.rsp[0] = top;
    // SAFETY: l'alias de la page GDT de ce cœur vient d'être attribué.
    // Les deux structures y tiennent sans se chevaucher et le cœur
    // n'est pas encore parti.
    unsafe {
        (alias as *mut [u64; GDT_ENTRIES]).write_volatile(gdt(tss));
        ((alias + TSS_OFFSET) as *mut Tss).write_volatile(state);
    }
    SECONDARY_GDT[slot as usize].store(alias, Ordering::Release);
}

static SECONDARY_GDT: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(0) }; basalte_smp::MAX_CPUS];

pub fn load_secondary(slot: usize) {
    let alias = SECONDARY_GDT[slot].load(Ordering::Acquire);
    assert_ne!(alias, 0);
    load_tables(
        crate::layout::cpu_entry(slot as u64),
        alias,
        crate::layout::ENTRY_IDT,
    );
}

/// Alias inscriptible (projection physique) de la page de la GDT et du
/// TSS, puis de la page de l'IDT, une fois déplacées par [`relocate`] ; 0
/// avant.
static TSS_ALIAS: AtomicU64 = AtomicU64::new(0);
static IDT_ALIAS: AtomicU64 = AtomicU64::new(0);

/// Décalage du TSS dans la page de la GDT.
pub const TSS_OFFSET: u64 = 64;

/// Déplace la GDT et le TSS dans la page `gdt_page` (adresse en lecture
/// seule, alias inscriptible `gdt_alias`), l'IDT dans la page `idt_page`
/// (alias `idt_alias`), et les charge : `ltr` avec `GDTR` sur l'alias
/// inscriptible (il écrit le bit « occupé »), puis `GDTR` sur l'adresse en
/// lecture seule. Tous les descripteurs ont déjà leur bit « accédé » : le
/// processeur n'écrit plus jamais la GDT. Un cœur, interruptions masquées,
/// une seule fois.
pub fn relocate(gdt_page: u64, gdt_alias: u64, idt_page: u64, idt_alias: u64) {
    // SAFETY: les deux pages viennent d'être prises par l'appelant, projetées
    // à `gdt_page` et `idt_page` (lecture seule) et à leurs alias
    // (inscriptibles), à personne d'autre ; GDT (56 octets), TSS (104
    // octets à `TSS_OFFSET`) et IDT (4 096 octets) y tiennent. Les tables
    // statiques sont lues alors que le processeur ne les écrit pas
    // (le TSS est déjà marqué occupé, l'IDT n'est jamais écrite par lui).
    unsafe {
        let tss = gdt_page + TSS_OFFSET;
        (gdt_alias as *mut [u64; GDT_ENTRIES]).write_volatile(gdt(tss));
        ((gdt_alias + TSS_OFFSET) as *mut Tss).write_volatile(TSS.as_ptr().read_volatile());
        (idt_alias as *mut [[u64; 2]; VECTORS]).write_volatile(IDT.as_ptr().read_volatile());
    }
    load_tables(gdt_page, gdt_alias, idt_page);
    TSS_ALIAS.store(gdt_alias + TSS_OFFSET, Ordering::SeqCst);
    IDT_ALIAS.store(idt_alias, Ordering::SeqCst);
}

fn load_tables(gdt_page: u64, gdt_alias: u64, idt_page: u64) {
    // SAFETY: les trois tables du cœur sont prêtes et projetées. LTR
    // écrit le bit occupé par l'alias, puis GDTR et IDTR ne désignent
    // que les pages en lecture seule. La paire 8/16 du code d'entrée
    // a les mêmes sélecteurs que celle du noyau.
    unsafe {
        let writable = DescriptorTablePointer {
            limit: (GDT_ENTRIES * 8 - 1) as u16,
            base: gdt_alias,
        };
        let read_only = DescriptorTablePointer {
            limit: (GDT_ENTRIES * 8 - 1) as u16,
            base: gdt_page,
        };
        let idt = DescriptorTablePointer {
            limit: (VECTORS * 16 - 1) as u16,
            base: idt_page,
        };
        // Les sélecteurs chargés désignent des descripteurs identiques :
        // aucun registre de segment n'est rechargé.
        asm!(
            "lgdt [{w}]",
            "ltr {sel:x}",
            // Aucune table locale (0.36.0, constat A-2 de l'audit), quoi
            // qu'ait laissé le micrologiciel.
            "lldt {none:x}",
            "lgdt [{r}]",
            "lidt [{i}]",
            w = in(reg) &raw const writable,
            r = in(reg) &raw const read_only,
            i = in(reg) &raw const idt,
            sel = in(reg) TSS_SELECTOR,
            none = in(reg) 0u16,
            options(nostack, preserves_flags),
        );
    }
}

/// TSS et IDT en service : leurs alias inscriptibles après [`relocate`],
/// les tables statiques avant.
fn tss_ptr() -> *mut Tss {
    match TSS_ALIAS.load(Ordering::SeqCst) {
        0 => TSS.as_ptr(),
        alias => alias as *mut Tss,
    }
}

fn idt_ptr() -> *mut [[u64; 2]; VECTORS] {
    match IDT_ALIAS.load(Ordering::SeqCst) {
        0 => IDT.as_ptr(),
        alias => alias as *mut [[u64; 2]; VECTORS],
    }
}

/// Fait passer la porte `vector` sur la pile de secours `ist`.
fn set_ist(vector: u8, ist: u8) {
    let [low, _] = interrupt_gate(
        entry::vector_entry(usize::from(vector)),
        KERNEL_CODE_SELECTOR,
        ist,
    );
    // SAFETY: IDT en service (statique, ou alias inscriptible de sa page
    // après `relocate`), un seul cœur, interruptions masquées ; le mot
    // bas de la porte (qui porte le champ IST) est écrit d'un seul accès
    // aligné de 8 octets : le processeur lit l'ancienne porte ou la
    // nouvelle, jamais un mélange.
    unsafe {
        let gate = &raw mut (*idt_ptr())[usize::from(vector)][0];
        gate.write_volatile(low);
    }
}

/// Écrit `TSS.RSP0`, sommet de la pile d'entrée : une interruption ou une
/// exception venue de l'anneau 3 y empile son cadre.
pub fn set_rsp0(top: u64) {
    // SAFETY: un seul cœur, interruptions masquées, aucune entrée depuis
    // l'anneau 3 n'a encore eu lieu : le processeur ne lit pas `RSP0`
    // pendant l'écriture. Écriture volatile d'un champ du TSS statique,
    // aligné sur 4 octets (`packed(4)`) : `write_unaligned`.
    unsafe {
        let rsp = &raw mut (*tss_ptr()).rsp;
        rsp.cast::<u64>().write_unaligned(top);
    }
}

/// Fonction Rust d'une trappe venue de l'anneau 0 : `frame` est le cadre
/// de la trappe, sur la pile où le processeur l'a empilée. Interruptions :
/// [`interrupt`] ; point d'arrêt attendu par l'autotest : relevé ; faute
/// de page d'une copie utilisateur : reprise (`usercopy::fixup`) ; tout le
/// reste : panique décrite.
pub extern "sysv64" fn kernel_trap(frame: &mut TrapFrame) {
    // Le point d'entrée a empilé un numéro de 0 à 255, à sa place même
    // quand le cadre est décalé.
    let vector = frame.vector as u8;
    let kind = kind_of(vector);
    // Un code d'erreur oublié ou en trop décale le cadre de 8 octets.
    if !(&raw const *frame as usize).is_multiple_of(16) {
        panic!("traps: misaligned trap frame (vector {vector})");
    }
    if interrupt(vector, kind, false) {
        return;
    }
    match kind {
        VectorKind::Exception
            if vector == BREAKPOINT && BREAKPOINT_EXPECTED.swap(false, Ordering::SeqCst) =>
        {
            BREAKPOINT_RIP.store(frame.rip, Ordering::SeqCst);
            BREAKPOINT_CS.store(frame.cs, Ordering::SeqCst);
            BREAKPOINT_RAX.store(frame.rax, Ordering::SeqCst);
        }
        // Faute de page d'une copie vers ou depuis l'espace utilisateur :
        // reprise au point de reprise de la copie (`BadAddress`).
        VectorKind::Exception if vector == PAGE_FAULT => {
            match usercopy::fixup(frame.rip, cpu::cr2()) {
                Some(resume) => frame.rip = resume,
                None => fatal(frame),
            }
        }
        _ => fatal(frame),
    }
}

/// Interruptions de périphérique reçues (vecteurs 33 à 253 en service),
/// comptées et acquittées, par cœur qui les a reçues (0.26.0).
static DEVICE: [AtomicU64; basalte_smp::MAX_CPUS] =
    [const { AtomicU64::new(0) }; basalte_smp::MAX_CPUS];

/// Portes des vecteurs (armé, signalé, en attente : `basalte_msg::Gates`),
/// changées par le gestionnaire sans verrou, par `interrupt_ack` et
/// `interrupt_bind` sous le verrou du noyau (jalon 1.6).
pub static GATES: basalte_msg::Gates = basalte_msg::Gates::new();

/// Vecteurs dont la porte a signalé, à livrer par le réveil différé
/// (`dispatch::serve_interrupts`) sous le verrou du noyau. Cœur 0 (par
/// cœur au jalon 1.8).
pub static SERVED: basalte_msg::Served = basalte_msg::Served::new();

/// Tempête simulée (fonctionnalité `debug-syscalls`, scénario
/// `irq-storm`) : ligne coincée sur le vecteur [`STORM_VECTOR`] (0 :
/// aucune), qui se relève à chaque fin d'interruption jusqu'au battement
/// [`STORM_END`] — un périphérique qui ne baisse jamais sa ligne, ou un
/// MSI rejoué sans fin par un pilote compromis. Si la minuterie était
/// moins prioritaire, le battement n'arriverait jamais et la tempête ne
/// finirait pas (relecture finale du jalon 1.6, S1).
#[cfg(feature = "debug-syscalls")]
pub static STORM_VECTOR: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "debug-syscalls")]
pub static STORM_END: AtomicU64 = AtomicU64::new(0);

/// Interruptions de périphérique reçues depuis le démarrage, tous cœurs.
pub fn device_interrupts() -> u64 {
    DEVICE.iter().map(|c| c.load(Ordering::Relaxed)).sum()
}

/// Interruptions de périphérique reçues par le cœur `cpu` (0.26.0).
pub fn device_interrupts_of(cpu: usize) -> u64 {
    DEVICE.get(cpu).map_or(0, |c| c.load(Ordering::Relaxed))
}

/// Interruptions de périphérique parasites : reçues sur un vecteur sans
/// objet lié (jamais lié, ou rendu à la réserve), jamais signalées.
static STRAY: AtomicU64 = AtomicU64::new(0);

/// Interruptions parasites de périphérique reçues depuis le démarrage.
pub fn stray_interrupts() -> u64 {
    STRAY.load(Ordering::Relaxed)
}

/// Interruptions de périphérique reçues par un autre cœur que celui vers
/// lequel leur vecteur est dirigé (le cœur 0 pour tous jusqu'à 0.25.0 ;
/// un message MSI écrit par un pilote fautif) : closes sans rien toucher
/// des portes, étranglées sur ce cœur au-delà de quelques-unes par battement.
static ELSEWHERE: AtomicU64 = AtomicU64::new(0);

/// Cœur vers lequel chaque vecteur est dirigé (0.26.0, K6) : celui qui le
/// sert et dont la priorité de tâche l'étrangle. Le cœur 0 pour les
/// lignes, les vecteurs étrangers et ceux de la réserve sans objet.
static OWNER: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];

/// Le vecteur `vector` est désormais dirigé vers le cœur `cpu`.
pub fn set_owner(vector: u8, cpu: usize) {
    OWNER[usize::from(vector)].store(cpu as u8, Ordering::Release);
}

/// Cœur vers lequel `vector` est dirigé.
pub fn owner(vector: u8) -> usize {
    usize::from(OWNER[usize::from(vector)].load(Ordering::Acquire))
}

/// Interruptions de périphérique reçues hors de leur cœur depuis le
/// démarrage.
pub fn interrupts_elsewhere() -> u64 {
    ELSEWHERE.load(Ordering::Relaxed)
}

/// Contrôle du démarrage sur plusieurs cœurs, par le cœur 0, interruptions
/// masquées : `tick` fait servir un battement à un autre cœur, `device`
/// lui envoie le premier vecteur des périphériques ; tous deux attendent
/// qu'il l'ait servi. L'étranglement est celui du cœur 0, seul à recevoir
/// des périphériques : le battement d'un autre cœur ne le lève pas (la
/// priorité de tâche du cœur 0 resterait levée sans rien pour la baisser,
/// et la classe du vecteur ne passerait plus), et une interruption de
/// périphérique reçue ailleurs n'étrangle rien. Sinon, panique.
pub fn check_other_cores(tick: impl FnOnce(), device: impl FnOnce(u8)) {
    let v = FIRST_FREE_VECTOR;
    // Comme `throttle`, sans compter une mise en étranglement.
    apic::write(basalte_apic::reg::TPR, u32::from(throttle_of(0).hold(v)));
    tick();
    if !throttle_of(0).held(v) {
        panic!("smp: another core's tick lifted the throttle of cpu 0");
    }
    unthrottle_all();
    let strays = stray_interrupts();
    device(v);
    if throttle_of(0).held(v) || stray_interrupts() != strays || SERVED.take(&GATES) != [0; 4] {
        panic!("smp: a device interrupt on another core touched cpu 0");
    }
    if apic::read(basalte_apic::reg::TPR) != 0 {
        panic!("smp: task priority not restored");
    }
}

/// Interruptions reçues sur un vecteur étranger ([`VectorKind::Foreign`] :
/// 16 à 32, 255 en service), comptées aussi parmi les parasites.
static FOREIGN: AtomicU64 = AtomicU64::new(0);

/// Interruptions sur un vecteur étranger reçues depuis le démarrage.
pub fn foreign_interrupts() -> u64 {
    FOREIGN.load(Ordering::Relaxed)
}

/// Vecteurs étranglés (`basalte_msg::Throttle`) : relevés sans
/// acquittement de leur pilote, ou sans objet lié. La priorité de tâche
/// de l'APIC local retient leur classe et les classes inférieures jusqu'à
/// l'acquittement, à défaut jusqu'au battement suivant ; la minuterie,
/// seule de sa classe avec les vecteurs gardés au noyau, passe toujours.
/// Un ensemble par cœur depuis 0.26.0 (celui du cœur 0 seul avant) : un
/// vecteur est étranglé sur le cœur vers lequel il est dirigé.
static THROTTLES: [basalte_msg::Throttle; basalte_smp::MAX_CPUS] =
    [const { basalte_msg::Throttle::new() }; basalte_smp::MAX_CPUS];

/// Vecteurs étranglés du cœur `cpu`.
pub fn throttle_of(cpu: usize) -> &'static basalte_msg::Throttle {
    &THROTTLES[cpu]
}

/// Mises en étranglement depuis le démarrage.
static THROTTLED: AtomicU64 = AtomicU64::new(0);

/// Mises en étranglement depuis le démarrage.
pub fn throttled_interrupts() -> u64 {
    THROTTLED.load(Ordering::Relaxed)
}

/// Étrangle le vecteur `vector` (gestionnaire d'interruption).
/// Interruptions remappées (0.36.0, constat C1 de l'audit) : son entrée est
/// tue à l'IOMMU, et aucun autre vecteur n'est retenu ; la priorité de
/// tâche retenait sa classe et toutes les classes inférieures, donc les
/// périphériques des autres. Sans remappage, ou pour une ligne de niveau,
/// la priorité de tâche reste le seul masque, posée sur son
/// cœur : depuis un autre (périphérique simulé, 0.16.0), la priorité de
/// tâche y est posée par une interruption de replanification.
fn throttle(vector: u8) {
    if vector >> 4 >= basalte_msg::TIMER_CLASS {
        // La classe de la minuterie n'est jamais retenue, donc pas comptée.
        return;
    }
    THROTTLED.fetch_add(1, Ordering::Relaxed);
    if !apic::is_level(vector) && crate::iommu::silence(vector) {
        return;
    }
    let cpu = owner(vector);
    let priority = throttle_of(cpu).hold(vector);
    if crate::entry::current_cpu() == cpu {
        apic::write(basalte_apic::reg::TPR, u32::from(priority));
    } else {
        crate::smp::reschedule(cpu);
    }
}

/// Le vecteur `vector` n'est plus étranglé (acquittement, liaison neuve).
/// La priorité de tâche est celle de l'APIC du cœur 0, seul à servir les
/// périphériques : depuis un autre cœur (0.16.0, le pilote qui acquitte y
/// tourne), elle est posée par le cœur 0 à la réception d'une
/// interruption de replanification.
fn unthrottle(vector: u8) {
    let cpu = owner(vector);
    if throttle_of(cpu).held(vector) {
        let priority = throttle_of(cpu).release(vector);
        if crate::entry::current_cpu() == cpu {
            apic::write(basalte_apic::reg::TPR, u32::from(priority));
        } else {
            crate::smp::reschedule(cpu);
        }
        release_simulated();
    }
}

/// Plus aucun vecteur n'est étranglé sur ce cœur (son battement, fin d'un
/// autotest). La priorité de tâche est remise à 0 même si l'ensemble
/// était déjà vide : un autre cœur a pu le vider (0.16.0).
///
/// Un vecteur tu à l'IOMMU livre de nouveau ; un front a pu se perdre
/// pendant son silence, même après l'acquittement de son pilote (un autre
/// cœur) : sa porte est tirée comme s'il venait d'arriver. Au pire, un
/// signal de trop.
pub fn unthrottle_all() {
    let here = crate::entry::current_cpu();
    throttle_of(here).clear();
    apic::write(basalte_apic::reg::TPR, 0);
    for (word, mut bits) in crate::iommu::silenced().into_iter().enumerate() {
        while bits != 0 {
            let vector = (word * 64) as u8 + bits.trailing_zeros() as u8;
            bits &= bits - 1;
            if owner(vector) == here
                && crate::iommu::unsilence(vector)
                && let basalte_msg::Fired::Signal(generation) = GATES.fire(vector)
            {
                SERVED.mark(vector, generation);
            }
        }
    }
    release_simulated();
}

/// Porte du vecteur `v` remise à neuf, armée, et vecteur plus étranglé
/// (liaison à un objet neuf : rien de son ancien détenteur ne passe au
/// suivant).
pub fn gate_reset(v: u8) {
    crate::iommu::unsilence(v);
    GATES.reset(v);
    unthrottle(v);
    apic::mask_line(v, false);
}

/// `interrupt_ack` du vecteur `v` : porte réarmée, vecteur plus étranglé
/// (s'il est encore levé, il interrompt de nouveau, une fois). Vrai s'il
/// faut signaler aussitôt une interruption qui attendait.
pub fn gate_ack(v: u8) -> bool {
    // Avant la porte : un front perdu pendant le silence l'a trouvée
    // tenue, donc l'acquittement le signale.
    crate::iommu::unsilence(v);
    let signal = GATES.ack(v);
    unthrottle(v);
    if !signal {
        apic::hold_line(v, false);
    }
    signal
}

/// Contrôle du démarrage : trois interruptions envoyées à soi-même sur le
/// premier vecteur des périphériques, chacune comptée et acquittée (plus
/// en service), sans panique : vecteur libre, parasite et rien de
/// signalé ; porte armée, vecteur marqué servi ; vecteur rendu à la
/// réserve par [`KernelMachine`](crate::objects::KernelMachine) (fin d'un
/// `Interrupt`), de nouveau parasite. Sinon, panique.
pub fn check_device_interrupt() {
    use basalte_cap::Machine;

    let v = FIRST_FREE_VECTOR;
    let expect = |stray: bool, served: [u64; 4]| {
        let (before, strays) = (device_interrupts(), stray_interrupts());
        send_to_self(v);
        if device_interrupts() != before + 1 || apic::in_service(v) {
            panic!("traps: device interrupt not counted and acknowledged");
        }
        if stray_interrupts() != strays + u64::from(stray) || SERVED.take(&GATES) != served {
            panic!("traps: interrupt on a free vector not counted stray");
        }
    };
    expect(true, [0; 4]);
    // Parasite : étranglé (la priorité de tâche retient sa classe) ; la
    // liaison le relâche.
    if !throttle_of(0).held(v) || apic::read(basalte_apic::reg::TPR) != u32::from(v & 0xF0) {
        panic!("traps: stray vector not throttled");
    }
    gate_reset(v);
    if throttle_of(0).held(v) || apic::read(basalte_apic::reg::TPR) != 0 {
        panic!("traps: bound vector still throttled");
    }
    let mut served = [0; 4];
    served[usize::from(v / 64)] = 1 << (v % 64);
    expect(false, served);
    crate::objects::KernelMachine.free_vector(v);
    expect(true, [0; 4]);
    // La minuterie n'est pas encore armée : aucun battement ne lèverait
    // l'étranglement.
    unthrottle_all();
    if apic::read(basalte_apic::reg::TPR) != 0 {
        panic!("traps: task priority not restored");
    }
}

/// Envoie le vecteur `v` à soi-même et attend qu'il soit servi.
fn send_to_self(v: u8) {
    use basalte_apic::{reg, self_interrupt};

    apic::write(reg::ICR, self_interrupt(v));
    // Livrée au plus tard après le `sti` qui suit sa mise en attente ; un
    // nombre fixe de fenêtres borne l'attente.
    for _ in 0..1000 {
        cpu::serve_pending_interrupts();
        if !apic::pending(v) {
            break;
        }
    }
}

/// Sert l'interruption de genre `kind`, d'où qu'elle vienne : battement de
/// la minuterie, interruption parasite (comptée, sans fin d'interruption,
/// SDM vol. 3A, 13.9), interruption d'un périphérique (comptée, fin
/// d'interruption : un détenteur de périphérique qui programme un MSI ou
/// une broche ne fait pas paniquer le noyau ; sa porte décide du signal,
/// marqué pour le réveil différé, règle du jalon 1.3 : pas
/// d'allocation ici, ni d'autre verrou que celui de l'IOMMU). Faux si ce n'est pas une interruption servie ici.
/// `from_user` : l'interruption a pris la main à un processus.
pub fn interrupt(vector: u8, kind: VectorKind, from_user: bool) -> bool {
    let here = crate::entry::current_cpu();
    match kind {
        VectorKind::Timer => {
            // Un battement (pas une échéance, 0.39.0) : les vecteurs
            // étranglés de ce cœur sont relâchés (encore levés, ils
            // interrompent une fois et le sont de nouveau). Chaque cœur a
            // les siens (0.26.0).
            if timer::tick(from_user) {
                unthrottle_all();
            }
        }
        // Un vecteur reçu ailleurs que sur le cœur vers lequel il est
        // dirigé (0.26.0 ; le cœur 0 pour tous avant) vient d'un message
        // MSI écrit par un pilote fautif. Compté et clos, sans toucher aux
        // portes ni aux IOAPIC, qui se manipulent sans verrou ; au-delà de
        // quelques-uns par battement, étranglé ici jusqu'au battement
        // suivant de ce cœur (0.36.0, constat C2 de l'audit : rien ne
        // bornait une tempête dirigée vers un autre cœur).
        VectorKind::Device | VectorKind::Foreign if here != owner(vector) => {
            ELSEWHERE.fetch_add(1, Ordering::Relaxed);
            if let Some(priority) = throttle_of(here).stray(vector) {
                THROTTLED.fetch_add(1, Ordering::Relaxed);
                apic::write(basalte_apic::reg::TPR, u32::from(priority));
            }
            apic::end_of_interrupt();
        }
        VectorKind::Spurious => {
            SPURIOUS.fetch_add(1, Ordering::Relaxed);
        }
        // Entre processeurs (0.16.0) : la replanification ne fait rien de
        // plus ici (le répartiteur élit à la sortie de l'interruption) ;
        // l'invalidation est servie sur place, sans verrou.
        VectorKind::Reschedule => {
            // La priorité de tâche suit l'étranglement de ce cœur, qu'un
            // autre cœur a pu changer (acquittement d'un pilote, 0.16.0 ;
            // chaque cœur depuis 0.26.0).
            apic::write(
                basalte_apic::reg::TPR,
                u32::from(throttle_of(here).priority()),
            );
            apic::end_of_interrupt();
        }
        VectorKind::Shootdown => {
            crate::smp::serve_shootdown();
            apic::end_of_interrupt();
        }
        VectorKind::Device => {
            device_fired(vector);
            #[cfg(feature = "debug-syscalls")]
            if STORM_VECTOR.load(Ordering::Relaxed) == u64::from(vector) {
                if crate::timer::ticks() < STORM_END.load(Ordering::Relaxed) {
                    // La ligne reste levée : de nouveau en attente, livrée
                    // dès la fin de celle-ci.
                    apic::write(basalte_apic::reg::ICR, basalte_apic::self_interrupt(vector));
                } else {
                    STORM_VECTOR.store(0, Ordering::Relaxed);
                }
            }
            apic::end_of_interrupt();
        }
        // Vecteur étranger : seul un périphérique dont le pilote a écrit
        // la donnée MSI le lève. Compté, masqué jusqu'au battement suivant
        // (sauf dans la classe de la minuterie, que rien ne retient), clos.
        VectorKind::Foreign => {
            foreign_fired(vector);
            apic::end_of_interrupt();
        }
        _ => return false,
    }
    true
}

/// Interruption du périphérique au vecteur `vector`, reçue (hors fin
/// d'interruption).
fn device_fired(vector: u8) {
    DEVICE[crate::entry::current_cpu()].fetch_add(1, Ordering::Relaxed);
    // Avant l'EOI : une source de niveau encore active doit rester
    // silencieuse tant que le pilote ne l'acquitte pas. Une ligne sur
    // front n'est pas masquée (un front serait perdu) : la porte retient
    // le suivant.
    apic::hold_line(vector, true);
    match GATES.fire(vector) {
        basalte_msg::Fired::Signal(generation) => SERVED.mark(vector, generation),
        // Relevé sans acquittement : la source est masquée jusqu'à
        // l'acquittement de son pilote (relecture de 0.6.2 à 0.6.9, m5 :
        // sans cela une ligne coincée interrompt à chaque retour vers
        // l'anneau 3 et plus aucun fil n'avance, pas même celui qui
        // tuerait le pilote).
        basalte_msg::Fired::Held => throttle(vector),
        // Vecteur sans objet lié : parasite (en service, il attend sa fin
        // d'interruption comme les autres), et personne ne l'acquittera :
        // masqué jusqu'au battement suivant.
        basalte_msg::Fired::Stray => {
            STRAY.fetch_add(1, Ordering::Relaxed);
            throttle(vector);
        }
    }
}

/// Vecteur étranger `vector` reçu : compté, masqué jusqu'au battement
/// suivant (hors fin d'interruption).
fn foreign_fired(vector: u8) {
    STRAY.fetch_add(1, Ordering::Relaxed);
    FOREIGN.fetch_add(1, Ordering::Relaxed);
    throttle(vector);
}

/// Périphérique simulé (`interrupt_trigger`, appels de débogage) depuis
/// un autre cœur que le 0 (0.16.0) : les interruptions de périphérique ne
/// sont servies que par le cœur 0, et une interruption envoyée à soi-même
/// y serait perdue. Le vecteur `vector` est servi sur place comme le
/// ferait le gestionnaire du cœur 0, sans passer par l'APIC ; l'appelant,
/// sous le verrou du noyau, livre aussitôt les vecteurs marqués servis.
/// Un vecteur de périphérique que l'étranglement retiendrait à l'APIC du
/// cœur 0 y reste en attente (`SIMULATED`) et passe, comme à l'APIC, dès
/// que la priorité de tâche le laisse passer (`release_simulated`).
#[cfg(feature = "debug-syscalls")]
pub fn simulate(vector: u8) {
    match basalte_trap::classify(vector, true) {
        VectorKind::Device if blocked(vector) => {
            SIMULATED[usize::from(vector / 64)].fetch_or(1 << (vector % 64), Ordering::AcqRel);
        }
        VectorKind::Device => device_fired(vector),
        VectorKind::Foreign => foreign_fired(vector),
        _ => {}
    }
}

/// Vecteurs simulés en attente, retenus par l'étranglement (un bit par
/// vecteur, comme le registre des demandes de l'APIC).
#[cfg(feature = "debug-syscalls")]
static SIMULATED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// La priorité de tâche posée par l'étranglement retiendrait-elle
/// `vector` ? (Classe du vecteur au plus celle de la priorité.)
#[cfg(feature = "debug-syscalls")]
fn blocked(vector: u8) -> bool {
    let priority = throttle_of(owner(vector)).priority();
    priority != 0 && vector >> 4 <= priority >> 4
}

/// Les vecteurs simulés en attente que la priorité laisse désormais
/// passer sont servis, comme l'APIC les livrerait à la baisse de la
/// priorité de tâche.
fn release_simulated() {
    #[cfg(feature = "debug-syscalls")]
    for (word, bits) in SIMULATED.iter().enumerate() {
        let mut pending = bits.load(Ordering::Acquire);
        while pending != 0 {
            let vector = (word * 64) as u8 + pending.trailing_zeros() as u8;
            pending &= pending - 1;
            let bit = 1 << (vector % 64);
            if !blocked(vector) && bits.fetch_and(!bit, Ordering::AcqRel) & bit != 0 {
                device_fired(vector);
            }
        }
    }
}

/// Genre du vecteur `vector`, d'après l'APIC local.
pub fn kind_of(vector: u8) -> VectorKind {
    classify(vector, apic::in_service(vector))
}

/// Fonction Rust des vecteurs à pile de secours (NMI, double faute,
/// erreur machine), venus de l'un ou l'autre anneau : jamais `GS`, `CR3`
/// déjà sur la vue du noyau. Toutes trois sont fatales, sauf une NMI que la
/// carte n'explique pas ([`platform_reports_nmi`]), et, avec
/// `selftest-nmi` (scénario `nmi-user`), une NMI venue de l'anneau 3 :
/// avec `AC` levé dans l'interrompu (la sonde), décrite et QEMU arrêté en
/// succès ; sans, décrite et reprise (la sonde n'était pas sur le cœur) ;
/// venue de l'anneau 0, ignorée.
pub extern "sysv64" fn ist_trap(frame: &mut TrapFrame) {
    // Arrêt sur panique d'un autre cœur : avant tout le reste, sans rien
    // écrire (le cœur qui panique tient la console).
    if frame.vector == u64::from(NMI) {
        crate::smp::stop_on_nmi();
        #[cfg(feature = "test-kpti-on")]
        NMIS_TAKEN.fetch_add(1, Ordering::Relaxed);
    }
    #[cfg(feature = "selftest-nmi")]
    if frame.vector == 2 && frame.cs & 3 == 3 {
        // `AC` de l'interrompu, lu dans le cadre ; celui du gestionnaire
        // est contrôlé par l'entrée (`basalte_scrub_check`).
        if frame.rflags & 1 << 18 != 0 {
            // Le port série de QEMU est multiplexé avec son moniteur, qui
            // écrit encore son invite et rend la main au port série : la
            // ligne attend 200 ms pour ne pas s'y mêler, puis 300 ms avant
            // l'arrêt pour atteindre l'hôte.
            spin_ms(200);
            crate::println!("nmi: taken in ring 3 with ac set, handler ran with ac clear");
            spin_ms(300);
            crate::exit::exit_qemu(crate::exit::ExitCode::Success);
        }
        crate::println!("nmi: taken in ring 3 without ac");
        return;
    }
    // Même autotest : une NMI de l'hôte tombée dans l'anneau 0 (appel en
    // cours, battement) est ignorée sans rien toucher (pas même le port
    // série, dont le verrou peut être tenu) ; l'hôte en envoie d'autres.
    #[cfg(feature = "selftest-nmi")]
    if frame.vector == 2 {
        return;
    }
    if frame.vector == u64::from(NMI) && !platform_reports_nmi() {
        UNEXPLAINED_NMIS.fetch_add(1, Ordering::Relaxed);
        return;
    }
    fatal(frame)
}

/// NMI servies, expliquées ou non, tous cœurs réunis.
#[cfg(feature = "test-kpti-on")]
static NMIS_TAKEN: AtomicU64 = AtomicU64::new(0);

/// Compte des NMI servies : une lecture de la pile de secours pendant
/// laquelle il change est à refaire.
#[cfg(feature = "test-kpti-on")]
pub fn nmis_taken() -> u64 {
    NMIS_TAKEN.load(Ordering::Relaxed)
}

/// NMI que la carte n'explique pas, reprises ([`ist_trap`]).
static UNEXPLAINED_NMIS: AtomicU64 = AtomicU64::new(0);
/// Combien [`report_nmis`] en a dit.
static REPORTED_NMIS: AtomicU64 = AtomicU64::new(0);

/// La carte annonce une erreur grave : `SERR#` ou `IOCHK#` au port B de
/// contrôle du système (0x61, bits 7 et 6 ; tous levés sans ce port). Sans
/// elle, une NMI vient d'un message : un pilote sans remappage des
/// interruptions en forge un (0.36.0, constats A-4 et C2 de l'audit), et
/// ne doit pas arrêter la machine.
fn platform_reports_nmi() -> bool {
    use basalte_uart16550::PortIo;
    crate::port::X86Ports.read(0x61) & 0xC0 != 0
}

/// Dit les NMI reprises depuis la dernière fois (cœur 0, avant le repos :
/// le gestionnaire d'une NMI ne peut pas prendre le verrou du journal).
pub fn report_nmis() {
    let seen = UNEXPLAINED_NMIS.load(Ordering::Relaxed);
    if REPORTED_NMIS.swap(seen, Ordering::Relaxed) != seen {
        crate::println!("traps: unexplained NMI ignored ({seen} so far)");
    }
}

/// Attente active de `ms` millisecondes (scénario `nmi-user`).
#[cfg(feature = "selftest-nmi")]
fn spin_ms(ms: u64) {
    let end = crate::wallclock::monotonic_ns() + ms * 1_000_000;
    while crate::wallclock::monotonic_ns() < end {
        core::hint::spin_loop();
    }
}

/// Panique qui décrit la trappe `frame` ; une faute de page ou une double
/// faute dans la page de garde de la pile du noyau est nommée débordement.
fn fatal(frame: &TrapFrame) -> ! {
    let vector = frame.vector as u8;
    let cr2 = if vector == PAGE_FAULT || vector == DOUBLE_FAULT {
        cpu::cr2()
    } else {
        0
    };
    let description = describe(frame, cr2);
    if let Some(stack) = overflowed(vector, cr2) {
        panic!("kernel stack overflow (cr2 {cr2:#x}, {stack}): {description}");
    }
    panic!("{description}")
}

/// Pile du noyau débordée (0.25.0).
#[derive(Debug, Clone, Copy)]
enum Stack {
    /// Pile du chargeur, jusqu'à `bootstack::switch`.
    Loader,
    /// Pile du cœur `n` (0 : sa pile de démarrage, 0.17.2).
    Cpu(u64),
    /// Pile de secours `index` (1 à 3) du cœur `cpu`.
    Ist { cpu: u64, index: u64 },
}

impl core::fmt::Display for Stack {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Stack::Loader => write!(f, "loader stack"),
            Stack::Cpu(n) => write!(f, "cpu {n} stack"),
            Stack::Ist { cpu, index } => write!(f, "cpu {cpu} IST {index}"),
        }
    }
}

/// Pile dont la garde porte `cr2`, pour une faute de page ou une double
/// faute. Sans allocation : un débordement dans l'allocateur en tient le
/// verrou.
fn overflowed(vector: u8, cr2: u64) -> Option<Stack> {
    use basalte_trap::overflowed_stack;

    use crate::layout::{BSP_STACK_GUARD, CPU_STACK_STRIDE, cpu_stack_guard};
    let cpus = basalte_smp::MAX_CPUS as u64;
    let ists = IST_STACKS as u64;
    if is_stack_overflow(vector, cr2, KERNEL_STACK_GUARD) {
        Some(Stack::Loader)
    } else if is_stack_overflow(vector, cr2, BSP_STACK_GUARD) {
        Some(Stack::Cpu(0))
    } else if let Some(slot) =
        overflowed_stack(vector, cr2, cpu_stack_guard(0), CPU_STACK_STRIDE, cpus)
    {
        Some(Stack::Cpu(slot))
    } else {
        overflowed_stack(vector, cr2, IST_REGION_BASE, IST_STRIDE, cpus * ists).map(|i| {
            Stack::Ist {
                cpu: i / ists,
                index: i % ists + 1,
            }
        })
    }
}

/// Interruptions parasites reçues.
static SPURIOUS: AtomicU64 = AtomicU64::new(0);

/// Armé par l'autotest juste avant `int3`, désarmé par le gestionnaire.
static BREAKPOINT_EXPECTED: AtomicBool = AtomicBool::new(false);
static BREAKPOINT_RIP: AtomicU64 = AtomicU64::new(0);
static BREAKPOINT_CS: AtomicU64 = AtomicU64::new(0);
static BREAKPOINT_RAX: AtomicU64 = AtomicU64::new(0);

/// Valeur placée dans `rax` pendant l'autotest : le gestionnaire doit la
/// voir dans le cadre, et `rax` doit la porter encore après la reprise.
const SENTINEL: u64 = 0x5113_C0DE_0000_0003;

/// Autotest de chaque démarrage : `int3` est attrapé (le gestionnaire
/// désarme l'attente), le cadre montre l'adresse de reprise, le code du
/// noyau et `rax`, et le code interrompu reprend avec ses registres.
/// Panique en nommant l'écart.
pub fn self_test() {
    BREAKPOINT_EXPECTED.store(true, Ordering::SeqCst);
    let resume: u64;
    let rax: u64;
    // SAFETY: `int3` déclenche le point d'arrêt, servi par le gestionnaire
    // ci-dessus (porte du vecteur 3 dans l'IDT chargée), qui reprend juste
    // après l'instruction avec tous les registres restaurés. `resume`
    // (`out`, jamais `rax`) reçoit l'adresse de reprise avant l'exception.
    // La pile reçoit le cadre de l'exception sous `rsp` : l'asm n'est pas
    // `nostack`, et la cible n'a pas de zone rouge.
    unsafe {
        asm!(
            "lea {resume}, [rip + 2f]",
            "int3",
            "2:",
            resume = out(reg) resume,
            inout("rax") SENTINEL => rax,
        );
    }
    let fail = |what: &str| -> ! { panic!("traps: breakpoint self-test failed: {what}") };
    if BREAKPOINT_EXPECTED.load(Ordering::SeqCst) {
        fail("breakpoint not handled");
    }
    if BREAKPOINT_RIP.load(Ordering::SeqCst) != resume {
        fail("wrong rip in the trap frame");
    }
    if BREAKPOINT_CS.load(Ordering::SeqCst) != u64::from(KERNEL_CODE_SELECTOR) {
        fail("wrong cs in the trap frame");
    }
    if BREAKPOINT_RAX.load(Ordering::SeqCst) != SENTINEL {
        fail("wrong rax in the trap frame");
    }
    if rax != SENTINEL {
        fail("rax not restored");
    }
}
