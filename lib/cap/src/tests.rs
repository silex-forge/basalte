extern crate std;

use std::collections::BTreeMap;
use std::vec::Vec;

use silex_abi::{INFO_TAG_HIDDEN, MAX_GENERATION};
use silex_slab::sim::SimMachine;

use super::*;

const SEND: u64 = Rights::SEND.bits() as u64;
const RECEIVE: u64 = Rights::RECEIVE.bits() as u64;
const DUP: u64 = Rights::DUPLICATE.bits() as u64;
const TRANSFER: u64 = Rights::TRANSFER.bits() as u64;

fn kernel(frames: usize) -> Kernel<SimMachine> {
    Kernel::new(SimMachine::new(frames), 4, |m| m.free_frames() as u64).unwrap()
}

/// Vérifie la cohérence de tout ce qui est visible : chaque case pleine
/// est dans la liste de son objet, les liens sont symétriques, le nombre
/// de poignées est la longueur de la liste, chaque compte tient son
/// invariant.
fn check(k: &Kernel<SimMachine>, processes: &[u64]) {
    let mut by_object: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for &p in processes {
        if k.flags(p) & FLAG_DEAD != 0 {
            continue;
        }
        assert!(k.account(p).is_consistent());
        for index in 1..k.r(p + P_NEXT_INDEX) {
            let slot = k.slot_of(p, index).unwrap();
            let obj = k.r(slot + S_OBJECT);
            if obj != 0 && obj != p {
                assert_eq!(k.r(slot + S_TABLE), p);
                by_object.entry(obj).or_default().push(slot);
            }
        }
    }
    for (obj, slots) in by_object {
        let mut walked = Vec::new();
        let mut prev = 0;
        let mut s = k.r(obj + HANDLES);
        while s != 0 {
            assert_eq!(k.r(s + S_PREV), prev, "lien précédent");
            walked.push(s);
            prev = s;
            s = k.r(s + S_NEXT);
        }
        assert_eq!(k.count(obj), walked.len() as u64);
        walked.sort();
        let mut slots = slots;
        slots.sort();
        assert_eq!(walked, slots);
    }
}

#[test]
fn the_root_process_holds_itself_at_index_1_with_read_and_map_only() {
    let mut k = kernel(64);
    let root = k.root();
    let cap = k.lookup(root, 1).unwrap();
    assert_eq!(cap.object, root);
    assert_eq!(cap.otype, ObjectType::Process);
    assert_eq!(cap.rights, Rights::SELF_PROCESS);
    // Elle ne se donne pas.
    assert_eq!(
        k.sys_handle_duplicate(root, 1, 0, 0, 0),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.sys_object_destroy(root, 1), Err(Error::AccessDenied));
    // Compte racine : trames libres moins la réserve, déjà débité de sa
    // table (répertoire et première page de cases).
    let a = k.account(root);
    assert_eq!(a.used, 2);
    assert_eq!(a.limit, 64 - 1 - 4);
}

#[test]
fn invalid_handles_are_refused() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(root).unwrap();
    for bad in [0, 2000, 40_000, e | 1 << 32, e + (1 << 15)] {
        assert_eq!(k.lookup(root, bad), Err(Error::InvalidHandle), "{bad:#x}");
    }
    k.sys_handle_close(root, e).unwrap();
    assert_eq!(k.sys_handle_close(root, e), Err(Error::InvalidHandle));
    // La case est réutilisée, sous une autre génération : l'ancienne
    // valeur reste invalide.
    let again = k.sys_endpoint_create(root).unwrap();
    assert_eq!(again & 0x7FFF, e & 0x7FFF);
    assert_ne!(again, e);
    assert_eq!(k.lookup(root, e), Err(Error::InvalidHandle));
}

#[test]
fn a_slot_at_the_maximal_generation_is_retired() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(root).unwrap();
    let slot = k.lookup(root, e).unwrap().slot;
    let index = k.r(slot + S_GEN) & !0xFFFF_FFFF;
    k.w(slot + S_GEN, index | u64::from(MAX_GENERATION));
    let e = u64::from(e as u32 & 0x7FFF) | u64::from(MAX_GENERATION) << 15;
    k.sys_handle_close(root, e).unwrap();
    let next = k.sys_endpoint_create(root).unwrap();
    assert_ne!(next & 0x7FFF, e & 0x7FFF, "case retirée");
}

#[test]
fn duplication_reduces_rights_and_never_widens_them() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(root).unwrap();
    let all = u64::from(Rights::for_creator(ObjectType::Endpoint).bits());
    let send = k.sys_handle_duplicate(root, e, SEND | DUP, 0, 0).unwrap();
    assert_eq!(
        k.lookup(root, send).unwrap().rights.bits() as u64,
        SEND | DUP
    );
    assert_eq!(
        k.sys_handle_duplicate(root, send, SEND | RECEIVE, 0, 0),
        Err(Error::AccessDenied)
    );
    // Un droit sans objet pour le type, un bit inconnu : `InvalidArgument`.
    let read = u64::from(Rights::READ.bits());
    assert_eq!(
        k.sys_handle_duplicate(root, e, read, 0, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_handle_duplicate(root, e, 1 << 12, 0, 0),
        Err(Error::InvalidArgument)
    );
    // Sans `DUPLICATE` : rien.
    let bare = k.sys_handle_duplicate(root, e, SEND, 0, 0).unwrap();
    assert_eq!(
        k.sys_handle_duplicate(root, bare, SEND, 0, 0),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_handle_duplicate(root, e, all, 0, 2),
        Err(Error::InvalidArgument)
    );
}

/// Générateur déterministe (xorshift64).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn no_sequence_of_duplications_grows_a_set_of_rights() {
    let mut k = kernel(64);
    let root = k.root();
    let mut rng = Rng(0x1234_5678);
    let first = k.sys_endpoint_create(root).unwrap();
    let mut handles = Vec::from([(first, k.lookup(root, first).unwrap().rights)]);
    let rounds = if cfg!(miri) { 60 } else { 600 };
    for _ in 0..rounds {
        let (h, rights) = handles[rng.next() as usize % handles.len()];
        let asked = rng.next() & 0x3FF;
        match k.sys_handle_duplicate(root, h, asked, 0, 0) {
            Ok(new) => {
                let got = k.lookup(root, new).unwrap().rights;
                assert!(got.is_subset_of(rights));
                assert_eq!(u64::from(got.bits()), asked);
                handles.push((new, got));
            }
            Err(e) => assert!(matches!(e, Error::AccessDenied | Error::InvalidArgument)),
        }
    }
}

#[test]
fn only_a_receiver_or_a_manager_sets_a_tag_and_a_tagged_handle_cannot_serve() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(root).unwrap();
    let send = k.sys_handle_duplicate(root, e, SEND | DUP, 0, 0).unwrap();
    // Un simple détenteur de `SEND` ne fabrique pas d'étiquette.
    assert_eq!(
        k.sys_handle_duplicate(root, send, SEND, 7, SET_TAG),
        Err(Error::AccessDenied)
    );
    // Une étiquette sans `SET_TAG` : refusée.
    assert_eq!(
        k.sys_handle_duplicate(root, send, SEND, 7, 0),
        Err(Error::InvalidArgument)
    );
    let tagged = k
        .sys_handle_duplicate(root, e, SEND | DUP | TRANSFER, 0xABCD, SET_TAG)
        .unwrap();
    assert_eq!(k.lookup(root, tagged).unwrap().tag, 0xABCD);
    // Une poignée étiquetée n'est jamais une poignée de serveur.
    assert_eq!(
        k.sys_handle_duplicate(root, e, RECEIVE, 1, SET_TAG),
        Err(Error::AccessDenied)
    );
    // La copie garde l'étiquette ; le détenteur ne peut pas la changer.
    let copy = k.sys_handle_duplicate(root, tagged, SEND, 0, 0).unwrap();
    assert_eq!(k.lookup(root, copy).unwrap().tag, 0xABCD);
    assert_eq!(
        k.sys_handle_duplicate(root, tagged, SEND, 1, SET_TAG),
        Err(Error::AccessDenied)
    );
    // `SET_TAG` sur un autre type : `WrongType`.
    let child = k.sys_process_create(root, 4, 1, 0, 0).unwrap();
    assert_eq!(
        k.sys_handle_duplicate(root, child, DUP, 1, SET_TAG),
        Err(Error::WrongType)
    );
}

#[test]
fn handle_info_shows_the_tag_only_to_a_proven_receiver() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(root).unwrap();
    let tagged = k.sys_handle_duplicate(root, e, SEND, 42, SET_TAG).unwrap();
    let (word, size, tag) = k.sys_handle_info(root, tagged, 0).unwrap();
    assert_eq!(word & 0xFF, ObjectType::Endpoint as u64);
    assert_eq!((word >> 8) & 0xFFFF, SEND);
    assert_eq!(word & INFO_TAG_HIDDEN, INFO_TAG_HIDDEN);
    assert_eq!((size, tag), (0, 0));
    // Preuve : une poignée `RECEIVE` de la même `Endpoint`.
    let (word, _, tag) = k.sys_handle_info(root, tagged, e).unwrap();
    assert_eq!((word & INFO_TAG_HIDDEN, tag), (0, 42));
    // Une preuve d'une autre `Endpoint`, ou sans `RECEIVE` ni `MANAGE` :
    // étiquette cachée.
    let other = k.sys_endpoint_create(root).unwrap();
    assert_eq!(k.sys_handle_info(root, tagged, other).unwrap().2, 0);
    assert_eq!(k.sys_handle_info(root, tagged, tagged).unwrap().2, 0);
    assert_eq!(
        k.sys_handle_info(root, tagged, 9999),
        Err(Error::InvalidHandle)
    );
    // Hors `Endpoint` : rien de caché.
    let (word, _, _) = k.sys_handle_info(root, 1, 0).unwrap();
    assert_eq!(word & INFO_TAG_HIDDEN, 0);
}

#[test]
fn destroying_an_endpoint_held_in_two_tables_empties_both_and_refunds_everything() {
    let mut k = kernel(64);
    let root = k.root();
    let start = (k.account(root), k.machine.free_frames());
    let child = k.sys_process_create(root, 8, 1, 0, 0).unwrap();
    let child_p = k.lookup(root, child).unwrap().object;
    let e = k.sys_endpoint_create(root).unwrap();
    let there = k.copy_handle(root, e, child_p, SEND).unwrap();
    let there = u64::from(there.raw());
    check(&k, &[root, child_p]);
    k.sys_object_destroy(root, e).unwrap();
    assert_eq!(k.lookup(root, e), Err(Error::InvalidHandle));
    assert_eq!(k.lookup(child_p, there), Err(Error::InvalidHandle));
    check(&k, &[root, child_p]);
    k.sys_object_destroy(root, child).unwrap();
    assert_eq!(k.lookup(root, child), Err(Error::InvalidHandle));
    assert_eq!((k.account(root), k.machine.free_frames()), start);
}

#[test]
fn an_object_held_elsewhere_keeps_its_dead_creator_account_alive() {
    let mut k = kernel(64);
    let root = k.root();
    let start = (k.account(root), k.machine.free_frames());
    let child = k.sys_process_create(root, 8, 1, 0, 0).unwrap();
    let child_p = k.lookup(root, child).unwrap().object;
    // L'enfant crée une `Endpoint` (payée par lui) ; la racine en garde
    // une copie, puis l'enfant meurt.
    let e = k.sys_endpoint_create(child_p).unwrap();
    let here = k.copy_handle(child_p, e, root, SEND).unwrap();
    k.sys_handle_close(root, child).unwrap();
    assert!(k.flags(child_p) & FLAG_DEAD != 0);
    assert_eq!(k.account(child_p).used, 1, "la page de l'Endpoint");
    assert_eq!(k.account(root).reserved, 8);
    // La dernière poignée fermée : tout revient.
    k.sys_handle_close(root, u64::from(here.raw())).unwrap();
    assert_eq!((k.account(root), k.machine.free_frames()), start);
}

#[test]
fn process_creation_rules() {
    let mut k = kernel(64);
    let root = k.root();
    assert_eq!(
        k.sys_process_create(root, MIN_PROCESS_QUOTA - 1, 1, 0, 0),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(
        k.sys_process_create(root, 4, 4, 0, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_process_create(root, 4, 1, 0, 1),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_process_create(root, 4, 1, 9, 0),
        Err(Error::NotSupported)
    );
    assert_eq!(
        k.sys_process_create(root, 10_000, 1, 0, 0),
        Err(Error::QuotaExceeded)
    );
    let child = k.sys_process_create(root, 6, 2, 0, 0).unwrap();
    let cap = k.lookup(root, child).unwrap();
    assert_eq!(cap.rights, Rights::for_creator(ObjectType::Process));
    // Une bande plus prioritaire que la sienne : refusée.
    assert_eq!(
        k.sys_process_create(cap.object, 3, 1, 0, 0),
        Err(Error::AccessDenied)
    );
    // Sa propre table : soi à l'indice 1, compte débité de sa table.
    assert_eq!(k.lookup(cap.object, 1).unwrap().object, cap.object);
    assert_eq!(k.account(cap.object).used, 2);
    assert_eq!(k.account(root).reserved, 6);
}

#[test]
fn a_deep_chain_of_processes_dies_without_recursion() {
    let mut k = kernel(2048);
    let root = k.root();
    let start = (k.account(root), k.machine.free_frames());
    let depth = if cfg!(miri) { 20 } else { 300 };
    let first = k.sys_process_create(root, 4 * depth + 8, 1, 0, 0).unwrap();
    let mut p = k.lookup(root, first).unwrap().object;
    for d in 1..depth {
        let h = k
            .sys_process_create(p, 4 * (depth - d) + 4, 1, 0, 0)
            .unwrap();
        p = k.lookup(p, h).unwrap().object;
    }
    k.sys_handle_close(root, first).unwrap();
    assert_eq!((k.account(root), k.machine.free_frames()), start);
}

#[test]
fn the_table_is_full_at_32767_handles() {
    if cfg!(miri) {
        return; // 32 767 insertions : trop long sous Miri.
    }
    let mut k = kernel(1024);
    let root = k.root();
    let e = k.sys_endpoint_create(root).unwrap();
    let mut last = Ok(0);
    let mut n = 2; // indice 1 : soi ; indice 2 : `e`.
    while last.is_ok() {
        last = k.sys_handle_duplicate(root, e, SEND, 0, 0);
        n += 1;
    }
    assert_eq!(last, Err(Error::TableFull));
    assert_eq!(n - 1, 32_767);
    // Destruction : chaque poignée vidée, chaque case libre à nouveau.
    k.sys_object_destroy(root, e).unwrap();
    assert!(k.sys_endpoint_create(root).is_ok());
}

#[test]
fn random_handle_operations_keep_every_list_consistent() {
    let seeds: u64 = if cfg!(miri) { 1 } else { 12 };
    for seed in 1..=seeds {
        let mut k = kernel(512);
        let root = k.root();
        let start = (k.account(root), k.machine.free_frames());
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut procs = Vec::from([root]);
        // Processus créés et leur poignée chez la racine : un processus
        // n'est suivi que tant que cette poignée le désigne encore (son
        // objet peut être rendu, puis réutilisé, après sa mort).
        let mut owned: Vec<(u64, u64)> = Vec::new();
        let steps = if cfg!(miri) { 120 } else { 800 };
        for _ in 0..steps {
            let p = procs[rng.next() as usize % procs.len()];
            if k.flags(p) & FLAG_DEAD != 0 {
                continue;
            }
            let top = k.r(p + P_NEXT_INDEX);
            let any = 1 + rng.next() % top;
            let any = match k.slot_of(p, any) {
                Some(s) => (k.r(s + S_GEN) & 0xFFFF_FFFF) << 15 | any,
                None => any,
            };
            match rng.next() % 6 {
                0 => {
                    let _ = k.sys_endpoint_create(p);
                }
                1 => {
                    let _ = k.sys_handle_duplicate(p, any, rng.next() & 0x3FF, 0, 0);
                }
                2 => {
                    let _ = k.sys_handle_close(p, any);
                }
                3 => {
                    let _ = k.sys_object_destroy(p, any);
                }
                4 => {
                    let to = procs[rng.next() as usize % procs.len()];
                    if k.flags(to) & FLAG_DEAD == 0 {
                        let _ = k.copy_handle(p, any, to, rng.next() & 0x3FF);
                    }
                }
                _ => {
                    if let Ok(h) = k.sys_process_create(root, 8, 1, 0, 0) {
                        let q = k.lookup(root, h).unwrap().object;
                        procs.push(q);
                        owned.push((q, h));
                    }
                }
            }
            owned.retain(|&(q, h)| {
                k.lookup(root, h).map(|c| c.object) == Ok(q) && k.flags(q) & FLAG_DEAD == 0
            });
            procs = core::iter::once(root)
                .chain(owned.iter().map(|&(q, _)| q))
                .collect();
            check(&k, &procs);
        }
        // Tout fermer : la racine retrouve son compte et les trames.
        for (_, h) in owned {
            let _ = k.sys_object_destroy(root, h);
        }
        for index in 2..k.r(root + P_NEXT_INDEX) {
            let slot = k.slot_of(root, index).unwrap();
            if k.r(slot + S_OBJECT) != 0 {
                k.remove_slot(slot);
            }
        }
        k.drain();
        let a = k.account(root);
        assert_eq!(
            (a.reserved, k.machine.free_frames() as u64 + a.used),
            (start.0.reserved, start.1 as u64 + start.0.used)
        );
    }
}

// ---- Mémoire (jalon 1.4, tâche 4) ----

const READ: u64 = Rights::READ.bits() as u64;
const WRITE: u64 = Rights::WRITE.bits() as u64;
const MAP: u64 = Rights::MAP.bits() as u64;
const DMA: u64 = Rights::DMA.bits() as u64;
const ARENA: u64 = 0x100_0000;
const ARENA_PAGES: u64 = 4096;

/// Noyau avec une arène DMA déclarée à l'indice 3 de la racine.
fn kernel_with_arena(frames: usize) -> Kernel<SimMachine> {
    let mut k = kernel(frames);
    k.machine.add_ram(ARENA, ARENA + ARENA_PAGES * PAGE);
    k.install_arena(ARENA, ARENA_PAGES).unwrap();
    k
}

#[test]
fn memory_create_charges_pages_and_nodes_up_front_and_refunds_them() {
    let mut k = kernel(1024);
    let root = k.root();
    let start = (k.account(root), k.machine.free_frames());
    let used = k.account(root).used;
    // 600 pages : 600 + 3 nœuds promis, plus une page de slab.
    let m = k.sys_memory_create(root, 600, 0, 0).unwrap();
    assert_eq!(k.account(root).used, used + 600 + 3 + 1);
    // Rien n'est pris tant que rien n'est touché.
    assert_eq!(k.machine.free_frames(), start.1 - 1);
    let (word, size, _) = k.sys_handle_info(root, m, 0).unwrap();
    assert_eq!((word & 0xFF, size), (ObjectType::Memory as u64, 600 * PAGE));
    let cap = k.lookup(root, m).unwrap();
    assert_eq!(cap.rights, Rights::for_creator(ObjectType::Memory));
    // Pages prises (comme le fera la faute de page), puis tout rendu.
    for i in [0, 599, 300] {
        k.back_page(cap.object, i).unwrap();
    }
    k.sys_handle_close(root, m).unwrap();
    assert_eq!((k.account(root), k.machine.free_frames()), start);
}

#[test]
fn memory_create_refuses_bad_sizes_flags_and_a_foreign_account_without_manage() {
    let mut k = kernel(256);
    let root = k.root();
    assert_eq!(
        k.sys_memory_create(root, 0, 0, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_create(root, (1 << 24) + 1, 0, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_create(root, 1, 1, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_create(root, 1 << 24, 0, 0),
        Err(Error::QuotaExceeded)
    );
    let child = k.sys_process_create(root, 16, 1, 0, 0).unwrap();
    let cp = k.lookup(root, child).unwrap().object;
    // Payée par l'enfant, sur désignation de la racine (`MANAGE`).
    let m = k.sys_memory_create(root, 4, 0, child).unwrap();
    assert_eq!(k.account(cp).used, 2 + 4 + 1 + 1);
    k.sys_handle_close(root, m).unwrap();
    assert_eq!(k.account(cp).used, 2);
    // Sans `MANAGE` sur le compte désigné : refusé.
    let weak = k
        .sys_handle_duplicate(root, child, DUP | READ, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_create(root, 4, 0, weak),
        Err(Error::AccessDenied)
    );
    // Le compte désigné doit être un processus.
    let e = k.sys_endpoint_create(root).unwrap();
    assert_eq!(k.sys_memory_create(root, 4, 0, e), Err(Error::WrongType));
}

#[test]
fn the_quota_of_a_process_is_exhausted_by_memory_create() {
    let mut k = kernel(512);
    let root = k.root();
    let child = k.sys_process_create(root, 64, 1, 0, 0).unwrap();
    let cp = k.lookup(root, child).unwrap().object;
    let mut made = 0;
    loop {
        match k.sys_memory_create(cp, 8, 0, 0) {
            Ok(_) => made += 1,
            Err(e) => {
                assert_eq!(e, Error::QuotaExceeded);
                break;
            }
        }
    }
    assert!(made >= 5);
    let a = k.account(cp);
    assert!(a.free() < 8 + 1 + 1);
}

#[test]
fn a_window_shares_the_frames_of_its_source_and_keeps_it_alive() {
    let mut k = kernel(256);
    let root = k.root();
    let start = (k.account(root), k.machine.free_frames());
    let m = k.sys_memory_create(root, 16, 0, 0).unwrap();
    let src = k.lookup(root, m).unwrap().object;
    let f = k.back_page(src, 5).unwrap();
    let w = k
        .sys_memory_derive(root, m, 4, 4, READ | MAP | DUP, 0)
        .unwrap();
    let wo = k.lookup(root, w).unwrap().object;
    assert_eq!(k.back_page(wo, 1).unwrap(), f, "page 5 de la source");
    // Fenêtre d'une fenêtre : rapportée à la source.
    let ww = k.sys_memory_derive(root, w, 1, 2, READ, 0).unwrap();
    let wwo = k.lookup(root, ww).unwrap().object;
    assert_eq!(k.back_page(wwo, 0).unwrap(), f);
    assert_eq!(k.sys_handle_info(root, ww, 0).unwrap().1, 2 * PAGE);
    // La source fermée vit tant qu'une fenêtre la tient.
    k.sys_handle_close(root, m).unwrap();
    assert_eq!(k.back_page(wwo, 0).unwrap(), f);
    k.sys_handle_close(root, w).unwrap();
    k.sys_handle_close(root, ww).unwrap();
    assert_eq!((k.account(root), k.machine.free_frames()), start);
}

#[test]
fn memory_derive_checks_range_rights_and_cache() {
    let mut k = kernel(256);
    let root = k.root();
    let m = k.sys_memory_create(root, 16, 0, 0).unwrap();
    assert_eq!(
        k.sys_memory_derive(root, m, 15, 2, READ, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_derive(root, m, 0, 0, READ, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_derive(root, m, u64::MAX, 2, READ, 0),
        Err(Error::InvalidArgument)
    );
    // `WC` hors d'une mémoire de périphérique.
    assert_eq!(
        k.sys_memory_derive(root, m, 0, 1, READ, 1),
        Err(Error::InvalidArgument)
    );
    // Droits : jamais plus que la source ; `DMA` jamais ajouté.
    let ro = k.sys_memory_derive(root, m, 0, 4, READ | DUP, 0).unwrap();
    assert_eq!(
        k.sys_memory_derive(root, ro, 0, 1, READ | WRITE, 0),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_memory_derive(root, m, 0, 1, READ | DMA, 0),
        Err(Error::AccessDenied)
    );
    // Sans `DUPLICATE` : refusé.
    let bare = k.sys_memory_derive(root, m, 0, 4, READ, 0).unwrap();
    assert_eq!(
        k.sys_memory_derive(root, bare, 0, 1, READ, 0),
        Err(Error::AccessDenied)
    );
    // Pas une `Memory` : `WrongType`.
    let e = k.sys_endpoint_create(root).unwrap();
    assert_eq!(
        k.sys_memory_derive(root, e, 0, 1, 0, 0),
        Err(Error::WrongType)
    );
}

#[test]
fn the_arena_keeps_dma_only_when_asked_and_present_and_memory_physical_requires_it() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let arena = u64::from(silex_abi::INIT_DMA_ARENA);
    let cap = k.lookup(root, arena).unwrap();
    assert!(cap.rights.contains(Rights::DMA));
    assert!(!cap.rights.contains(Rights::EXECUTE));
    assert_eq!(k.sys_memory_physical(root, arena), Ok(ARENA));
    // Dérivée avec `DMA` : adresse décalée.
    let d = k
        .sys_memory_derive(root, arena, 16, 8, READ | WRITE | DMA | DUP, 0)
        .unwrap();
    assert_eq!(k.sys_memory_physical(root, d), Ok(ARENA + 16 * PAGE));
    // Dérivée sans `DMA` : `memory_physical` refusé, et `DMA` ne revient
    // jamais par une dérivation suivante.
    let plain = k.sys_memory_derive(root, d, 0, 4, READ | DUP, 0).unwrap();
    assert_eq!(k.sys_memory_physical(root, plain), Err(Error::AccessDenied));
    assert_eq!(
        k.sys_memory_derive(root, plain, 0, 1, READ | DMA, 0),
        Err(Error::AccessDenied)
    );
    // Une mémoire anonyme n'a jamais `DMA`.
    let m = k.sys_memory_create(root, 1, 0, 0).unwrap();
    assert_eq!(k.sys_memory_physical(root, m), Err(Error::AccessDenied));
    // L'arène survit à la destruction de ses poignées (tenue par le noyau).
    k.sys_object_destroy(root, arena).unwrap();
    assert_eq!(k.sys_memory_physical(root, d), Ok(ARENA + 16 * PAGE));
}

/// Suite aléatoire de dérivations : aucun ensemble de droits ne grandit,
/// `DMA` n'apparaît jamais là où la source ne l'avait pas.
#[test]
fn no_sequence_of_derivations_adds_a_right_or_dma() {
    let mut k = kernel_with_arena(512);
    let root = k.root();
    let mut rng = Rng(0xD1A);
    let m = k.sys_memory_create(root, 64, 0, 0).unwrap();
    let mut handles = Vec::from([m, u64::from(silex_abi::INIT_DMA_ARENA)]);
    let rounds = if cfg!(miri) { 40 } else { 400 };
    for _ in 0..rounds {
        let h = handles[rng.next() as usize % handles.len()];
        let src = k.lookup(root, h).unwrap();
        let pages = k.sys_handle_info(root, h, 0).unwrap().1 / PAGE;
        let off = rng.next() % pages;
        let n = 1 + rng.next() % (pages - off);
        if let Ok(new) = k.sys_memory_derive(root, h, off, n, rng.next() & 0x3FF, 0) {
            let got = k.lookup(root, new).unwrap().rights;
            assert!(got.is_subset_of(src.rights));
            handles.push(new);
        }
    }
}
