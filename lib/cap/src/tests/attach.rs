//! `memory_attach` (0.18.0, demande W1) : une mémoire DMA ouverte à la
//! seule fonction PCI dont on tient la page de configuration, retirée de
//! son domaine à sa fin, avant que ses pages ne resservent.

use super::*;

/// Page de configuration de la fonction 00:03.0 dans une ECAM à
/// 0xB000_0000 (hors de la mémoire vive simulée).
const CONFIG: u64 = 0xB000_0000 + (3 << 15);

/// Noyau avec arène et racine des périphériques ; rend une fenêtre de 2
/// pages de l'arène (décalage 10) avec `DMA` et la page de configuration
/// (`WRITE`).
fn setup(k: &mut Kernel<TestMachine>) -> (u64, u64) {
    let root = k.root();
    k.install_device_root(40, [(0x10_0000, 0x800_0000), (0xFEE0_0000, 0xFEE0_1000)])
        .unwrap();
    let rw = READ | WRITE | MAP | DMA;
    let window = k
        .sys_memory_derive(&root, u64::from(basalte_abi::INIT_DMA_ARENA), 10, 2, rw, 0)
        .unwrap();
    let device = k
        .sys_memory_derive(&root, DEVICE_ROOT, CONFIG / PAGE, 1, READ | WRITE | MAP, 0)
        .unwrap();
    (window, device)
}

#[test]
fn a_dma_window_is_opened_to_one_function_then_closed_at_its_end() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let (window, device) = setup(&mut k);
    k.machine.events.clear();
    k.sys_memory_attach(&root, window, device).unwrap();
    let id = (CONFIG >> 12) + 1;
    let base = ARENA + 10 * PAGE;
    assert_eq!(k.machine.events, [Event::Attach(CONFIG, base, 2)]);
    // Une seconde fois : déjà attachée.
    assert_eq!(k.sys_memory_attach(&root, window, device), Err(Error::Busy));
    // La page de configuration fermée, rien ne change ; la mémoire
    // fermée, elle sort du domaine.
    k.sys_handle_close(&root, device).unwrap();
    assert_eq!(k.machine.events, [Event::Attach(CONFIG, base, 2)]);
    k.sys_handle_close(&root, window).unwrap();
    settle(&mut k);
    assert_eq!(
        k.machine.events,
        [Event::Attach(CONFIG, base, 2), Event::Detach(id, base, 2)]
    );
}

#[test]
fn the_pages_leave_the_domain_before_the_range_is_given_again() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let (window, device) = setup(&mut k);
    k.sys_memory_attach(&root, window, device).unwrap();
    // La fenêtre projetée : elle vit tant que la projection reste.
    k.sys_memory_map(
        &root,
        u64::from(basalte_abi::INIT_SELF),
        window,
        VA,
        0,
        2,
        R | W,
    )
    .unwrap();
    k.sys_handle_close(&root, window).unwrap();
    assert!(
        !k.machine
            .events
            .iter()
            .any(|e| matches!(e, Event::Detach(..)))
    );
    k.sys_memory_unmap(&root, u64::from(basalte_abi::INIT_SELF), VA, 2)
        .unwrap();
    settle(&mut k);
    let detached = k
        .machine
        .events
        .iter()
        .position(|e| matches!(e, Event::Detach(..)));
    assert!(detached.is_some());
    // La même plage, dérivée de nouveau : rien n'y est attaché.
    k.machine.events.clear();
    let again = k
        .sys_memory_derive(
            &root,
            u64::from(basalte_abi::INIT_DMA_ARENA),
            10,
            2,
            READ | WRITE | DMA,
            0,
        )
        .unwrap();
    k.sys_handle_close(&root, again).unwrap();
    settle(&mut k);
    assert!(
        !k.machine
            .events
            .iter()
            .any(|e| matches!(e, Event::Detach(..)))
    );
}

#[test]
fn attaching_needs_dma_on_the_memory_and_write_on_one_config_page() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let (window, device) = setup(&mut k);
    let arena = u64::from(basalte_abi::INIT_DMA_ARENA);
    // Sans `DMA` : refusé.
    let plain = k
        .sys_memory_derive(&root, arena, 20, 1, READ | WRITE, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_attach(&root, plain, device),
        Err(Error::AccessDenied)
    );
    let anonymous = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    assert_eq!(
        k.sys_memory_attach(&root, anonymous, device),
        Err(Error::AccessDenied)
    );
    // Page de configuration sans `WRITE` : refusée.
    let read_only = k
        .sys_memory_derive(&root, DEVICE_ROOT, CONFIG / PAGE, 1, READ, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_attach(&root, window, read_only),
        Err(Error::AccessDenied)
    );
    // Deux pages, ou autre chose qu'une mémoire de périphérique : refusé.
    let two = k
        .sys_memory_derive(&root, DEVICE_ROOT, CONFIG / PAGE, 2, WRITE, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_attach(&root, window, two),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_attach(&root, window, window),
        Err(Error::InvalidArgument)
    );
    // Une poignée d'un autre type.
    let ep = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(
        k.sys_memory_attach(&root, window, ep),
        Err(Error::WrongType)
    );
    assert!(
        !k.machine
            .events
            .iter()
            .any(|e| matches!(e, Event::Attach(..)))
    );
}

#[test]
fn a_refusal_of_the_unit_leaves_nothing_attached() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let (window, device) = setup(&mut k);
    k.machine.attach_error = Some(Error::OutOfMemory);
    assert_eq!(
        k.sys_memory_attach(&root, window, device),
        Err(Error::OutOfMemory)
    );
    k.machine.attach_error = None;
    k.sys_handle_close(&root, window).unwrap();
    settle(&mut k);
    assert!(
        !k.machine
            .events
            .iter()
            .any(|e| matches!(e, Event::Detach(..)))
    );
}

/// Audit 0.28.0, constat B1 : une mémoire DMA tenue sans `WRITE` (fenêtre
/// de l'arène ou bloc DMA dupliqué en lecture) n'est ouverte au
/// périphérique qu'en lecture ; jusqu'ici `memory_attach` l'ouvrait
/// toujours en écriture.
#[test]
fn audit_b1_a_dma_memory_without_write_is_attached_read_only() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let (_, device) = setup(&mut k);
    let read_dma = READ | MAP | DMA;
    let window = k
        .sys_memory_derive(
            &root,
            u64::from(basalte_abi::INIT_DMA_ARENA),
            20,
            2,
            read_dma,
            0,
        )
        .unwrap();
    k.machine.events.clear();
    k.sys_memory_attach(&root, window, device).unwrap();
    let base = ARENA + 20 * PAGE;
    assert_eq!(k.machine.events, [Event::AttachReadOnly(CONFIG, base, 2)]);
    // Bloc DMA dupliqué sans `WRITE`.
    let block = k
        .sys_memory_create_dma(&root, u64::from(basalte_abi::INIT_DMA_ARENA), 1)
        .unwrap();
    let read_only = k
        .sys_handle_duplicate(&root, block, read_dma, 0, 0)
        .unwrap();
    k.machine.events.clear();
    k.sys_memory_attach(&root, read_only, device).unwrap();
    assert!(
        matches!(k.machine.events[..], [Event::AttachReadOnly(CONFIG, _, 1)]),
        "{:?}",
        k.machine.events
    );
}
