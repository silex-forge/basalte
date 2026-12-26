//! Scénarios `memory-revoke` et `memory-revoke-smp4` (0.38.0, demande OB-6
//! d'Opale) : une mémoire confiée puis reprise n'est plus lue ni écrite par
//! personne, et sa place peut servir à un autre.
//!
//! Un seul programme, plusieurs rôles selon son premier argument :
//! - le service lui-même (sans argument), qui tient les mémoires et juge ;
//! - `keeper` : garde sa projection et y lit et écrit sans fin ; il finit
//!   par une faute de page, ou avec [`LEAKED`] s'il lit ce qui a pris la
//!   place ;
//! - `next` : reçoit la mémoire qui a pris la place, et vit jusqu'au bout ;
//!   il sort avec [`SPOILED`] si un autre y a écrit ;
//! - `crowd`, `sender`, `taker` : se servent sans cesse d'une mémoire
//!   qu'on leur reprend ; chaque refus est `InvalidHandle` ;
//! - `driver` : dérive une mémoire révocable, la projette chez un `keeper`,
//!   et se fait tuer.
//!
//! 1. Trois `keeper` écrivent (sur quatre processeurs : en même temps) ;
//!    `memory_revoke` ; aussitôt la place est réécrite et rien n'y change
//!    plus ; tous meurent d'une faute de page à leur page.
//! 2. Soixante-quatre mémoires reprises de suite chez un même `keeper`.
//! 3. Une révocation en plus de cinquante passes, pendant laquelle les
//!    autres cœurs projettent, dérivent, copient (`crowd`), envoient par
//!    message (`sender`, `taker`) et écrivent (`keeper`) : dès la première
//!    passe tout leur est refusé, au retour rien ne reste.
//! 4. Le `driver` est tué : à l'annonce de sa fin, tout est déjà repris ;
//!    relancé, il recommence avec la même place.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_sys::spawn::{Child, Command, Grant, Loader, Mounts, Shared};
use basalte_sys::start::{StartWord, launch_block, start_block};
use basalte_sys::{
    ACCESS_READ, ACCESS_REVOCABLE, ACCESS_WRITE, BUFFER_ACCEPT, BUFFER_HANDLES, CAUSE_EXITED,
    CAUSE_FAULT, Error, INIT_SELF, PROCESS_DEAD, Rights, call, clock_now, cpu_count, cycle_counter,
    debug_write, endpoint_create, handle_close, handle_duplicate, handle_info, memory_create,
    memory_derive, memory_map, memory_protect, memory_revoke, memory_unmap, message_info,
    notification_create, process_exit, process_fault, process_kill, process_status, receive, reply,
    thread_yield, wait,
};

#[used]
static TEST_BUILD: [u8; 32] = *b"BASALTE-TEST-BUILD: revoke-probe";

const PAGE: u64 = 4096;
const ME: u64 = INIT_SELF as u64;
const TOOL_VA: u64 = 1 << 40;
const SCRATCH_VA: u64 = 2 << 40;
/// Vue du service sur ses propres mémoires, et page de commande.
const OWN_VA: u64 = 4 << 40;
const CTL_VA: u64 = 5 << 40;
/// Projection gardée par un enfant.
const KEPT_VA: u64 = 6 << 40;
const CHILD_QUOTA: u64 = 320;
const MS: u64 = 1_000_000;
const SECOND: u64 = 1000 * MS;
const RW: u64 = ACCESS_READ | ACCESS_WRITE;

/// Mémoires d'une session, reprises de suite.
const SESSION: u64 = 64;
const KEEPERS: u64 = 3;

/// Mots de chaque page : ce qu'elle est, puis le compteur de qui l'écrit.
const TAG: u64 = 0;
const COUNT: u64 = 1;
const BEFORE: u64 = 0x0A0A_0A0A_0A0A_0A0A;
const AFTER: u64 = 0x0B0B_0B0B_0B0B_0B0B;
/// Mot de la page de commande : pages à garder (0 : pas encore), ou
/// [`STOP`].
const GO: u64 = 0;
const STOP: u64 = u64::MAX;

/// Suite de la page de commande, pour la révocation en plusieurs passes :
/// projections prêtes, révocation rendue, refus vus entre deux passes,
/// messages livrés.
const READY: u64 = 1;
const RETURNED: u64 = 2;
const REFUSED: u64 = 3;
const DELIVERED: u64 = 4;
/// Projections de `crowd` : huit par passe.
const CROWD: u64 = 400;
const CROWD_VA: u64 = 7 << 40;
/// Projection de passage de `crowd` et de `taker`.
const EXTRA_VA: u64 = 8 << 40;

const LEAKED: u64 = 66;
const SPOILED: u64 = 67;
const DONE: u64 = 71;

fn say(parts: &[&[u8]]) {
    for p in parts {
        if debug_write(p).is_err() {
            process_exit(1);
        }
    }
}

fn fail(why: &[u8]) -> ! {
    say(&[b"revoke-probe: FAILED (", why, b")\n"]);
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"clock"))
}

fn bits(r: Rights) -> u64 {
    u64::from(r.bits())
}

/// Droits confiés : tout sauf celui de reprendre.
fn lent() -> u64 {
    bits(Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE | Rights::TRANSFER)
}

/// Mot `i` de la page à `page`, partagé avec d'autres processus.
fn word(page: u64, i: u64) -> &'static AtomicU64 {
    // SAFETY: chaque appelant donne une page projetée en lecture et
    // écriture (`OWN_VA`, `CTL_VA`, `KEPT_VA`), alignée ; elle est partagée
    // entre processus, d'où l'atomique. Qu'une projection reprise faute à
    // la lecture est ce que le scénario éprouve : le processus en meurt.
    unsafe { &*((page + 8 * i) as *const AtomicU64) }
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(start: u64) -> ! {
    // SAFETY: lancé par `init` ou par `basalte_sys::spawn` (ci-dessous) ;
    // `start` est son mot de départ.
    let launch = unsafe { launch_block(start) }.unwrap_or_else(|_| fail(b"launch block"));
    let handle = |name| u64::from(launch.handle(name).unwrap_or_else(|| fail(b"handle")));
    let mut args = launch.args();
    let role = args.nth(1);
    let page = args.next().map_or(0, |a| u64::from(a.as_bytes()[0] - b'0'));
    match role {
        None => judge(start),
        Some("keeper") if launch.handle("blob").is_some() => {
            let blob = handle("blob");
            check(
                memory_map(ME, blob, KEPT_VA, 0, KEEPERS, RW) == Err(Error::AccessDenied),
                b"mapped without accepting",
            );
            check(
                memory_revoke(blob) == Err(Error::AccessDenied),
                b"revoked by who received it",
            );
            keep(blob, KEEPERS, page, 1)
        }
        Some("keeper") => {
            map_control(handle("ctl"));
            let pages = commanded();
            use_pages(0, pages)
        }
        Some("next") => next(handle("blob"), handle("ctl")),
        Some("crowd") => crowd(handle("blob"), handle("ctl")),
        Some("sender") => sender(handle("blob"), handle("ep"), start),
        Some("taker") => taker(handle("ep"), handle("ctl"), start),
        Some("driver") => driver(handle("window"), handle("keeper"), handle("ctl")),
        Some(_) => fail(b"role"),
    }
}

fn map_control(ctl: u64) {
    check(
        memory_map(ME, ctl, CTL_VA, 0, 1, RW).is_ok(),
        b"control map",
    );
}

/// Attend la commande.
fn commanded() -> u64 {
    loop {
        match word(CTL_VA, GO).load(Ordering::Acquire) {
            0 => thread_yield(),
            n => return n,
        }
    }
}

fn keep(blob: u64, pages: u64, first: u64, count: u64) -> ! {
    check(
        memory_map(ME, blob, KEPT_VA, 0, pages, RW | ACCESS_REVOCABLE).is_ok(),
        b"keeper map",
    );
    use_pages(first, count)
}

/// Lit et écrit `count` pages gardées, sans fin et sans appel au noyau.
fn use_pages(first: u64, count: u64) -> ! {
    let mut n = 0_u64;
    loop {
        n += 1;
        for i in first..first + count {
            let page = KEPT_VA + i * PAGE;
            if word(page, TAG).load(Ordering::Relaxed) != BEFORE {
                process_exit(LEAKED);
            }
            word(page, COUNT).store(n, Ordering::Relaxed);
        }
    }
}

/// Tient la mémoire qui a pris la place.
fn next(blob: u64, ctl: u64) -> ! {
    map_control(ctl);
    check(
        memory_map(ME, blob, KEPT_VA, 0, KEEPERS, RW | ACCESS_REVOCABLE).is_ok(),
        b"next map",
    );
    while word(CTL_VA, GO).load(Ordering::Acquire) != STOP {
        for i in 0..KEEPERS {
            let page = KEPT_VA + i * PAGE;
            if word(page, TAG).load(Ordering::Relaxed) != AFTER
                || word(page, COUNT).load(Ordering::Relaxed) != AFTER
            {
                process_exit(SPOILED);
            }
        }
        thread_yield();
    }
    process_exit(DONE)
}

/// Vrai si `r` a réussi, faux si la mémoire est reprise ; rien d'autre
/// n'est permis.
fn served<T>(r: Result<T, Error>, why: &[u8]) -> bool {
    match r {
        Ok(_) => true,
        Err(Error::InvalidHandle) => false,
        Err(_) => fail(why),
    }
}

/// Garde [`CROWD`] projections, puis projette, dérive et copie sans fin. Au
/// premier refus, tous les suivants sont des refus.
fn crowd(blob: u64, ctl: u64) -> ! {
    map_control(ctl);
    let access = RW | ACCESS_REVOCABLE;
    for i in 0..CROWD {
        let va = CROWD_VA + 2 * i * PAGE;
        check(memory_map(ME, blob, va, 0, 1, access).is_ok(), b"crowd map");
        word(va, 2).fetch_add(1, Ordering::Relaxed);
    }
    let returned = || word(CTL_VA, RETURNED).load(Ordering::SeqCst) != 0;
    word(CTL_VA, READY).store(1, Ordering::Release);
    let mut refused = false;
    loop {
        // Lu avant les appels : ce qui suit un retour vu est refusé.
        let over = returned();
        let mapped = served(memory_map(ME, blob, EXTRA_VA, 0, 1, access), b"crowd map");
        let derived = memory_derive(blob, 0, 1, lent(), 0);
        let copied = handle_duplicate(blob, lent(), 0, 0);
        let results = [
            mapped,
            served(derived, b"crowd derive"),
            served(copied, b"crowd copy"),
        ];
        if mapped {
            check(memory_unmap(ME, EXTRA_VA, 1).is_ok(), b"crowd unmap");
        }
        for h in [derived, copied].into_iter().flatten() {
            served(handle_close(h), b"crowd close");
        }
        check(
            !(refused || over) || results == [false; 3],
            b"born after the revocation",
        );
        refused |= results.contains(&false);
        if over {
            // Aucune des projections n'est restée.
            for i in 0..CROWD {
                let gone = memory_protect(ME, CROWD_VA + 2 * i * PAGE, 1, RW);
                check(gone == Err(Error::InvalidArgument), b"a projection is left");
            }
            process_exit(DONE);
        }
        // La première projection part la dernière : tant qu'elle est là
        // (`AccessDenied` ; `InvalidArgument` une fois retirée), la
        // révocation est entre deux passes.
        if refused && memory_protect(ME, CROWD_VA, 1, RW) == Err(Error::AccessDenied) {
            word(CTL_VA, REFUSED).fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// Envoie copie sur copie, jusqu'au refus.
fn sender(blob: u64, ep: u64, start: u64) -> ! {
    let handles = StartWord::decode(start).messages + BUFFER_HANDLES;
    while let Ok(copy) = handle_duplicate(blob, lent(), 0, 0) {
        // SAFETY: zone des poignées du tampon de messages de ce fil,
        // projeté en écriture par le lanceur ; mot aligné.
        unsafe { (handles as *mut u32).write_volatile(copy as u32) };
        if !served(call(ep, message_info(0, 1, 0, false), [0; 4]), b"send") {
            break;
        }
    }
    check(
        handle_duplicate(blob, lent(), 0, 0) == Err(Error::InvalidHandle),
        b"sender refused for another reason",
    );
    process_exit(DONE)
}

/// Reçoit ces copies et s'en sert ; la dernière est morte comme les autres.
fn taker(ep: u64, ctl: u64, start: u64) -> ! {
    map_control(ctl);
    let buffer = StartWord::decode(start).messages;
    let mut last = 0;
    loop {
        let over = word(CTL_VA, RETURNED).load(Ordering::SeqCst) != 0;
        // SAFETY: tampon de messages de ce fil ; mot aligné.
        unsafe { ((buffer + BUFFER_ACCEPT) as *mut u64).write_volatile(1) };
        match receive(ep, now() + 20 * MS) {
            Ok(m) => {
                check(m.info >> 9 & 7 == 1, b"one handle");
                // SAFETY: idem ; écrit par le noyau à la livraison.
                let h =
                    u64::from(unsafe { ((buffer + BUFFER_HANDLES) as *const u32).read_volatile() });
                check(!over, b"delivered after the revocation");
                if served(
                    memory_map(ME, h, EXTRA_VA, 0, 1, RW | ACCESS_REVOCABLE),
                    b"taker map",
                ) {
                    check(memory_unmap(ME, EXTRA_VA, 1).is_ok(), b"taker unmap");
                }
                if last != 0 {
                    served(handle_close(last), b"taker close");
                }
                last = h;
                word(CTL_VA, DELIVERED).fetch_add(1, Ordering::SeqCst);
                check(reply(0, [0; 4]).is_ok(), b"reply");
            }
            // Plus rien en file après le retour : fini.
            Err(Error::TimedOut) if over => break,
            Err(Error::TimedOut) => {}
            Err(_) => fail(b"receive"),
        }
    }
    check(
        memory_map(ME, last, EXTRA_VA, 0, 1, RW | ACCESS_REVOCABLE) == Err(Error::InvalidHandle),
        b"the last handle received still works",
    );
    process_exit(DONE)
}

/// Pilote d'essai : confie une mémoire révocable au `keeper`, puis attend
/// d'être tué.
fn driver(window: u64, keeper: u64, ctl: u64) -> ! {
    map_control(ctl);
    let blob = memory_derive(window, 0, KEEPERS, lent() | bits(Rights::REVOKE), 0)
        .unwrap_or_else(|_| fail(b"driver derive"));
    check(
        memory_map(keeper, blob, KEPT_VA, 0, KEEPERS, RW | ACCESS_REVOCABLE).is_ok(),
        b"driver map",
    );
    // La poignée fermée ne rend pas la mémoire à ses emprunteurs : la mort
    // de l'auteur la reprend quand même.
    check(handle_close(blob).is_ok(), b"driver close");
    word(CTL_VA, GO).store(KEEPERS, Ordering::Release);
    loop {
        thread_yield();
    }
}

struct Judge {
    loader: Loader,
    tool: u64,
    program: &'static [u8],
    ended: u64,
}

impl Judge {
    fn spawn(&mut self, args: &[&str], grants: &[Grant<'_>]) -> Child {
        let seed = cycle_counter();
        self.loader
            .spawn_from(
                &Command {
                    image: self.program,
                    quota: CHILD_QUOTA,
                    band: 1,
                    end_notification: self.ended,
                    end_bits: 1,
                    grants,
                    args,
                    env: &[],
                    cwd: "/",
                    random: [seed, seed.rotate_left(32) ^ 0x9E37_79B9_7F4A_7C15],
                },
                &Mounts::NONE,
                Shared {
                    memory: self.tool,
                    first_page: 0,
                },
            )
            .unwrap_or_else(|why| fail(why))
    }

    /// Attend la fin de `child`, sans plus.
    fn wait_end(&self, child: Child) {
        let deadline = now() + 10 * SECOND;
        while process_status(child.process).map(|s| s.state & 0xFF) != Ok(PROCESS_DEAD) {
            check(now() < deadline, b"a child did not end");
            let _ = wait(self.ended, now() + 10 * MS);
        }
    }

    /// `child` meurt d'une faute de page dans `[KEPT_VA, + pages)`.
    fn dies_of_a_page_fault(&self, child: Child, first: u64, pages: u64) {
        self.wait_end(child);
        let f = process_fault(child.process).unwrap_or_else(|_| fail(b"fault"));
        check(f.state >> 8 & 0xFF == CAUSE_FAULT, b"not a fault");
        check(f.state >> 16 & 0xFF == 14, b"not a page fault");
        let kept = KEPT_VA + first * PAGE..KEPT_VA + (first + pages) * PAGE;
        check(kept.contains(&f.address), b"fault elsewhere");
        check(handle_close(child.process).is_ok(), b"close");
    }
}

/// Donne à toutes les pages de `pages` la marque `tag`.
fn mark(pages: core::ops::Range<u64>, tag: u64) {
    for i in pages {
        for w in [TAG, COUNT] {
            word(OWN_VA + i * PAGE, w).store(tag, Ordering::SeqCst);
        }
    }
}

/// Attend que chaque page soit en cours d'écriture par qui la garde.
fn written_by_its_keeper(pages: core::ops::Range<u64>) {
    let deadline = now() + 10 * SECOND;
    for i in pages {
        let count = word(OWN_VA + i * PAGE, COUNT);
        for _ in 0..2 {
            let seen = count.load(Ordering::Relaxed);
            while count.load(Ordering::Relaxed) == seen {
                check(now() < deadline, b"a keeper does not write");
                let _ = wait_a_little();
            }
        }
    }
}

fn wait_a_little() -> Result<u64, Error> {
    // Notification neuve, jamais signalée : une pause.
    let n = notification_create()?;
    let r = wait(n, now() + MS);
    handle_close(n)?;
    r
}

/// Rien n'écrit plus dans `pages`, réécrites à l'instant.
fn stays(pages: core::ops::Range<u64>) {
    let end = now() + 20 * MS;
    while now() < end {
        for i in pages.clone() {
            for w in [TAG, COUNT] {
                check(
                    word(OWN_VA + i * PAGE, w).load(Ordering::SeqCst) == AFTER,
                    b"written after the revocation",
                );
            }
        }
    }
}

fn judge(start: u64) -> ! {
    // SAFETY: service lancé par `init` (manifeste `memory-revoke.silex`).
    let block = unsafe { start_block(start) }.unwrap_or_else(|_| fail(b"start block"));
    let entry = block
        .entry("revoke-probe")
        .unwrap_or_else(|| fail(b"entry"));
    let tool = u64::from(entry.handle.unwrap_or_else(|| fail(b"entry handle")));
    let bytes = u64::from(entry.bytes);
    check(
        memory_map(ME, tool, TOOL_VA, 0, bytes.div_ceil(PAGE), ACCESS_READ).is_ok(),
        b"tool map",
    );
    let mut j = Judge {
        // SAFETY: `SCRATCH_VA` n'est projetée par rien d'autre ; un seul
        // fil, un seul chargeur.
        loader: unsafe { Loader::new(SCRATCH_VA) },
        tool,
        // SAFETY: pages projetées en lecture à l'instant, gardées jusqu'à
        // la fin du processus ; `bytes` y tient.
        program: unsafe { core::slice::from_raw_parts(TOOL_VA as *const u8, bytes as usize) },
        ended: notification_create().unwrap_or_else(|_| fail(b"notification")),
    };
    let source = memory_create(SESSION).unwrap_or_else(|_| fail(b"memory"));
    check(
        memory_map(ME, source, OWN_VA, 0, SESSION, RW).is_ok(),
        b"own map",
    );
    let next = revoked_under_its_keepers(&mut j, source);
    a_session_closed_at_once(&mut j, source);
    revoked_by_steps(&mut j, source);
    the_author_dies(&mut j, source);
    // L'autre a continué pendant tout ce temps.
    word(CTL_VA, GO).store(STOP, Ordering::Release);
    j.wait_end(next);
    let s = process_status(next.process).unwrap_or_else(|_| fail(b"status"));
    check(
        s.state >> 8 & 0xFF == CAUSE_EXITED && s.code == DONE,
        b"the next holder did not live on",
    );
    say(&[b"revoke-probe: the holder of the memory that took the place lived on, untouched\n"]);
    process_exit(0)
}

fn derive(source: u64, at: u64, pages: u64) -> u64 {
    memory_derive(source, at, pages, lent() | bits(Rights::REVOKE), 0)
        .unwrap_or_else(|_| fail(b"derive"))
}

/// Page de commande neuve, projetée à `CTL_VA + page` ; rend sa poignée.
fn control(page: u64) -> u64 {
    let ctl = memory_create(1).unwrap_or_else(|_| fail(b"control"));
    check(
        memory_map(ME, ctl, CTL_VA + page * PAGE, 0, 1, RW).is_ok(),
        b"control map",
    );
    ctl
}

fn grant(name: &'static str, handle: u64, rights: u64) -> Grant<'static> {
    Grant {
        name,
        handle,
        rights,
    }
}

const READ_WRITE_MAP: Rights = Rights::from_bits(0b1011).unwrap();

/// 1. Rend le processus qui tient la mémoire suivante.
fn revoked_under_its_keepers(j: &mut Judge, source: u64) -> Child {
    let rwm = bits(READ_WRITE_MAP);
    mark(0..KEEPERS, BEFORE);
    let blob = derive(source, 0, KEEPERS);
    let keepers = ["0", "1", "2"]
        .map(|i| j.spawn(&["revoke-probe", "keeper", i], &[grant("blob", blob, rwm)]));
    written_by_its_keeper(0..KEEPERS);
    check(memory_revoke(blob).is_ok(), b"revoke");
    mark(0..KEEPERS, AFTER);
    stays(0..KEEPERS);
    check(
        handle_info(blob, 0) == Err(Error::InvalidHandle)
            && memory_revoke(blob) == Err(Error::InvalidHandle),
        b"the revoked handle still works",
    );
    let ctl = control(0);
    let after = derive(source, 0, KEEPERS);
    let next = j.spawn(
        &["revoke-probe", "next"],
        &[grant("blob", after, rwm), grant("ctl", ctl, rwm)],
    );
    for (i, k) in (0..).zip(keepers) {
        j.dies_of_a_page_fault(k, i, 1);
    }
    say(&[b"revoke-probe: 3 processes writing through a revoked memory: nothing written after the call, each killed by a page fault\n"]);
    next
}

/// 2. La fermeture d'une session de 64 mémoires.
fn a_session_closed_at_once(j: &mut Judge, source: u64) {
    let pages = KEEPERS..SESSION;
    mark(pages.clone(), BEFORE);
    let ctl = control(1);
    let keeper = j.spawn(
        &["revoke-probe", "keeper"],
        &[grant("ctl", ctl, bits(READ_WRITE_MAP))],
    );
    // Les pages du tenant de la première partie restent à lui : elles
    // reviennent ici en seconde place.
    let place = |i: u64| if i < KEEPERS { KEEPERS + i } else { i };
    let mut blobs = [0; SESSION as usize];
    for (i, blob) in (0..).zip(&mut blobs) {
        *blob = derive(source, place(i), 1);
        let va = KEPT_VA + i * PAGE;
        check(
            memory_map(keeper.process, *blob, va, 0, 1, RW | ACCESS_REVOCABLE).is_ok(),
            b"map for the keeper",
        );
    }
    word(CTL_VA + PAGE, GO).store(SESSION, Ordering::Release);
    written_by_its_keeper(pages.clone());
    for blob in blobs {
        check(memory_revoke(blob).is_ok(), b"revoke of the session");
    }
    mark(pages.clone(), AFTER);
    stays(pages);
    j.dies_of_a_page_fault(keeper, 0, SESSION);
    say(&[b"revoke-probe: 64 memories of one session revoked in a row\n"]);
}

/// 3. Beaucoup de passes, sous les courses des autres cœurs.
///
/// À quatre cœurs, un autre doit avoir pris le verrou entre deux passes ;
/// l'hôte peut l'en priver une fois : cinq essais.
fn revoked_by_steps(j: &mut Judge, source: u64) {
    let raced = (4..9).any(|page| revoked_while_used(j, source, page) || !four_cpus());
    say(&[b"revoke-probe: one memory of 400 projections revoked by steps, while mapped, derived, copied and sent: all refused, nothing left\n"]);
    if four_cpus() {
        check(raced, b"no other core ran between two steps");
        say(&[
            b"revoke-probe: other cores were refused between two steps, before the call returned\n",
        ]);
    }
}

fn four_cpus() -> bool {
    cpu_count().is_ok_and(|n| n >= 4)
}

/// Un essai, page de commande `page` ; vrai si un refus a été vu entre deux
/// passes.
fn revoked_while_used(j: &mut Judge, source: u64, page: u64) -> bool {
    let rwm = bits(READ_WRITE_MAP);
    let own = 2 * KEEPERS..3 * KEEPERS;
    mark(own.clone(), BEFORE);
    let ctl = control(page);
    let said = |w| word(CTL_VA + page * PAGE, w);
    let blob = derive(source, own.start, KEEPERS);
    let ep = endpoint_create().unwrap_or_else(|_| fail(b"endpoint"));
    let crowd = j.spawn(
        &["revoke-probe", "crowd"],
        &[grant("blob", blob, lent()), grant("ctl", ctl, rwm)],
    );
    let keeper = j.spawn(
        &["revoke-probe", "keeper", "1"],
        &[grant("blob", blob, rwm)],
    );
    let taker = j.spawn(
        &["revoke-probe", "taker"],
        &[
            grant("ep", ep, bits(Rights::RECEIVE)),
            grant("ctl", ctl, rwm),
        ],
    );
    let sender = j.spawn(
        &["revoke-probe", "sender"],
        &[
            grant("blob", blob, lent()),
            grant("ep", ep, bits(Rights::SEND)),
        ],
    );
    written_by_its_keeper(own.start + 1..own.start + 2);
    let deadline = now() + 10 * SECOND;
    while said(READY).load(Ordering::Acquire) == 0 || said(DELIVERED).load(Ordering::SeqCst) < 4 {
        check(now() < deadline, b"the crowd is not ready");
        let _ = wait_a_little();
    }
    check(memory_revoke(blob).is_ok(), b"revoke by steps");
    said(RETURNED).store(1, Ordering::SeqCst);
    mark(own.clone(), AFTER);
    stays(own);
    j.dies_of_a_page_fault(keeper, 1, 1);
    for child in [crowd, taker, sender] {
        j.wait_end(child);
        let s = process_status(child.process).unwrap_or_else(|_| fail(b"status"));
        check(
            s.state >> 8 & 0xFF == CAUSE_EXITED && s.code == DONE,
            b"a child of the crowd failed",
        );
        check(handle_close(child.process).is_ok(), b"close");
    }
    check(handle_close(ep).is_ok(), b"close endpoint");
    said(REFUSED).load(Ordering::SeqCst) != 0
}

/// 4. L'auteur meurt, deux fois.
fn the_author_dies(j: &mut Judge, source: u64) {
    let rwm = bits(READ_WRITE_MAP);
    let own = KEEPERS..2 * KEEPERS;
    let window =
        memory_derive(source, KEEPERS, KEEPERS, lent(), 0).unwrap_or_else(|_| fail(b"window"));
    for page in [2, 3] {
        mark(own.clone(), BEFORE);
        let ctl = control(page);
        let keeper = j.spawn(&["revoke-probe", "keeper"], &[grant("ctl", ctl, rwm)]);
        let driver = j.spawn(
            &["revoke-probe", "driver"],
            &[
                grant("window", window, lent()),
                grant("keeper", keeper.process, bits(Rights::MANAGE | Rights::MAP)),
                grant("ctl", ctl, rwm),
            ],
        );
        written_by_its_keeper(own.clone());
        check(process_kill(driver.process).is_ok(), b"kill");
        j.wait_end(driver);
        // Sa fin est annoncée : la place est déjà libre.
        mark(own.clone(), AFTER);
        stays(own.clone());
        check(handle_close(driver.process).is_ok(), b"close driver");
        j.dies_of_a_page_fault(keeper, 0, KEEPERS);
    }
    say(&[b"revoke-probe: author killed, its memory revoked before its end is announced; started again on the same place\n"]);
}
