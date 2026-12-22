//! Sonde `virtio-rng` : un pilote virtio complet en espace utilisateur,
//! avec les seules capacités d'un gestionnaire de périphériques. Elle
//! prouve de bout en bout ce que le noyau offre à un pilote PCI : la
//! fenêtre ECAM lue dans la MCFG de la copie des tables ACPI, les
//! registres d'un BAR projetés, une file en mémoire DMA dont l'adresse
//! physique est donnée par le noyau, une interruption MSI-X reçue par
//! notification.
//!
//! Poignées, dans l'ordre du manifeste : copie des tables (2), racine des
//! périphériques (3), arène DMA (4), racine des interruptions (5).
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_acpi::PhysicalMemory;
use basalte_acpi::enumerate::CopyView;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, INIT_SELF, Rights, clock_now, debug_write,
    handle_close, handle_info, interrupt_ack, interrupt_bind, interrupt_create,
    interrupt_msi_message, memory_derive, memory_map, memory_physical, memory_unmap,
    notification_create, process_exit, wait,
};

#[used]
static TEST_BUILD: [u8; 30] = *b"BASALTE-TEST-BUILD: virtio-rng";

const TABLES: u64 = 2;
const DEVICE_ROOT: u64 = 3;
const ARENA: u64 = 4;
const IRQ_ROOT: u64 = 5;

const PAGE: u64 = 4096;
/// Adresses virtuelles de la sonde, une région par projection.
const TABLES_VA: u64 = 64 << 30;
const CONFIG_VA: u64 = 65 << 30;
const COMMON_VA: u64 = 66 << 30;
const NOTIFY_VA: u64 = 67 << 30;
const MSIX_VA: u64 = 68 << 30;
const QUEUE_VA: u64 = 69 << 30;

/// Identité PCI d'un générateur d'aléa virtio moderne (virtio 1.2, 4.1.2 :
/// 0x1040 + numéro de périphérique 4).
const VENDOR_VIRTIO: u16 = 0x1AF4;
const DEVICE_RNG: u16 = 0x1044;

/// Capacités PCI : propre au vendeur (structures virtio) et MSI-X.
const CAP_VENDOR: u8 = 0x09;
const CAP_MSIX: u8 = 0x11;
/// Structures virtio (`cfg_type`, virtio 1.2, 4.1.4).
const CFG_COMMON: u8 = 1;
const CFG_NOTIFY: u8 = 2;

/// Registres de la structure commune (virtio 1.2, 4.1.4.3).
const DEVICE_FEATURE_SELECT: u64 = 0x00;
const DEVICE_FEATURE: u64 = 0x04;
const DRIVER_FEATURE_SELECT: u64 = 0x08;
const DRIVER_FEATURE: u64 = 0x0C;
const MSIX_CONFIG: u64 = 0x10;
const DEVICE_STATUS: u64 = 0x14;
const QUEUE_SELECT: u64 = 0x16;
const QUEUE_SIZE: u64 = 0x18;
const QUEUE_MSIX_VECTOR: u64 = 0x1A;
const QUEUE_ENABLE: u64 = 0x1C;
const QUEUE_NOTIFY_OFF: u64 = 0x1E;
const QUEUE_DESC: u64 = 0x20;
const QUEUE_DRIVER: u64 = 0x28;
const QUEUE_DEVICE: u64 = 0x30;

const STATUS_ACKNOWLEDGE: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_DRIVER_OK: u8 = 4;
const STATUS_FEATURES_OK: u8 = 8;
const NO_VECTOR: u16 = 0xFFFF;

/// File de la sonde : 8 descripteurs, tout dans une page de l'arène.
const QUEUE: u16 = 8;
const DESC_AT: u64 = 0x000;
const AVAIL_AT: u64 = 0x100;
const USED_AT: u64 = 0x200;
const BUFFER_AT: u64 = 0x800;
const BUFFER_LEN: u32 = 64;
const DESC_WRITE: u16 = 2;

const TIMEOUT: u64 = 2_000_000_000;

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"virtio: FAILED ");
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
    clock_now(0).unwrap_or_else(|_| fail(b"clock"))
}

/// Registres projetés : `pages` pages à `va`, sans cache.
#[derive(Clone, Copy)]
struct Registers {
    va: u64,
    bytes: u64,
}

impl Registers {
    /// Projette `pages` pages de la mémoire `h` à `va`, en lecture et en
    /// écriture.
    fn map(h: u64, va: u64, pages: u64, why: &[u8]) -> Self {
        let access = ACCESS_READ | ACCESS_WRITE;
        if memory_map(u64::from(INIT_SELF), h, va, 0, pages, access).is_err() {
            fail(why);
        }
        Self {
            va,
            bytes: pages * PAGE,
        }
    }

    fn at<T>(&self, offset: u64) -> *mut T {
        check(
            offset + size_of::<T>() as u64 <= self.bytes
                && offset.is_multiple_of(align_of::<T>() as u64),
            b"register outside its mapping",
        );
        (self.va + offset) as *mut T
    }

    fn read<T: Copy>(&self, offset: u64) -> T {
        // SAFETY: `at` a vérifié que le registre tient, aligné, dans les
        // pages projetées en lecture et en écriture par `map`.
        unsafe { self.at::<T>(offset).read_volatile() }
    }

    fn write<T: Copy>(&self, offset: u64, value: T) {
        // SAFETY: comme `read`.
        unsafe { self.at::<T>(offset).write_volatile(value) }
    }
}

/// Dérive de la racine des périphériques les pages qui couvrent
/// `[address, address + len)` et les projette à `va` ; rend les registres
/// décalés au premier octet demandé.
fn device(address: u64, len: u64, va: u64, why: &[u8]) -> (Registers, u64, u64) {
    let first = address / PAGE;
    let pages = (address + len).div_ceil(PAGE) - first;
    let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP).bits());
    let h = memory_derive(DEVICE_ROOT, first, pages, rights, CACHE_UNCACHED)
        .unwrap_or_else(|_| fail(why));
    (Registers::map(h, va, pages, why), address % PAGE, h)
}

/// Fenêtre ECAM du segment 0 : (base, premier bus), lus dans la MCFG de
/// la copie des tables (PCI Firmware 3.3, 4.1.2 : en-tête de 36 octets,
/// 8 réservés, puis des entrées de 16 octets).
fn ecam() -> (u64, u8) {
    let info = handle_info(TABLES, 0).unwrap_or_else(|_| fail(b"(no ACPI copy)"));
    let pages = info.bytes / PAGE;
    let me = u64::from(INIT_SELF);
    if memory_map(me, TABLES, TABLES_VA, 0, pages, ACCESS_READ).is_err() {
        fail(b"(ACPI copy not mapped)");
    }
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
    let segment = u16::from_le_bytes([entry[8], entry[9]]);
    check(segment == 0 && base != 0, b"(MCFG segment)");
    let mut done = 0;
    while done < pages {
        match memory_unmap(me, TABLES_VA + done * PAGE, pages - done) {
            Ok(n) if n >= 1 => done += n,
            _ => fail(b"(ACPI copy not unmapped)"),
        }
    }
    (base, entry[10])
}

/// Cherche le générateur d'aléa sur le premier bus et rend l'espace de
/// configuration de sa fonction, projeté, avec son numéro.
fn find(base: u64) -> (Registers, u64) {
    for slot in 0..32u64 {
        let (page, at, h) = device(base + (slot << 15), PAGE, CONFIG_VA, b"(ECAM page)");
        check(at == 0, b"(ECAM alignment)");
        if page.read::<u16>(0) == VENDOR_VIRTIO && page.read::<u16>(2) == DEVICE_RNG {
            return (page, slot);
        }
        if memory_unmap(u64::from(INIT_SELF), CONFIG_VA, 1) != Ok(1) || handle_close(h).is_err() {
            fail(b"(ECAM page not released)");
        }
    }
    fail(b"(no virtio-rng on bus 0)")
}

/// Adresse physique du BAR `index` (mémoire, 32 ou 64 bits).
fn bar(config: &Registers, index: u8) -> u64 {
    check(index < 6, b"(BAR index)");
    let at = 0x10 + 4 * u64::from(index);
    let low: u32 = config.read(at);
    check(low & 1 == 0, b"(I/O BAR)");
    let mut address = u64::from(low & !0xF);
    if low >> 1 & 3 == 2 {
        check(index < 5, b"(64-bit BAR index)");
        address |= u64::from(config.read::<u32>(at + 4)) << 32;
    }
    check(address != 0, b"(BAR not assigned)");
    address
}

/// Ce que la liste des capacités PCI dit du périphérique.
#[derive(Default)]
struct Layout {
    common: Option<(u8, u32)>,
    notify: Option<(u8, u32, u32)>,
    msix: Option<(u64, u8, u32)>,
}

fn layout(config: &Registers) -> Layout {
    let mut found = Layout::default();
    check(
        config.read::<u16>(0x06) & 0x10 != 0,
        b"(no capability list)",
    );
    let mut at = u64::from(config.read::<u8>(0x34) & !3);
    for _ in 0..48 {
        if at == 0 {
            break;
        }
        match config.read::<u8>(at) {
            CAP_VENDOR => {
                let bar: u8 = config.read(at + 4);
                let offset: u32 = config.read(at + 8);
                match config.read::<u8>(at + 3) {
                    CFG_COMMON if found.common.is_none() => found.common = Some((bar, offset)),
                    CFG_NOTIFY if found.notify.is_none() => {
                        found.notify = Some((bar, offset, config.read(at + 16)));
                    }
                    _ => {}
                }
            }
            CAP_MSIX => {
                let table: u32 = config.read(at + 4);
                found.msix = Some((at, (table & 7) as u8, table & !7));
            }
            _ => {}
        }
        at = u64::from(config.read::<u8>(at + 1) & !3);
    }
    found
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_: u64) -> ! {
    let (base, first_bus) = ecam();
    check(first_bus == 0, b"(first bus)");
    let (config, slot) = find(base);
    let mut line = *b"virtio: rng found at 00:00.0\n";
    line[24] = b'0' + (slot / 10) as u8;
    line[25] = b'0' + (slot % 10) as u8;
    say(&line);

    // Décodage de la mémoire et maîtrise du bus (commande PCI, bits 1 et 2).
    config.write::<u16>(0x04, config.read::<u16>(0x04) | 0x6);
    let found = layout(&config);
    let (common_bar, common_at) = found
        .common
        .unwrap_or_else(|| fail(b"(no common structure)"));
    let (notify_bar, notify_at, multiplier) = found
        .notify
        .unwrap_or_else(|| fail(b"(no notify structure)"));
    let (msix_cap, table_bar, table_at) = found.msix.unwrap_or_else(|| fail(b"(no MSI-X)"));

    let (common, c0, _) = device(
        bar(&config, common_bar) + u64::from(common_at),
        0x38,
        COMMON_VA,
        b"(common structure)",
    );
    let status = |bits: u8| common.write::<u8>(c0 + DEVICE_STATUS, bits);
    status(0);
    let end = now() + TIMEOUT;
    while common.read::<u8>(c0 + DEVICE_STATUS) != 0 {
        check(now() < end, b"(reset)");
        core::hint::spin_loop();
    }
    status(STATUS_ACKNOWLEDGE);
    status(STATUS_ACKNOWLEDGE | STATUS_DRIVER);
    // Seule fonction négociée : VIRTIO_F_VERSION_1 (bit 32).
    common.write::<u32>(c0 + DEVICE_FEATURE_SELECT, 1);
    check(
        common.read::<u32>(c0 + DEVICE_FEATURE) & 1 != 0,
        b"(not a virtio 1 device)",
    );
    common.write::<u32>(c0 + DRIVER_FEATURE_SELECT, 0);
    common.write::<u32>(c0 + DRIVER_FEATURE, 0);
    common.write::<u32>(c0 + DRIVER_FEATURE_SELECT, 1);
    common.write::<u32>(c0 + DRIVER_FEATURE, 1);
    let negotiating = STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK;
    status(negotiating);
    check(
        common.read::<u8>(c0 + DEVICE_STATUS) == negotiating,
        b"(features refused)",
    );

    // Interruption : un vecteur du noyau, lié à une notification, écrit
    // dans l'entrée 0 de la table MSI-X, puis MSI-X activé (bit 15 du mot
    // de contrôle, masque de fonction au bit 14 levé).
    let irq = interrupt_create(IRQ_ROOT, 0).unwrap_or_else(|_| fail(b"(interrupt_create)"));
    let signal = notification_create().unwrap_or_else(|_| fail(b"(notification)"));
    check(interrupt_bind(irq, signal, 1).is_ok(), b"(interrupt_bind)");
    let (address, data) = interrupt_msi_message(irq).unwrap_or_else(|_| fail(b"(MSI message)"));
    let (table, t0, _) = device(
        bar(&config, table_bar) + u64::from(table_at),
        16,
        MSIX_VA,
        b"(MSI-X table)",
    );
    table.write::<u32>(t0, address as u32);
    table.write::<u32>(t0 + 4, (address >> 32) as u32);
    table.write::<u32>(t0 + 8, data as u32);
    table.write::<u32>(t0 + 12, 0);
    let control: u16 = config.read(msix_cap + 2);
    config.write::<u16>(msix_cap + 2, (control | 0x8000) & !0x4000);

    // File 0 dans une page de l'arène DMA : le périphérique reçoit les
    // adresses physiques que le noyau donne pour cette page.
    let rights = u64::from((Rights::READ | Rights::WRITE | Rights::MAP | Rights::DMA).bits());
    let page =
        memory_derive(ARENA, 0, 1, rights, CACHE_UNCACHED).unwrap_or_else(|_| fail(b"(DMA page)"));
    let physical = memory_physical(page).unwrap_or_else(|_| fail(b"(memory_physical)"));
    let queue = Registers::map(page, QUEUE_VA, 1, b"(DMA page not mapped)");
    for at in (0..PAGE).step_by(8) {
        queue.write::<u64>(at, 0);
    }
    common.write::<u16>(c0 + MSIX_CONFIG, NO_VECTOR);
    common.write::<u16>(c0 + QUEUE_SELECT, 0);
    check(
        common.read::<u16>(c0 + QUEUE_SIZE) >= QUEUE,
        b"(queue too small)",
    );
    common.write::<u16>(c0 + QUEUE_SIZE, QUEUE);
    common.write::<u16>(c0 + QUEUE_MSIX_VECTOR, 0);
    check(
        common.read::<u16>(c0 + QUEUE_MSIX_VECTOR) == 0,
        b"(MSI-X vector refused)",
    );
    common.write::<u64>(c0 + QUEUE_DESC, physical + DESC_AT);
    common.write::<u64>(c0 + QUEUE_DRIVER, physical + AVAIL_AT);
    common.write::<u64>(c0 + QUEUE_DEVICE, physical + USED_AT);
    common.write::<u16>(c0 + QUEUE_ENABLE, 1);
    let notify_at = u64::from(notify_at)
        + u64::from(common.read::<u16>(c0 + QUEUE_NOTIFY_OFF)) * u64::from(multiplier);
    let (notify, n0, _) = device(
        bar(&config, notify_bar) + notify_at,
        2,
        NOTIFY_VA,
        b"(notify structure)",
    );
    status(negotiating | STATUS_DRIVER_OK);
    say(b"virtio: queue of 8 ready, msi-x bound\n");

    // Aucune interruption tant qu'aucun tampon n'est offert. Vérifié
    // avant de publier l'anneau, pas après (0.29.0) : au passage à
    // DRIVER_OK, QEMU se notifie lui-même la file (trace
    // `virtio_queue_notify` sans écriture du pilote), de façon asynchrone ;
    // si ce coup arrive après la publication (hôte chargé), le tampon est
    // rempli et l'interruption part avant la notification du pilote.
    // Reproduction forcée (0.30.0) : anneau publié juste après DRIVER_OK,
    // jamais notifié, rempli à chaque essai, avec et sans KVM.
    check(wait(signal, 0).is_err(), b"(interrupt before any request)");
    // Une demande : un tampon de 64 octets que le périphérique remplit.
    queue.write::<u64>(DESC_AT, physical + BUFFER_AT);
    queue.write::<u32>(DESC_AT + 8, BUFFER_LEN);
    queue.write::<u16>(DESC_AT + 12, DESC_WRITE);
    queue.write::<u16>(AVAIL_AT + 4, 0);
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    queue.write::<u16>(AVAIL_AT + 2, 1);
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    notify.write::<u16>(n0, 0);
    check(wait(signal, now() + TIMEOUT) == Ok(1), b"(no interrupt)");
    check(queue.read::<u16>(USED_AT + 2) == 1, b"(used index)");
    check(
        queue.read::<u32>(USED_AT + 4) == 0 && queue.read::<u32>(USED_AT + 8) == BUFFER_LEN,
        b"(used element)",
    );
    let mut any = 0u64;
    for at in (0..u64::from(BUFFER_LEN)).step_by(8) {
        any |= queue.read::<u64>(BUFFER_AT + at);
    }
    check(any != 0, b"(buffer left empty)");
    check(interrupt_ack(irq).is_ok(), b"(interrupt_ack)");
    check(wait(signal, 0).is_err(), b"(interrupt signalled twice)");
    say(b"virtio: 64 random bytes received on an interrupt\n");
    // Le périphérique est arrêté avant que sa file ne soit rendue.
    status(0);
    process_exit(0)
}
