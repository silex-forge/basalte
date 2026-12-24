//! Sonde des capacités nombreuses (scénario `many-caps`, 0.27.0) : un
//! service qui déclare seize capacités, deux fois l'ancienne borne de
//! huit, les retrouve toutes dans son bloc de départ (version 3) et se sert
//! de chacune par l'appel qui lui est propre.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_acpi::PhysicalMemory;
use basalte_acpi::enumerate::CopyView;
use basalte_bootimg::Image;
use basalte_sys::start::{Cap, start_block};
use basalte_sys::{
    ACCESS_READ, CACHE_UNCACHED, Error, INIT_SELF, Rights, clock_set, clock_utc, debug_write,
    handle_close, handle_info, interrupt_bind, interrupt_create, interrupt_msi_message,
    ioports_read, ioports_write, log_write, memory_create_dma, memory_derive, memory_map,
    memory_physical, memory_unmap, notification_create, process_exit, receive,
};

#[used]
static TEST_BUILD: [u8; 29] = *b"BASALTE-TEST-BUILD: many-caps";

/// Capacités du manifeste `many-caps.silex`, dans l'ordre des poignées
/// qu'`init` donne (`receive` en tête, puis l'ordre du texte).
const DECLARED: [Cap; 16] = [
    Cap::Receive,
    Cap::Log,
    Cap::Acpi,
    Cap::DeviceRoot,
    Cap::Dma,
    Cap::IrqRoot,
    Cap::Irq(1),
    Cap::Ports(0x60, 1),
    Cap::Ports(0x64, 1),
    Cap::Ports(0x378, 2),
    Cap::Ports(0x80, 1),
    Cap::KernelLog,
    Cap::BootImage,
    Cap::Framebuffer,
    Cap::Ports(0x2F8, 8),
    Cap::Clock,
];

const PAGE: u64 = 4096;
/// Fenêtre où chaque mémoire reçue est projetée tour à tour.
const VIEW_VA: u64 = 64 << 30;

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"many-caps: FAILED (");
    say(why);
    say(b")\n");
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

/// Projette en lecture les `bytes` premiers octets de la mémoire `h`, les
/// passe à `f`, puis retire la projection.
fn with_mapped<T>(h: u64, bytes: u64, f: impl FnOnce(&[u8]) -> T) -> T {
    let pages = bytes.div_ceil(PAGE).max(1);
    let me = u64::from(INIT_SELF);
    check(
        memory_map(me, h, VIEW_VA, 0, pages, ACCESS_READ).is_ok(),
        b"map",
    );
    // SAFETY: `pages` pages projetées en lecture à `VIEW_VA`, retirées
    // ci-dessous après la dernière lecture.
    let seen = f(unsafe { core::slice::from_raw_parts(VIEW_VA as *const u8, bytes as usize) });
    let mut done = 0;
    while done < pages {
        match memory_unmap(me, VIEW_VA + done * PAGE, pages - done) {
            Ok(n) if n >= 1 => done += n,
            _ => fail(b"unmap"),
        }
    }
    seen
}

/// Taille de la mémoire `h`.
fn size_of(h: u64) -> u64 {
    handle_info(h, 0).map_or(0, |i| i.bytes)
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: service lancé par `init` (manifeste `many-caps.silex`),
    // `word` est son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block refused"));
    check(block.grants().len() == DECLARED.len(), b"capability count");
    for (i, (grant, cap)) in block.grants().iter().zip(DECLARED).enumerate() {
        check(grant.cap == cap, b"capability order");
        if grant.handle != Some(2 + i as u32) {
            let mut why = *b"handle of capability 00";
            why[21] = b'0' + i as u8 / 10;
            why[22] = b'0' + i as u8 % 10;
            fail(&why);
        }
    }
    say(b"many-caps: 16 capabilities listed, handles 2 to 17\n");
    let h = |cap: Cap| block.handle(cap).map_or(0, u64::from);
    let mut used = 0u32;
    let mut done = |ok: bool, why: &[u8]| {
        check(ok, why);
        used += 1;
    };

    // `receive` : son point de réception, vide.
    done(
        receive(h(Cap::Receive), 0).err() == Some(Error::WouldBlock),
        b"receive",
    );
    // `log` : une ligne à son nom.
    done(
        log_write(h(Cap::Log), b"written through capability 2 of 16").is_ok(),
        b"log",
    );
    // `acpi` puis `device-root` : la MCFG donne la fenêtre ECAM, la racine
    // des périphériques en dérive la page de 00:00.0, qui a un fabricant.
    let tables = h(Cap::Acpi);
    let ecam = with_mapped(tables, size_of(tables), |copy| {
        let mut view = CopyView::parse(copy).ok()?;
        let mcfg = view.find(b"MCFG")?;
        let mut entry = [0u8; 8];
        view.read(mcfg.addr + 44, &mut entry)
            .then_some(u64::from_le_bytes(entry))
    });
    done(ecam.is_some_and(|b| b != 0), b"acpi");
    let rights = u64::from((Rights::READ | Rights::MAP).bits());
    let config = memory_derive(
        h(Cap::DeviceRoot),
        ecam.unwrap_or(0) >> 12,
        1,
        rights,
        CACHE_UNCACHED,
    );
    let vendor = config.map(|c| {
        let v = with_mapped(c, 4, |b| u16::from_le_bytes([b[0], b[1]]));
        let _ = handle_close(c);
        v
    });
    done(
        matches!(vendor, Ok(v) if v != 0xFFFF && v != 0),
        b"device-root",
    );
    // `dma` : un bloc pris hors de l'arène, d'adresse physique connue.
    let dma = memory_create_dma(h(Cap::Dma), 1);
    done(
        dma.is_ok_and(|b| memory_physical(b).is_ok_and(|pa| pa != 0) && handle_close(b).is_ok()),
        b"dma",
    );
    // `irq-root` : un vecteur et son message MSI.
    let vector = interrupt_create(h(Cap::IrqRoot), 0);
    done(
        vector.is_ok_and(|v| interrupt_msi_message(v).is_ok() && handle_close(v).is_ok()),
        b"irq-root",
    );
    // `irq:1` : la ligne liée à une notification.
    let notif = notification_create().unwrap_or_else(|_| fail(b"notification"));
    done(interrupt_bind(h(Cap::Irq(1)), notif, 1).is_ok(), b"irq:1");
    // Quatre plages de ports, chacune lue ou écrite par sa poignée.
    done(
        ioports_read(h(Cap::Ports(0x60, 1)), 0x60).is_ok(),
        b"ports:0x60",
    );
    done(
        ioports_read(h(Cap::Ports(0x64, 1)), 0x64).is_ok(),
        b"ports:0x64",
    );
    let parallel = h(Cap::Ports(0x378, 2));
    done(
        ioports_write(parallel, 0x378, 0).is_ok() && ioports_read(parallel, 0x379).is_ok(),
        b"ports:0x378",
    );
    done(
        ioports_write(h(Cap::Ports(0x80, 1)), 0x80, 0).is_ok(),
        b"ports:0x80",
    );
    // `kernel-log`, `boot-image`, `framebuffer` : projetés et reconnus ;
    // une cinquième plage de ports, lue.
    let journal = h(Cap::KernelLog);
    done(
        with_mapped(journal, PAGE, |b| b.iter().any(|v| *v != 0)),
        b"kernel-log",
    );
    let image = h(Cap::BootImage);
    done(
        with_mapped(image, size_of(image), |b| {
            Image::parse(b).is_ok_and(|i| i.find("many-caps").is_some())
        }),
        b"boot-image",
    );
    let screen = h(Cap::Framebuffer);
    done(
        block.framebuffer.is_some_and(|g| g.valid(size_of(screen)))
            && with_mapped(screen, PAGE, |b| b.len() == PAGE as usize),
        b"framebuffer",
    );
    done(
        ioports_read(h(Cap::Ports(0x2F8, 8)), 0x2FD).is_ok(),
        b"ports:0x2f8",
    );
    // `clock` : l'heure murale réglée à elle-même.
    let utc = clock_utc().unwrap_or_else(|_| fail(b"clock read"));
    done(clock_set(h(Cap::Clock), utc).is_ok(), b"clock");

    check(used == 16, b"not every capability used");
    say(b"many-caps: each of the 16 capabilities used through its own handle\n");
    process_exit(0)
}
