//! `memory_pin` et `memory_pin_page` (0.22.0, demande K3) : le pilote
//! graphique, avec la poignée de lecture seule d'une surface que lui passe
//! le compositeur, en obtient les adresses physiques ; les pages restent
//! tenues tant qu'il garde l'épingle, même si l'application ferme ou
//! détruit sa surface.

use super::*;
use crate::memory::PIN_STEP;

const ARENA_H: u64 = basalte_abi::INIT_DMA_ARENA as u64;

/// Page de configuration de la fonction 00:02.0 dans une ECAM à
/// 0xB000_0000 (hors de la mémoire vive simulée).
const CONFIG: u64 = 0xB000_0000 + (2 << 15);

/// Un pilote (enfant qui tient l'arène avec `DMA`) et la surface de 4
/// pages d'une application (la racine), dont il reçoit une poignée de
/// lecture seule. Rend (pilote, sa poignée chez la racine, arène chez
/// lui, surface chez la racine, surface chez le pilote).
fn setup(k: &mut Kernel<TestMachine>) -> (ProcessRef, u64, u64, u64, u64) {
    let root = k.root();
    let child = k.sys_process_create(&root, 200, 1, 0, 0).unwrap();
    let driver = k.process_of(&root, child).unwrap();
    let arena = k
        .sys_process_grant(&root, child, ARENA_H, READ | WRITE | MAP | DMA)
        .unwrap();
    let surface = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let lent = k.sys_process_grant(&root, child, surface, READ).unwrap();
    (driver, child, arena, surface, lent)
}

fn frames(k: &mut Kernel<TestMachine>, p: &ProcessRef, pin: u64, pages: u64) -> Vec<u64> {
    (0..pages)
        .map(|i| k.sys_memory_pin_page(p, pin, i).unwrap())
        .collect()
}

#[test]
fn a_pinned_surface_gives_its_frames_and_holds_them_after_the_application_lets_go() {
    let mut k = kernel_with_arena(512);
    let root = k.root();
    let (driver, _, arena, surface, lent) = setup(&mut k);
    let pin = k.sys_memory_pin(&driver, arena, lent).unwrap();
    let got = frames(&mut k, &driver, pin, 4);
    // Quatre trames distinctes, prises à l'épingle, toujours les mêmes.
    assert_eq!(got.iter().collect::<BTreeSet<_>>().len(), 4);
    for &f in &got {
        assert!(k.machine.is_taken(f));
    }
    assert_eq!(frames(&mut k, &driver, pin, 4), got);
    assert_eq!(
        k.sys_memory_pin_page(&driver, pin, 4),
        Err(Error::InvalidArgument)
    );
    // L'épingle : lecture et DMA, rien d'autre (la source était en
    // lecture seule).
    let info = k.lookup(&driver, pin).unwrap();
    assert_eq!(info.rights, Rights::READ | Rights::DMA);
    // L'application ferme et détruit sa surface, le pilote la sienne : les
    // trames restent tenues par l'épingle.
    k.sys_handle_close(&driver, lent).unwrap();
    let _ = k.sys_object_destroy(&root, surface);
    let _ = k.sys_handle_close(&root, surface);
    settle(&mut k);
    for &f in &got {
        assert!(k.machine.is_taken(f));
    }
    assert_eq!(frames(&mut k, &driver, pin, 4), got);
    // L'épingle fermée, tout revient.
    k.sys_handle_close(&driver, pin).unwrap();
    settle(&mut k);
    for &f in &got {
        assert!(!k.machine.is_taken(f));
    }
}

#[test]
fn a_pinned_window_gives_the_frames_of_its_own_pages() {
    let mut k = kernel_with_arena(512);
    let root = k.root();
    let surface = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let whole = k.sys_memory_pin(&root, ARENA_H, surface).unwrap();
    let all = frames(&mut k, &root, whole, 4);
    // Source inscriptible : l'épingle l'est aussi.
    assert!(
        k.lookup(&root, whole)
            .unwrap()
            .rights
            .contains(Rights::WRITE)
    );
    let window = k.sys_memory_derive(&root, surface, 2, 2, READ, 0).unwrap();
    let pin = k.sys_memory_pin(&root, ARENA_H, window).unwrap();
    assert_eq!(frames(&mut k, &root, pin, 2), all[2..]);
}

#[test]
fn only_a_dma_authority_pins_and_only_a_readable_ram_memory_is_pinned() {
    let mut k = kernel_with_arena(512);
    let root = k.root();
    let (driver, _, arena, surface, lent) = setup(&mut k);
    // Sans `DMA` sur l'autorité, ou autre chose que l'arène.
    let weak = k
        .sys_handle_duplicate(&root, ARENA_H, READ | MAP | DUP, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_pin(&root, weak, surface),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_memory_pin(&driver, lent, lent),
        Err(Error::AccessDenied)
    );
    // Une source sans `READ`.
    let blind = k.sys_handle_duplicate(&root, surface, MAP, 0, 0).unwrap();
    assert_eq!(
        k.sys_memory_pin(&root, ARENA_H, blind),
        Err(Error::AccessDenied)
    );
    // Une source qui n'est pas de la mémoire vive anonyme.
    assert_eq!(
        k.sys_memory_pin(&driver, arena, arena),
        Err(Error::InvalidArgument)
    );
    let ep = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(k.sys_memory_pin(&root, ARENA_H, ep), Err(Error::WrongType));
    // Une épingle ne se projette pas, ne se dérive pas, ne s'épingle pas,
    // et n'a pas d'adresse unique.
    let pin = k.sys_memory_pin(&driver, arena, lent).unwrap();
    assert_eq!(
        k.sys_memory_derive(&driver, pin, 0, 1, READ, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_pin(&driver, arena, pin),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_physical(&driver, pin),
        Err(Error::InvalidArgument)
    );
    let me = u64::from(basalte_abi::INIT_SELF);
    assert!(k.sys_memory_map(&driver, me, pin, VA, 0, 1, R).is_err());
    // `memory_pin_page` exige une épingle.
    assert_eq!(
        k.sys_memory_pin_page(&root, surface, 0),
        Err(Error::AccessDenied)
    );
}

#[test]
fn a_pinned_surface_is_attached_page_by_page_read_only_and_leaves_the_domain_first() {
    let mut k = kernel_with_arena(512);
    let root = k.root();
    k.install_device_root(40, [(0x10_0000, 0x800_0000), (0xFEE0_0000, 0xFEE0_1000)])
        .unwrap();
    let (driver, child, arena, _, lent) = setup(&mut k);
    let device = k
        .sys_memory_derive(
            &root,
            DEVICE_ROOT,
            CONFIG / PAGE,
            1,
            READ | WRITE | DUP | TRANSFER,
            0,
        )
        .unwrap();
    let device = k
        .sys_process_grant(&root, child, device, READ | WRITE)
        .unwrap();
    let pin = k.sys_memory_pin(&driver, arena, lent).unwrap();
    let got = frames(&mut k, &driver, pin, 4);
    k.machine.events.clear();
    k.sys_memory_attach(&driver, pin, device).unwrap();
    let attached: Vec<Event> = got
        .iter()
        .map(|&f| Event::AttachReadOnly(CONFIG, f, 1))
        .collect();
    assert_eq!(k.machine.events, attached);
    assert_eq!(k.sys_memory_attach(&driver, pin, device), Err(Error::Busy));
    k.machine.events.clear();
    k.sys_handle_close(&driver, pin).unwrap();
    settle(&mut k);
    let id = (CONFIG >> 12) + 1;
    let detached: Vec<Event> = got.iter().map(|&f| Event::Detach(id, f, 1)).collect();
    assert_eq!(k.machine.events[..4], detached[..]);
}

#[test]
fn a_pin_beyond_its_limit_is_refused() {
    let mut k = kernel_with_arena(8400);
    let root = k.root();
    let big = k
        .sys_memory_create(&root, basalte_abi::PIN_PAGES_MAX + 1, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_pin(&root, ARENA_H, big),
        Err(Error::InvalidArgument)
    );
}

const ME: u64 = basalte_abi::INIT_SELF as u64;

/// La surface de `setup`, mais confiée au pilote en lecture et écriture.
fn writable_setup(k: &mut Kernel<TestMachine>) -> (ProcessRef, u64, u64, u64) {
    let root = k.root();
    let (driver, child, arena, surface, _) = setup(k);
    let lent = k
        .sys_process_grant(&root, child, surface, READ | WRITE)
        .unwrap();
    (driver, arena, surface, lent)
}

#[test]
fn a_writable_pin_keeps_its_source_from_being_sealed() {
    let mut k = kernel_with_arena(512);
    let root = k.root();
    let (driver, arena, surface, lent) = writable_setup(&mut k);
    let pin = k.sys_memory_pin(&driver, arena, lent).unwrap();
    assert!(
        k.lookup(&driver, pin)
            .unwrap()
            .rights
            .contains(Rights::WRITE)
    );
    let rx = basalte_abi::ACCESS_READ | basalte_abi::ACCESS_EXECUTE;
    // Un périphérique pourrait écrire du code : pas de sceau.
    assert_eq!(
        k.sys_memory_map(&root, ME, surface, VA, 0, 1, rx).err(),
        Some(Error::Busy)
    );
    k.sys_handle_close(&driver, pin).unwrap();
    settle(&mut k);
    k.sys_memory_map(&root, ME, surface, VA, 0, 1, rx).unwrap();
    k.sys_memory_unmap(&root, ME, VA, 1).unwrap();
}

#[test]
fn a_pin_of_sealed_memory_is_read_only_whatever_the_handle_says() {
    let mut k = kernel_with_arena(512);
    let root = k.root();
    let (driver, arena, surface, lent) = writable_setup(&mut k);
    let rx = basalte_abi::ACCESS_READ | basalte_abi::ACCESS_EXECUTE;
    k.sys_memory_map(&root, ME, surface, VA, 0, 1, rx).unwrap();
    let pin = k.sys_memory_pin(&driver, arena, lent).unwrap();
    assert_eq!(
        k.lookup(&driver, pin).unwrap().rights,
        Rights::READ | Rights::DMA
    );
    k.sys_memory_unmap(&root, ME, VA, 1).unwrap();
}

/// Pilote, sa poignée chez la racine, fonction 00:02.0 chez lui, arène,
/// poignée de la surface.
fn device_setup(k: &mut Kernel<TestMachine>) -> (ProcessRef, u64, u64, u64, u64) {
    let root = k.root();
    k.install_device_root(40, [(0x10_0000, 0x800_0000), (0xFEE0_0000, 0xFEE0_1000)])
        .unwrap();
    let (driver, child, arena, _, lent) = setup(k);
    let device = k
        .sys_memory_derive(
            &root,
            DEVICE_ROOT,
            CONFIG / PAGE,
            1,
            READ | WRITE | DUP | TRANSFER,
            0,
        )
        .unwrap();
    let device = k
        .sys_process_grant(&root, child, device, READ | WRITE)
        .unwrap();
    (driver, child, device, arena, lent)
}

#[test]
fn two_pins_of_the_same_pages_are_not_open_twice_to_one_function() {
    let mut k = kernel_with_arena(512);
    let (driver, _, device, arena, lent) = device_setup(&mut k);
    let first = k.sys_memory_pin(&driver, arena, lent).unwrap();
    let second = k.sys_memory_pin(&driver, arena, lent).unwrap();
    k.sys_memory_attach(&driver, first, device).unwrap();
    // Sa fin fermerait les pages sous la première.
    assert_eq!(
        k.sys_memory_attach(&driver, second, device),
        Err(Error::Busy)
    );
    let open = k.machine.open.clone();
    k.sys_handle_close(&driver, second).unwrap();
    settle(&mut k);
    assert_eq!(k.machine.open, open, "les pages de la première restent");
    k.sys_handle_close(&driver, first).unwrap();
    settle(&mut k);
    assert!(k.machine.open.is_empty());
}

#[test]
fn a_large_pin_is_attached_and_detached_with_one_invalidation() {
    let mut k = kernel_with_arena(1024);
    let root = k.root();
    let (driver, child, device, arena, _) = device_setup(&mut k);
    let big = k.sys_memory_create(&root, 100, 0, 0).unwrap();
    let lent = k.sys_process_grant(&root, child, big, READ).unwrap();
    let pin = k.sys_memory_pin(&driver, arena, lent).unwrap();
    k.machine.invalidations = 0;
    k.sys_memory_attach(&driver, pin, device).unwrap();
    assert_eq!(k.machine.invalidations, 1, "deux lots, une invalidation");
    assert_eq!(k.machine.open.len(), 100);
    k.machine.invalidations = 0;
    k.sys_handle_close(&driver, pin).unwrap();
    settle(&mut k);
    assert_eq!(k.machine.invalidations, 1);
    assert!(k.machine.open.is_empty());
}

/// D-5 de l'audit (0.36.0) : un appel ne prend (et ne met à zéro) qu'un
/// nombre borné de trames ; `WouldBlock`, que le noyau refait au même
/// `syscall`, garde ce qui est fait.
#[test]
fn a_large_memory_is_pinned_by_bounded_steps() {
    const PAGES: u64 = 1200;
    let mut k = kernel_with_arena(4096);
    let root = k.root();
    let big = k.sys_memory_create(&root, PAGES, 0, 0).unwrap();
    let window = k
        .sys_memory_derive(&root, big, 100, PAGES - 100, READ, 0)
        .unwrap();
    // La source ensuite : ses pages prises par la fenêtre ne le sont plus,
    // mais son propre compte repart de zéro.
    for (source, pages) in [(window, PAGES - 100), (big, PAGES)] {
        let mut calls = 1;
        let pin = loop {
            let before = k.machine.free_frames();
            let got = k.sys_memory_pin(&root, ARENA_H, source);
            // Trames de données, et tables de l'arbre de la mémoire.
            let taken = before - k.machine.free_frames();
            assert!(taken as u64 <= PIN_STEP + 8, "{taken} trames en un appel");
            match got {
                Err(Error::WouldBlock) => calls += 1,
                got => break got.unwrap(),
            }
            assert!(calls < 10, "l'appel n'avance pas");
        };
        assert_eq!(calls, 3);
        k.sys_memory_pin_page(&root, pin, pages - 1).unwrap();
    }
}
