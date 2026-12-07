//! Noyau Silex : reçoit le `BootInfo` du chargeur, affiche sa bannière et la
//! mémoire utilisable sur le port série, puis arrête QEMU.
#![no_std]
#![no_main]

mod console;
mod exit;
mod port;

use core::fmt::Write;
use core::panic::PanicInfo;

use silex_boot_info::{BootInfo, MemoryRegion, usable_bytes};
use silex_uart16550::{COM1, Uart};

use exit::{ExitCode, exit_qemu};
use port::X86Ports;

const BYTES_PER_MIB: u64 = 1024 * 1024;

/// Point d'entrée, appelé par le chargeur avec `rsp = KERNEL_STACK_TOP`,
/// interruptions coupées et NX actif.
#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(boot_info: &'static BootInfo) -> ! {
    println!("silex {}", env!("CARGO_PKG_VERSION"));
    if cfg!(feature = "selftest-panic") {
        panic!("selftest");
    }
    if !boot_info.is_valid() {
        panic!("invalid boot info");
    }
    let usable = usable_bytes(regions(boot_info));
    println!("memory: {} MiB usable", usable / BYTES_PER_MIB);
    println!("boot: ok");
    exit_qemu(ExitCode::Success)
}

/// Carte mémoire transmise par le chargeur.
fn regions(boot_info: &'static BootInfo) -> &'static [MemoryRegion] {
    // `usize` fait 64 bits sur x86_64 : la conversion est exacte.
    let len = boot_info.regions_len as usize;
    if len == 0 {
        return &[];
    }
    if boot_info.regions_ptr.is_null() {
        panic!("invalid boot info: null regions");
    }
    // SAFETY: contrat du chargeur (non vérifiable ici ; `is_valid` ne contrôle
    // que la signature et la version) : `regions_ptr`, non nul, pointe dans la
    // projection de la mémoire physique sur `regions_len` régions initialisées
    // et alignées, jamais modifiées ni libérées pendant toute la vie du noyau.
    unsafe { core::slice::from_raw_parts(boot_info.regions_ptr, len) }
}

/// Écrit `panic: <message>` puis l'emplacement, et arrête QEMU en échec.
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    // UART dédiée, hors du verrou de la console : une panique survenue
    // pendant un affichage ne doit pas se bloquer sur ce verrou.
    let mut uart = Uart::new(X86Ports, COM1);
    let _ = writeln!(uart, "panic: {}", info.message());
    if let Some(location) = info.location() {
        let _ = writeln!(uart, "  at {}:{}", location.file(), location.line());
    }
    exit_qemu(ExitCode::Failure)
}
