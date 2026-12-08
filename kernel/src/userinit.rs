//! Chargement et lancement d'`init` (jalon 1.5), seul programme que le
//! noyau charge jamais : l'entrée 0 de l'image de démarrage, validée par
//! `silex_elf::pie`, placée au hasard (`silex_uspace::init_layout`) dans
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
//!   initial (objet `Thread`) avec `rdi` = 0.
//!
//! Les poignées des segments sont fermées une fois projetés : la table
//! d'`init` ne garde que ses capacités de départ.

use core::arch::asm;

use silex_abi::{ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, INIT_SELF, Rights};
use silex_boot_info::PHYS_OFFSET;
use silex_cap::{Kernel, PAGE, ProcessRef};
use silex_elf::Segment;
use silex_elf::pie::Pie;
use silex_paging::PhysAddr;
use silex_trap::{TrapFrame, USER_CODE_SELECTOR, USER_DATA_SELECTOR};
use silex_uspace::{INIT_STACK_PAGES, init_layout};

use crate::dispatch::{self, Exit};
use crate::objects::{self, KernelMachine};
use crate::{bootimg, context, cpu, entry, features, println, takeover, usertest};

/// Essais de `rdrand` avant de conclure à un générateur épuisé (Intel,
/// « Digital Random Number Generator Software Implementation Guide »).
const RDRAND_TRIES: usize = 10;

const _: () = assert!(size_of::<TrapFrame>() as u64 == silex_cap::THREAD_FRAME_BYTES);

/// Charge `init`, écrit `user: init entered at <n> ms` (TSC depuis
/// `start_tsc`, l'entrée du noyau), le lance et rend sa fin. Après
/// `entry::init` et `objects::init` ; interruptions permises ou non.
pub fn run(start_tsc: u64, tsc_hz: u64) -> Exit {
    let image = bootimg::image();
    let file = image
        .entry(0)
        .unwrap_or_else(|| panic!("boot image: no init"));
    let bytes = image.bytes(&file);
    let pie = Pie::parse(bytes).unwrap_or_else(|e| panic!("boot image: init: {e}"));
    let (r_image, r_stack) = entropy();
    let layout = init_layout(r_image, r_stack, pie.span())
        .unwrap_or_else(|| panic!("init: image too large ({} bytes)", pie.span()));
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("init: kernel not initialised");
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
    let thread = k
        .thread_new(&root, u64::from(features::get().xsave_size))
        .unwrap_or_else(|e| panic!("init: thread ({e:?})"));
    let area = k.thread_xsave(&thread);
    let fs_base = k.thread_fs_base(&thread);
    context::init_area(area);
    let frame = (PHYS_OFFSET + k.thread_frame(&thread)) as *mut TrapFrame;
    // SAFETY: le cadre est dans l'enregistrement du fil, que la référence
    // `thread` tient vivant, aligné sur 8 octets, dans la projection
    // physique ; le fil n'a jamais tourné : personne d'autre ne le lit.
    unsafe {
        frame.write(TrapFrame {
            rip: layout.base + pie.entry(),
            cs: u64::from(USER_CODE_SELECTOR | 3),
            rflags: entry::user_rflags(0),
            rsp: layout.stack_top,
            ss: u64::from(USER_DATA_SELECTOR | 3),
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
    let kernel = takeover::active_root();
    takeover::load_root(PhysAddr::new(space));
    let ms = (cpu::rdtsc() - start_tsc) * 1000 / tsc_hz.max(1);
    context::switch_to(area, fs_base);
    // L'autotest de l'anneau 3 a laissé sa valeur dans `xmm0` : `init` ne
    // doit pas la recevoir.
    if context::xmm0_low() == usertest::XMM_MARKER {
        panic!("context: extended state of the previous thread leaked");
    }
    println!("user: init entered at {ms} ms");
    let changes = entry::space_changes();
    // SAFETY: cadre écrit ci-dessus (`rip` dans le texte d'`init`, sous
    // 64 Gio, sélecteurs de l'anneau 3, pile projetée) ; l'espace d'`init`
    // est chargé ; aucun autre `run_user` en cours.
    unsafe { entry::run_user(frame) };
    // L'autotest de l'anneau 3 tournait dans un autre espace : la première
    // sortie vers `init` en est un changement (IBPB, RSB).
    if entry::space_changes() == changes {
        panic!("entry: no barrier on the switch to init's space");
    }
    takeover::load_root(kernel);
    context::forget();
    let thread = dispatch::set_current(None).expect("init: current thread lost");
    let mut guard = objects::KERNEL.lock();
    let k = guard.as_mut().expect("init: kernel not initialised");
    k.put_thread(thread);
    drop(guard);
    dispatch::take_exit().expect("init: no exit recorded")
}

/// Projette `segment` d'`init` à `base` + son adresse.
fn load_segment(
    k: &mut Kernel<KernelMachine>,
    root: &ProcessRef,
    pie: &Pie<'_>,
    segment: &Segment<'_>,
    base: u64,
) {
    let fail = |what: &str, e: silex_abi::Error| -> ! { panic!("init: segment {what} ({e:?})") };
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
        }
        k.read_only_memory(root, phys, pages, rights)
            .unwrap_or_else(|e| fail("read-only memory", e))
    };
    let me = u64::from(INIT_SELF);
    k.sys_memory_map(root, me, mem, base + segment.virt_addr, 0, pages, access)
        .and_then(|()| k.sys_handle_close(root, mem))
        .unwrap_or_else(|e| fail("map", e));
}

/// Écrit `bytes` à l'octet `offset` de la `Memory` anonyme `mem` (poignée
/// de `root`), par la projection physique de ses trames.
fn write_bytes(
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
            .unwrap_or_else(|e| panic!("init: segment frame ({e:?})"));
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

/// Deux mots aléatoires pour le placement : `rdrand` si le processeur
/// l'annonce, sinon le TSC (ligne `aslr: no rdrand, weak entropy`).
fn entropy() -> (u64, u64) {
    if features::get().rdrand
        && let (Some(a), Some(b)) = (rdrand(), rdrand())
    {
        return (a, b);
    }
    println!("aslr: no rdrand, weak entropy");
    let t = cpu::rdtsc();
    (t, t.rotate_left(29) ^ 0x9E37_79B9_7F4A_7C15)
}

/// Un mot de `rdrand`, en au plus [`RDRAND_TRIES`] essais : `CF` = 1 quand
/// la valeur est valide (SDM vol. 2B, `RDRAND`).
fn rdrand() -> Option<u64> {
    for _ in 0..RDRAND_TRIES {
        let (value, ok): (u64, u8);
        // SAFETY: `rdrand` annoncé (`CPUID.01H:ECX` bit 30, vérifié par
        // l'appelant) ; ne touche que ses registres de sortie et `CF`.
        unsafe {
            asm!("rdrand {v}", "setc {ok}", v = out(reg) value, ok = out(reg_byte) ok, options(nomem, nostack));
        }
        if ok == 1 {
            return Some(value);
        }
    }
    None
}
