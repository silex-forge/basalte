//! Constats de l'audit indépendant du 24 décembre 2026 (0.36.0) : chacun
//! reproduit ici avant d'être corrigé.

use std::format;
use std::string::String;

use super::*;

/// Profondeur maximale de l'arbre des processus sous la racine (B1).
const DEPTH: u64 = 16;

/// Témoin : un enfant de la racine tué, puis servi par `serve_tick` seul
/// (aucun cœur au repos) jusqu'à `PROCESS_DEAD` ; rend les battements.
fn witness_ticks(k: &mut Kernel<TestMachine>, start: u64) -> u64 {
    let root = k.root();
    let min = k.min_process_quota();
    let w = k.sys_process_create(&root, min, 1, 0, 0).unwrap();
    let wp = k.process_of(&root, w).unwrap();
    k.sys_process_kill(&root, w).unwrap();
    let mut ticks = 0;
    while k.state(wp.0) != PROCESS_DEAD {
        ticks += 1;
        k.served_at_tick(0, start + ticks);
        assert!(ticks < 1_000_000, "témoin jamais mort");
    }
    ticks
}

/// Battements du témoin seul, sur un noyau neuf.
fn alone() -> u64 {
    let mut k = kernel(1024);
    witness_ticks(&mut k, 0)
}

/// Borne de la note de conception : le témoin, enfant de la racine, a un
/// client de plus au niveau de la racine (le sous-arbre hostile), et
/// partage avec les autres genres ; quatre fois son délai seul suffit.
fn assert_not_delayed(behind: u64, what: &str) {
    let what = String::from(what);
    let alone = alone();
    assert!(
        behind <= 4 * alone + 4,
        "seul : {alone} battements ; {what} : {behind}"
    );
}

/// Tout ce qui reste démonté, puis la liste vide.
fn drain_all(k: &mut Kernel<TestMachine>) {
    let mut n = 0;
    while k.reap(0, REAP_STEP) {
        n += 1;
        assert!(n < 10_000_000, "démontage sans fin");
    }
}

/// Mots lus et écrits pour démonter un processus de profondeur `depth` qui
/// tient `handles` poignées : par le tourniquet, puis le même démontage
/// d'un trait, sans aucun rangement (référence).
fn teardown_cost(depth: u64, handles: u64) -> (u64, u64) {
    let cost = |through_the_queue: bool| {
        let mut k = kernel(4096);
        widen_root(&mut k, 1 << 20);
        let mut chain = std::vec![k.root()];
        let mut h = 0;
        for d in 1..=depth {
            let owner = chain.last().unwrap();
            let quota = (DEPTH - d + 1) * 256;
            h = k.sys_process_create(owner, quota, 1, 0, 0).unwrap();
            let p = k.process_of(owner, h).unwrap();
            chain.push(p);
        }
        let owner = &chain[depth as usize - 1];
        let ep = k.sys_endpoint_create(owner).unwrap();
        for _ in 0..handles {
            k.sys_process_grant(owner, h, ep, SEND).unwrap();
        }
        let p = chain[depth as usize].0;
        let start = k.machine.accesses.get();
        if through_the_queue {
            k.sys_process_kill(owner, h).unwrap();
            drain_all(&mut k);
        } else {
            k.mark_dying(p, basalte_abi::CAUSE_KILLED, 0);
            k.reap_now(p);
            k.reap(0, 1);
        }
        let spent = k.machine.accesses.get() - start;
        assert_eq!(k.state(p), PROCESS_DEAD);
        spent
    };
    (cost(true), cost(false))
}

/// Le tourniquet ne coûte pas plus que le travail qu'il range, quelle que
/// soit la profondeur du mourant. La première rédaction de la 0.36.0
/// redescendait l'arbre à chaque unité : de 2,4 à 63 fois le travail nu.
#[test]
fn the_cost_of_a_teardown_is_that_of_its_units() {
    let sizes: &[u64] = if cfg!(miri) { &[16] } else { &[16, 256, 4096] };
    for depth in [1, DEPTH] {
        for &handles in sizes {
            let (queued, bare) = teardown_cost(depth, handles);
            assert!(
                queued <= 2 * bare,
                "profondeur {depth}, {handles} poignées : {queued} accès, {bare} sans rangement"
            );
        }
    }
}

/// B1 : la liste de démontage est unique et servie à 64 unités par
/// battement ; un processus qui crée et tue des enfants vides en boucle
/// faisait attendre la mort d'un tiers derrière tout son arriéré (environ
/// 776 unités par enfant vide).
#[test]
fn a_backlog_of_killed_children_does_not_delay_the_death_of_another() {
    let backlog = if cfg!(miri) { 24 } else { 200 };
    let mut k = kernel(8192);
    let root = k.root();
    let a = k.sys_process_create(&root, 4096, 1, 0, 0).unwrap();
    let a_ref = k.process_of(&root, a).unwrap();
    let min = k.min_process_quota();
    for _ in 0..backlog {
        let kid = k.sys_process_create(&a_ref, min, 1, 0, 0).unwrap();
        k.sys_process_kill(&a_ref, kid).unwrap();
    }
    let behind = witness_ticks(&mut k, 0);
    assert_not_delayed(behind, &format!("derrière {backlog} enfants tués"));
    drain_all(&mut k);
    check(&k, &[&root, &a_ref]);
}

/// B1 : un arbre entier tué d'un coup (2 000 processus) ne fait pas
/// attendre la mort d'un autre enfant de la racine.
#[test]
fn a_whole_tree_killed_at_once_does_not_delay_the_death_of_another() {
    let (kids, grandkids) = if cfg!(miri) { (4, 4) } else { (40, 50) };
    let mut k = kernel(16384);
    widen_root(&mut k, 1 << 20);
    let root = k.root();
    let min = k.min_process_quota();
    let per_kid = (grandkids + 2) * (min + 2);
    let t = k
        .sys_process_create(&root, kids * (per_kid + 2) + 64, 1, 0, 0)
        .unwrap();
    let t_ref = k.process_of(&root, t).unwrap();
    let mut all = Vec::new();
    for _ in 0..kids {
        let c = k.sys_process_create(&t_ref, per_kid, 1, 0, 0).unwrap();
        let c_ref = k.process_of(&t_ref, c).unwrap();
        for _ in 0..grandkids {
            let g = k.sys_process_create(&c_ref, min, 1, 0, 0).unwrap();
            let g_ref = k.process_of(&c_ref, g).unwrap();
            all.push(g_ref.0);
        }
        all.push(c_ref.0);
    }
    k.sys_process_kill(&root, t).unwrap();
    // Tout l'arbre mourant avant le témoin : la mort se propage d'un
    // enfant par unité ; servie jusqu'à ce que chacun soit rangé.
    let mut tick = 0;
    while all.iter().any(|&p| k.state(p) < PROCESS_DYING) {
        tick += 1;
        k.served_at_tick(0, tick);
        assert!(tick < 1_000_000);
    }
    let behind = witness_ticks(&mut k, tick);
    assert_not_delayed(
        behind,
        &format!("derrière un arbre de {} tué", kids * (grandkids + 1) + 1),
    );
    drain_all(&mut k);
    check(&k, &[&root]);
}

/// B1 : des enfants vivants qui tuent chacun leurs propres enfants (ce
/// qui contournerait un regroupement à un seul niveau) ne font pas
/// attendre la mort d'un autre enfant de la racine.
#[test]
fn living_children_that_each_kill_their_own_do_not_delay_another() {
    let (kids, killed) = if cfg!(miri) { (4, 4) } else { (40, 20) };
    let mut k = kernel(16384);
    widen_root(&mut k, 1 << 20);
    let root = k.root();
    let min = k.min_process_quota();
    let per_kid = (killed + 2) * (min + 2);
    let a = k
        .sys_process_create(&root, kids * (per_kid + 2) + 64, 1, 0, 0)
        .unwrap();
    let a_ref = k.process_of(&root, a).unwrap();
    let mut refs = Vec::new();
    for _ in 0..kids {
        let c = k.sys_process_create(&a_ref, per_kid, 1, 0, 0).unwrap();
        refs.push(k.process_of(&a_ref, c).unwrap());
    }
    for c_ref in &refs {
        for _ in 0..killed {
            let g = k.sys_process_create(c_ref, min, 1, 0, 0).unwrap();
            k.sys_process_kill(c_ref, g).unwrap();
        }
    }
    let behind = witness_ticks(&mut k, 0);
    assert_not_delayed(
        behind,
        &format!("derrière {kids} enfants vivants qui en ont tué {killed} chacun"),
    );
    drain_all(&mut k);
    let mut all = Vec::from([&root, &a_ref]);
    all.extend(refs.iter());
    check(&k, &all);
}

/// B1 : l'arbre est borné en profondeur (la descente du tourniquet en
/// dépend) ; une chaîne de la profondeur maximale, tuée par le haut, est
/// démontée entière, et la création d'un niveau de plus est refusée.
#[test]
fn the_tree_depth_is_bounded_and_a_deepest_chain_is_torn_down() {
    let mut k = kernel(4096);
    let root = k.root();
    let min = k.min_process_quota();
    let mut chain = Vec::new();
    let mut parent = ProcessRef(root.0);
    for depth in 1..=DEPTH {
        let quota = (DEPTH - depth + 1) * (min + 4);
        let h = k.sys_process_create(&parent, quota, 1, 0, 0).unwrap();
        let c = k.process_of(&parent, h).unwrap();
        parent = ProcessRef(c.0);
        chain.push((h, c));
    }
    assert_eq!(
        k.sys_process_create(&parent, min, 1, 0, 0),
        Err(Error::QuotaExceeded),
        "un niveau de plus que {DEPTH}"
    );
    k.sys_process_kill(&root, chain[0].0).unwrap();
    let behind = witness_ticks(&mut k, 0);
    assert_not_delayed(behind, "derrière une chaîne de profondeur maximale");
    drain_all(&mut k);
    for (_, c) in &chain {
        assert_eq!(k.state(c.0), PROCESS_DEAD);
    }
    check(&k, &[&root]);
}

/// B1 : un ancêtre vivant meurt pendant que ses descendants mourants sont
/// en file ; ses enfants sont rattachés à la racine en cours de route.
/// Chacun est démonté une fois, aucun n'est perdu.
#[test]
fn an_ancestor_dying_while_its_dying_descendants_wait_loses_none() {
    let mut k = kernel(8192);
    let root = k.root();
    let min = k.min_process_quota();
    let a = k.sys_process_create(&root, 2048, 1, 0, 0).unwrap();
    let a_ref = k.process_of(&root, a).unwrap();
    let mut dying = Vec::new();
    let mut living = Vec::new();
    for i in 0..12 {
        let c = k.sys_process_create(&a_ref, 4 * min, 1, 0, 0).unwrap();
        let c_ref = k.process_of(&a_ref, c).unwrap();
        let g = k.sys_process_create(&c_ref, min, 1, 0, 0).unwrap();
        let g_ref = k.process_of(&c_ref, g).unwrap();
        if i % 2 == 0 {
            k.sys_process_kill(&a_ref, c).unwrap();
            dying.push(c_ref);
        } else {
            k.sys_process_kill(&c_ref, g).unwrap();
            living.push(c_ref);
        }
        dying.push(g_ref);
    }
    // Quelques pas : des démontages à mi-chemin.
    for t in 0..3 {
        k.served_at_tick(0, t);
    }
    k.sys_process_kill(&root, a).unwrap();
    let behind = witness_ticks(&mut k, 10);
    assert_not_delayed(behind, "derrière un ancêtre mort sur ses mourants");
    drain_all(&mut k);
    assert_eq!(k.state(a_ref.0), PROCESS_DEAD);
    for p in dying.iter().chain(living.iter()) {
        assert_eq!(k.state(p.0), PROCESS_DEAD, "{p:?}");
    }
    assert_eq!(k.finish_refusals(), 0);
    check(&k, &[&root]);
}

/// B1 : arbres au hasard, morts au hasard mêlées au service ; aucun
/// mourant perdu (tous morts à la fin), invariants du noyau tenus en
/// route, et un témoin tué en dernier n'attend pas l'arriéré.
#[test]
fn random_trees_and_deaths_lose_no_one_and_keep_the_bound() {
    let seeds = if cfg!(miri) { 2 } else { 40 };
    for seed in 0..seeds {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (seed + 1));
        let mut k = kernel(8192);
        widen_root(&mut k, 1 << 20);
        let root = k.root();
        let min = k.min_process_quota();
        // (parent, poignée chez le parent, processus, profondeur)
        let mut nodes: Vec<(u64, u64, u64, u64)> = Vec::new();
        let target = if cfg!(miri) { 12 } else { 120 };
        while nodes.len() < target {
            let pick = rng.next() as usize % (nodes.len() + 1);
            let (parent, depth) = if pick == nodes.len() {
                (root.0, 0)
            } else {
                (nodes[pick].2, nodes[pick].3)
            };
            if depth >= 6 || parent != root.0 && k.state(parent) >= PROCESS_DYING {
                continue;
            }
            let quota = min + 40 * (6 - depth) * (min + 2);
            let Ok(h) = k.sys_process_create(&ProcessRef(parent), quota, 1, 0, 0) else {
                continue;
            };
            let c = k.process_of(&ProcessRef(parent), h).unwrap();
            // Référence gardée : l'état reste lisible après la mort.
            nodes.push((parent, h, c.0, depth + 1));
        }
        for step in 0..(8 * target) {
            let (parent, h, c, depth) = nodes[rng.next() as usize % nodes.len()];
            let alive = |k: &Kernel<TestMachine>, p: u64| k.state(p) < PROCESS_DYING;
            if rng.next().is_multiple_of(8) {
                if alive(&k, c) && (parent == root.0 || alive(&k, parent)) {
                    let _ = k.sys_process_kill(&ProcessRef(parent), h);
                }
            } else if alive(&k, c) && depth < 6 {
                // Un vivant crée un enfant vide et le tue aussitôt.
                if let Ok(g) = k.sys_process_create(&ProcessRef(c), min, 1, 0, 0) {
                    let g_ref = k.process_of(&ProcessRef(c), g).unwrap();
                    k.sys_process_kill(&ProcessRef(c), g).unwrap();
                    nodes.push((c, g, g_ref.0, depth + 1));
                }
            }
            for _ in 0..(rng.next() % 3) {
                k.served_at_tick(0, step as u64);
            }
        }
        // Borne de la note de conception pour un enfant de la racine : au
        // plus m + 1 clients à la racine (m actifs, plus le témoin), donc
        // (m + 1) fois son travail, et le partage avec les autres genres.
        // m compté sur le modèle de l'essai, pas sur le noyau : les enfants
        // de la racine dont le sous-arbre de créateurs a un mourant.
        let mut top = BTreeSet::new();
        for &(_, _, c, _) in &nodes {
            if k.state(c) == PROCESS_DYING {
                let mut x = c;
                while let Some(&(parent, ..)) = nodes.iter().find(|n| n.2 == x) {
                    if parent == root.0 {
                        break;
                    }
                    x = parent;
                }
                top.insert(x);
            }
        }
        let m = top.len() as u64;
        let behind = witness_ticks(&mut k, 1 << 20);
        let alone = alone();
        assert!(
            behind <= 4 * (m + 1) * alone + 4,
            "graine {seed} : seul {alone}, {m} clients à la racine, {behind}"
        );
        // Tout ce qui reste vivant tué par la racine, puis tout démonté.
        for &(parent, h, c, _) in &nodes {
            if parent == root.0 && k.state(c) < PROCESS_DYING {
                k.sys_process_kill(&root, h).unwrap();
            }
        }
        drain_all(&mut k);
        for &(_, _, c, _) in &nodes {
            assert_eq!(k.state(c), PROCESS_DEAD, "graine {seed}");
        }
        check(&k, &[&root]);
    }
}

/// B1, (3) de la décision : depuis la 0.35.0, un mourant rend aussitôt son
/// quota inemployé ; un parent qui recrée en boucle sans laisser le temps
/// au démontage ne dépasse jamais sa limite : ce que tiennent ses enfants
/// mourants lui reste débité, et `process_create` finit par `QuotaExceeded`.
#[test]
fn recreating_faster_than_teardown_stops_at_the_parents_limit() {
    let mut k = kernel(4096);
    let root = k.root();
    let min = k.min_process_quota();
    let limit = 64 * min;
    let a = k.sys_process_create(&root, limit, 1, 0, 0).unwrap();
    let a_ref = k.process_of(&root, a).unwrap();
    let before = k.machine.free_frames() as u64;
    let mut made = 0;
    loop {
        match k.sys_process_create(&a_ref, min, 1, 0, 0) {
            Ok(kid) => {
                k.sys_process_kill(&a_ref, kid).unwrap();
                made += 1;
            }
            Err(e) => {
                assert_eq!(e, Error::QuotaExceeded);
                break;
            }
        }
        assert!(made < 10_000, "recréation sans fin");
        let a = k.account_of(a_ref.0);
        assert!(a.used + a.reserved <= a.limit);
    }
    assert!(before - k.machine.free_frames() as u64 <= limit + 8);
    drain_all(&mut k);
    check(&k, &[&root, &a_ref]);
}

/// Un enfant de la racine qui tient la racine de l'arène, comme un service
/// dont le manifeste déclare `dma` : (processus, poignée de l'arène).
fn arena_holder(k: &mut Kernel<TestMachine>) -> (ProcessRef, u64) {
    let root = k.root();
    let child = k.sys_process_create(&root, 256, 1, 0, 0).unwrap();
    let arena = u64::from(basalte_abi::INIT_DMA_ARENA);
    let h = k
        .sys_process_grant(&root, child, arena, READ | WRITE | MAP | DMA | DUP)
        .unwrap();
    (k.process_of(&root, child).unwrap(), h)
}

/// Motif posé au début de la page `page` de l'arène, par la machine.
const PATTERN: u64 = 0x5117_EC5E_C2E7_0001;

/// D-1 : une plage de l'arène DMA tenue par un pilote ne se redérive pas
/// de la racine : un second détenteur la remettait à zéro et la lisait.
/// Rendue (sa dernière poignée fermée), elle repart, vidée.
#[test]
fn a_range_of_the_dma_arena_has_one_holder_at_a_time() {
    let mut k = kernel_with_arena(2048);
    let (a, arena_a) = arena_holder(&mut k);
    let (b, arena_b) = arena_holder(&mut k);
    let rw = READ | WRITE | MAP | DMA;
    let held = k.sys_memory_derive(&a, arena_a, 5, 2, rw, 0).unwrap();
    k.machine.write(ARENA + 5 * PAGE, PATTERN);
    for (first, pages) in [(5, 2), (6, 1), (0, ARENA_PAGES), (4, 2), (6, 10)] {
        assert_eq!(
            k.sys_memory_derive(&b, arena_b, first, pages, rw, 0),
            Err(Error::Busy),
            "pages {first} et {pages} de plus"
        );
        assert_eq!(k.machine.read(ARENA + 5 * PAGE), PATTERN, "vidée sous A");
    }
    // Ses voisines restent à prendre, et un refus ne prend rien.
    let before = k.sys_memory_derive(&b, arena_b, 4, 1, rw, 0).unwrap();
    let after = k.sys_memory_derive(&b, arena_b, 7, 9, rw, 0).unwrap();
    k.sys_handle_close(&a, held).unwrap();
    assert_eq!(k.machine.read(ARENA + 5 * PAGE), PATTERN);
    let next = k.sys_memory_derive(&b, arena_b, 5, 2, rw, 0).unwrap();
    assert_eq!(k.machine.read(ARENA + 5 * PAGE), 0, "rien du précédent");
    for h in [before, after, next] {
        k.sys_handle_close(&b, h).unwrap();
    }
    let all = k
        .sys_memory_derive(&b, arena_b, 0, ARENA_PAGES, rw, 0)
        .unwrap();
    k.sys_handle_close(&b, all).unwrap();
}

/// D-1 : une dérivée de dérivée garde la plage prise après la fermeture de
/// la première.
#[test]
fn a_part_of_a_dma_range_keeps_the_range_held() {
    let mut k = kernel_with_arena(2048);
    let (a, arena) = arena_holder(&mut k);
    let rw = READ | WRITE | MAP | DMA;
    let whole = k.sys_memory_derive(&a, arena, 8, 4, rw | DUP, 0).unwrap();
    let part = k.sys_memory_derive(&a, whole, 1, 1, rw | DUP, 0).unwrap();
    let part_of_part = k.sys_memory_derive(&a, part, 0, 1, rw, 0).unwrap();
    k.sys_handle_close(&a, whole).unwrap();
    k.sys_handle_close(&a, part).unwrap();
    assert_eq!(
        k.sys_memory_derive(&a, arena, 9, 1, rw, 0),
        Err(Error::Busy)
    );
    k.sys_handle_close(&a, part_of_part).unwrap();
    k.sys_memory_derive(&a, arena, 8, 4, rw, 0).unwrap();
}

/// D-1 : la racine de l'arène ne se projette pas : elle montrerait les
/// tampons de tous les pilotes.
#[test]
fn the_root_of_the_dma_arena_is_not_mapped() {
    let mut k = kernel_with_arena(2048);
    let (a, arena) = arena_holder(&mut k);
    let me = u64::from(basalte_abi::INIT_SELF);
    let _held = k
        .sys_memory_derive(&a, arena, 5, 1, READ | WRITE | MAP, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_map(&a, me, arena, VA, 5, 1, R | W),
        Err(Error::AccessDenied)
    );
}

/// B2 : des ouvertures et fermetures sans nombre ne vident pas une table
/// pour toujours. Toutes les cases à la génération maximale (2³²
/// fermetures), les plus anciennement retirées resservent, une à une.
#[test]
fn a_worn_out_table_serves_again_from_its_oldest_slots() {
    let mut k = kernel(64);
    let root = k.root();
    let worn: Vec<u64> = (0..3)
        .map(|_| k.sys_notification_create(&root).unwrap())
        .collect();
    for &h in &worn {
        let slot = k.slot_of(root.0, h).unwrap();
        k.w(slot + S_GEN, h << 32 | u64::from(MAX_GENERATION));
        k.sys_handle_close(&root, h | u64::from(MAX_GENERATION) << 15)
            .unwrap();
    }
    // Neuve d'abord : aucune valeur ne revient tant qu'il en reste.
    let fresh = k.sys_notification_create(&root).unwrap();
    assert!(!worn.contains(&(fresh & 0x7FFF)));
    let index = k.r(root.0 + P_NEXT_INDEX);
    k.w(
        root.0 + P_NEXT_INDEX,
        u64::from(basalte_abi::MAX_HANDLE_INDEX) + 1,
    );
    for &h in &worn {
        assert_eq!(k.sys_notification_create(&root), Ok(h), "génération 0");
        assert!(k.sys_handle_info(&root, h, 0).is_ok());
    }
    assert_eq!(k.sys_notification_create(&root), Err(Error::TableFull));
    k.sys_handle_close(&root, worn[1]).unwrap();
    assert_eq!(k.sys_notification_create(&root), Ok(worn[1] | 1 << 15));
    k.w(root.0 + P_NEXT_INDEX, index);
    check(&k, &[&root]);
}

/// B3 : `process_kill` d'un enfant déjà mort tue la descendance qui lui a
/// survécu, à toute profondeur, et rend toute la réserve.
#[test]
fn killing_a_dead_child_ends_the_descendants_it_left_behind() {
    let mut k = kernel(1024);
    let root = k.root();
    let before = k.account(&root);
    // Démarrés : la mort d'un créateur, qui ferme sa seule poignée sur eux,
    // ne les tue pas.
    let (c, cp) = started_child(&mut k, &root, 300);
    let (_, dp) = started_child(&mut k, &cp, 200);
    let orphans: Vec<_> = (0..3)
        .map(|_| {
            let e = k.sys_process_create(&dp, 20, 1, 0, 0).unwrap();
            let spec = spec(VA, VA + 16 * PAGE);
            let (_, t) = k.sys_thread_create(&dp, e, &spec, 64).unwrap();
            k.put_thread(t);
            k.sys_process_start(&dp, 0, e).unwrap();
            k.process_of(&dp, e).unwrap()
        })
        .collect();
    for p in [dp, cp] {
        k.start_dying(p.0, CAUSE_EXITED, 0);
        k.put(p);
        settle(&mut k);
    }
    assert!(orphans.iter().all(|e| k.state(e.0) == PROCESS_RUNNING));
    for e in orphans {
        k.put(e);
    }
    assert!(k.account(&root).free() < before.free(), "E tient encore");
    k.sys_process_kill(&root, c).unwrap();
    settle(&mut k);
    k.sys_handle_close(&root, c).unwrap();
    assert_eq!(k.account(&root).reserved, before.reserved);
    check(&k, &[&root]);
}

/// B4 : le détenteur d'une copie de l'heure, de l'arrêt ou d'une racine ne
/// la retire pas aux autres.
#[test]
fn an_object_installed_by_the_kernel_is_never_destroyed() {
    let mut k = kernel_with_arena(2048);
    k.install_wall_clock().unwrap();
    k.install_power().unwrap();
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    for (index, rights) in [
        (basalte_abi::INIT_CLOCK, MANAGE_BITS),
        (basalte_abi::INIT_POWER, MANAGE_BITS),
        (basalte_abi::INIT_DMA_ARENA, MANAGE_BITS | DMA),
    ] {
        let index = u64::from(index);
        let h = k.sys_process_grant(&root, child, index, rights).unwrap();
        assert_eq!(k.sys_object_destroy(&cp, h), Err(Error::AccessDenied));
        assert!(
            k.sys_handle_info(&root, index, 0).is_ok(),
            "{index} révoquée"
        );
        assert!(k.sys_handle_info(&cp, h, 0).is_ok());
    }
}

/// D-3 : sceller une mémoire partagée (sa première projection exécutable)
/// la rend illisible en écriture à tous, pour toujours. Un pair qui ne
/// peut pas l'écrire, ou qui n'en tient qu'une fenêtre, ne le fait pas.
#[test]
fn only_a_writer_of_the_whole_memory_seals_it() {
    let mut k = kernel(512);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let rx = R | X;
    let reader = k
        .sys_handle_duplicate(
            &root,
            m,
            READ | MAP | u64::from(Rights::EXECUTE.bits()),
            0,
            0,
        )
        .unwrap();
    let window = k
        .sys_memory_derive(
            &root,
            m,
            1,
            1,
            READ | WRITE | MAP | u64::from(Rights::EXECUTE.bits()),
            0,
        )
        .unwrap();
    for h in [reader, window] {
        assert_eq!(
            k.sys_memory_map(&root, me, h, VA, 0, 1, rx),
            Err(Error::AccessDenied)
        );
        // Par `memory_protect` non plus.
        k.sys_memory_map(&root, me, h, VA, 0, 1, R).unwrap();
        assert_eq!(
            k.sys_memory_protect(&root, me, VA, 1, rx),
            Err(Error::AccessDenied)
        );
        k.sys_memory_unmap(&root, me, VA, 1).unwrap();
    }
    // Toujours inscriptible par son créateur, qui la scelle s'il le veut ;
    // scellée, chacun l'exécute.
    k.sys_memory_map(&root, me, m, VA, 0, 4, R | W).unwrap();
    k.sys_memory_unmap(&root, me, VA, 4).unwrap();
    k.sys_memory_map(&root, me, m, VA, 0, 4, rx).unwrap();
    for (h, i) in [(reader, 1), (window, 2)] {
        k.sys_memory_map(&root, me, h, VA + i * 16 * PAGE, 0, 1, rx)
            .unwrap();
    }
}

/// B6 : ni le CMOS (son bit 7 masque les NMI) ni le DMA ISA ne se donnent ;
/// le contrôleur 8042 se donne, mais pas ses commandes qui réinitialisent
/// la machine (impulsion sur la ligne 0, écriture de son port de sortie).
#[test]
fn no_driver_port_masks_nmis_programs_isa_dma_or_resets_the_machine() {
    let mut k = kernel(256);
    let root = k.root();
    k.install_ioports_root(None).unwrap();
    let ports = u64::from(basalte_abi::INIT_IOPORTS_ROOT);
    for (first, count) in [
        (0x70, 1),
        (0x71, 1),
        (0x00, 1),
        (0x0F, 1),
        (0x81, 1),
        (0x8F, 1),
        (0xC0, 1),
        (0xDF, 1),
        // Alias des mêmes registres sur les ponts d'Intel (relecture de la
        // 0.36.0, mineur 7).
        (0x10, 1),
        (0x1F, 1),
        (0x24, 1),
        (0x2D, 1),
        (0x30, 1),
        (0x3D, 1),
        (0x50, 1),
        (0x53, 1),
        (0x72, 1),
        (0x77, 1),
        (0x91, 1),
        (0x9F, 1),
        (0xA4, 1),
        (0xBD, 1),
    ] {
        assert_eq!(
            k.sys_ioports_derive(&root, ports, first, count),
            Err(Error::AccessDenied),
            "{first:#x}"
        );
    }
    // Le super-IO, entre deux alias du PIC, et les ports de diagnostic se
    // donnent.
    for (first, count) in [(0x2E, 2), (0x4E, 2), (0x80, 1), (0x90, 1)] {
        k.sys_ioports_derive(&root, ports, first, count).unwrap();
    }
    let i8042 = k.sys_ioports_derive(&root, ports, 0x64, 1).unwrap();
    let written = |k: &Kernel<TestMachine>| {
        let is_write = |e: &&Event| matches!(e, Event::WritePort(..));
        k.machine.events.iter().filter(is_write).count()
    };
    let before = written(&k);
    for command in [0xFE, 0xF0, 0xD1] {
        assert_eq!(
            k.sys_ioports_write(&root, i8042, 0x64, command),
            Err(Error::AccessDenied),
            "{command:#x}"
        );
    }
    assert_eq!(written(&k), before);
    // Celles d'un pilote PS/2 passent.
    for command in [0x20, 0x60, 0xA7, 0xA8, 0xAA, 0xAD, 0xAE, 0xD4] {
        k.sys_ioports_write(&root, i8042, 0x64, command).unwrap();
    }
}

/// Relecture de la 0.36.0 (mineur 5) : une case usée ne ressert que quand
/// la table a donné tous ses indices, pas quand une page de cases manque au
/// quota : une valeur ne revient qu'après 2³² fermetures.
#[test]
fn a_lack_of_quota_never_brings_a_worn_handle_back() {
    let mut k = kernel(256);
    let root = k.root();
    let kept = k.sys_notification_create(&root).unwrap();
    let h = k.sys_notification_create(&root).unwrap();
    let slot = k.slot_of(root.0, h).unwrap();
    k.w(slot + S_GEN, h << 32 | u64::from(MAX_GENERATION));
    k.sys_handle_close(&root, h | u64::from(MAX_GENERATION) << 15)
        .unwrap();
    // L'indice suivant ouvre une page de cases neuve, que rien ne paie.
    let index = k.r(root.0 + P_NEXT_INDEX);
    k.w(
        root.0 + P_NEXT_INDEX,
        index.next_multiple_of(SLOTS_PER_PAGE),
    );
    let full = k.account(&root);
    k.set_account(
        root.0,
        Account {
            used: full.limit - full.reserved,
            ..full
        },
    );
    assert_eq!(
        k.sys_handle_duplicate(&root, kept, SEND, 0, 0),
        Err(Error::QuotaExceeded)
    );
    k.set_account(root.0, full);
    k.w(root.0 + P_NEXT_INDEX, index);
    check(&k, &[&root]);
}

/// B7 : un processus laissé dans la liste d'attente (un battement l'y met
/// après l'avoir démonté), puis détruit : la liste est vidée d'abord, le
/// contrôle de `revoke` n'arrête pas le noyau, et tout revient.
#[test]
fn a_process_left_pending_is_destroyed_without_stopping_the_kernel() {
    let mut k = kernel(1024);
    let root = k.root();
    let before = k.account(&root);
    let min = k.min_process_quota();
    let h = k.sys_process_create(&root, min, 1, 0, 0).unwrap();
    let p = k.process_of(&root, h).unwrap();
    k.sys_process_kill(&root, h).unwrap();
    drain_all(&mut k);
    assert_eq!(k.state(p.0), PROCESS_DEAD);
    k.schedule(p.0);
    assert_ne!(k.flags(p.0) & FLAG_PENDING, 0);
    k.sys_object_destroy(&root, h).unwrap();
    k.put(p);
    drain_all(&mut k);
    assert_eq!(k.account(&root), before);
}
