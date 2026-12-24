//! Sonde du scénario `stats` (0.32.0, demande du moniteur système de
//! Jaspe) : un service qui déclare `stats` lit les statistiques du système
//! par `stats_read`, sans rien bloquer.
//!
//! 1. La capacité est l'objet des statistiques avec `READ` seul ; une
//!    page, un cœur ou un argument inconnus sont refusés.
//! 2. Chaque cœur en service a sa page, version 1 ; ses battements
//!    (repos, processus, noyau) ne font que croître, et ceux passés dans
//!    un processus croissent pendant que la sonde calcule.
//! 3. La page de la mémoire : total, libres, débitées aux processus,
//!    nombre de processus.
//! 4. La liste des processus se lit par pages de trois au plus, curseur
//!    tenu par le fil : autant de fiches que de processus, identifiants
//!    croissants, `init` et la sonde nommés, la sonde avec son
//!    compte, ses poignées et du temps de processeur.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::{Cap, StartWord, start_block};
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error, INIT_SELF, PROCESS_DEAD, Rights, STATS_CPU, STATS_CPU_WORDS,
    STATS_KERNEL, STATS_KERNEL_WORDS, STATS_MEMORY, STATS_MEMORY_WORDS, STATS_NEXT,
    STATS_PROCESS_BYTES, STATS_PROCESSES, STATS_PROCESSES_PER_READ, STATS_REWIND, STATS_VERSION,
    clock_now, debug_write, handle_info, memory_create, memory_map, notification_create,
    process_exit, stats_read, wait,
};

#[used]
static TEST_BUILD: [u8; 31] = *b"BASALTE-TEST-BUILD: stats-probe";

/// Cœurs au plus que la sonde suit.
const MAX_CPUS: usize = 16;

fn say(line: &[u8]) {
    if debug_write(line).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"stats-probe: FAILED (");
    say(why);
    say(b")\n");
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

/// Le mot `i` du tampon de messages.
fn word(buffer: u64, i: u64) -> u64 {
    // SAFETY: tampon de messages de ce fil (256 octets), écrit par le
    // noyau ; `i` reste sous 32.
    unsafe { core::ptr::read_volatile((buffer + 8 * i) as *const u64) }
}

/// Page du cœur `cpu` : (cœurs en service, repos, processus, noyau).
fn cpu_page(h: u64, buffer: u64, cpu: u64) -> (u64, u64, u64, u64) {
    let (n, more) = stats_read(h, STATS_CPU, cpu).unwrap_or_else(|_| fail(b"cpu page"));
    check(n == STATS_CPU_WORDS && !more, b"cpu page size");
    check(word(buffer, 0) == STATS_VERSION, b"cpu page version");
    check(word(buffer, 1) == cpu, b"cpu page number");
    check(word(buffer, 6) > 0, b"tick length");
    (
        word(buffer, 2),
        word(buffer, 3),
        word(buffer, 4),
        word(buffer, 5),
    )
}

/// Une fiche de processus du tampon.
struct Entry {
    id: u64,
    state: u64,
    used: u64,
    limit: u64,
    handles: u64,
    cpu_ns: u64,
    name: [u8; 15],
    len: usize,
}

fn entry(buffer: u64, e: u64) -> Entry {
    let base = e * STATS_PROCESS_BYTES / 8;
    let w = |i| word(buffer, base + i);
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&w(7).to_le_bytes());
    bytes[8..].copy_from_slice(&w(8).to_le_bytes());
    let mut name = [0u8; 15];
    name.copy_from_slice(&bytes[1..]);
    Entry {
        id: w(0),
        state: w(2) & 0xFF,
        cpu_ns: w(3),
        used: w(4),
        limit: w(5),
        handles: w(6),
        name,
        len: usize::from(bytes[0]).min(15),
    }
}

/// `stats-blind` dans la liste : mort ou non ; absent : `None`.
fn blind_state(h: u64, buffer: u64) -> Option<bool> {
    let mut arg = STATS_REWIND;
    let mut state = None;
    loop {
        let (n, more) =
            stats_read(h, STATS_PROCESSES, arg).unwrap_or_else(|_| fail(b"processes page"));
        for e in 0..n {
            let x = entry(buffer, e);
            if &x.name[..x.len] == b"stats-blind" {
                state = Some(x.state == PROCESS_DEAD);
            }
        }
        if !more {
            return state;
        }
        arg = STATS_NEXT;
    }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word0: u64) -> ! {
    let buffer = StartWord::decode(word0).messages;
    // SAFETY: service lancé par `init`, `word0` est son mot de départ.
    let block = unsafe { start_block(word0) }.unwrap_or_else(|_| fail(b"start block"));
    let h = u64::from(block.handle(Cap::Stats).unwrap_or_else(|| fail(b"stats")));

    // 0. `stats-blind` a fini (mort ou rendu), vu dans la liste : sa ligne
    // est dite avant les nôtres. Toutes les 10 ms, cinq secondes au plus.
    let nap = notification_create().unwrap_or_else(|_| fail(b"notification"));
    let mut gone = false;
    for _ in 0..500 {
        // Absent : déjà rendu. `init` crée tous les services avant d'en
        // démarrer un (0.36.0 : pris jusque-là pour « pas encore créé »,
        // l'essai échouait quand il finissait avant le premier regard).
        gone = blind_state(h, buffer) != Some(false);
        if gone {
            break;
        }
        let now = clock_now(0).unwrap_or_else(|_| fail(b"clock"));
        let _ = wait(nap, now + 10_000_000);
    }
    check(gone, b"stats-blind never ended");

    // 1. `READ` seul ; l'inconnu refusé.
    let info = handle_info(h, 0).unwrap_or_else(|_| fail(b"handle_info"));
    check(
        Rights::from_bits(info.word >> 8 & 0xFFFF) == Some(Rights::READ),
        b"rights",
    );
    check(
        stats_read(h, 4, 0) == Err(Error::InvalidArgument),
        b"unknown page",
    );
    check(
        stats_read(h, STATS_MEMORY, 1) == Err(Error::InvalidArgument),
        b"memory argument",
    );
    check(
        stats_read(h, STATS_PROCESSES, 2) == Err(Error::InvalidArgument),
        b"processes argument",
    );
    say(b"stats-probe: READ only, unknown pages and arguments refused\n");

    // 2. Les cœurs : battements croissants, ceux des processus aussi
    // pendant que la sonde calcule (100 ms).
    let (cpus, ..) = cpu_page(h, buffer, 0);
    check((1..=MAX_CPUS as u64).contains(&cpus), b"cpu count");
    check(
        stats_read(h, STATS_CPU, cpus) == Err(Error::InvalidArgument),
        b"cpu beyond the last",
    );
    let mut before = [(0, 0, 0); MAX_CPUS];
    for (c, b) in before.iter_mut().enumerate().take(cpus as usize) {
        let (n, idle, user, kernel) = cpu_page(h, buffer, c as u64);
        check(n == cpus, b"cpu count changed");
        *b = (idle, user, kernel);
    }
    // Relu sans cesse pendant le calcul : aucun compteur ne recule, même
    // lu pendant qu'un autre cœur compte un battement (« noyau » déduit du
    // total reculait d'un battement, 0.32.0 à 0.34.0).
    let mut last = before;
    let start = clock_now(0).unwrap_or_else(|_| fail(b"clock"));
    while clock_now(0).unwrap_or(start) < start + 100_000_000 {
        for (c, l) in last.iter_mut().enumerate().take(cpus as usize) {
            let (_, idle, user, kernel) = cpu_page(h, buffer, c as u64);
            check(
                idle >= l.0 && user >= l.1 && kernel >= l.2,
                b"ticks went back",
            );
            *l = (idle, user, kernel);
        }
    }
    let mut user_gained = 0;
    for (c, b) in before.iter().enumerate().take(cpus as usize) {
        let (_, idle, user, kernel) = cpu_page(h, buffer, c as u64);
        check(
            idle >= b.0 && user >= b.1 && kernel >= b.2,
            b"ticks went back",
        );
        user_gained += user - b.1;
    }
    check(user_gained > 0, b"no tick in a process while computing");
    say(b"stats-probe: one page per core, ticks only grow, process ticks while computing\n");

    // 3. La mémoire.
    let (n, more) = stats_read(h, STATS_MEMORY, 0).unwrap_or_else(|_| fail(b"memory page"));
    check(n == STATS_MEMORY_WORDS && !more, b"memory page size");
    check(word(buffer, 0) == STATS_VERSION, b"memory page version");
    let (total, free, used, processes) = (
        word(buffer, 1),
        word(buffer, 2),
        word(buffer, 3),
        word(buffer, 5),
    );
    check(total > 0 && free <= total, b"total and free");
    check(used > 0 && used <= total, b"pages debited");
    // `stats-blind` peut avoir déjà fini : `init` et la sonde au moins.
    check(processes >= 2, b"process count");
    say(b"stats-probe: memory page: total, free, debited, processes\n");

    // 3 bis. À qui sont les trames (0.37.0) : une mémoire jamais touchée n'a
    // pas pris ses trames, une mémoire touchée les a, au processus.
    let split = || {
        let (n, more) = stats_read(h, STATS_KERNEL, 0).unwrap_or_else(|_| fail(b"kernel page"));
        check(n == STATS_KERNEL_WORDS && !more, b"kernel page size");
        let w: [u64; 7] = core::array::from_fn(|i| word(buffer, i as u64));
        check(w[0] == STATS_VERSION, b"kernel page version");
        check(w[2] == w[3] + w[4] + w[5], b"frames split");
        check(w[1] > w[2] && w[5] > 0, b"kernel share");
        (w[4], w[5])
    };
    const PAGES: u64 = 64;
    const VA: u64 = 0x5000_0000_0000;
    let own = u64::from(INIT_SELF);
    let mem = memory_create(PAGES).unwrap_or_else(|_| fail(b"memory"));
    check(
        memory_map(own, mem, VA, 0, PAGES, ACCESS_READ | ACCESS_WRITE).is_ok(),
        b"memory map",
    );
    let before = split();
    for i in 0..PAGES {
        // SAFETY: plage projetée inscriptible ci-dessus, à cette sonde seule.
        unsafe { ((VA + i * 4096) as *mut u64).write_volatile(1) };
    }
    let after = split();
    // Les trames de la mémoire et les nœuds de son arbre. Un autre service
    // peut finir entre deux : jamais plus de 8 en trop.
    check(
        after.0 + 8 >= before.0 + PAGES && after.0 <= before.0 + PAGES + 8,
        b"touched pages held",
    );
    check(after.1 <= before.1 + 2, b"kernel share stable");
    say(b"stats-probe: kernel page: free, processes and kernel add up, touched pages held\n");

    // 4. La liste, par pages de trois.
    let mut arg = STATS_REWIND;
    let (mut count, mut last_id) = (0, 0);
    let mut named = [false; 2];
    let mut me = None;
    loop {
        let (n, more) =
            stats_read(h, STATS_PROCESSES, arg).unwrap_or_else(|_| fail(b"processes page"));
        check(n <= STATS_PROCESSES_PER_READ, b"too many entries");
        check(
            n == STATS_PROCESSES_PER_READ || !more,
            b"short page with more",
        );
        for e in 0..n {
            let x = entry(buffer, e);
            check(x.id > last_id, b"ids not increasing");
            last_id = x.id;
            check(x.used <= x.limit || x.id == 1, b"account");
            let name = &x.name[..x.len];
            for (i, want) in [b"init".as_slice(), b"stats-probe"].iter().enumerate() {
                named[i] |= name == *want;
            }
            if name == b"stats-probe" {
                me = Some((x.used, x.limit, x.handles, x.cpu_ns));
            }
            count += 1;
        }
        if !more {
            break;
        }
        arg = STATS_NEXT;
    }
    check(count == processes, b"entries and process count differ");
    check(named == [true; 2], b"names");
    let (used, limit, handles, cpu_ns) = me.unwrap_or_else(|| fail(b"own entry"));
    check(used > 0 && limit == 256, b"own account");
    // Sa poignée sur lui-même et celle des statistiques, au moins.
    check(handles >= 2, b"own handles");
    check(cpu_ns >= 50_000_000, b"own processor time");
    say(b"stats-probe: process list by pages of three, every process once, names, accounts, handles, time\n");
    process_exit(0)
}
