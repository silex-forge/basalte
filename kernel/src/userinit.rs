//! Chargement et lancement d'`init` (jalon 1.5), seul programme que le
//! noyau charge jamais : l'entrée 0 de l'image de démarrage, validée par
//! `basalte_elf::pie`, placée au hasard (`basalte_uspace::init_layout`) dans
//! l'espace du processus racine, qui la paie.
//!
//! - Segment en lecture seule (texte, données constantes) : projeté
//!   directement depuis les pages de l'image de démarrage, par une
//!   `ReadOnlyRam` (jamais inscriptible, son alias de la projection
//!   physique non plus : voir `bootimg`) ; aucune copie.
//! - Segment inscriptible : une `Memory` anonyme, remplie par la
//!   projection physique, relocations `RELATIVE` appliquées ; `RELRO`
//!   remis en lecture seule ensuite.
//! - Pile de [`INIT_STACK_PAGES`] pages sous une page de garde ; fil
//!   initial (objet `Thread`) avec `rdi` = 0 (1 avec `selftest-budget` :
//!   l'`init` de test n'éprouve alors que les budgets de processeur ; 2
//!   avec `bench` ; 3 avec `selftest-nmi` ; 4 avec `selftest-irq-storm` ;
//!   5 avec `ipc-bench` ; bits 8 à 10 : protections actives).
//! - Tampon de messages du fil initial : une page sous la page de garde de
//!   la pile, tenue par le fil, son adresse dans `rsi`.
//! - Géométrie du tampon GOP de l'indice 4 (E4, 0.6.10) : `rdx` = largeur |
//!   hauteur << 32, `r8` = pas | format << 32 ; 0 et 0 sans tampon.
//!
//! Les poignées des segments sont fermées une fois projetés : la table
//! d'`init` ne garde que ses capacités de départ.

use core::arch::{asm, global_asm};

use basalte_abi::{ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, INIT_SELF, Rights, Syscall};
use basalte_boot_info::PHYS_OFFSET;
use basalte_cap::{Kernel, PAGE, ProcessRef};
use basalte_elf::Segment;
use basalte_elf::pie::Pie;
use basalte_paging::PhysAddr;
use basalte_trap::{TrapFrame, USER_CODE_SELECTOR, USER_DATA_SELECTOR};
use basalte_uspace::{Entropy, INIT_STACK_PAGES, init_layout};

use crate::dispatch::{self, Exit};

/// Argument d'`init` (`rdi`, octet bas) : 0 ; 5 avec `ipc-bench` ; 4 avec
/// `selftest-irq-storm` ; 2 avec `bench` (mesures seules) ; 1 dans
/// le scénario `budget` (l'`init`
/// de test ne fait que l'épreuve des budgets de processeur, seule sur le
/// banc parce que sa mesure dépend du temps).
const INIT_ARG: u64 = if cfg!(feature = "selftest-budget") {
    1
} else if cfg!(feature = "ipc-bench") {
    5
} else if cfg!(feature = "bench") {
    2
} else if cfg!(feature = "selftest-nmi") {
    3
} else if cfg!(feature = "selftest-irq-storm") {
    4
} else {
    0
};
use crate::objects::{self, KernelMachine};
use crate::{
    bootimg, context, cpu, entry, features, frames, pcid, println, takeover, usercopy, usertest,
    vmm,
};

/// Protections actives, données à `init` dans `rdi` (bits 8 à 10 :
/// isolation des tables, PCID, IBPB) : le banc `ipc-bench` les écrit à
/// côté de sa mesure.
fn protections() -> u64 {
    u64::from(features::kpti_on()) << 8
        | u64::from(features::pcid_on()) << 9
        | u64::from(features::get().spec.ibpb) << 10
}

/// Essais de `rdrand` avant de conclure à un générateur épuisé (Intel,
/// « Digital Random Number Generator Software Implementation Guide »).
const RDRAND_TRIES: usize = 10;

const _: () = assert!(size_of::<TrapFrame>() as u64 == basalte_cap::THREAD_FRAME_BYTES);

/// Page de l'horloge (0.15.0, A24) : une trame gardée pour toujours où
/// le noyau publie l'origine et la conversion de `clock_now(0)`, lisible
/// par chaque processus à `CLOCK_PAGE` sans appel ; avant le premier
/// processus. `CR4.TSD` reste nul (`basalte_cpufeat::cr4`) : `rdtsc` est
/// déjà permis en anneau 3, la page n'y ajoute qu'une origine et une
/// échelle, les mêmes pour tous.
fn install_clock(k: &mut Kernel<objects::KernelMachine>, start_tsc: u64, tsc_hz: u64) {
    let frame = crate::frames::alloc_zeroed(0).unwrap_or_else(|| panic!("clock: no frame"));
    let invariant = basalte_tsc::invariant_tsc_with_cpuid(|leaf| {
        let r = crate::cpu::cpuid(leaf);
        [r.eax, r.ebx, r.ecx, r.edx]
    });
    let utc_base = crate::wallclock::utc_base();
    k.install_clock(frame.as_u64(), start_tsc, tsc_hz, invariant, utc_base)
        .unwrap_or_else(|e| panic!("clock: page not installed ({e:?})"));
    println!(
        "clock: readable without a system call at {:#x} (invariant TSC: {})",
        basalte_abi::CLOCK_PAGE,
        if invariant { "yes" } else { "no" }
    );
}

/// Charge `init`, écrit `user: init entered at <n> ms` (TSC depuis
/// `start_tsc`, l'entrée du noyau), le lance et rend sa fin. Après
/// `entry::init` et `objects::init` ; interruptions permises ou non.
pub fn run(start_tsc: u64, tsc_hz: u64) -> Exit {
    crate::wallclock::set_base(start_tsc, tsc_hz);
    fsgsbase_probe();
    let reloads = pcid::stale_reloads();
    let image = bootimg::image();
    let file = image
        .entry(0)
        .unwrap_or_else(|| panic!("boot image: no init"));
    let bytes = image.bytes(&file);
    let pie = Pie::parse(bytes).unwrap_or_else(|e| panic!("boot image: init: {e}"));
    // `init` n'a pas de variables locales aux fils : le noyau ne lui
    // prépare aucun bloc (ce que fait `init` pour ses services, 0.11.0).
    if pie.tls().is_some() {
        panic!("boot image: init: thread-local storage");
    }
    #[cfg(feature = "selftest-adverse")]
    check_two_placements();
    let (r_image, r_stack) = entropy();
    let layout = init_layout(r_image, r_stack, pie.span())
        .unwrap_or_else(|| panic!("init: image too large ({} bytes)", pie.span()));
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("init: kernel not initialised");
    install_clock(k, start_tsc, tsc_hz);
    let root = k.root();
    for segment in pie.segments() {
        load_segment(k, &root, &pie, &segment, layout.base);
    }
    let me = u64::from(INIT_SELF);
    if let Some((start, end)) = pie.relro() {
        // Règle de glibc (`_dl_protect_relro`) : début et fin arrondis à
        // la page inférieure.
        let (from, to) = (start & !(PAGE - 1), end & !(PAGE - 1));
        if to > from {
            k.sys_memory_protect(
                &root,
                me,
                layout.base + from,
                (to - from) / PAGE,
                ACCESS_READ,
            )
            .unwrap_or_else(|e| panic!("init: relro ({e:?})"));
        }
    }
    let stack = k
        .sys_memory_create(&root, INIT_STACK_PAGES, 0, 0)
        .unwrap_or_else(|e| panic!("init: stack ({e:?})"));
    let bottom = layout.stack_top - INIT_STACK_PAGES * PAGE;
    k.sys_memory_map(
        &root,
        me,
        stack,
        bottom,
        0,
        INIT_STACK_PAGES,
        ACCESS_READ | ACCESS_WRITE,
    )
    .and_then(|()| k.sys_handle_close(&root, stack))
    .unwrap_or_else(|e| panic!("init: stack ({e:?})"));
    // Tampon de messages du fil initial (inutilisé avant 1.6) : une page
    // projetée sous la garde de la pile, son adresse rendue dans `rsi` ;
    // le fil tient l'objet, dont la poignée est fermée au lancement.
    let messages = k
        .sys_memory_create(&root, 1, 0, 0)
        .and_then(|h| {
            k.sys_memory_map(
                &root,
                me,
                h,
                layout.messages(),
                0,
                1,
                ACCESS_READ | ACCESS_WRITE,
            )
            .map(|()| h)
        })
        .unwrap_or_else(|e| panic!("init: messages ({e:?})"));
    k.put(root);
    drop(guard);
    let elapsed = cpu::rdtsc() - start_tsc;
    let ms = elapsed * 1000 / tsc_hz.max(1);
    #[cfg(feature = "bench")]
    crate::bench::boot_work(elapsed, tsc_hz);
    // SAFETY: `rip` est le point d'entrée d'`init`, dans son texte projeté
    // exécutable ; `rsp` le haut de sa pile projetée.
    let (exit, _) = unsafe {
        run_thread(
            layout.base + pie.entry(),
            layout.stack_top,
            Some((messages, layout.messages())),
            // Le tampon d'écran est posé à l'indice 4 d'`init`, mais le
            // noyau y dessine jusqu'à ce qu'un service le projette
            // (`dispatch`, `memory_map`) : les lignes d'`init` et des
            // services se lisent à l'écran avant le bureau.
            || println!("user: init entered at {ms} ms"),
        )
    };
    // Espaces rechargés après avoir perdu une traduction inactifs pendant
    // la vie d'`init` : chacun a été vidé (sinon panique au chargement).
    println!(
        "pcid: {} reloads after an inactive unmap, all flushed",
        pcid::stale_reloads() - reloads
    );
    // Grandes pages de la projection physique découpées par les sceaux :
    // une trame chacune, prise au noyau (à aucun compte), jamais rendue
    // (au plus une par 2 Mio de mémoire vive).
    let split = vmm::split_tables();
    println!("physmap: {split} large pages split by seals, {split} kernel frames");
    exit
}

/// Lance un fil neuf du processus racine à `rip`, pile `rsp`, dans
/// l'espace de la racine ; `announce` est appelé juste avant le passage à
/// l'anneau 3. `messages` : poignée (fermée ici) et adresse d'un tampon de
/// messages donné au fil, adresse rendue dans `rsi`. Rend la fin du fil
/// et si la sortie vers lui a changé d'espace (IBPB, RSB). Le fil est
/// rendu ensuite.
///
/// # Safety
/// `rip` est dans une projection exécutable de l'espace de la racine ;
/// aucun autre `run_user` en cours, aucun fil courant.
unsafe fn run_thread(
    rip: u64,
    rsp: u64,
    messages: Option<(u64, u64)>,
    announce: impl FnOnce(),
) -> (Exit, bool) {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("init: kernel not initialised");
    let root = k.root();
    let thread = k
        .thread_new(&root, u64::from(features::get().xsave_size))
        .unwrap_or_else(|e| panic!("init: thread ({e:?})"));
    let mut rsi = 0;
    // E4 : géométrie du tampon GOP posé à l'indice 4 (0 sans tampon).
    let geometry = objects::framebuffer_geometry();
    if let Some((h, va)) = messages {
        k.thread_set_messages(&root, &thread, h, 0)
            .and_then(|()| k.sys_handle_close(&root, h))
            .unwrap_or_else(|e| panic!("init: messages ({e:?})"));
        rsi = va;
    }
    let area = k.thread_xsave(&thread);
    let fs_base = k.thread_fs_base(&thread);
    context::init_area(area);
    let frame = (PHYS_OFFSET + k.thread_frame(&thread)) as *mut TrapFrame;
    // SAFETY: le cadre est dans l'enregistrement du fil, que la référence
    // `thread` tient vivant, aligné sur 8 octets, dans la projection
    // physique ; le fil n'a jamais tourné : personne d'autre ne le lit.
    unsafe {
        frame.write(TrapFrame {
            rip,
            cs: u64::from(USER_CODE_SELECTOR | 3),
            rflags: entry::user_rflags(0),
            rsp,
            ss: u64::from(USER_DATA_SELECTOR | 3),
            rdi: INIT_ARG | protections(),
            rsi,
            rdx: geometry.0,
            r8: geometry.1,
            ..TrapFrame::default()
        });
    }
    let space = k
        .space_root(&root)
        .unwrap_or_else(|e| panic!("init: space ({e:?})"));
    k.put(root);
    drop(guard);
    if dispatch::set_current(Some(thread)).is_some() {
        panic!("init: a thread is already current");
    }
    vmm::check_exec_aliases(PhysAddr::new(space));
    let kernel = takeover::active_root();
    takeover::load_space(PhysAddr::new(space));
    context::switch_to(area, fs_base);
    // L'autotest de l'anneau 3 a laissé sa valeur dans `xmm0` : aucun fil
    // ne doit la recevoir.
    if context::xmm0_low() == usertest::XMM_MARKER {
        panic!("context: extended state of the previous thread leaked");
    }
    announce();
    let changes = entry::space_changes();
    dispatch::start_clock();
    // Les autres cœurs entrent dans le répartiteur (0.16.0) : leurs files
    // sont vides jusqu'au premier fil qu'`init` crée.
    dispatch::open();
    // SAFETY: cadre écrit ci-dessus (`rip` exécutable par le contrat,
    // sélecteurs de l'anneau 3) ; l'espace de la racine est chargé ; aucun
    // autre `run_user` en cours (contrat).
    unsafe { entry::run_user(frame) };
    let changed = entry::space_changes() != changes;
    takeover::load_root(kernel);
    context::forget();
    // Le fil courant est celui qui a fini la racine (peut-être un autre
    // que le premier) ; les autres fils en file sont rendus.
    let thread = dispatch::set_current(None).expect("init: current thread lost");
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("init: kernel not initialised");
    k.thread_finished(thread);
    k.thread_drain(0);
    drop(guard);
    let exit = dispatch::take_exit().expect("init: no exit recorded");
    (exit, changed)
}

global_asm!(
    ".pushsection .rodata.basalte_gs_probe,\"a\",@progbits",
    ".globl basalte_gs_probe",
    ".hidden basalte_gs_probe",
    "basalte_gs_probe:",
    "wrgsbase rax",
    "mov eax, {exit}",
    "xor edi, edi",
    "syscall",
    "ud2",
    // Cible du scénario `smep` : le noyau l'appelle.
    ".globl basalte_gs_probe_ret",
    ".hidden basalte_gs_probe_ret",
    "basalte_gs_probe_ret:",
    "ret",
    ".globl basalte_gs_probe_end",
    ".hidden basalte_gs_probe_end",
    "basalte_gs_probe_end:",
    ".popsection",
    exit = const Syscall::ProcessExit as u64,
);

unsafe extern "C" {
    static basalte_gs_probe: u8;
    #[cfg(feature = "selftest-smep")]
    static basalte_gs_probe_ret: u8;
    static basalte_gs_probe_end: u8;
}

/// Adresse de la page du fil de [`fsgsbase_probe`], sous l'image d'`init`
/// (placée à partir de 4 Gio).
const PROBE_VA: u64 = 0x40_0000;
/// `#UD`.
const INVALID_OPCODE: u64 = 6;

/// Scénarios `smep` et `smap` : dans l'espace de la racine, le noyau
/// appelle la page de la sonde (un `ret`) ou la lit, hors d'`usercopy`.
/// SMEP et SMAP levés, l'une et l'autre fautent : panique décrite. Sinon
/// `smep: NOT ENFORCED` ou `smap: NOT ENFORCED`, puis la suite.
#[cfg(any(feature = "selftest-smep", feature = "selftest-smap"))]
fn supervisor_access_selftest() {
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("init: kernel not initialised");
    let root = k.root();
    let space = k
        .space_root(&root)
        .unwrap_or_else(|e| panic!("init: space ({e:?})"));
    k.put(root);
    drop(guard);
    let kernel = takeover::active_root();
    takeover::load_space(PhysAddr::new(space));
    #[cfg(feature = "selftest-smep")]
    {
        let ret = (&raw const basalte_gs_probe_ret) as u64 - (&raw const basalte_gs_probe) as u64;
        let target = PROBE_VA + ret;
        println!("smep: calling {target:#x}");
        // SAFETY: scénario de test seulement. `target` est un `ret` dans
        // une page utilisateur exécutable de l'espace chargé ; sans SMEP
        // il rend aussitôt la main (pile et registres intacts), avec SMEP
        // la faute de page finit en panique décrite.
        unsafe {
            let call: extern "C" fn() = core::mem::transmute(target as usize);
            call();
        }
        println!("smep: NOT ENFORCED");
    }
    #[cfg(feature = "selftest-smap")]
    {
        println!("smap: reading {PROBE_VA:#x}");
        // SAFETY: scénario de test seulement : lecture d'un octet d'une
        // page utilisateur projetée de l'espace chargé, hors d'`usercopy`
        // (`AC` baissé) ; sans SMAP elle rend un octet quelconque, avec
        // SMAP la faute de page finit en panique décrite.
        let _ = unsafe { (PROBE_VA as *const u8).read_volatile() };
        println!("smap: NOT ENFORCED");
    }
    takeover::load_root(kernel);
}

/// Un fil de la racine exécute `wrgsbase` en anneau 3 : `CR4.FSGSBASE`
/// baissé, l'instruction faute (`#UD`) et ce fil seul se termine ; `init`
/// tourne ensuite dans le même processus. Sinon le fil appelle
/// `process_exit(0)` : panique `cpu: wrgsbase allowed in ring 3`. Premier
/// fil après l'autotest de l'anneau 3 : la sortie vers lui doit changer
/// d'espace (IBPB, RSB). Avant le chargement d'`init`.
fn fsgsbase_probe() {
    let code = frames::alloc_zeroed(0).unwrap_or_else(|| panic!("init: no frame"));
    let probe = (&raw const basalte_gs_probe) as usize;
    let len = (&raw const basalte_gs_probe_end) as usize - probe;
    assert!(len <= PAGE as usize);
    // SAFETY: trame prise à l'instant, à personne d'autre, inscriptible
    // dans la projection physique ; `len` ≤ une page, lu dans `.rodata`.
    unsafe {
        core::ptr::copy_nonoverlapping(
            probe as *const u8,
            (PHYS_OFFSET + code.as_u64()) as *mut u8,
            len,
        );
    }
    // Exécutable par la sonde : plus d'alias inscriptible.
    vmm::seal_kernel_frame(code);
    let me = u64::from(INIT_SELF);
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("init: kernel not initialised");
    let root = k.root();
    let text = k
        .read_only_memory(
            &root,
            code.as_u64(),
            1,
            Rights::READ | Rights::EXECUTE | Rights::MAP,
        )
        .and_then(|text| {
            k.sys_memory_map(
                &root,
                me,
                text,
                PROBE_VA,
                0,
                1,
                ACCESS_READ | ACCESS_EXECUTE,
            )
            .map(|()| text)
        })
        .unwrap_or_else(|e| panic!("init: gs probe ({e:?})"));
    k.put(root);
    drop(guard);
    // SAFETY: `PROBE_VA` vient d'être projetée exécutable dans l'espace de
    // la racine ; aucun fil courant, aucun `run_user` en cours.
    let (exit, changed) = unsafe { run_thread(PROBE_VA, PROBE_VA + PAGE, None, || {}) };
    if !changed {
        panic!("entry: no barrier on the switch to the root's space");
    }
    #[cfg(any(feature = "selftest-smep", feature = "selftest-smap"))]
    supervisor_access_selftest();
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("init: kernel not initialised");
    let root = k.root();
    let space = k
        .space_root(&root)
        .unwrap_or_else(|e| panic!("init: space ({e:?})"));
    // L'espace de la racine, inactif, garde sa case jusqu'au retrait de la
    // page de la sonde, qui doit l'évincer : `init` le rechargera sous une
    // case neuve, vidée (sinon la traduction de la page retirée resterait
    // sous son PCID).
    let pcid = features::pcid_on();
    if pcid && !pcid::cached(space) {
        panic!("pcid: the root's space lost its slot before the unmap");
    }
    // Lecture de la page dans l'espace de la racine : sa traduction entre
    // dans le TLB sous le PCID de l'espace (vue du noyau).
    let kernel = takeover::active_root();
    let start = pcid::flushes();
    takeover::load_space(PhysAddr::new(space));
    // Case reprise : chargée avec `NOFLUSH` (rien d'émis sans).
    if pcid && pcid::flushes() != start {
        panic!("pcid: a reused slot was loaded with a flush");
    }
    let mut byte = [0u8; 1];
    let before = usercopy::copy_from_user(&mut byte, PROBE_VA, &mut usercopy::no_pager);
    takeover::load_root(kernel);
    if before.is_err() {
        panic!("init: gs probe page unreadable");
    }
    k.sys_memory_unmap(&root, me, PROBE_VA, 1)
        .and_then(|_| k.sys_handle_close(&root, text))
        .unwrap_or_else(|e| panic!("init: gs probe teardown ({e:?})"));
    k.put(root);
    drop(guard);
    if pcid && pcid::cached(space) {
        panic!("pcid: an unmap in an inactive space kept its slot");
    }
    // Rechargé, l'espace ne doit plus traduire la page retirée : une case
    // reprise avec `NOFLUSH` la lirait encore. Preuve déterministe : le
    // chargement a réellement émis une écriture de `CR3` sans `NOFLUSH`
    // (compteur tenu sur la valeur écrite) ; la relecture, qui dépend de ce
    // que la TLB matérielle garde, la complète.
    let start = pcid::flushes();
    takeover::load_space(PhysAddr::new(space));
    if pcid && pcid::flushes().0 != start.0 + 1 {
        panic!("pcid: the reload after an inactive unmap did not flush");
    }
    let after = usercopy::copy_from_user(&mut byte, PROBE_VA, &mut usercopy::no_pager);
    takeover::load_root(kernel);
    if after.is_ok() {
        panic!("pcid: a stale translation survived the unmap");
    }
    alias_change_proof(PhysAddr::new(space), kernel);
    if pcid {
        let (k, u) = pcid::flushes();
        println!(
            "pcid: reused slot kept, reload after an inactive unmap flushed, alias seal and unseal flushed the other spaces ({k} kernel, {u} user flushes)"
        );
    } else {
        println!("pcid: off");
    }
    vmm::unseal_kernel_frame(code);
    frames::free(code, 0);
    match exit {
        Exit::Fault {
            vector: INVALID_OPCODE,
            address: PROBE_VA,
            ..
        } => {}
        Exit::Code(_) => panic!("cpu: wrgsbase allowed in ring 3"),
        other => panic!("cpu: wrgsbase probe ended with {other:?}"),
    }
}

/// Preuve déterministe qu'un changement de l'alias d'une trame dans la
/// projection physique (sceau : droit d'écriture retiré ; désceau : rendu)
/// ne survit sous le PCID d'aucun autre espace. L'espace `space`, en case,
/// écrit l'alias d'une trame (l'entrée inscriptible entre dans le TLB sous
/// son PCID), puis, inactif, voit l'alias scellé depuis la racine du noyau
/// `kernel` : sa case doit avoir disparu et son rechargement doit émettre
/// exactement une écriture de `CR3` sans `NOFLUSH` (compteur tenu sur la
/// valeur écrite) ; les tables qu'il charge doivent montrer l'alias en
/// lecture seule. Même chose au désceau, alias inscriptible. Le contrôle
/// indépendant de `pcid::note_kernel_pcid` panique, lui, à tout
/// rechargement avec `NOFLUSH` d'un PCID inactif pendant le changement,
/// pendant toute la vie du système. Sans PCID, seule la relecture des
/// tables reste.
fn alias_change_proof(space: PhysAddr, kernel: PhysAddr) {
    let frame = frames::alloc_zeroed(0).unwrap_or_else(|| panic!("init: no frame"));
    let alias = (PHYS_OFFSET + frame.as_u64()) as *mut u64;
    let pcid = features::pcid_on();
    for writable in [false, true] {
        takeover::load_space(space);
        if !writable {
            // SAFETY: trame prise ci-dessus, à personne d'autre ; son alias
            // est inscriptible (pas encore scellé).
            unsafe { alias.write_volatile(1) };
        }
        takeover::load_root(kernel);
        if writable {
            vmm::unseal_kernel_frame(frame);
        } else {
            vmm::seal_kernel_frame(frame);
        }
        if pcid && pcid::cached(space.as_u64()) {
            panic!("pcid: an alias change kept another space's slot");
        }
        let start = pcid::flushes();
        takeover::load_space(space);
        let seen = crate::physmap::is_writable(space, PHYS_OFFSET + frame.as_u64(), 8);
        if seen && writable {
            // SAFETY: alias rendu inscriptible par le désceau (tables
            // relues ci-dessus) ; une entrée en lecture seule restée sous ce
            // PCID ferait fauter ici.
            unsafe { alias.write_volatile(0) };
        }
        takeover::load_root(kernel);
        if pcid && pcid::flushes().0 != start.0 + 1 {
            panic!("pcid: the reload after an alias change did not flush");
        }
        if seen != writable {
            panic!("pcid: alias writable={seen} in another space after the change");
        }
    }
    frames::free(frame, 0);
}

/// Projette `segment` d'`init` à `base` + son adresse.
fn load_segment(
    k: &mut Kernel<KernelMachine>,
    root: &ProcessRef,
    pie: &Pie<'_>,
    segment: &Segment<'_>,
    base: u64,
) {
    let fail = |what: &str, e: basalte_abi::Error| -> ! { panic!("init: segment {what} ({e:?})") };
    let pages = segment.mem_size.div_ceil(PAGE);
    let mut access = ACCESS_READ;
    if segment.flags.write {
        access |= ACCESS_WRITE;
    }
    if segment.flags.execute {
        access |= ACCESS_EXECUTE;
    }
    let mem = if segment.flags.write {
        let mem = k
            .sys_memory_create(root, pages, 0, 0)
            .unwrap_or_else(|e| fail("memory", e));
        write_bytes(k, root, mem, 0, segment.data);
        let (start, end) = (segment.virt_addr, segment.virt_addr + segment.mem_size);
        for r in pie
            .relocations()
            .filter(|r| (start..end).contains(&r.offset))
        {
            let value = base.wrapping_add(r.addend);
            write_bytes(k, root, mem, r.offset - start, &value.to_le_bytes());
        }
        mem
    } else {
        // Projeté depuis l'image : le segment doit commencer une page du
        // fichier et ne rien demander au-delà de ses octets (une fin à
        // zéro viendrait sinon des octets suivants de l'image).
        let phys = bootimg::physical(segment.data.as_ptr());
        if !phys.is_multiple_of(PAGE) || segment.data.len() as u64 != segment.mem_size {
            panic!(
                "init: read-only segment at {:#x} not page-aligned in the image",
                segment.virt_addr
            );
        }
        let mut rights = Rights::READ | Rights::MAP;
        if segment.flags.execute {
            rights = rights | Rights::EXECUTE;
            #[cfg(feature = "selftest-exec-alias")]
            exec_alias_selftest(phys);
        }
        k.read_only_memory(root, phys, pages, rights)
            .unwrap_or_else(|e| fail("read-only memory", e))
    };
    let me = u64::from(INIT_SELF);
    k.sys_memory_map(root, me, mem, base + segment.virt_addr, 0, pages, access)
        .and_then(|()| k.sys_handle_close(root, mem))
        .unwrap_or_else(|e| fail("map", e));
}

/// Scénario `exec-alias` : le noyau écrit par la projection physique dans
/// la trame `phys` du texte d'`init`. Alias en lecture seule : faute de
/// page décrite. Sinon `exec-alias: STILL WRITABLE`.
#[cfg(feature = "selftest-exec-alias")]
fn exec_alias_selftest(phys: u64) {
    let alias = PHYS_OFFSET + phys;
    println!("exec-alias: writing {alias:#x}");
    // SAFETY: scénario de test seulement. `alias` est dans la projection
    // physique, sur une trame de l'image de démarrage (réservée, à
    // personne d'autre) ; l'octet est relu puis réécrit tel quel, si bien
    // que même un alias inscriptible ne change rien au texte d'`init`.
    unsafe {
        let p = alias as *mut u8;
        p.write_volatile(p.read_volatile());
    }
    println!("exec-alias: STILL WRITABLE");
}

/// Écrit `bytes` à l'octet `offset` de la `Memory` anonyme `mem` (poignée
/// de `root`), par la projection physique de ses trames.
pub(crate) fn write_bytes(
    k: &mut Kernel<KernelMachine>,
    root: &ProcessRef,
    mem: u64,
    offset: u64,
    bytes: &[u8],
) {
    let mut at = offset;
    let mut rest = bytes;
    while !rest.is_empty() {
        let frame = k
            .back_page(root, mem, at / PAGE)
            .unwrap_or_else(|e| panic!("init: memory frame ({e:?})"));
        let inside = at % PAGE;
        let n = rest.len().min((PAGE - inside) as usize);
        // SAFETY: `frame` est une trame de `mem`, prise à l'instant, à
        // personne d'autre tant qu'elle n'est pas projetée ; la copie reste
        // dans la page (`inside + n <= PAGE`), dans la projection physique.
        unsafe {
            core::ptr::copy_nonoverlapping(
                rest.as_ptr(),
                (PHYS_OFFSET + frame + inside) as *mut u8,
                n,
            );
        }
        at += n as u64;
        rest = &rest[n..];
    }
}

/// Deux mots aléatoires pour le placement : `rdrand` et `rdseed`, si le
/// processeur les annonce et qu'ils ne sont pas en panne, mêlés au TSC
/// (0.36.0). Dit au journal ce qui a servi ; ni l'un ni l'autre : ligne
/// `aslr: no rdrand, weak entropy`.
fn entropy() -> (u64, u64) {
    let cpu = features::get();
    let twice = |on: bool, draw: fn() -> Option<u64>| on.then(|| draw().zip(draw())).flatten();
    let before = cpu::rdtsc();
    let mixed = Entropy {
        rdrand: twice(cpu.rdrand, rdrand),
        rdseed: twice(cpu.rdseed, rdseed),
        tsc: [before, cpu::rdtsc()],
    }
    .mix();
    match (mixed.rdrand, mixed.rdseed) {
        (true, true) => println!("aslr: entropy from rdrand, rdseed, tsc"),
        (true, false) => println!("aslr: entropy from rdrand, tsc"),
        (false, true) => println!("aslr: entropy from rdseed, tsc"),
        (false, false) => println!("aslr: no rdrand, weak entropy"),
    }
    mixed.words
}

/// Scénario `adverse-start` (constat E-1) : `rdrand` et `rdseed` annoncent
/// un succès et rendent toujours la même valeur. Deux tirages de suite
/// doivent placer `init` à deux endroits.
#[cfg(feature = "selftest-adverse")]
fn check_two_placements() {
    let place = || {
        let (image, stack) = entropy();
        init_layout(image, stack, PAGE)
    };
    if place() == place() {
        panic!("aslr: same placement twice with a constant generator");
    }
    println!("aslr: two placements differ with constant generators");
}

/// Un mot de `rdrand`, en au plus [`RDRAND_TRIES`] essais : `CF` = 1 quand
/// la valeur est valide (SDM vol. 2B, `RDRAND`).
fn rdrand() -> Option<u64> {
    if cfg!(feature = "selftest-adverse") {
        return Some(u64::MAX);
    }
    (0..RDRAND_TRIES).find_map(|_| {
        let (value, ok): (u64, u8);
        // SAFETY: `rdrand` annoncé (`CPUID.01H:ECX` bit 30, vérifié par
        // l'appelant) ; ne touche que ses registres de sortie et `CF`.
        unsafe {
            asm!("rdrand {v}", "setc {ok}", v = out(reg) value, ok = out(reg_byte) ok, options(nomem, nostack));
        }
        (ok == 1).then_some(value)
    })
}

/// Comme [`rdrand`], de `rdseed` (`CPUID.(7,0):EBX` bit 18).
fn rdseed() -> Option<u64> {
    if cfg!(feature = "selftest-adverse") {
        return Some(u64::MAX);
    }
    (0..RDRAND_TRIES).find_map(|_| {
        let (value, ok): (u64, u8);
        // SAFETY: `rdseed` annoncé, vérifié par l'appelant ; ne touche que
        // ses registres de sortie et `CF`.
        unsafe {
            asm!("rdseed {v}", "setc {ok}", v = out(reg) value, ok = out(reg_byte) ok, options(nomem, nostack));
        }
        (ok == 1).then_some(value)
    })
}
