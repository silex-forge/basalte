//! Statistiques du système (0.32.0) : `stats_read` et `process_name`.

use super::*;

use basalte_abi::{
    BUFFER_DATA, STATS_CPU, STATS_CPU_WORDS, STATS_KERNEL, STATS_KERNEL_WORDS, STATS_MEMORY,
    STATS_MEMORY_WORDS, STATS_NEXT, STATS_PROCESS_BYTES, STATS_PROCESSES, STATS_REWIND,
    STATS_VERSION,
};

const STATS: u64 = basalte_abi::INIT_STATS as u64;

/// Comptes d'un cœur que donne le noyau : repos, processus, noyau,
/// nanosecondes d'un battement, interruptions, puis (0.39.0) interruptions
/// d'échéance, échéances perdues, échéances fines servies.
fn hardware(cpu: usize) -> [u64; 8] {
    let c = cpu as u64;
    [
        100 + c,
        200 + c,
        300 + c,
        10_000_000,
        400 + c,
        500 + c,
        600 + c,
        1,
    ]
}

fn with_stats() -> (Kernel<TestMachine>, ProcessRef, ThreadRef, u64) {
    let mut k = kernel(512);
    let root = k.root();
    k.install_stats().unwrap();
    let me = u64::from(basalte_abi::INIT_SELF);
    let (t, frame) = super::messages::buffered(&mut k, &root, me);
    (k, root, t, frame)
}

fn read(
    k: &mut Kernel<TestMachine>,
    root: &ProcessRef,
    t: &ThreadRef,
    h: u64,
    page: u64,
    arg: u64,
) -> Result<(u64, bool), Error> {
    let frames = FrameCounts {
        ram: 5000,
        total: 4000,
        free: 1000,
        held: 2900,
        arena: 256,
    };
    k.sys_stats_read(root, t, h, page, arg, hardware, frames, |cycles| cycles / 3)
}

fn words(k: &Kernel<TestMachine>, frame: u64, n: u64) -> Vec<u64> {
    (0..n).map(|i| k.r(frame + BUFFER_DATA + 8 * i)).collect()
}

/// Une fiche de processus : (identifiant, parent, état, temps, pages,
/// limite, poignées, nom).
type Entry = (u64, u64, u64, u64, u64, u64, u64, Vec<u8>);

/// Les `n` fiches écrites au début du tampon.
fn entries(k: &Kernel<TestMachine>, frame: u64, n: u64) -> Vec<Entry> {
    (0..n)
        .map(|e| {
            let w = |i: u64| k.r(frame + BUFFER_DATA + e * STATS_PROCESS_BYTES + 8 * i);
            let mut name = Vec::new();
            let (a, b) = (w(7), w(8));
            let bytes: Vec<u8> = a.to_le_bytes().into_iter().chain(b.to_le_bytes()).collect();
            name.extend_from_slice(&bytes[1..1 + bytes[0] as usize]);
            (w(0), w(1), w(2), w(3), w(4), w(5), w(6), name)
        })
        .collect()
}

/// Lit toute la liste depuis le premier processus.
fn all(k: &mut Kernel<TestMachine>, root: &ProcessRef, t: &ThreadRef, frame: u64) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut arg = STATS_REWIND;
    loop {
        let (n, more) = read(k, root, t, STATS, STATS_PROCESSES, arg).unwrap();
        assert!(n <= 3);
        out.extend(entries(k, frame, n));
        if !more {
            return out;
        }
        arg = STATS_NEXT;
    }
}

/// La capacité est posée une fois, `READ` et `DUPLICATE` ; elle ne s'ouvre
/// qu'en lecture ; une autre poignée, un fil sans tampon, une page ou un
/// cœur inconnus sont refusés, sans rien débiter.
#[test]
fn stats_read_needs_the_stats_object_with_read() {
    let (mut k, root, t, _) = with_stats();
    assert_eq!(k.install_stats(), Err(Error::Busy));
    let account = k.account(&root);
    let manage = u64::from(Rights::DUPLICATE.bits());
    let blind = k.sys_handle_duplicate(&root, STATS, manage, 0, 0).unwrap();
    assert_eq!(
        read(&mut k, &root, &t, blind, STATS_MEMORY, 0),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        read(&mut k, &root, &t, 1, STATS_MEMORY, 0),
        Err(Error::WrongType)
    );
    assert_eq!(
        read(&mut k, &root, &t, 0x7777, STATS_MEMORY, 0),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        read(&mut k, &root, &t, STATS, 4, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        read(&mut k, &root, &t, STATS, STATS_CPU, CPUS as u64),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        read(&mut k, &root, &t, STATS, STATS_PROCESSES, 2),
        Err(Error::InvalidArgument)
    );
    let bare = k.thread_new(&root, XSAVE).unwrap();
    assert_eq!(
        read(&mut k, &root, &bare, STATS, STATS_MEMORY, 0),
        Err(Error::BadState)
    );
    let reader = k
        .sys_handle_duplicate(&root, STATS, u64::from(Rights::READ.bits()), 0, 0)
        .unwrap();
    assert!(read(&mut k, &root, &t, reader, STATS_MEMORY, 0).is_ok());
    k.sys_handle_close(&root, reader).unwrap();
    k.sys_handle_close(&root, blind).unwrap();
    k.thread_finished(bare);
    settle(&mut k);
    assert_eq!(k.account(&root), account);
}

/// Page d'un cœur : version, cœur, cœurs en service, comptes du noyau,
/// appels `call` et passages directs de ce cœur.
#[test]
fn the_cpu_page_carries_the_times_and_counts_of_a_core() {
    let (mut k, root, t, frame) = with_stats();
    assert_eq!(
        read(&mut k, &root, &t, STATS, STATS_CPU, 0),
        Ok((STATS_CPU_WORDS, false))
    );
    let w = words(&k, frame, STATS_CPU_WORDS);
    assert_eq!(
        w[..7],
        [
            STATS_VERSION,
            0,
            k.cpus_serving().count_ones() as u64,
            100,
            200,
            300,
            10_000_000
        ]
    );
    assert_eq!(w[7], 400);
    assert_eq!(w[10..], [500, 600, 1]);
    // Un `call` servi compte sur le cœur qui le sert.
    let ep = k.sys_endpoint_create(&root).unwrap();
    let before = w[8];
    let _ = k.sys_call(&root, 0, &t, ep, Message::default());
    read(&mut k, &root, &t, STATS, STATS_CPU, 0).unwrap();
    assert_eq!(words(&k, frame, STATS_CPU_WORDS)[8], before + 1);
}

/// Page de la mémoire : les pages débitées et réservées sont la somme des
/// comptes des processus, à toute création et à toute fin.
#[test]
fn the_memory_page_sums_the_accounts_of_all_processes() {
    let (mut k, root, t, frame) = with_stats();
    let sums = |k: &Kernel<TestMachine>, processes: &[&ProcessRef]| {
        processes.iter().fold((0, 0), |(u, r), p| {
            let a = k.account(p);
            (u + a.used, r + a.reserved)
        })
    };
    assert_eq!(
        read(&mut k, &root, &t, STATS, STATS_MEMORY, 0),
        Ok((STATS_MEMORY_WORDS, false))
    );
    let w = words(&k, frame, STATS_MEMORY_WORDS);
    assert_eq!((w[0], w[1], w[2]), (STATS_VERSION, 4000, 1000));
    assert_eq!((w[3], w[4]), sums(&k, &[&root]));
    assert_eq!(w[5], 1);
    let child = k.sys_process_create(&root, 40, 1, 0, 0).unwrap();
    let cp = ProcessRef(k.find(root.0, child).unwrap().object);
    let mem = k.sys_memory_create(&root, 4, 0, child).unwrap();
    read(&mut k, &root, &t, STATS, STATS_MEMORY, 0).unwrap();
    let w = words(&k, frame, STATS_MEMORY_WORDS);
    assert_eq!((w[3], w[4]), sums(&k, &[&root, &cp]));
    assert_eq!(w[5], 2);
    k.sys_handle_close(&root, child).unwrap();
    k.sys_handle_close(&root, mem).unwrap();
    settle(&mut k);
    read(&mut k, &root, &t, STATS, STATS_MEMORY, 0).unwrap();
    let w = words(&k, frame, STATS_MEMORY_WORDS);
    assert_eq!((w[3], w[4], w[5]), {
        let (u, r) = sums(&k, &[&root]);
        (u, r, 1)
    });
}

/// La liste des processus : trois fiches par lecture, curseur tenu par
/// le fil, chaque processus une fois dans l'ordre de création, avec son
/// nom, son parent, son temps, son compte et ses poignées.
#[test]
fn the_process_list_is_read_by_pages_of_three_with_names() {
    let (mut k, root, t, frame) = with_stats();
    let mut children = Vec::new();
    for (i, name) in [
        b"bureau".as_slice(),
        b"terminal",
        b"moniteur",
        b"reseau",
        b"son",
    ]
    .iter()
    .enumerate()
    {
        let h = k.sys_process_create(&root, 40 + i as u64, 1, 0, 0).unwrap();
        k.sys_process_name(&root, h, name).unwrap();
        children.push(h);
    }
    let list = all(&mut k, &root, &t, frame);
    assert_eq!(list.len(), 6, "la racine et ses cinq enfants");
    let root_id = list[0].0;
    assert_eq!(list[0].1, 0, "la racine n'a pas de parent");
    let names: Vec<&[u8]> = list[1..].iter().map(|e| e.7.as_slice()).collect();
    assert_eq!(
        names,
        [
            b"bureau".as_slice(),
            b"terminal",
            b"moniteur",
            b"reseau",
            b"son"
        ]
    );
    for (i, e) in list[1..].iter().enumerate() {
        let p = ProcessRef(k.find(root.0, children[i]).unwrap().object);
        let a = k.account(&p);
        assert_eq!(e.1, root_id);
        assert_eq!(e.2, basalte_abi::PROCESS_CREATED);
        assert_eq!((e.4, e.5), (a.used, 40 + i as u64));
        assert_eq!(e.6, 1, "sa poignée sur lui-même");
        assert!(e.0 > root_id);
    }
    // Les identifiants croissent : l'ordre de création.
    assert!(list.windows(2).all(|w| w[0].0 < w[1].0));
    // Les poignées de la racine : celles du démarrage, le moniteur, ses enfants.
    assert_eq!(list[0].6, k.handle_count(&root));
}

/// Un processus qui meurt pendant la lecture : le curseur le tient, la
/// lecture continue sans sauter personne, puis le rend ; un processus
/// créé derrière le curseur est lu au passage.
#[test]
fn a_process_that_dies_under_the_cursor_neither_stops_nor_leaks_the_reading() {
    let (mut k, root, t, frame) = with_stats();
    let hs: Vec<u64> = (0..5)
        .map(|_| k.sys_process_create(&root, 40, 1, 0, 0).unwrap())
        .collect();
    // Première page : la racine et deux enfants ; le curseur tient le
    // troisième enfant, qu'on tue.
    assert_eq!(
        read(&mut k, &root, &t, STATS, STATS_PROCESSES, STATS_REWIND),
        Ok((3, true))
    );
    let third = entries(&k, frame, 3)[2].0 + 1;
    k.sys_handle_close(&root, hs[2]).unwrap();
    settle(&mut k);
    let late = k.sys_process_create(&root, 40, 1, 0, 0).unwrap();
    let (n, more) = read(&mut k, &root, &t, STATS, STATS_PROCESSES, STATS_NEXT).unwrap();
    assert_eq!((n, more), (3, true));
    let page = entries(&k, frame, 3);
    assert_eq!(page[0].0, third);
    assert_eq!(
        page[0].2 & 0xFF,
        basalte_abi::PROCESS_DEAD,
        "tenu, encore lu"
    );
    let (n, more) = read(&mut k, &root, &t, STATS, STATS_PROCESSES, STATS_NEXT).unwrap();
    assert_eq!((n, more), (1, false));
    let _ = late;
    // Le mort, rendu par le curseur, disparaît de la liste.
    let list = all(&mut k, &root, &t, frame);
    assert_eq!(list.len(), 6);
    for h in hs
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 2)
        .map(|(_, h)| *h)
        .chain([late])
    {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    assert_eq!(all(&mut k, &root, &t, frame).len(), 1);
    // Un curseur qui tient un enfant, puis la fin du fil : l'enfant mort
    // n'est plus tenu par personne et son enregistrement revient.
    let more: Vec<u64> = (0..4)
        .map(|_| k.sys_process_create(&root, 40, 1, 0, 0).unwrap())
        .collect();
    assert_eq!(
        read(&mut k, &root, &t, STATS, STATS_PROCESSES, STATS_REWIND),
        Ok((3, true))
    );
    assert_eq!(k.process_count(), 5);
    k.sys_handle_close(&root, more[2]).unwrap();
    settle(&mut k);
    assert_eq!(k.process_count(), 5, "le mort tenu par le curseur");
    k.thread_finished(t);
    settle(&mut k);
    assert_eq!(k.process_count(), 4, "rendu à la fin du fil");
    check(&k, &[&root]);
}

/// `process_name` : `MANAGE` sur le processus, un nom de service (comme
/// un journal), changeable ; rien n'est débité.
#[test]
fn a_process_is_named_by_whoever_manages_it() {
    let (mut k, root, t, frame) = with_stats();
    let child = k.sys_process_create(&root, 40, 1, 0, 0).unwrap();
    let account = k.account(&root);
    for bad in [
        b"".as_slice(),
        b"sixteen-bytes-ab",
        b"Bureau",
        b"a b",
        b"a:b",
        b"-a",
    ] {
        assert_eq!(
            k.sys_process_name(&root, child, bad),
            Err(Error::InvalidArgument),
            "{bad:?}"
        );
    }
    let read_only = k
        .sys_handle_duplicate(&root, child, u64::from(Rights::READ.bits()), 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_process_name(&root, read_only, b"intrus"),
        Err(Error::AccessDenied)
    );
    let ep = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(k.sys_process_name(&root, ep, b"x"), Err(Error::WrongType));
    k.sys_process_name(&root, child, b"fifteen-bytes-1")
        .unwrap();
    k.sys_process_name(&root, child, b"court").unwrap();
    let list = all(&mut k, &root, &t, frame);
    assert_eq!(list[1].7, b"court");
    assert_eq!(list[0].7, b"", "la racine n'a pas de nom");
    k.sys_handle_close(&root, read_only).unwrap();
    k.sys_handle_close(&root, ep).unwrap();
    assert_eq!(k.account(&root), account);
}

/// La racine (`init`), que personne ne gère, est nommée par le noyau ; un
/// processus ne se nomme pas lui-même (sa poignée sur lui n'a pas
/// `MANAGE`) : il n'imite pas un autre service.
#[test]
fn the_root_is_named_by_the_kernel_and_no_process_names_itself() {
    let (mut k, root, t, frame) = with_stats();
    k.name_root(b"init").unwrap();
    assert_eq!(k.name_root(b"Init"), Err(Error::InvalidArgument));
    let me = u64::from(basalte_abi::INIT_SELF);
    assert_eq!(
        k.sys_process_name(&root, me, b"autre"),
        Err(Error::AccessDenied)
    );
    assert_eq!(all(&mut k, &root, &t, frame)[0].7, b"init");
}

/// À qui sont les trames (0.37.0) : distribuées = libres + processus +
/// noyau. Déduite des pages débitées, la part du noyau tombait à 0.
#[test]
fn the_kernel_page_splits_every_frame_between_free_processes_and_kernel() {
    let (mut k, root, t, frame) = with_stats();
    assert_eq!(
        read(&mut k, &root, &t, STATS, STATS_KERNEL, 0),
        Ok((STATS_KERNEL_WORDS, false))
    );
    let w = words(&k, frame, STATS_KERNEL_WORDS);
    assert_eq!(w, [STATS_VERSION, 5000, 4000, 1000, 2900, 100, 256]);
    assert_eq!(w[2], w[3] + w[4] + w[5]);
    assert_eq!(
        read(&mut k, &root, &t, STATS, STATS_KERNEL, 1),
        Err(Error::InvalidArgument)
    );
}
