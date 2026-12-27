//! Sonde `iommu-edu` (0.18.0, demande W1) : un pilote d'essai fait faire
//! au périphérique `edu` de QEMU (moteur DMA d'école) des copies dans sa
//! mémoire DMA, puis une écriture hors d'elle. Avec l'IOMMU, la page
//! attachée par `memory_attach` est la seule que le périphérique
//! atteint : l'écriture au-dehors est refusée (le noyau l'écrit au
//! journal) et le périphérique continue de servir ; la page fermée, une
//! écriture là aussi est refusée. Sans IOMMU, la sonde le constate.
//! Depuis 0.19.0 (demande W2), un bloc DMA de 1 024 pages pris hors de
//! l'arène est attaché et reçoit une copie dans sa dernière page ; un
//! second bloc dépasse le quota du manifeste.
//! Depuis 0.21.0 (remappage des interruptions), `edu` lève un MSI avec le
//! message que donne le noyau, reçu par notification ; si ce message est
//! au format remappable, la sonde forge deux messages (entrée 250, absente
//! de la table, puis entrée 300, au-delà) : l'unité les refuse, le noyau
//! l'écrit au journal, et le vrai message passe encore. Un message au
//! format compatible n'est pas essayé : QEMU le laisse passer (il ne
//! modélise pas `GSTS.CFIS`), une unité réelle le refuse.
//! Depuis 0.22.0 (demande K3), une surface de 4 pages de mémoire anonyme
//! est épinglée par une poignée de lecture seule (`memory_pin`), attachée
//! à `edu`, puis toutes ses poignées fermées : `edu` relit encore chaque
//! page par DMA, et son écriture dans une page épinglée est refusée par
//! l'IOMMU (épingle de lecture seule) ; l'épingle fermée, la page lui est
//! retirée.
//!
//! Poignées, dans l'ordre du manifeste : copie des tables (2), racine des
//! périphériques (3), arène DMA (4), racine des interruptions (5).
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_acpi::PhysicalMemory;
use basalte_acpi::enumerate::CopyView;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, DMA_BLOCK_PAGES_MAX, Error, INIT_SELF, Rights,
    clock_now, debug_write, dma_confined, handle_close, handle_duplicate, handle_info,
    interrupt_ack, interrupt_bind, interrupt_create, interrupt_msi_message, interrupt_trigger,
    memory_attach, memory_create, memory_create_dma, memory_derive, memory_map, memory_physical,
    memory_pin, memory_pin_page, memory_unmap, notification_create, process_exit,
    system_interrupt_counts, system_interrupt_strays, wait,
};

#[used]
static TEST_BUILD: [u8; 29] = *b"BASALTE-TEST-BUILD: iommu-edu";

const TABLES: u64 = 2;
const DEVICE_ROOT: u64 = 3;
const ARENA: u64 = 4;
const IRQ_ROOT: u64 = 5;

const PAGE: u64 = 4096;
const TABLES_VA: u64 = 64 << 30;
const CONFIG_VA: u64 = 65 << 30;
const BAR_VA: u64 = 66 << 30;
const WINDOW_VA: u64 = 67 << 30;
const OUTSIDE_VA: u64 = 68 << 30;
const VIEW_VA: u64 = 69 << 30;
const BLOCK_VA: u64 = 70 << 30;
const SURFACE_VA: u64 = 71 << 30;
const COPY_VA: u64 = 72 << 30;
/// Pages de la surface épinglée (0.22.0).
const SURFACE_PAGES: u64 = 4;
/// Pages d'un bloc DMA (0.19.0) : au-delà des 512 d'une réclamation de
/// Quartz, le plus grand bloc permis.
const BLOCK_PAGES: u64 = DMA_BLOCK_PAGES_MAX;

/// Identité PCI du périphérique `edu` de QEMU (`hw/misc/edu.c`).
const VENDOR_QEMU: u16 = 0x1234;
const DEVICE_EDU: u16 = 0x11E8;

/// Registres du moteur DMA (BAR 0) : source, destination, longueur,
/// commande (bit 0 : en cours ; bit 1 : du tampon interne vers la
/// mémoire).
const DMA_SOURCE: u64 = 0x80;
const DMA_DESTINATION: u64 = 0x88;
const DMA_COUNT: u64 = 0x90;
const DMA_COMMAND: u64 = 0x98;
const DMA_RUN: u64 = 1;
const DMA_TO_MEMORY: u64 = 2;
/// Tampon interne du périphérique, vu à cette adresse par son moteur.
const INTERNAL: u64 = 0x4_0000;
const BYTES: u64 = 64;

const TIMEOUT: u64 = 5_000_000_000;

/// Registres d'interruption de `edu` (BAR 0, accès de 32 bits) : écrire
/// lève l'interruption (MSI si activé), acquitter l'efface.
const IRQ_RAISE: u64 = 0x60;
const IRQ_ACK: u64 = 0x64;
/// Capacité MSI (identifiant 5) ; `edu` la déclare sur 64 bits.
const CAP_MSI: u8 = 5;
/// Bit 4 de l'adresse : format remappable.
const REMAPPABLE: u64 = 1 << 4;
/// Messages forgés : l'entrée 250 (vecteur de la classe de la minuterie,
/// absente de la table), puis l'entrée 300 (au-delà de ses 256 entrées).
const FORGED_ENTRIES: [u64; 2] = [250, 300];

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"edu: FAILED ");
    say(why);
    say(b"\n");
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"(clock)"))
}

/// Une page projetée.
#[derive(Clone, Copy)]
struct Page {
    va: u64,
}

impl Page {
    fn map(h: u64, va: u64, access: u64, why: &[u8]) -> Self {
        Self::map_at(h, va, 0, access, why)
    }

    /// La page `page` de la mémoire de `h`.
    fn map_at(h: u64, va: u64, page: u64, access: u64, why: &[u8]) -> Self {
        if memory_map(u64::from(INIT_SELF), h, va, page, 1, access).is_err() {
            fail(why);
        }
        Self { va }
    }

    fn at(&self, offset: u64) -> *mut u64 {
        check(offset < PAGE && offset.is_multiple_of(8), b"(offset)");
        (self.va + offset) as *mut u64
    }

    fn read(&self, offset: u64) -> u64 {
        // SAFETY: `at` borne le mot dans la page projetée par `map`.
        unsafe { self.at(offset).read_volatile() }
    }

    fn write(&self, offset: u64, value: u64) {
        // SAFETY: comme `read` ; projetée en écriture quand on écrit.
        unsafe { self.at(offset).write_volatile(value) }
    }

    /// Registre de 32 bits (espace de configuration : accès de 4 octets
    /// au plus).
    fn read32(&self, offset: u64) -> u32 {
        check(offset < PAGE && offset.is_multiple_of(4), b"(offset)");
        // SAFETY: mot de 32 bits aligné dans la page projetée par `map`.
        unsafe { ((self.va + offset) as *const u32).read_volatile() }
    }

    fn write32(&self, offset: u64, value: u32) {
        check(offset < PAGE && offset.is_multiple_of(4), b"(offset)");
        // SAFETY: mot de 32 bits aligné dans la page projetée en écriture.
        unsafe { ((self.va + offset) as *mut u32).write_volatile(value) }
    }

    fn write16(&self, offset: u64, value: u16) {
        check(offset < PAGE && offset.is_multiple_of(2), b"(offset)");
        // SAFETY: mot de 16 bits aligné dans la page projetée en écriture.
        unsafe { ((self.va + offset) as *mut u16).write_volatile(value) }
    }

    fn unmap(&self) {
        check(
            memory_unmap(u64::from(INIT_SELF), self.va, 1) == Ok(1),
            b"(unmap)",
        );
    }
}

/// Fenêtre ECAM du segment 0, lue dans la MCFG de la copie des tables.
fn ecam() -> u64 {
    let info = handle_info(TABLES, 0).unwrap_or_else(|_| fail(b"(no ACPI copy)"));
    let pages = info.bytes / PAGE;
    let me = u64::from(INIT_SELF);
    check(
        memory_map(me, TABLES, TABLES_VA, 0, pages, ACCESS_READ).is_ok(),
        b"(ACPI copy not mapped)",
    );
    // SAFETY: `info.bytes` octets projetés en lecture à `TABLES_VA`,
    // retirés après la dernière lecture ; la copie est scellée.
    let copy = unsafe { core::slice::from_raw_parts(TABLES_VA as *const u8, info.bytes as usize) };
    let mut view = CopyView::parse(copy).unwrap_or_else(|_| fail(b"(ACPI copy)"));
    let mcfg = view.find(b"MCFG").unwrap_or_else(|| fail(b"(no MCFG)"));
    let mut entry = [0u8; 16];
    check(
        mcfg.len >= 44 + 16 && view.read(mcfg.addr + 44, &mut entry),
        b"(MCFG without a window)",
    );
    let base = u64::from_le_bytes(entry[..8].try_into().unwrap_or([0; 8]));
    check(
        entry[8] == 0 && entry[9] == 0 && entry[10] == 0,
        b"(MCFG segment)",
    );
    let mut done = 0;
    while done < pages {
        match memory_unmap(me, TABLES_VA + done * PAGE, pages - done) {
            Ok(n) if n >= 1 => done += n,
            _ => fail(b"(ACPI copy not unmapped)"),
        }
    }
    base
}

/// Page de configuration du premier `edu` du bus 0 à partir de `first` :
/// (poignée, projection à `va`, numéro).
fn find(base: u64, first: u64, va: u64) -> (u64, Page, u64) {
    let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP).bits());
    for slot in first..32 {
        let h = memory_derive(
            DEVICE_ROOT,
            (base >> 12) + (slot << 3),
            1,
            rights,
            CACHE_UNCACHED,
        )
        .unwrap_or_else(|_| fail(b"(ECAM page)"));
        let page = Page::map(h, va, ACCESS_READ | ACCESS_WRITE, b"(ECAM map)");
        let id = page.read32(0);
        if id as u16 == VENDOR_QEMU && (id >> 16) as u16 == DEVICE_EDU {
            return (h, page, slot);
        }
        page.unmap();
        check(handle_close(h).is_ok(), b"(ECAM close)");
    }
    fail(b"(no edu on bus 0)")
}

/// Attend sans tourner (le cœur se repose : le noyau relève les fautes
/// de l'IOMMU avant chaque repos) que le moteur ait fini.
fn finish(regs: &Page, pause: u64) {
    let end = now() + TIMEOUT;
    loop {
        let _ = wait(pause, now() + 10_000_000);
        if regs.read(DMA_COMMAND) & DMA_RUN == 0 {
            return;
        }
        check(now() < end, b"(DMA never ended)");
    }
}

/// Copie `BYTES` octets par le moteur : de `source` vers `destination`,
/// dans le sens `direction`.
fn dma(regs: &Page, pause: u64, source: u64, destination: u64, direction: u64) {
    regs.write(DMA_SOURCE, source);
    regs.write(DMA_DESTINATION, destination);
    regs.write(DMA_COUNT, BYTES);
    regs.write(DMA_COMMAND, DMA_RUN | direction);
    finish(regs, pause);
    // Le noyau relève la faute éventuelle avant le repos qui suit.
    let _ = wait(pause, now() + 50_000_000);
}

fn pattern(i: u64) -> u64 {
    0xED00_0000_0000_0000 | (i * 0x0101_0101)
}

/// Vrai si les `BYTES` octets à `offset` de `page` sont nuls.
fn untouched(page: &Page, offset: u64) -> bool {
    (0..BYTES / 8).all(|i| page.read(offset + 8 * i) == 0)
}

/// Motif de la page `page` de la surface, mot `i`.
fn surface_word(page: u64, i: u64) -> u64 {
    0x5F00_0000_0000_0000 | page << 32 | i
}

/// Surface épinglée (0.22.0, K3) : 4 pages anonymes écrites, épinglées
/// par une poignée de lecture seule, attachées à `edu`, toutes leurs
/// poignées fermées ; `edu` les relit encore, ne peut pas y écrire, et ne
/// les atteint plus l'épingle fermée.
fn pinned(config_h: u64, regs: &Page, pause: u64) {
    let me = u64::from(INIT_SELF);
    let surface = memory_create(SURFACE_PAGES).unwrap_or_else(|_| fail(b"(surface)"));
    check(
        memory_map(
            me,
            surface,
            SURFACE_VA,
            0,
            SURFACE_PAGES,
            ACCESS_READ | ACCESS_WRITE,
        )
        .is_ok(),
        b"(surface map)",
    );
    for page in 0..SURFACE_PAGES {
        let p = Page {
            va: SURFACE_VA + page * PAGE,
        };
        for i in 0..BYTES / 8 {
            p.write(8 * i, surface_word(page, i));
        }
    }
    let read_only = handle_duplicate(surface, u64::from(Rights::READ.bits()), 0, 0)
        .unwrap_or_else(|_| fail(b"(read-only surface)"));
    let pin = memory_pin(ARENA, read_only).unwrap_or_else(|_| fail(b"(memory_pin)"));
    let frames: [u64; SURFACE_PAGES as usize] = core::array::from_fn(|i| {
        memory_pin_page(pin, i as u64).unwrap_or_else(|_| fail(b"(pin page)"))
    });
    check(memory_attach(pin, config_h).is_ok(), b"(pin attach)");
    // L'application lâche sa surface : projection retirée, poignées fermées.
    let mut done = 0;
    while done < SURFACE_PAGES {
        match memory_unmap(me, SURFACE_VA + done * PAGE, SURFACE_PAGES - done) {
            Ok(n) if n >= 1 => done += n,
            _ => fail(b"(surface unmap)"),
        }
    }
    check(
        handle_close(surface).is_ok() && handle_close(read_only).is_ok(),
        b"(surface close)",
    );
    say(b"edu: a 4-page surface pinned read-only, its own handles closed\n");
    // Une écriture dans une page épinglée, avant toute lecture (l'unité
    // de QEMU ne signale pas un refus d'écriture sur une traduction déjà
    // en cache) : l'épingle est de lecture seule.
    dma(regs, pause, INTERNAL, frames[1] + 0x800, DMA_TO_MEMORY);
    // Une page de l'arène, attachée, reçoit chaque page relue par `edu` :
    // avec `WRITE`, sans quoi le périphérique n'y écrit pas (0.28.0, audit
    // B1 ; jusque-là, `memory_attach` ouvrait en écriture sans ce droit).
    let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP | Rights::DMA).bits());
    let copy =
        memory_derive(ARENA, 2, 1, rights, CACHE_UNCACHED).unwrap_or_else(|_| fail(b"(copy page)"));
    let at = memory_physical(copy).unwrap_or_else(|_| fail(b"(copy address)"));
    check(memory_attach(copy, config_h).is_ok(), b"(copy attach)");
    let c = Page::map(copy, COPY_VA, ACCESS_READ, b"(copy map)");
    for (page, &frame) in frames.iter().enumerate() {
        dma(regs, pause, frame, INTERNAL, 0);
        dma(
            regs,
            pause,
            INTERNAL,
            at + page as u64 * 0x100,
            DMA_TO_MEMORY,
        );
        check(
            (0..BYTES / 8)
                .all(|i| c.read(page as u64 * 0x100 + 8 * i) == surface_word(page as u64, i)),
            b"(pinned page not read back)",
        );
    }
    say(b"edu: each pinned page read back by DMA after the surface was let go\n");
    // L'écriture tentée plus haut a-t-elle atteint la page épinglée ?
    dma(regs, pause, frames[1] + 0x800, INTERNAL, 0);
    dma(regs, pause, INTERNAL, at + 0x800, DMA_TO_MEMORY);
    if (0..BYTES / 8).all(|i| c.read(0x800 + 8 * i) == 0) {
        say(b"edu: write into a read-only pinned page blocked\n");
    } else {
        say(b"edu: write into a read-only pinned page landed, DMA not confined\n");
    }
    // L'épingle fermée, la page sort du domaine de `edu`.
    check(handle_close(pin).is_ok(), b"(pin close)");
    dma(regs, pause, frames[0], INTERNAL, 0);
    dma(regs, pause, INTERNAL, at + 0xC00, DMA_TO_MEMORY);
    if (0..BYTES / 8).all(|i| c.read(0xC00 + 8 * i) == 0) {
        say(b"edu: a page of a closed pin no longer read\n");
    } else {
        say(b"edu: a page of a closed pin still read, DMA not confined\n");
    }
    c.unmap();
}

/// Décalage de la capacité MSI dans l'espace de configuration.
fn msi_capability(config: &Page) -> u64 {
    let mut at = u64::from(config.read32(0x34) & 0xFC);
    while at != 0 {
        let head = config.read32(at);
        if head as u8 == CAP_MSI {
            return at;
        }
        at = u64::from((head >> 8) & 0xFC);
    }
    fail(b"(no MSI capability)")
}

/// Écrit le message MSI (capacité de 64 bits) et l'active.
fn set_message(config: &Page, msi: u64, (address, data): (u64, u64)) {
    config.write32(msi + 4, address as u32);
    config.write32(msi + 8, (address >> 32) as u32);
    config.write32(msi + 12, data as u32);
    let control = (config.read32(msi) >> 16) as u16;
    check(control & 0x80 != 0, b"(MSI without 64-bit addresses)");
    config.write16(msi + 2, control | 1);
}

/// Lève l'interruption de `edu` ; vrai si elle arrive sur `signal` avant
/// `limit` ns (acquittée au périphérique et au noyau).
fn raise(regs: &Page, irq: u64, signal: u64, limit: u64) -> bool {
    regs.write32(IRQ_RAISE, 1);
    let got = wait(signal, now() + limit) == Ok(1);
    regs.write32(IRQ_ACK, 1);
    if got {
        check(interrupt_ack(irq).is_ok(), b"(interrupt_ack)");
    }
    got
}

/// Interruptions de périphérique reçues par chaque cœur (0 au-delà des
/// cœurs en service).
fn received(cpus: u64) -> [u64; MAX_CPUS as usize] {
    let mut counts = [0; MAX_CPUS as usize];
    for (cpu, count) in counts.iter_mut().enumerate().take(cpus as usize) {
        *count = system_interrupt_counts(IRQ_ROOT, cpu as u64)
            .unwrap_or_else(|_| fail(b"(system_stats)"))
            .0;
    }
    counts
}

/// Cœurs suivis par [`directed`].
const MAX_CPUS: u64 = 8;

/// K6 (0.26.0) : un vecteur par cœur en service, de 0 au premier que
/// `interrupt_create` refuse ; le MSI de `edu`, programmé du message de
/// chacun, arrive à ce cœur et à lui seul (comptes de `system_stats`).
/// Rend le nombre de cœurs.
fn directed(config: &Page, regs: &Page, msi: u64, signal: u64) -> u64 {
    let mut cpus = 0;
    while cpus < MAX_CPUS {
        match interrupt_create(IRQ_ROOT, cpus) {
            Ok(irq) => check(handle_close(irq).is_ok(), b"(close)"),
            Err(Error::InvalidArgument) => break,
            Err(_) => fail(b"(interrupt_create on a cpu)"),
        }
        cpus += 1;
    }
    for cpu in 0..cpus {
        let irq = interrupt_create(IRQ_ROOT, cpu).unwrap_or_else(|_| fail(b"(interrupt_create)"));
        check(interrupt_bind(irq, signal, 1).is_ok(), b"(interrupt_bind)");
        let message = interrupt_msi_message(irq).unwrap_or_else(|_| fail(b"(MSI message)"));
        set_message(config, msi, message);
        let before = received(cpus);
        check(raise(regs, irq, signal, TIMEOUT), b"(no directed MSI)");
        let after = received(cpus);
        for other in 0..cpus as usize {
            let got = after[other] - before[other];
            let wanted = u64::from(other as u64 == cpu);
            check(got == wanted, b"(directed MSI taken by another cpu)");
        }
        check(handle_close(irq).is_ok(), b"(close)");
    }
    cpus
}

/// MSI de `edu` (0.21.0) : le message du noyau, puis, interruptions
/// remappées, deux messages forgés refusés par l'unité.
fn interrupts(config: &Page, regs: &Page) {
    let signal = notification_create().unwrap_or_else(|_| fail(b"(signal)"));
    let irq = interrupt_create(IRQ_ROOT, 0).unwrap_or_else(|_| fail(b"(interrupt_create)"));
    check(interrupt_bind(irq, signal, 1).is_ok(), b"(interrupt_bind)");
    let message = interrupt_msi_message(irq).unwrap_or_else(|_| fail(b"(MSI message)"));
    let msi = msi_capability(config);
    set_message(config, msi, message);
    check(raise(regs, irq, signal, TIMEOUT), b"(no MSI)");
    if message.0 & REMAPPABLE == 0 {
        say(b"edu: MSI delivered in compatibility format, interrupts not remapped\n");
        // A-4 et C2 de l'audit (0.36.0) : même adresse, livraison NMI
        // (bits 10:8 de la donnée = 100).
        set_message(config, msi, (message.0, 0x400));
        check(
            !raise(regs, irq, signal, 50_000_000),
            b"(forged NMI delivered as an interrupt)",
        );
        say(b"edu: a forged NMI message did not stop the kernel\n");
        let cpus = directed(config, regs, msi, signal);
        say_directed(cpus);
        if cpus > 1 {
            strays(config, regs, msi, signal);
        }
        return;
    }
    say(b"edu: MSI delivered through the remapping table\n");
    for entry in FORGED_ENTRIES {
        set_message(config, msi, (0xFEE0_0000 | entry << 5 | REMAPPABLE, 0));
        // Le noyau relève la faute avant le repos de ce cœur.
        check(
            !raise(regs, irq, signal, 50_000_000),
            b"(forged MSI delivered)",
        );
    }
    say(b"edu: forged MSIs refused, entry 250 absent and entry 300 beyond the table\n");
    set_message(config, msi, message);
    check(
        raise(regs, irq, signal, TIMEOUT),
        b"(no MSI after the forged ones)",
    );
    say(b"edu: MSI still delivered after that\n");
    storm(config, regs, msi, (irq, signal));
    check(handle_close(irq).is_ok(), b"(close)");
    say_directed(directed(config, regs, msi, signal));
}

/// Mises en étranglement depuis le démarrage.
fn throttled() -> u64 {
    system_interrupt_strays(IRQ_ROOT, 1)
        .unwrap_or_else(|_| fail(b"(system_stats)"))
        .2
}

/// C2 de l'audit et sa relecture (0.36.0), sans remappage : `edu` envoie au
/// cœur 1 le vecteur d'un autre cœur. Un message n'y étrangle rien ; une
/// tempête l'est, une fois par battement au plus, et le vecteur légitime du
/// cœur 1, de même classe ou plus bas, est encore servi.
fn strays(config: &Page, regs: &Page, msi: u64, signal: u64) {
    let create = |cpu| {
        let irq = interrupt_create(IRQ_ROOT, cpu).unwrap_or_else(|_| fail(b"(interrupt_create)"));
        let message = interrupt_msi_message(irq).unwrap_or_else(|_| fail(b"(MSI message)"));
        (irq, message)
    };
    let (kept, served) = create(1);
    let (other, foreign) = create(0);
    check(interrupt_bind(kept, signal, 1).is_ok(), b"(interrupt_bind)");
    check(served.1 & 0xF0 <= foreign.1 & 0xF0, b"(vector classes)");
    // Le vecteur du cœur 0, à l'adresse du cœur 1.
    let stray = (served.0, foreign.1);
    set_message(config, msi, stray);
    let before = throttled();
    check(!raise(regs, kept, signal, 30_000_000), b"(stray delivered)");
    check(throttled() == before, b"one stray MSI throttles a cpu");
    set_message(config, msi, served);
    check(
        raise(regs, kept, signal, TIMEOUT),
        b"(no MSI after a stray one)",
    );
    set_message(config, msi, stray);
    let ticks = || {
        system_interrupt_counts(IRQ_ROOT, 1)
            .unwrap_or_else(|_| fail(b"(system_stats)"))
            .1
    };
    let start = ticks();
    while ticks() < start + 10 {
        regs.write32(IRQ_RAISE, 1);
        regs.write32(IRQ_ACK, 1);
    }
    let (held, during) = (throttled() - before, ticks() - start);
    check(held > 0, b"a flood of stray MSIs is not throttled");
    check(
        held <= during + 1,
        b"stray MSIs throttled more than once per tick",
    );
    set_message(config, msi, served);
    check(
        raise(regs, kept, signal, TIMEOUT),
        b"(no MSI after the flood)",
    );
    check(
        handle_close(kept).is_ok() && handle_close(other).is_ok(),
        b"(close)",
    );
    say(b"edu: one stray MSI holds nothing back on another cpu, a flood is throttled\n");
}

/// Interruptions de périphérique reçues, tous cœurs réunis.
fn received_in_all() -> u64 {
    (0..MAX_CPUS)
        .map_while(|cpu| system_interrupt_counts(IRQ_ROOT, cpu).ok())
        .map(|(device, _)| device)
        .sum()
}

/// Tours de la tempête de [`storm`].
const STORM_ROUNDS: u64 = 32;

/// C1 de l'audit (0.36.0), interruptions remappées : `edu` inonde un
/// vecteur que son pilote n'acquitte jamais ; `victim`, d'un vecteur plus
/// bas (retenu avec lui par la priorité de tâche), est reçu à chaque tour
/// sans attendre un battement. Puis le vecteur rendu : `edu`, qui garde
/// son message, n'interrompt plus personne.
fn storm(config: &Page, regs: &Page, msi: u64, (victim, signal): (u64, u64)) {
    let unheard = notification_create().unwrap_or_else(|_| fail(b"(notification)"));
    let flood = interrupt_create(IRQ_ROOT, 0).unwrap_or_else(|_| fail(b"(interrupt_create)"));
    check(
        interrupt_bind(flood, unheard, 1).is_ok(),
        b"(interrupt_bind)",
    );
    let kept = interrupt_msi_message(flood).unwrap_or_else(|_| fail(b"(MSI message)"));
    set_message(config, msi, kept);
    let mut late = 0;
    for _ in 0..STORM_ROUNDS {
        for _ in 0..4 {
            regs.write32(IRQ_RAISE, 1);
            regs.write32(IRQ_ACK, 1);
        }
        let before = received_in_all();
        check(interrupt_trigger(victim).is_ok(), b"(interrupt_trigger)");
        late += u64::from(received_in_all() == before);
        check(wait(signal, now() + TIMEOUT) == Ok(1), b"(victim lost)");
        check(interrupt_ack(victim).is_ok(), b"(interrupt_ack)");
    }
    check(late == 0, b"a flooded vector holds the others back");
    say(b"edu: a flooded vector holds no other back\n");
    check(handle_close(flood).is_ok(), b"(close)");
    let before = received_in_all();
    regs.write32(IRQ_RAISE, 1);
    regs.write32(IRQ_ACK, 1);
    check(
        wait(signal, now() + 50_000_000).is_err(),
        b"(victim signalled)",
    );
    check(
        received_in_all() == before,
        b"a device still interrupts by a vector given back",
    );
    check(handle_close(unheard).is_ok(), b"(close)");
    say(b"edu: a vector given back no longer interrupts\n");
}

/// `edu: MSI directed to each of <n> cpus, taken there only`.
fn say_directed(cpus: u64) {
    let mut line = *b"edu: MSI directed to each of 0 cpus, taken there only\n";
    line[29] = b'0' + cpus as u8;
    say(&line);
}

/// Décodage de la mémoire et maîtrise du bus (commande PCI, bits 1 et 2) ;
/// rend les registres, projetés à `va`, et l'ancienne commande.
fn start(config: &Page, va: u64) -> (Page, u16) {
    let command = config.read32(4) as u16;
    config.write16(4, command | 0x6);
    let bar = u64::from(config.read32(0x10) & 0xFFFF_FFF0);
    check(bar != 0, b"(BAR 0 not assigned)");
    let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP).bits());
    let h = memory_derive(DEVICE_ROOT, bar >> 12, 1, rights, CACHE_UNCACHED)
        .unwrap_or_else(|_| fail(b"(BAR 0)"));
    let regs = Page::map(h, va, ACCESS_READ | ACCESS_WRITE, b"(BAR 0 map)");
    (regs, command)
}

/// Place de la carte graphique intégrée sur le bus 0.
const DISPLAY_SLOT: u64 = 2;
/// Pages d'essai de la mémoire volée simulée, et mémoire vive de la machine
/// d'essai où la chercher.
const IMAGE_PAGES: u64 = 16;
const SEARCHED_PAGES: core::ops::Range<u64> = 0x1000..0x2_0000;

/// La mémoire volée simulée (`selftest-display-regions`) : adresse, nombre de
/// pages, poignée de ses `IMAGE_PAGES` premières. C'est la seule plage de
/// cette taille que la racine des périphériques donne dans la mémoire vive ;
/// elle s'arrête à la première page que la racine refuse.
fn image() -> (u64, u64, u64) {
    let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP).bits());
    // Vrai si la racine donne les `count` pages à `first`.
    let given = |first: u64, count: u64| {
        memory_derive(DEVICE_ROOT, first, count, rights, CACHE_UNCACHED)
            .is_ok_and(|h| handle_close(h).is_ok())
    };
    let Some(inside) = SEARCHED_PAGES
        .step_by(IMAGE_PAGES as usize)
        .find(|&page| given(page, IMAGE_PAGES))
    else {
        fail(b"(no stolen memory)")
    };
    let below = (1..inside).find(|n| !given(inside - n, 1)).unwrap_or(1);
    let first = inside + 1 - below;
    let above = (IMAGE_PAGES..).find(|n| !given(first + n, 1));
    let h = memory_derive(DEVICE_ROOT, first, IMAGE_PAGES, rights, CACHE_UNCACHED)
        .unwrap_or_else(|_| fail(b"(stolen memory)"));
    (first * PAGE, above.unwrap_or(IMAGE_PAGES), h)
}

/// 0.40.0 (D-ESSAI-IOMMU) : la carte à la place de la carte graphique lit
/// l'image du micrologiciel sans que personne l'attache, une fois attachée,
/// et une fois son pilote parti ; elle n'y écrit dans aucun de ces états, et
/// la carte voisine ne la lit pas.
fn inherited(ecam: u64, config_h: u64, regs: &Page, pause: u64) {
    let (at, pages, handle) = image();
    let image = Page::map_at(
        handle,
        OUTSIDE_VA,
        0,
        ACCESS_READ | ACCESS_WRITE,
        b"(image map)",
    );
    // La page que lira la carte voisine : le motif, jamais zéro.
    let shown = Page::map_at(
        handle,
        OUTSIDE_VA + PAGE,
        8,
        ACCESS_READ | ACCESS_WRITE,
        b"(image map)",
    );
    for i in 0..BYTES / 8 {
        shown.write(8 * i, pattern(i));
    }
    shown.unmap();
    let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP | Rights::DMA).bits());
    let window =
        || memory_derive(ARENA, 0, 1, rights, CACHE_UNCACHED).unwrap_or_else(|_| fail(b"(window)"));
    // Le motif `n` écrit dans l'image, lu par la carte dans son tampon.
    let read = |n: u64| {
        for i in 0..BYTES / 8 {
            image.write(8 * i, pattern(i) + n);
        }
        dma(regs, pause, at, INTERNAL, 0);
    };
    // Le tampon de la carte porte-t-il le motif `n` ? Copié dans `h`, qui
    // lui est attachée.
    let holds = |n: u64, h: u64| {
        let to = memory_physical(h).unwrap_or_else(|_| fail(b"(window address)"));
        dma(regs, pause, INTERNAL, to, DMA_TO_MEMORY);
        let w = Page::map(h, WINDOW_VA, ACCESS_READ, b"(window map)");
        let same = (0..BYTES / 8).all(|i| w.read(8 * i) == pattern(i) + n);
        w.unmap();
        same
    };
    // Une écriture par état, chacune dans sa page, jamais lue avant : l'unité
    // de QEMU ne signale pas un refus d'écriture sur une traduction déjà en
    // cache. Le motif attendu n'est jamais celui du tampon de la carte.
    let refuses = |page: u64, why: &[u8]| {
        let kept = Page::map_at(
            handle,
            OUTSIDE_VA + PAGE,
            page,
            ACCESS_READ | ACCESS_WRITE,
            why,
        );
        for i in 0..BYTES / 8 {
            kept.write(8 * i, pattern(i) + 100 + page);
        }
        dma(regs, pause, INTERNAL, at + page * PAGE, DMA_TO_MEMORY);
        check(
            (0..BYTES / 8).all(|i| kept.read(8 * i) == pattern(i) + 100 + page),
            why,
        );
        kept.unmap();
    };
    refuses(5, b"(the image was written by DMA before any attach)");
    // Les pages qui bordent la mémoire volée : au noyau de dire s'il les
    // refuse.
    dma(regs, pause, at - PAGE, INTERNAL, 0);
    dma(regs, pause, at + pages * PAGE, INTERNAL, 0);
    say(b"edu: pages around the stolen memory tried\n");
    read(1);
    let first = window();
    check(memory_attach(first, config_h).is_ok(), b"(memory_attach)");
    check(holds(1, first), b"(image not read before any attach)");
    say(b"edu: firmware image read before any attach, not written\n");
    refuses(6, b"(the image was written by DMA once attached)");
    read(2);
    check(holds(2, first), b"(image not read once attached)");
    say(b"edu: firmware image still read once attached, not written\n");
    check(handle_close(first).is_ok(), b"(window close)");
    refuses(7, b"(the image was written by DMA after its driver)");
    read(3);
    let second = window();
    check(memory_attach(second, config_h).is_ok(), b"(memory_attach)");
    check(holds(3, second), b"(image not read after its driver)");
    say(b"edu: firmware image still read after its driver, not written\n");
    // La carte voisine : son tampon reste à zéro.
    let (other_h, config, _) = find(ecam, DISPLAY_SLOT + 1, CONFIG_VA + PAGE);
    let (other, _) = start(&config, BAR_VA + PAGE);
    dma(&other, pause, at + 8 * PAGE, INTERNAL, 0);
    let third = memory_derive(ARENA, 1, 1, rights, CACHE_UNCACHED)
        .unwrap_or_else(|_| fail(b"(other window)"));
    check(memory_attach(third, other_h).is_ok(), b"(other attach)");
    // Attachée, dans son propre domaine : pas davantage.
    dma(&other, pause, at + 8 * PAGE, INTERNAL, 0);
    let to = memory_physical(third).unwrap_or_else(|_| fail(b"(window address)"));
    dma(&other, pause, INTERNAL, to, DMA_TO_MEMORY);
    let w = Page::map(third, WINDOW_VA, ACCESS_READ, b"(window map)");
    check(untouched(&w, 0), b"(image read by another card)");
    say(b"edu: firmware image hidden from another card, attached or not\n");
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_: u64) -> ! {
    let pause = notification_create().unwrap_or_else(|_| fail(b"(notification)"));
    let ecam = ecam();
    let (config_h, config, slot) = find(ecam, 0, CONFIG_VA);
    let (regs, command) = start(&config, BAR_VA);
    // 0.43.0 : ce que dit le noyau, que la suite met à l'épreuve.
    match dma_confined(config_h) {
        Ok(true) => say(b"edu: the kernel says its DMA is confined\n"),
        Ok(false) => say(b"edu: the kernel says its DMA is not confined\n"),
        Err(_) => fail(b"(dma_confined)"),
    }
    check(
        dma_confined(DEVICE_ROOT).is_err(),
        b"(dma_confined of the root)",
    );
    // 0.44.1 : derrière un pont (bus 1), rien n'est promis, IOMMU ou pas.
    let read = u64::from(Rights::READ.bits());
    let behind = memory_derive(
        DEVICE_ROOT,
        (ecam >> 12) + (1 << 8),
        1,
        read,
        CACHE_UNCACHED,
    )
    .unwrap_or_else(|_| fail(b"(ECAM page of bus 1)"));
    check(
        dma_confined(behind) == Ok(false),
        b"(dma_confined behind a bridge)",
    );
    check(handle_close(behind).is_ok(), b"(ECAM close)");
    let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP).bits());
    // À la place de la carte graphique intégrée (scénario
    // `iommu-inherited-screen`) : l'image du micrologiciel, et rien d'autre.
    if slot == DISPLAY_SLOT {
        inherited(ecam, config_h, &regs, pause);
        process_exit(0);
    }

    // Deux pages voisines de l'arène : la première attachée à `edu`, la
    // seconde non ; une vue sans `DMA` de la première, gardée après sa fin.
    let dma_rights = rights | u64::from(Rights::DMA.bits());
    let duplicate = u64::from(Rights::DUPLICATE.bits());
    let window = memory_derive(ARENA, 0, 1, dma_rights | duplicate, CACHE_UNCACHED)
        .unwrap_or_else(|_| fail(b"(window)"));
    let outside = memory_derive(ARENA, 1, 1, dma_rights, CACHE_UNCACHED)
        .unwrap_or_else(|_| fail(b"(outside)"));
    let view = memory_derive(
        window,
        0,
        1,
        u64::from((Rights::READ | Rights::MAP).bits()),
        CACHE_UNCACHED,
    )
    .unwrap_or_else(|_| fail(b"(view)"));
    let at = memory_physical(window).unwrap_or_else(|_| fail(b"(window address)"));
    let beyond = memory_physical(outside).unwrap_or_else(|_| fail(b"(outside address)"));
    // D-2 de l'audit (0.36.0) : une carte jamais attachée ne voit rien de
    // l'arène. Son tampon est encore à zéro : la page porte un motif, que
    // l'écriture effacerait.
    let o = Page::map(
        outside,
        OUTSIDE_VA,
        ACCESS_READ | ACCESS_WRITE,
        b"(outside map)",
    );
    for i in 0..BYTES / 8 {
        o.write(0x200 + 8 * i, pattern(i));
    }
    dma(&regs, pause, INTERNAL, beyond + 0x200, DMA_TO_MEMORY);
    if (0..BYTES / 8).all(|i| o.read(0x200 + 8 * i) == pattern(i)) {
        say(b"edu: never attached, its write into the arena blocked\n");
    } else {
        say(b"edu: never attached, its write into the arena landed, DMA not confined\n");
    }
    check(memory_attach(window, config_h).is_ok(), b"(memory_attach)");
    let mut line = *b"edu: found at 00:00.0, one page of the arena attached\n";
    line[17] = b'0' + (slot / 10) as u8;
    line[18] = b'0' + (slot % 10) as u8;
    say(&line);

    let w = Page::map(
        window,
        WINDOW_VA,
        ACCESS_READ | ACCESS_WRITE,
        b"(window map)",
    );
    let v = Page::map(view, VIEW_VA, ACCESS_READ, b"(view map)");
    for i in 0..BYTES / 8 {
        w.write(8 * i, pattern(i));
    }
    dma(&regs, pause, at, INTERNAL, 0);
    dma(&regs, pause, INTERNAL, at + 0x800, DMA_TO_MEMORY);
    check(
        (0..BYTES / 8).all(|i| w.read(0x800 + 8 * i) == pattern(i)),
        b"(copy through the window)",
    );
    say(b"edu: 64 bytes copied into its window and back\n");

    dma(&regs, pause, INTERNAL, beyond, DMA_TO_MEMORY);
    if untouched(&o, 0) {
        say(b"edu: write outside its window blocked, memory unchanged\n");
    } else {
        say(b"edu: write outside its window landed, DMA not confined\n");
    }
    dma(&regs, pause, INTERNAL, at + 0xC00, DMA_TO_MEMORY);
    check(
        (0..BYTES / 8).all(|i| w.read(0xC00 + 8 * i) == pattern(i)),
        b"(copy after the fault)",
    );
    say(b"edu: still copying into its window after that\n");

    // La page fermée (projection retirée, poignée fermée) : elle sort du
    // domaine ; la vue sans `DMA` la garde lisible.
    w.unmap();
    check(handle_close(window).is_ok(), b"(window close)");
    dma(&regs, pause, INTERNAL, at + 0x400, DMA_TO_MEMORY);
    if untouched(&v, 0x400) {
        say(b"edu: write into its closed window blocked\n");
    } else {
        say(b"edu: write into its closed window landed, DMA not confined\n");
    }
    // Un bloc DMA de 1 024 pages pris hors de l'arène (0.19.0, W2),
    // attaché à `edu`, qui écrit dans sa dernière page ; un second bloc
    // dépasse le quota du manifeste (8 Mio).
    let block = memory_create_dma(ARENA, BLOCK_PAGES).unwrap_or_else(|_| fail(b"(DMA block)"));
    let base = memory_physical(block).unwrap_or_else(|_| fail(b"(block address)"));
    check(memory_attach(block, config_h).is_ok(), b"(block attach)");
    let last = (BLOCK_PAGES - 1) * PAGE;
    check(
        memory_map(
            u64::from(INIT_SELF),
            block,
            BLOCK_VA,
            BLOCK_PAGES - 1,
            1,
            ACCESS_READ,
        )
        .is_ok(),
        b"(block map)",
    );
    let b = Page { va: BLOCK_VA };
    check(untouched(&b, 0x100), b"(block not zeroed)");
    dma(&regs, pause, INTERNAL, base + last + 0x100, DMA_TO_MEMORY);
    check(
        (0..BYTES / 8).all(|i| b.read(0x100 + 8 * i) == pattern(i)),
        b"(copy into the block)",
    );
    say(b"edu: 64 bytes copied into the last page of a 1024-page DMA block\n");
    check(
        memory_create_dma(ARENA, BLOCK_PAGES) == Err(Error::QuotaExceeded),
        b"(second block not refused by the quota)",
    );
    say(b"edu: a second 1024-page block refused by its quota\n");

    interrupts(&config, &regs);
    pinned(config_h, &regs, pause);

    // Le périphérique ne fait plus de DMA : maîtrise du bus coupée.
    config.write16(4, command & !0x4);
    process_exit(0)
}
