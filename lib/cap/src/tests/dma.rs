//! `memory_create_dma` (0.19.0, demande W2) : des blocs DMA contigus pris
//! hors de l'arène, à la demande, débités au compte de l'appelant et
//! rendus à leur fin.

use super::*;

const ARENA_H: u64 = basalte_abi::INIT_DMA_ARENA as u64;

/// Page de configuration de la fonction 00:03.0 dans une ECAM à
/// 0xB000_0000 (hors de la mémoire vive simulée).
const CONFIG: u64 = 0xB000_0000 + (3 << 15);

/// Enfant de quota `limit` qui tient l'arène (avec `DMA`) ; rend sa
/// référence et l'indice de l'arène chez lui.
fn child_with_arena(k: &mut Kernel<TestMachine>, limit: u64) -> (ProcessRef, u64) {
    let (cp, arena, _) = child_and_handle(k, limit);
    (cp, arena)
}

/// Comme [`child_with_arena`], avec la poignée de l'enfant chez la racine.
fn child_and_handle(k: &mut Kernel<TestMachine>, limit: u64) -> (ProcessRef, u64, u64) {
    let root = k.root();
    let child = k.sys_process_create(&root, limit, 1, 0, 0).unwrap();
    let rights = READ | WRITE | MAP | DMA | DUP;
    let arena = k.sys_process_grant(&root, child, ARENA_H, rights).unwrap();
    (k.process_of(&root, child).unwrap(), arena, child)
}

#[test]
fn a_dma_block_is_contiguous_aligned_zeroed_charged_and_given_back() {
    let mut k = kernel_with_arena(2048);
    let (cp, arena) = child_with_arena(&mut k, 2000);
    let before = k.account(&cp).used;
    let free = k.machine.free_frames();
    // Trois pages demandées : un bloc de quatre, débité en entier.
    let h = k.sys_memory_create_dma(&cp, arena, 3).unwrap();
    let base = k.sys_memory_physical(&cp, h).unwrap();
    assert_eq!(base % (4 * PAGE), 0);
    assert!(k.account(&cp).used >= before + 4);
    assert!(k.machine.free_frames() <= free - 4);
    for i in 0..4 {
        assert!(k.machine.is_taken(base + i * PAGE));
        assert_eq!(k.machine.read(base + i * PAGE + 8 * 17), 0);
    }
    let info = k.lookup(&cp, h).unwrap();
    assert!(info.rights.contains(Rights::DMA));
    assert!(!info.rights.contains(Rights::EXECUTE));
    // Sa fin rend les quatre trames et le compte.
    k.sys_handle_close(&cp, h).unwrap();
    settle(&mut k);
    for i in 0..4 {
        assert!(!k.machine.is_taken(base + i * PAGE));
    }
    assert_eq!(k.account(&cp).used, before);
    assert_eq!(k.machine.free_frames(), free);
}

#[test]
fn a_block_goes_beyond_512_pages_up_to_1024() {
    let mut k = kernel_with_arena(4096);
    let (cp, arena) = child_with_arena(&mut k, 3000);
    let h = k.sys_memory_create_dma(&cp, arena, 1024).unwrap();
    let base = k.sys_memory_physical(&cp, h).unwrap();
    assert_eq!(base % (1024 * PAGE), 0);
    assert!(k.machine.is_taken(base + 1023 * PAGE));
    assert_eq!(
        k.sys_memory_create_dma(&cp, arena, 1025),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_create_dma(&cp, arena, 0),
        Err(Error::InvalidArgument)
    );
}

#[test]
fn the_quota_of_the_caller_bounds_the_blocks_and_a_refusal_takes_nothing() {
    let mut k = kernel_with_arena(2048);
    let (cp, arena) = child_with_arena(&mut k, 200);
    let free = k.machine.free_frames();
    let used = k.account(&cp).used;
    assert_eq!(
        k.sys_memory_create_dma(&cp, arena, 256),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(k.machine.free_frames(), free);
    assert_eq!(k.account(&cp).used, used);
    // Sous le quota, des blocs à la demande jusqu'à l'épuiser.
    let mut made = 0;
    while k.sys_memory_create_dma(&cp, arena, 16).is_ok() {
        made += 1;
    }
    assert!(made >= 8, "{made}");
    assert_eq!(
        k.sys_memory_create_dma(&cp, arena, 16),
        Err(Error::QuotaExceeded)
    );
}

#[test]
fn without_a_contiguous_block_nothing_is_taken_nor_charged() {
    // 1 500 trames de 1 Mio à 7 Mio environ : assez de quota, mais aucun
    // bloc de 4 Mio aligné sur sa taille.
    let mut k = kernel_with_arena(1500);
    let root = k.root();
    let used = k.account(&root).used;
    let free = k.machine.free_frames();
    assert_eq!(
        k.sys_memory_create_dma(&root, ARENA_H, 1024),
        Err(Error::OutOfMemory)
    );
    assert_eq!(k.account(&root).used, used);
    assert_eq!(k.machine.free_frames(), free);
}

#[test]
fn only_an_arena_handle_with_dma_authorises_a_block() {
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    // Une dérivée de l'arène sans `DMA`, une mémoire anonyme : refusées.
    let plain = k
        .sys_memory_derive(&root, ARENA_H, 0, 1, READ | WRITE, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_create_dma(&root, plain, 1),
        Err(Error::AccessDenied)
    );
    let anonymous = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    assert_eq!(
        k.sys_memory_create_dma(&root, anonymous, 1),
        Err(Error::AccessDenied)
    );
    // Un bloc ne sert pas d'autorité pour un autre, ni de source d'une
    // dérivée.
    let block = k.sys_memory_create_dma(&root, ARENA_H, 2).unwrap();
    assert_eq!(
        k.sys_memory_create_dma(&root, block, 1),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_derive(&root, block, 0, 1, READ, 0),
        Err(Error::InvalidArgument)
    );
    // Une poignée d'un autre type.
    let ep = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(k.sys_memory_create_dma(&root, ep, 1), Err(Error::WrongType));
}

#[test]
fn a_block_is_attached_to_one_function_and_leaves_its_domain_before_its_frames() {
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    k.install_device_root(40, [(0x10_0000, 0x800_0000), (0xFEE0_0000, 0xFEE0_1000)])
        .unwrap();
    let device = k
        .sys_memory_derive(&root, DEVICE_ROOT, CONFIG / PAGE, 1, READ | WRITE, 0)
        .unwrap();
    let block = k.sys_memory_create_dma(&root, ARENA_H, 8).unwrap();
    let base = k.sys_memory_physical(&root, block).unwrap();
    k.machine.events.clear();
    k.sys_memory_attach(&root, block, device).unwrap();
    assert_eq!(k.machine.events, [Event::Attach(CONFIG, base, 8)]);
    assert_eq!(k.sys_memory_attach(&root, block, device), Err(Error::Busy));
    k.sys_handle_close(&root, block).unwrap();
    settle(&mut k);
    let id = (CONFIG >> 12) + 1;
    assert_eq!(k.machine.events[1], Event::Detach(id, base, 8));
    let freed: BTreeSet<u64> = k.machine.events[2..]
        .iter()
        .filter_map(|e| match e {
            Event::Free(f) => Some(*f),
            _ => None,
        })
        .collect();
    assert_eq!(freed, (0..8).map(|i| base + i * PAGE).collect());
}

#[test]
fn a_mapped_block_lives_until_its_last_projection_and_maps_its_own_frames() {
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    let block = k.sys_memory_create_dma(&root, ARENA_H, 4).unwrap();
    let base = k.sys_memory_physical(&root, block).unwrap();
    let me = u64::from(basalte_abi::INIT_SELF);
    k.sys_memory_map(&root, me, block, VA, 0, 4, R | W).unwrap();
    // Jamais exécutable : le bloc n'a pas `EXECUTE`.
    assert_eq!(
        k.sys_memory_map(&root, me, block, VA + 4 * PAGE, 0, 1, R | X),
        Err(Error::AccessDenied)
    );
    let entries = lower_entries(&k, root.0);
    for i in 0..4 {
        assert!(
            entries
                .iter()
                .any(|&(va, pte)| va == VA + i * PAGE && pte & PTE_ADDRESS == base + i * PAGE),
            "page {i}"
        );
    }
    k.sys_handle_close(&root, block).unwrap();
    settle(&mut k);
    assert!(k.machine.is_taken(base));
    k.sys_memory_unmap(&root, me, VA, 4).unwrap();
    settle(&mut k);
    assert!(!k.machine.is_taken(base));
}

#[test]
fn a_dying_process_gives_its_blocks_back() {
    let mut k = kernel_with_arena(2048);
    let root = k.root();
    let free = k.machine.free_frames();
    let (cp, arena, child) = child_and_handle(&mut k, 1000);
    let h = k.sys_memory_create_dma(&cp, arena, 64).unwrap();
    let base = k.sys_memory_physical(&cp, h).unwrap();
    k.sys_process_kill(&root, child).unwrap();
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    for i in 0..64 {
        assert!(!k.machine.is_taken(base + i * PAGE));
    }
    assert!(k.machine.free_frames() + 8 >= free);
}
