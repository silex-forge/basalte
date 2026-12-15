//! Tables SMBIOS (0.9.0) : le point d'entrée transmis par le chargeur
//! (`BOOT_INFO_SMBIOS`, suite du `BootInfo`) est vérifié contre la carte
//! mémoire, puis le point d'entrée et sa table sont copiés pour le seul
//! service dont le manifeste déclare `smbios` (`objects::install_smbios_copy`,
//! indice `INIT_SMBIOS_TABLES`). Rien n'est remis si une vérification
//! échoue ; la raison est dite sur une ligne `smbios:`.
//!
//! Sans le drapeau, aucun octet n'est lu au-delà du `BootInfo`.

use basalte_acpi::smbios::{self, COPY_HEADER, COPY_TABLE, Smbios};
use basalte_acpi::{PageByPage, PhysicalMemory};
use basalte_boot_info::{
    BOOT_INFO_SMBIOS, BootInfo, MemoryRegion, boot_info_smbios_address, in_firmware_data,
};

use crate::apic::TableWindow;
use crate::sync::SpinLock;
use crate::{physmap, println, takeover};

/// Point d'entrée vérifié ; `None` : rien à remettre.
static FOUND: SpinLock<Option<Smbios>> = SpinLock::new(None);

/// Adresse physique du point d'entrée dite par le chargeur ; `None` sans
/// le drapeau ou si la suite du `BootInfo` n'est pas lisible.
fn entry_from_loader(info: &BootInfo) -> Option<u64> {
    if info.flags & BOOT_INFO_SMBIOS == 0 {
        println!("smbios: not given by the loader");
        return None;
    }
    let at = boot_info_smbios_address(core::ptr::from_ref(info) as u64)
        .filter(|at| physmap::is_mapped(takeover::active_root(), *at, 8));
    let Some(at) = at else {
        println!("smbios: refused (entry address unreadable after the boot info), nothing handed");
        return None;
    };
    // SAFETY: le drapeau `BOOT_INFO_SMBIOS` engage le chargeur : les 8
    // octets qui suivent le `BootInfo` sont à lui, écrits avant le saut et
    // jamais libérés ; ils sont dans la moitié de la projection physique
    // et projetés dans les tables actives (vérifié ci-dessus) ; l'adresse
    // est alignée sur 8 (taille du `BootInfo`, multiple de son alignement).
    // Lecture brute d'un entier : tout motif de bits est valide.
    Some(unsafe { (at as *const u64).read() })
}

/// Joue le chargeur (scénario `smbios`) : cherche l'ancre `_SM3_`, à
/// défaut `_SM_`, alignée sur 16 octets, dans les régions que le
/// micrologiciel garde pour ses données.
#[cfg(feature = "selftest-smbios")]
fn entry_from_scan(regions: &[MemoryRegion]) -> Option<u64> {
    use basalte_boot_info::MemoryKind;
    const PAGE: u64 = 4096;
    let mut mem = PageByPage(TableWindow);
    let mut old = None;
    for r in regions.iter().filter(|r| r.kind == MemoryKind::Firmware) {
        println!(
            "smbios: selftest: scanning {} firmware pages at {:#x}",
            r.page_count, r.start
        );
        let mut page = [0u8; PAGE as usize];
        for at in (r.start..r.start.saturating_add(r.page_count.saturating_mul(PAGE)))
            .step_by(PAGE as usize)
        {
            if !mem.read(at, &mut page) {
                continue;
            }
            for (i, anchor) in page.chunks_exact(16).enumerate() {
                let addr = at + 16 * i as u64;
                if anchor.starts_with(b"_SM3_") {
                    return Some(addr);
                }
                if anchor.starts_with(b"_SM_") && old.is_none() {
                    old = Some(addr);
                }
            }
        }
    }
    old
}

/// Vérifie ce que le chargeur a transmis et dit ce qui en sera remis.
/// Après `apic::enumerate_tables` (fenêtre de lecture prête).
pub fn init(info: &BootInfo, regions: &[MemoryRegion]) {
    #[cfg(feature = "selftest-smbios")]
    let entry = {
        let _ = info;
        println!("smbios: selftest: the kernel plays the loader and scans for the entry point");
        entry_from_scan(regions)
    };
    // Scénario `smbios-refused` : une adresse de la mémoire distribuable.
    #[cfg(feature = "selftest-smbios-refused")]
    let entry = {
        let _ = info;
        println!("smbios: selftest: an entry address in usable memory");
        regions
            .iter()
            .find(|r| r.kind == basalte_boot_info::MemoryKind::Usable)
            .map(|r| r.start)
    };
    #[cfg(not(any(feature = "selftest-smbios", feature = "selftest-smbios-refused")))]
    let entry = entry_from_loader(info);
    let Some(entry) = entry else {
        #[cfg(any(feature = "selftest-smbios", feature = "selftest-smbios-refused"))]
        println!("smbios: selftest: no entry point found");
        return;
    };
    match smbios::locate(&mut PageByPage(TableWindow), entry, |addr, len| {
        in_firmware_data(regions, addr, len)
    }) {
        Ok(found) => {
            let (major, minor) = found.version();
            println!(
                "smbios: version {major}.{minor}, {} bytes of structures",
                found.table_len()
            );
            *FOUND.lock() = Some(found);
        }
        Err(why) => println!("smbios: refused ({why}), nothing handed"),
    }
    if physmap::is_mapped(takeover::active_root(), crate::layout::ACPI_WINDOW, 4096) {
        panic!("smbios: table window left mapped");
    }
}

/// Longueur de la copie à remettre ; `None` : rien.
pub fn copy_len() -> Option<u64> {
    (*FOUND.lock()).map(|s| s.copy_len())
}

/// Écrit la copie par `write(décalage, octets)` : en-tête, point d'entrée,
/// table relue morceau par morceau. Faux si la table ne se relit pas : la
/// copie, incomplète, ne doit pas être remise.
pub fn copy(mut write: impl FnMut(u64, &[u8])) -> bool {
    let Some(found) = *FOUND.lock() else {
        return false;
    };
    write(0, &found.header());
    write(COPY_HEADER, found.entry());
    let mut mem = PageByPage(TableWindow);
    let mut buf = [0u8; 512];
    let (mut done, len) = (0u64, u64::from(found.table_len()));
    while done < len {
        let n = (len - done).min(buf.len() as u64) as usize;
        if !mem.read(found.table_addr() + done, &mut buf[..n]) {
            return false;
        }
        write(COPY_TABLE + done, &buf[..n]);
        done += n as u64;
    }
    true
}
