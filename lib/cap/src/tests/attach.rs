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

/// Relecture de la 0.36.0 (mineur 1) : la racine de l'arène ne s'attache
/// pas plus qu'elle ne se projette : la carte verrait les tampons de tous
/// les pilotes, et l'attache ne finirait jamais. Une plage s'attache.
#[test]
fn the_root_of_the_dma_arena_is_not_attached() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let (window, device) = setup(&mut k);
    let arena = u64::from(basalte_abi::INIT_DMA_ARENA);
    assert_eq!(
        k.sys_memory_attach(&root, arena, device),
        Err(Error::AccessDenied)
    );
    k.sys_memory_attach(&root, window, device).unwrap();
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

/// Audit 0.28.0, constat B3 : les tables du domaine de l'IOMMU étaient
/// prises hors de tout compte et gardées jusqu'à l'arrêt. Elles sont
/// débitées au compte qui paie la mémoire attachée (ici : une racine et
/// une table par plage de 2 Mio, au modèle de la machine d'essai), et
/// rendues quand la dernière page sort du domaine ; une autre mémoire du
/// même compte partage le domaine ; un autre compte est refusé (`Busy`)
/// tant qu'il vit ; sans place au compte, `OutOfMemory`, rien d'attaché
/// ni de débité.
#[test]
fn audit_b3_the_tables_of_a_domain_are_charged_to_the_payer_and_given_back() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let (window, device) = setup(&mut k);
    let arena = u64::from(basalte_abi::INIT_DMA_ARENA);
    let rw = READ | WRITE | MAP | DMA;
    let second = k.sys_memory_derive(&root, arena, 12, 1, rw, 0).unwrap();
    // Un enfant qui paie sa propre fenêtre, avec la même page de
    // configuration.
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let ca = k.sys_process_grant(&root, child, arena, rw | DUP).unwrap();
    let shared = k
        .sys_memory_derive(
            &root,
            DEVICE_ROOT,
            CONFIG / PAGE,
            1,
            READ | WRITE | MAP | DUP,
            0,
        )
        .unwrap();
    let cd = k
        .sys_process_grant(&root, child, shared, READ | WRITE | MAP)
        .unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let theirs = k.sys_memory_derive(&cp, ca, 30, 1, rw, 0).unwrap();
    let (mine, before) = (k.account(&root), k.account(&cp));

    k.sys_memory_attach(&root, window, device).unwrap();
    assert_eq!(k.machine.domain_tables(CONFIG), 2);
    assert_eq!(k.account(&root).used, mine.used + 2, "tables débitées");
    // La même plage de 2 Mio : aucune table de plus.
    k.sys_memory_attach(&root, second, device).unwrap();
    assert_eq!(k.account(&root).used, mine.used + 2);
    // Un autre compte : refusé tant que le domaine vit.
    assert_eq!(k.sys_memory_attach(&cp, theirs, cd), Err(Error::Busy));
    assert_eq!(k.account(&cp), before);
    // La première fermée, le domaine vit encore : rien de rendu.
    k.sys_handle_close(&root, window).unwrap();
    settle(&mut k);
    assert_eq!(k.machine.domain_tables(CONFIG), 2);
    // La dernière fermée : toutes les tables rendues.
    k.sys_handle_close(&root, second).unwrap();
    settle(&mut k);
    assert_eq!(k.machine.domain_tables(CONFIG), 0);
    assert!(k.account(&root).used <= mine.used, "tables rendues");

    // L'enfant, maintenant seul : son compte paie, ou refuse sans place.
    let room = k.account(&cp).free();
    // Une page de plus que les pages demandées : la table de la mémoire.
    let filler = k.sys_memory_create(&cp, room - 2, 0, 0).unwrap();
    assert_eq!(k.account(&cp).free(), 1);
    let full = k.account(&cp);
    assert_eq!(
        k.sys_memory_attach(&cp, theirs, cd),
        Err(Error::OutOfMemory)
    );
    assert_eq!(k.account(&cp), full);
    assert_eq!(k.machine.domain_tables(CONFIG), 0);
    k.sys_handle_close(&cp, filler).unwrap();
    settle(&mut k);
    k.sys_memory_attach(&cp, theirs, cd).unwrap();
    assert_eq!(k.account(&cp).used, before.used + 2);
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    assert_eq!(k.machine.domain_tables(CONFIG), 0, "rendues à la mort");
    k.put(cp);
    check(&k, &[&root]);
}

/// Une fenêtre fermée sort aussitôt du domaine de la carte, même si une
/// partie dérivée vit encore : tenir la plage (D-1 de l'audit, 0.36.0) ne
/// garde pas la première dérivée en vie.
#[test]
fn a_closed_window_leaves_the_device_even_while_a_part_of_it_lives() {
    let mut k = kernel_with_arena(512);
    let root = k.root();
    k.install_device_root(40, [(0x10_0000, 0x800_0000), (0xFEE0_0000, 0xFEE0_1000)])
        .unwrap();
    let arena = u64::from(basalte_abi::INIT_DMA_ARENA);
    let rights = READ | WRITE | MAP | DMA | DUP;
    let window = k.sys_memory_derive(&root, arena, 3, 2, rights, 0).unwrap();
    let view = k.sys_memory_derive(&root, window, 0, 1, READ, 0).unwrap();
    let device = k
        .sys_memory_derive(
            &root,
            u64::from(basalte_abi::INIT_DEVICE_ROOT),
            0xB000_0000 / PAGE + 8,
            1,
            READ | WRITE,
            0,
        )
        .unwrap();
    k.sys_memory_attach(&root, window, device).unwrap();
    k.machine.events.clear();
    k.sys_handle_close(&root, window).unwrap();
    settle(&mut k);
    assert!(
        k.machine
            .events
            .iter()
            .any(|e| matches!(e, Event::Detach(_, _, 2))),
        "fermée, la carte l'atteint encore"
    );
    // La vue tient toujours sa page, et elle seule.
    assert_eq!(
        k.sys_memory_derive(&root, arena, 3, 1, READ, 0),
        Err(Error::Busy)
    );
    k.sys_memory_derive(&root, arena, 4, 1, READ, 0).unwrap();
    k.sys_handle_close(&root, view).unwrap();
    k.sys_memory_derive(&root, arena, 3, 1, READ, 0).unwrap();
}

/// 0.43.0 (demande 9 de Quartz) : ce que dit la machine, à qui peut lire la
/// page de configuration de la fonction, et d'elle seule.
#[test]
fn confinement_is_told_to_whoever_reads_the_config_page_of_the_function() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let (window, device) = setup(&mut k);
    assert_eq!(k.sys_dma_confined(&root, device), Ok(0));
    k.machine.confined.push(CONFIG);
    k.machine.events.clear();
    let mut derive = |pages, rights| {
        k.sys_memory_derive(&root, DEVICE_ROOT, CONFIG / PAGE, pages, rights, 0)
            .unwrap()
    };
    let (read_only, blind, two) = (derive(1, READ), derive(1, WRITE), derive(2, READ));
    let next = k
        .sys_memory_derive(&root, DEVICE_ROOT, CONFIG / PAGE + 8, 1, READ, 0)
        .unwrap();
    let endpoint = k.sys_endpoint_create(&root).unwrap();
    for (h, told) in [
        (device, Ok(1)),
        (read_only, Ok(1)),
        (next, Ok(0)),
        (blind, Err(Error::AccessDenied)),
        (two, Err(Error::InvalidArgument)),
        (window, Err(Error::InvalidArgument)),
        (DEVICE_ROOT, Err(Error::AccessDenied)),
        (endpoint, Err(Error::WrongType)),
        (0xDEAD, Err(Error::InvalidHandle)),
    ] {
        assert_eq!(k.sys_dma_confined(&root, h), told, "{h:#x}");
    }
    // Rien n'a changé chez la machine.
    assert_eq!(k.machine.events, []);
}
