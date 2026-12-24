//! Autotests réservés à des scénarios de test, chacun derrière sa
//! fonctionnalité cargo : ils épuisent volontairement une ressource ou
//! provoquent une exception, ce qu'un démarrage ordinaire ne fait jamais.

#[cfg(any(feature = "selftest-oom", feature = "selftest-heap-guard"))]
use core::alloc::Layout;
// Chaque pointeur rendu par `alloc` passe par `black_box` : sans cela, le
// compilateur peut supprimer une allocation dont le résultat ne sert qu'à
// une comparaison avec nul, et la tenir pour réussie sans appeler le tas.
#[cfg(any(feature = "selftest-oom", feature = "selftest-heap-guard"))]
use core::hint::black_box;

#[cfg(any(feature = "selftest-oom", feature = "selftest-heap-guard"))]
use basalte_heap::PAGE;

#[cfg(any(feature = "selftest-oom", feature = "selftest-heap-guard"))]
use crate::frames;
#[cfg(any(
    feature = "selftest-oom",
    feature = "selftest-heap-guard",
    feature = "selftest-page-fault",
    feature = "selftest-divide-error",
    feature = "selftest-stack-overflow",
    feature = "selftest-stack-overflow-cpu",
    feature = "selftest-stack-overflow-ist",
    feature = "selftest-tick-wall",
    feature = "selftest-interrupt-17",
    feature = "selftest-early-vector-32",
    feature = "selftest-ioapic-unmasked",
    feature = "selftest-adverse"
))]
use crate::println;

/// Scénario `oom` : alloue des trames une à une jusqu'au refus de
/// l'allocateur, chacune chaînée à la précédente par un lien écrit dans la
/// trame (rien d'autre n'est alloué) ; vérifie que toutes les trames libres
/// ont été données, que le tas refuse alors proprement un bloc qui demande
/// des pages neuves (pointeur nul, aucune panique), puis rend tout et
/// vérifie que le compte est revenu et que les blocs ont entièrement
/// fusionné : le nombre de blocs libres de chaque ordre est exactement
/// celui d'avant l'épuisement (une fusion manquée, même partielle, laisse
/// des blocs plus petits en trop).
#[cfg(feature = "selftest-oom")]
pub fn oom() {
    use basalte_boot_info::PHYS_OFFSET;
    use basalte_paging::PhysAddr;

    /// Fin de la chaîne (jamais une adresse de trame alignée).
    const END: u64 = u64::MAX;
    let (free_before, _) = frames::counts();
    let blocks_before = frames::free_blocks();
    let mut head = END;
    let mut count = 0u64;
    while let Some(frame) = frames::alloc_zeroed(0) {
        // SAFETY: `frame` vient d'être allouée à ce test seul ; c'est une
        // trame entière d'une région `Usable`, projetée inscriptible à
        // `PHYS_OFFSET + frame` par construction de la projection physique
        // (voir `frames::alloc_zeroed`), alignée sur 4 Kio.
        unsafe { ((PHYS_OFFSET + frame.as_u64()) as *mut u64).write(head) };
        head = frame.as_u64();
        count += 1;
    }
    if count != free_before || frames::counts().0 != 0 {
        panic!("oom: {count} frames allocated, {free_before} were free");
    }
    let layout =
        Layout::from_size_align(2 * PAGE, PAGE).unwrap_or_else(|_| panic!("oom: bad layout"));
    // SAFETY: `layout` a une taille non nulle.
    let block = black_box(unsafe { alloc::alloc::alloc(layout) });
    if !block.is_null() {
        panic!("oom: heap block allocated with no frame left");
    }
    println!("oom: {count} frames allocated, then refused");
    while head != END {
        // SAFETY: `head` est une trame de la chaîne, encore allouée à ce
        // test ; son premier mot a été écrit ci-dessus.
        let next = unsafe { ((PHYS_OFFSET + head) as *const u64).read() };
        frames::free(PhysAddr::new(head), 0);
        head = next;
    }
    if frames::counts().0 != free_before {
        panic!(
            "oom: {} frames free after return, {free_before} before",
            frames::counts().0
        );
    }
    let blocks_after = frames::free_blocks();
    if blocks_after != blocks_before {
        panic!(
            "oom: freed frames did not merge back: free blocks per order {blocks_after:?}, {blocks_before:?} before"
        );
    }
    println!("oom: all frames returned");
}

/// Scénario `heap-guard` : alloue des blocs de 1 Mio jusqu'au refus du tas,
/// et vérifie que ce refus vient de la borne `KERNEL_HEAP_MAX` — il reste
/// des trames libres, rien n'est projeté juste après la région — et qu'un
/// bloc plus grand que toute la région est refusé ; puis rend tout et
/// vérifie que pages et trames sont revenues.
#[cfg(feature = "selftest-heap-guard")]
pub fn heap_guard() {
    use crate::heap;
    use crate::layout::{KERNEL_HEAP_BASE, KERNEL_HEAP_MAX};
    use crate::physmap;
    use crate::takeover;

    const BLOCK: usize = 1024 * 1024;
    const SLOTS: usize = KERNEL_HEAP_MAX as usize / BLOCK + 1;
    let layout =
        Layout::from_size_align(BLOCK, PAGE).unwrap_or_else(|_| panic!("heap-guard: bad layout"));
    let mapped_before = heap::mapped_pages();
    let (free_before, _) = frames::counts();
    let mut blocks = [core::ptr::null_mut::<u8>(); SLOTS];
    let mut count = 0;
    while count < SLOTS {
        // SAFETY: `layout` a une taille non nulle.
        let p = black_box(unsafe { alloc::alloc::alloc(layout) });
        if p.is_null() {
            break;
        }
        blocks[count] = p;
        count += 1;
    }
    if count == SLOTS {
        panic!("heap-guard: more than KERNEL_HEAP_MAX allocated");
    }
    let (free_now, _) = frames::counts();
    if free_now < (BLOCK / PAGE) as u64 {
        panic!("heap-guard: refusal caused by missing frames ({free_now} free)");
    }
    if physmap::is_mapped(
        takeover::active_root(),
        KERNEL_HEAP_BASE + KERNEL_HEAP_MAX,
        1,
    ) {
        panic!("heap-guard: page mapped past the end of the heap");
    }
    let whole = Layout::from_size_align(KERNEL_HEAP_MAX as usize + PAGE, PAGE)
        .unwrap_or_else(|_| panic!("heap-guard: bad layout"));
    // SAFETY: `whole` a une taille non nulle.
    if !black_box(unsafe { alloc::alloc::alloc(whole) }).is_null() {
        panic!("heap-guard: block larger than the heap allocated");
    }
    println!("heap-guard: refused after {count} MiB, {free_now} frames still free");
    for p in &blocks[..count] {
        // SAFETY: chaque bloc a été rendu par `alloc` avec `layout`, et
        // n'est rendu qu'une fois.
        unsafe { alloc::alloc::dealloc(*p, layout) };
    }
    if heap::mapped_pages() != mapped_before || frames::counts().0 != free_before {
        panic!("heap-guard: pages or frames not returned");
    }
    println!("heap-guard: all pages returned");
}

/// Scénario `page-fault` : lit l'octet qui suit la région du tas, jamais
/// projeté (le scénario `heap-guard` le vérifie) ; la faute de page doit
/// être décrite, `cr2` compris, et arrêter QEMU en échec.
#[cfg(feature = "selftest-page-fault")]
pub fn page_fault() {
    use crate::layout::{KERNEL_HEAP_BASE, KERNEL_HEAP_MAX};

    println!(
        "page-fault: reading {:#x}",
        KERNEL_HEAP_BASE + KERNEL_HEAP_MAX
    );
    // SAFETY: lecture volontairement hors de toute donnée Rust, d'une
    // adresse canonique de la moitié haute que rien ne projette : elle
    // faute toujours, et la faute de page finit en panique décrite.
    let _ = unsafe { ((KERNEL_HEAP_BASE + KERNEL_HEAP_MAX) as *const u8).read_volatile() };
    println!("page-fault: NOT FAULTED");
}

/// Scénario `divide-error` : `div` par zéro ; l'exception doit être
/// décrite et arrêter QEMU en échec.
#[cfg(feature = "selftest-divide-error")]
pub fn divide_error() {
    println!("divide-error: dividing by zero");
    // SAFETY: `div ecx` avec `ecx = 0` lève `#DE` avant d'écrire quoi que
    // ce soit ; les registres touchés sont déclarés. Ni mémoire ni pile.
    unsafe {
        core::arch::asm!(
            "xor edx, edx",
            "mov eax, 1",
            "xor ecx, ecx",
            "div ecx",
            out("eax") _,
            out("ecx") _,
            out("edx") _,
            options(nomem, nostack),
        );
    }
    println!("divide-error: NOT FAULTED");
}

/// Scénario `stack-overflow` : récursion sans fin, 512 octets de pile par
/// appel, jusqu'à la page de garde de la pile du noyau ; la faute ne
/// pouvant être empilée sur cette pile, le processeur lève une double
/// faute, servie sur sa pile de secours et décrite.
#[cfg(feature = "selftest-stack-overflow")]
pub fn stack_overflow() {
    println!("stack-overflow: recursing");
    let depth = recurse(0);
    println!("stack-overflow: NOT FAULTED ({depth})");
}

/// Scénarios `stack-overflow-cpu` et `stack-overflow-ist` (0.25.0) : le
/// cœur `slot`, interruptions masquées, récurse sur sa propre pile, ou
/// sur le haut de sa pile de secours des NMI, jusqu'à la garde ; la faute
/// de page ne peut pas y être empilée, la double faute est servie sur la
/// pile de secours des doubles fautes et nomme la pile débordée.
#[cfg(any(
    feature = "selftest-stack-overflow-cpu",
    feature = "selftest-stack-overflow-ist"
))]
pub fn stack_overflow_on(slot: u64) -> ! {
    extern "sysv64" fn run() -> ! {
        let depth = recurse(0);
        panic!("stack-overflow: NOT FAULTED ({depth})")
    }
    let ist = cfg!(feature = "selftest-stack-overflow-ist");
    println!(
        "stack-overflow: recursing on cpu {slot}{}",
        if ist { " IST 2" } else { "" }
    );
    if !ist {
        crate::cpu::disable_interrupts();
        run();
    }
    let nmi = u64::from(basalte_trap::ist_index(basalte_trap::NMI)) - 1;
    let ists = basalte_trap::IST_STACKS as u64;
    let top = crate::layout::IST_REGION_BASE + (slot * ists + nmi + 1) * crate::layout::IST_STRIDE;
    // SAFETY: pile de secours des NMI de ce cœur, projetée sous `top`,
    // interruptions masquées ; une NMI la reprendrait, aucune n'est
    // attendue ; `run` ne revient jamais.
    unsafe {
        core::arch::asm!(
            "cli",
            "mov rsp, {top}",
            "call {run}",
            "ud2",
            top = in(reg) top,
            run = sym run,
            options(noreturn),
        )
    }
}

/// Appel récursif dont le compilateur ne peut ni supprimer le cadre ni
/// faire une boucle : le tableau passe par `black_box`, la condition aussi.
#[cfg(any(
    feature = "selftest-stack-overflow",
    feature = "selftest-stack-overflow-cpu",
    feature = "selftest-stack-overflow-ist"
))]
fn recurse(depth: u64) -> u64 {
    let frame = core::hint::black_box([depth; 64]);
    if core::hint::black_box(true) {
        recurse(depth + 1) + frame[0]
    } else {
        frame[1]
    }
}

/// Scénario `tick-wall` : deux lignes à `WALL_CHECK_TICKS` battements
/// d'écart, la première juste après un battement ; l'hôte chronomètre
/// l'intervalle à sa propre horloge, indépendante du TSC qui a étalonné la
/// minuterie. Attente interruptions permises dans `hlt` seulement.
#[cfg(feature = "selftest-tick-wall")]
pub fn tick_wall() {
    use basalte_apic::WALL_CHECK_TICKS;

    use crate::{cpu, timer};

    let before = timer::ticks();
    while timer::ticks() == before {
        cpu::wait_for_interrupt();
    }
    let start = timer::ticks();
    println!("tick-wall: start");
    while timer::ticks() < start + WALL_CHECK_TICKS {
        cpu::wait_for_interrupt();
    }
    println!("tick-wall: {WALL_CHECK_TICKS} ticks");
}

/// Scénario `interrupt-17` : interruptions fixes envoyées à soi-même sur
/// des vecteurs étrangers — 17 et 21, qui sont aussi ceux de `#AC` et de
/// `#CP` (avec code d'erreur : le point d'entrée remplace le code que
/// l'APIC n'empile pas), 16 (sans code), 32 et 255 — comme un périphérique
/// dont le pilote a écrit lui-même la donnée MSI. Chacune est mise en
/// service par l'APIC ; le noyau la compte, la clôt et reprend (jusqu'à
/// 0.6.12 la première était une panique). 17, 21, 16 et 32 sont
/// étranglés ; 255, de la classe de la minuterie, ne peut pas l'être.
#[cfg(feature = "selftest-interrupt-17")]
pub fn interrupt_17() {
    use basalte_apic::{reg, self_interrupt};

    use crate::{apic, cpu, trap};

    println!("interrupt-17: sending");
    let (foreign, stray) = (trap::foreign_interrupts(), trap::stray_interrupts());
    for (i, v) in [17u8, 21, 16, 32, 255].into_iter().enumerate() {
        apic::write(reg::ICR, self_interrupt(v));
        cpu::serve_pending_interrupts();
        if apic::in_service(v) || apic::pending(v) {
            panic!("interrupt-17: vector {v} not served and closed");
        }
        if trap::foreign_interrupts() != foreign + i as u64 + 1 {
            panic!("interrupt-17: vector {v} not counted foreign");
        }
        if trap::throttle_of(0).held(v) != (v < 240) {
            panic!("interrupt-17: vector {v} throttle");
        }
        // La minuterie n'est pas armée : rien d'autre ne relâche.
        trap::unthrottle_all();
        if apic::read(reg::TPR) != 0 {
            panic!("interrupt-17: task priority not restored");
        }
    }
    if trap::stray_interrupts() != stray + 5 {
        panic!("interrupt-17: foreign vectors not counted stray");
    }
    println!("interrupt-17: 5 foreign vectors counted and closed (17, 21, 16, 32, 255)");
}

/// Scénario `early-vector-32` : `int 32` avant la prise en main de l'APIC ;
/// le vecteur de la minuterie, hors service, est une interruption
/// inattendue (et non un battement compté).
#[cfg(feature = "selftest-early-vector-32")]
pub fn early_vector_32() {
    println!("early-vector-32: raising");
    // SAFETY: `int 32` passe par la porte 32 de l'IDT chargée (niveau 0),
    // dont le gestionnaire panique ; aucune mémoire n'est touchée.
    unsafe { core::arch::asm!("int 32", options(nomem, nostack)) };
    println!("early-vector-32: NOT FAULTED");
}

/// Scénario `ioapic-unmasked` : la broche 23 du premier IOAPIC est
/// démasquée (vecteur 0x41, front, sans source sur q35) juste avant le
/// masquage de toutes les broches, comme un micrologiciel qui l'aurait
/// laissée active ; le masquage doit la trouver et la masquer.
#[cfg(feature = "selftest-ioapic-unmasked")]
pub fn ioapic_unmask(regs: &mut impl basalte_apic::ioapic::Registers) {
    use basalte_apic::ioapic;
    regs.write(ioapic::redirection_low(23), 0x41);
    println!("ioapic-unmasked: pin 23 unmasked");
}

/// Adresse physique de la région du scénario `dmesg`, nulle avant lui.
#[cfg(feature = "selftest-dmesg")]
static DMESG_REGION: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Scénario `dmesg` : le chargeur épinglé ne réserve pas encore de région
/// pour le journal préservé ; seize trames contiguës en tiennent lieu. Le
/// journal y est copié puis tenu à jour ligne par ligne par le chemin de
/// production (`console::attach_mirror`). Ensuite — **code de test
/// seulement**, le noyau ne relit jamais sa région — la région est relue
/// comme le chargeur la relira (`dmesg::parse`, sommes et bornes), et son
/// texte doit porter tout ce qui a été dit depuis la bannière jusqu'à la
/// dernière ligne.
#[cfg(feature = "selftest-dmesg")]
pub fn dmesg() {
    use basalte_boot_info::PHYS_OFFSET;
    use basalte_boot_info::dmesg::{PRESERVED_LOG_BYTES, parse};

    use crate::{console, frames, println};

    // 2^4 trames contiguës, jamais rendues.
    let region = frames::alloc_zeroed(4)
        .unwrap_or_else(|| panic!("dmesg-test: no sixteen contiguous frames"));
    DMESG_REGION.store(region.as_u64(), core::sync::atomic::Ordering::Relaxed);
    console::attach_mirror(region.as_u64())
        .unwrap_or_else(|e| panic!("dmesg-test: region not attached ({e:?})"));
    println!("dmesg: preserved in a 64 KiB region kept by the loader");
    println!("dmesg-test: a line written after the region was attached");
    // SAFETY: seize trames `Usable` allouées ci-dessus, dans la projection
    // physique ; lecture seule, pendant qu'aucun affichage n'a lieu (un
    // seul cœur, pas encore de fil).
    let bytes = unsafe {
        core::slice::from_raw_parts(
            (PHYS_OFFSET + region.as_u64()) as *const u8,
            PRESERVED_LOG_BYTES,
        )
    };
    let log = parse(bytes).unwrap_or_else(|e| panic!("dmesg-test: region refused ({e:?})"));
    let has = |needle: &[u8]| log.first.windows(needle.len()).any(|w| w == needle);
    if !log.second.is_empty() || log.lost != 0 || log.panicked() || log.rested() {
        panic!("dmesg-test: unexpected wrap or flags");
    }
    if !log.first.starts_with(b"silex ")
        || !has(b"\nheap: ok\n")
        || !has(b"\ndmesg: preserved in a 64 KiB region kept by the loader\n")
        || !log
            .first
            .ends_with(b"dmesg-test: a line written after the region was attached\n")
    {
        panic!("dmesg-test: the region does not hold the journal");
    }
    println!(
        "dmesg-test: region read back as the loader will, {} bytes from the banner to the last line",
        log.len()
    );
    #[cfg(feature = "selftest-dmesg-panic")]
    panic!("dmesg-test: deliberate panic");
}

/// Scénario `dmesg-panic`, appelé par le gestionnaire de panique après
/// qu'il a écrit son message — **code de test seulement** : la région est
/// relue comme le chargeur la relira au démarrage suivant ; elle doit
/// porter le drapeau de panique et finir par le message et son
/// emplacement. Ne panique jamais (elle est déjà dans la panique) : dit
/// ce qu'elle trouve.
#[cfg(feature = "selftest-dmesg-panic")]
pub fn dmesg_after_panic() {
    use basalte_boot_info::PHYS_OFFSET;
    use basalte_boot_info::dmesg::{PRESERVED_LOG_BYTES, parse};

    use crate::console::panic_print;

    let region = DMESG_REGION.load(core::sync::atomic::Ordering::Relaxed);
    if region == 0 {
        panic_print(format_args!(
            "dmesg-test: FAILED, panic before the region\n"
        ));
        return;
    }
    // SAFETY: les seize trames du scénario `dmesg`, dans la projection
    // physique ; lecture seule, plus rien d'autre ne s'exécute.
    let bytes = unsafe {
        core::slice::from_raw_parts((PHYS_OFFSET + region) as *const u8, PRESERVED_LOG_BYTES)
    };
    let verdict = match parse(bytes) {
        Err(_) => "FAILED, region refused",
        Ok(log) if !log.panicked() => "FAILED, no panic flag",
        Ok(log) => {
            let needle = b"\npanic: dmesg-test: deliberate panic\n  at ";
            let found = log.first.windows(needle.len()).any(|w| w == needle);
            if found && log.first.ends_with(b"\n") && log.second.is_empty() {
                "panic flag set, message and place kept in the region"
            } else {
                "FAILED, message not in the region"
            }
        }
    };
    panic_print(format_args!("dmesg-test: {verdict}\n"));
}

/// Scénarios `bad-pixel-format`, `no-framebuffer` et `diag-*` : gâte le
/// `BootInfo` reçu (tampon d'écran, ou bit de diagnostic), avant toute vérification, comme l'aurait
/// transmis un chargeur fautif ou sans écran. Écritures brutes, champ par
/// champ : le chargeur de test a transmis un `BootInfo` valide, en mémoire
/// que la projection physique couvre en écriture.
#[cfg(any(
    feature = "selftest-bad-pixel-format",
    feature = "selftest-no-framebuffer",
    feature = "selftest-diagnostic"
))]
pub fn spoil_boot_info(ptr: *const basalte_boot_info::BootInfo) {
    let ptr = ptr.cast_mut();
    // Scénarios `diag-*` : le bit de diagnostic, que le chargeur épinglé
    // ne sait pas encore poser, est levé comme il le fera.
    #[cfg(feature = "selftest-diagnostic")]
    // SAFETY: comme ci-dessous ; écriture brute d'un entier.
    unsafe {
        let flags = &raw mut (*ptr).flags;
        flags.write(flags.read() | basalte_boot_info::BOOT_INFO_DIAGNOSTIC);
    }
    #[cfg(any(
        feature = "selftest-bad-pixel-format",
        feature = "selftest-no-framebuffer"
    ))]
    // SAFETY: voir ci-dessus ; un seul cœur, rien d'autre ne lit encore la
    // structure ; aucune référence n'est formée.
    unsafe {
        let fb = &raw mut (*ptr).framebuffer;
        if cfg!(feature = "selftest-bad-pixel-format") {
            (&raw mut (*fb).format).cast::<u32>().write(7);
        } else {
            (&raw mut (*fb).addr).write(0);
            (&raw mut (*fb).width).write(0);
            (&raw mut (*fb).height).write(0);
        }
    }
}

/// Scénarios à capture d'écran d'une panique : dit `panic-hold: waiting`
/// (journal, port série, écran), puis `panic-hold: capture` sur le port
/// série **seul** — l'hôte capture l'écran sur cette ligne-ci, écrite
/// après que la précédente est dessinée, et qui n'a pas à l'être — puis
/// attend un octet sur le port série, 20 millions de lectures de son
/// registre d'état au plus, avant que l'appelant n'arrête QEMU.
#[cfg(feature = "selftest-panic-hold")]
pub fn hold_after_panic() {
    use core::fmt::Write;

    use basalte_uart16550::{COM1, PortIo, Uart};

    crate::console::panic_print(format_args!("panic-hold: waiting\n"));
    let _ = Uart::attach(crate::port::X86Ports, COM1).write_str("panic-hold: capture\n");
    let mut ports = crate::port::X86Ports;
    for _ in 0..20_000_000u32 {
        // Bit 0 du registre d'état : un octet reçu attend.
        if ports.read(COM1 + 5) & 1 != 0 {
            break;
        }
        core::hint::spin_loop();
    }
}

/// Scénario `adverse-start`, avant le réglage du processeur : l'état que
/// laisserait un micrologiciel hostile ou négligent. `sysenter` mène à
/// [`sysenter_landed`], à l'anneau 0 ; une table locale est chargée ; le
/// noyau peut écrire dans ses pages en lecture seule.
#[cfg(feature = "selftest-adverse")]
pub fn adverse_start() {
    use basalte_trap::KERNEL_CODE_SELECTOR;

    use crate::cpu;

    #[repr(C, packed)]
    struct Pointer {
        limit: u16,
        base: u64,
    }
    /// Sélecteur de la table locale dans la GDT d'un instant.
    const LDT_SELECTOR: u16 = 8;
    // Descripteur de table locale (type 2, présent), d'une entrée, à une
    // adresse quelconque : rien ne la lit.
    let gdt: [u64; 3] = [0, 0x0000_8200_0000_0007, 0];
    let ours = Pointer {
        limit: size_of_val(&gdt) as u16 - 1,
        base: gdt.as_ptr() as u64,
    };
    let mut kept = Pointer { limit: 0, base: 0 };
    let ldt: u16;
    // SAFETY: interruptions masquées, un seul cœur, scénario de test. Les
    // registres de segment gardent leurs descripteurs en cache pendant
    // l'échange de la GDT, rendue aussitôt ; les trois MSR ne servent qu'à
    // `sysenter` ; baisser `WP` et `NE` n'ôte qu'une protection.
    unsafe {
        core::arch::asm!(
            "sgdt [{kept}]",
            "lgdt [{ours}]",
            "lldt {sel:x}",
            "lgdt [{kept}]",
            "sldt {ldt:x}",
            kept = in(reg) &raw mut kept,
            ours = in(reg) &raw const ours,
            sel = in(reg) LDT_SELECTOR,
            ldt = out(reg) ldt,
            options(nostack, preserves_flags),
        );
        cpu::wrmsr(0x174, u64::from(KERNEL_CODE_SELECTOR));
        cpu::wrmsr(0x175, crate::layout::BSP_STACK_TOP);
        cpu::wrmsr(0x176, sysenter_landed as *const () as u64);
        cpu::write_cr0(cpu::cr0() & !(1 << 16 | 1 << 5));
    }
    println!(
        "adverse: sysenter open, ldtr {ldt:#x}, cr0.wp and cr0.ne {}",
        if cpu::cr0() & (1 << 16 | 1 << 5) == 0 {
            "off"
        } else {
            "on"
        }
    );
}

/// Où mène `sysenter` s'il est resté ouvert.
#[cfg(feature = "selftest-adverse")]
extern "sysv64" fn sysenter_landed() -> ! {
    panic!("adverse: sysenter reached ring 0");
}

/// Fin du scénario `adverse-start` : écrit dans la page des paramètres
/// d'entrée, scellée. `CR0.WP` posé, l'écriture faute.
#[cfg(feature = "selftest-adverse")]
pub fn write_sealed() {
    let page = crate::layout::ENTRY_PARAMS;
    println!("adverse: writing to the sealed page {page:#x}");
    // SAFETY: scénario de test seulement. Page projetée en lecture seule ;
    // si l'écriture passe, elle remet la valeur lue.
    unsafe {
        let p = page as *mut u64;
        p.write_volatile(p.read_volatile());
    }
    println!("adverse: sealed page NOT ENFORCED");
}
