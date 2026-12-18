//! Plusieurs cœurs (0.16.0) : placement d'un fil rendu prêt, vol par un
//! cœur dont la file est vide, démontage qui attend un fil en cours sur
//! un autre cœur.

use super::*;

/// Processus enfant démarré, de bande `band`, avec `n` fils (pas encore
/// en file : à l'appelant de les rendre prêts).
fn child(k: &mut Kernel<TestMachine>, band: u64, n: usize) -> (u64, ProcessRef, Vec<ThreadRef>) {
    let root = k.root();
    let h = k.sys_process_create(&root, 256, band, 0, 0).unwrap();
    let threads = (0..n)
        .map(|_| {
            k.sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
                .unwrap()
                .1
        })
        .collect();
    k.sys_process_start(&root, 0, h).unwrap();
    let p = k.process_of(&root, h).unwrap();
    (h, p, threads)
}

fn cpu_of(k: &Kernel<TestMachine>, t: &ThreadRef) -> u64 {
    k.r(t.0 + T_CPU) - 1
}

/// Un seul cœur en service : tout va au cœur 0, personne n'est réveillé.
#[test]
fn on_one_core_every_thread_goes_to_core_0() {
    let mut k = kernel(1024);
    let (_, p, ts) = child(&mut k, 3, 3);
    k.machine.idle = 0b1110;
    for t in ts {
        k.thread_ready(0, t);
    }
    assert!(k.thread_queued(0));
    for _ in 0..3 {
        let t = k.thread_pick(0).unwrap();
        assert_eq!(cpu_of(&k, &t), 0);
        k.thread_ready(0, t);
    }
    assert!(k.machine.kicks.is_empty());
    k.put(p);
}

/// Quatre cœurs dont trois au repos : chaque fil rendu prêt va à un cœur
/// au repos, qui est réveillé ; jamais un fil de la racine.
#[test]
fn a_ready_thread_goes_to_an_idle_core_and_wakes_it() {
    let mut k = kernel(1024);
    k.machine.online = 0b1111;
    k.machine.idle = 0b0100;
    let (_, p, ts) = child(&mut k, 3, 2);
    let [a, b] = <[ThreadRef; 2]>::try_from(ts).ok().unwrap();
    let (ia, ib) = (a.0, b.0);
    k.thread_ready(0, a);
    assert_eq!(k.r(ia + T_CPU), 3, "cœur 2");
    assert_eq!(k.machine.kicks, [(2, 3)]);
    // Plus aucun cœur au repos : un cœur sans fil en file.
    k.machine.idle = 0;
    k.thread_ready(0, b);
    assert_eq!(k.r(ib + T_CPU), 1, "cœur 0, sans fil en file");
    // Le cœur 2 élit le sien ; le cœur 0 aussi.
    assert_eq!(k.thread_pick(2).map(|t| t.0), Some(ia));
    let tb = k.thread_pick(0).unwrap();
    assert_eq!(tb.0, ib);
    // Revenu prêt, `b` retourne à son dernier cœur s'il est au repos...
    k.machine.idle = 0b1001;
    k.thread_ready(1, tb);
    assert_eq!(k.r(ib + T_CPU), 1);
    let tb = k.thread_pick(0).unwrap();
    // ... sinon au premier cœur au repos.
    k.machine.idle = 0b1000;
    k.thread_ready(1, tb);
    assert_eq!(k.r(ib + T_CPU), 4);
    let tb = k.thread_pick(3).unwrap();
    // Aucun au repos : son dernier cœur.
    k.machine.idle = 0;
    k.thread_ready(1, tb);
    assert_eq!(k.r(ib + T_CPU), 4);
    k.put(p);
}

/// Les fils de la racine restent au cœur 0, même quand d'autres cœurs se
/// reposent, et ne sont jamais volés.
#[test]
fn the_root_threads_stay_on_core_0() {
    let mut k = kernel(1024);
    k.machine.online = 0b1111;
    k.machine.idle = 0b1110;
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let (_, t) = k
        .sys_thread_create(&root, me, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    let id = t.0;
    k.thread_ready(1, t);
    assert_eq!(k.r(id + T_CPU), 1);
    assert!(
        k.machine.kicks.iter().all(|&(c, _)| c == 0),
        "un autre cœur réveillé"
    );
    assert_eq!(k.thread_pick(1), None, "volé par le cœur 1");
    assert_eq!(k.thread_pick(0).map(|t| t.0), Some(id));
}

/// Un cœur dont la file est vide vole le premier fil de la meilleure
/// bande des autres cœurs ; sans cœur au repos, un fil rendu prêt va à un
/// cœur sans fil en file.
#[test]
fn an_empty_core_steals_the_best_thread_of_another() {
    let mut k = kernel(2048);
    k.machine.online = 0b111;
    let (_, p3, low) = child(&mut k, 3, 1);
    let (_, p1, high) = child(&mut k, 1, 1);
    let (lo, hi) = (low[0].0, high[0].0);
    for t in low.into_iter().chain(high) {
        k.thread_ready(0, t);
    }
    assert_eq!((k.r(lo + T_CPU), k.r(hi + T_CPU)), (1, 2), "cœurs 0 et 1");
    // Le cœur 2 vole d'abord la meilleure bande, puis le reste.
    let first = k.thread_pick(2).unwrap();
    assert_eq!(first.0, hi);
    assert_eq!(k.r(hi + T_CPU), 3, "le fil volé est au cœur 2");
    let second = k.thread_pick(2).unwrap();
    assert_eq!(second.0, lo);
    assert_eq!(k.thread_steals(2), 2);
    assert_eq!(k.thread_pick(0), None);
    assert_eq!(k.thread_pick(1), None);
    assert_eq!(k.thread_steals(1), 0);
    k.thread_ready(2, first);
    k.thread_ready(2, second);
    k.put(p3);
    k.put(p1);
}

/// Un processus tué pendant qu'un de ses fils tourne sur un autre cœur :
/// son démontage s'arrête à ce fil (rien de ses projections ni de ses
/// tables n'est rendu sous lui), son cœur est réveillé ; le fil fini par
/// ce cœur, le démontage reprend et rend tout.
#[test]
fn a_teardown_waits_for_a_thread_running_on_another_core() {
    let mut k = kernel(2048);
    k.machine.online = 0b11;
    let root = k.root();
    let free = k.machine.free_frames();
    let (h, p, ts) = child(&mut k, 3, 2);
    let m = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    k.sys_memory_map(&root, h, m, VA, 0, 1, R | W).unwrap();
    k.user_fault(&p, VA, W).unwrap();
    for t in ts {
        k.thread_ready(0, t);
    }
    // Un fil élu sur le cœur 1, l'autre en file.
    let running = k.thread_pick(1).unwrap();
    assert_eq!(cpu_of(&k, &running), 1);
    let page = k.translate(&p, VA).unwrap() & PTE_ADDRESS;
    k.machine.kicks.clear();
    k.machine.events.clear();
    k.sys_process_kill(&root, h).unwrap();
    // Le démontage attend : la liste de travail n'est pas vide, mais
    // rien n'y est échu pour ce cœur, qui peut se reposer (0.17.3 : les
    // cœurs inactifs reprenaient le verrou sans fin et réveillaient le
    // cœur 1 à chaque tour, qui ne le prenait plus sous un hôte chargé).
    let mut rounds = 0;
    while k.reap(0, REAP_STEP) {
        rounds += 1;
        assert!(rounds < 64, "le démontage bloqué reste échu");
    }
    for _ in 0..64 {
        assert!(!k.reap(0, REAP_STEP));
        assert!(k.reap_pending());
    }
    assert_eq!(k.r(p.0 + P_REAP_PHASE), process::PHASE_THREADS);
    assert!(
        k.translate(&p, VA).is_some(),
        "projection rendue sous un fil en cours"
    );
    assert!(k.machine.kicks.contains(&(1, 0)), "cœur 1 non réveillé");
    // L'espace n'est pas retiré sous le fil qui y tourne encore : le cœur
    // 1 reprendrait l'anneau 3 sans ses tables (0.16.0, KPTI).
    let space = k.r(p.0 + P_ASPACE);
    assert!(
        !k.machine.events.contains(&Event::Retire(space)),
        "espace retiré sous un fil en cours"
    );
    // Le cœur 1 entre dans le noyau : le fil doit finir.
    k.machine.here = 1;
    assert!(k.thread_must_end(&running));
    k.thread_finished(running);
    k.machine.here = 0;
    settle(&mut k);
    assert!(k.state(p.0) >= PROCESS_DYING);
    assert_eq!(k.r(p.0 + P_REAP_PHASE), process::PHASE_DONE);
    // Retiré avant que sa racine ne revienne (sa page projetée, tenue par
    // la poignée de la racine, ne revient pas ici).
    let ev = &k.machine.events;
    let at = |e: Event| ev.iter().position(|&x| x == e);
    let retired = at(Event::Retire(space)).expect("espace jamais retiré");
    for f in [page, space] {
        assert!(
            at(Event::Free(f)).is_none_or(|i| i > retired),
            "{f:#x} : {ev:?}"
        );
    }
    let close = k.sys_handle_close(&root, h);
    assert_eq!(close, Ok(()));
    let _ = k.sys_handle_close(&root, m);
    k.put(p);
    settle(&mut k);
    assert_eq!(k.machine.free_frames(), free, "trames perdues");
    check(&k, &[&root]);
}

/// Le fil courant du cœur qui démonte (dans le noyau, il sert l'appel) ne
/// retient pas le démontage : comme sur un seul cœur.
#[test]
fn the_current_thread_of_the_reaping_core_does_not_hold_the_teardown() {
    let mut k = kernel(2048);
    k.machine.online = 0b11;
    let root = k.root();
    let (h, p, ts) = child(&mut k, 3, 1);
    for t in ts {
        k.thread_ready(0, t);
    }
    let running = k.thread_pick(1).unwrap();
    k.machine.here = 1;
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    assert!(k.r(p.0 + P_REAP_PHASE) > process::PHASE_THREADS);
    k.thread_finished(running);
    k.machine.here = 0;
    settle(&mut k);
    let _ = k.sys_handle_close(&root, h);
    k.put(p);
    settle(&mut k);
    check(&k, &[&root]);
}

/// Le fil courant d'un cœur qui cède (`thread_cede` : `thread_yield`,
/// battement) sans
/// autre fil en file sur ce cœur y reste, même si d'autres cœurs se
/// reposent : le déplacer coûterait une interruption et un réveil à
/// chaque cession, pour rien. Avec un autre fil en file ici, il part à un
/// cœur au repos (le travail se répartit).
#[test]
fn a_yielding_thread_alone_on_its_core_stays_there() {
    let mut k = kernel(1024);
    k.machine.online = 0b1111;
    let (_, p, ts) = child(&mut k, 3, 2);
    let [a, b] = <[ThreadRef; 2]>::try_from(ts).ok().unwrap();
    let ia = a.0;
    k.machine.idle = 0;
    k.thread_ready(1, a);
    let a = k.thread_pick(1).unwrap();
    assert_eq!(a.0, ia);
    // `a` tourne sur le cœur 1, file vide ; les cœurs 2 et 3 se reposent.
    k.machine.here = 1;
    k.machine.idle = 0b1100;
    k.machine.kicks.clear();
    k.thread_cede(1, a);
    assert_eq!(cpu_of(&k, &ThreadRef(ia)), 1);
    assert!(k.machine.kicks.is_empty());
    let a = k.thread_pick(1).unwrap();
    assert_eq!(a.0, ia);
    // Un autre fil attend sur le cœur 1 : `a` part au cœur au repos.
    // La référence de `b` passe à la file.
    let (ib, band) = (b.0, k.band_of(b.0));
    k.run_enqueue(1, ib, band);
    k.machine.idle = 0b1100;
    k.thread_cede(1, a);
    assert_eq!(cpu_of(&k, &ThreadRef(ia)), 2);
    assert_eq!(k.machine.kicks, [(2, 3)]);
    k.put(p);
}

/// Un fil réveillé (sorti de son attente) n'est pas un fil qui cède : il
/// va à un cœur au repos, même s'il a tourné en dernier sur le cœur qui
/// le réveille et que la file de ce cœur est vide.
#[test]
fn a_woken_thread_goes_to_an_idle_core_even_from_its_last_core() {
    let mut k = kernel(1024);
    k.machine.online = 0b1111;
    let (_, p, ts) = child(&mut k, 3, 1);
    let [a] = <[ThreadRef; 1]>::try_from(ts).ok().unwrap();
    let ia = a.0;
    k.machine.idle = 0;
    k.machine.here = 1;
    k.thread_ready(1, a);
    let a = k.thread_pick(1).unwrap();
    // Il attend, puis est réveillé depuis le cœur 1, où il a tourné :
    // `leave_wheel` l'a remis courant (`TS_RUNNING`) avant `thread_ready`.
    k.w(ia + T_STATE, TS_RUNNING);
    k.machine.idle = 0b1000;
    k.thread_ready(1, a);
    assert_eq!(cpu_of(&k, &ThreadRef(ia)), 3);
    k.put(p);
}
