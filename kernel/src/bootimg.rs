//! Image de démarrage (jalon 1.5) : les programmes que le chargeur a lus
//! dans `\silex\boot.img` et laissés en mémoire `Loader`, réservée au
//! noyau. Vérifiée avant toute lecture (adresse, pages projetées, aucune
//! page `Loader` du noyau couverte, format
//! `basalte-bootimg`), puis `init` vérifié comme exécutable indépendant de la
//! position (`basalte_elf::pie`).

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_boot_info::{
    BootImageCheck, BootInfo, MemoryRegion, PHYS_OFFSET, boot_image_check, boot_image_frames,
};
use basalte_bootimg::Image;
use basalte_elf::pie::Pie;

use crate::{physmap, println, takeover};

/// Adresse (projection physique) et longueur de l'image, posées par
/// [`init`].
static ADDR: AtomicU64 = AtomicU64::new(0);
static LEN: AtomicU64 = AtomicU64::new(0);

/// Vérifie l'image transmise par le chargeur et `init` ; panique
/// `boot image: <raison>` sinon. Ligne `bootimg: <n> file(s), init <octets>
/// bytes`.
pub fn init(boot_info: &BootInfo, regions: &[MemoryRegion]) {
    let (addr, len) = (boot_info.boot_image, boot_info.boot_image_len);
    match boot_image_check(regions, addr, len, boot_info.is_truncated()) {
        BootImageCheck::Valid => {}
        BootImageCheck::Absent => panic!("boot image: absent"),
        BootImageCheck::Invalid => panic!("boot image: outside loader memory"),
    }
    // La projection physique ne couvre que la mémoire vive (contrôlé au
    // démarrage, `check_non_ram_unmapped`, quand la carte le permet) :
    // projetée, l'image est en mémoire vive, même sous une carte tronquée.
    if !physmap::is_mapped(takeover::active_root(), addr, len) {
        panic!("boot image: unmapped");
    }
    // Adresses physiques : `Valid` garantit `addr >= PHYS_OFFSET`.
    let (start, end) = (addr - PHYS_OFFSET, addr - PHYS_OFFSET + len);
    if let Some(part) = physmap::kernel_frame_in(takeover::active_root(), start, end) {
        panic!("boot image: overlaps the kernel {part}");
    }
    let info = core::ptr::from_ref(boot_info) as u64 - PHYS_OFFSET;
    let map = regions.as_ptr() as u64 - PHYS_OFFSET;
    let touches = |from: u64, bytes: u64| from < end && start < from + bytes;
    if touches(info, size_of::<BootInfo>() as u64) {
        panic!("boot image: overlaps the boot info");
    }
    if touches(map, size_of_val(regions) as u64) {
        panic!("boot image: overlaps the memory map");
    }
    // Le texte d'`init` est projeté depuis ces pages, sans copie : aucun
    // alias de l'image dans la projection physique n'est inscriptible
    // (posé par le chargeur, vérifié ici page par page).
    let mut page = addr & !0xFFF;
    while page < addr + len {
        if physmap::is_writable(takeover::active_root(), page, 4096) {
            panic!("boot image: writable alias at {page:#x}");
        }
        page += 4096;
    }
    // Fin de la dernière page, projetée elle aussi : nulle (relecture du
    // jalon 1.5, mineur 11).
    let rounded = (addr + len).next_multiple_of(4096) - addr;
    // SAFETY: pages de l'image en mémoire vive, projetées (contrôlé
    // ci-dessus) jusqu'à la fin de la dernière, lues seulement ; personne
    // ne les écrit (aucun alias inscriptible).
    let pages = unsafe { core::slice::from_raw_parts(addr as *const u8, rounded as usize) };
    if !basalte_bootimg::padding_is_zero(pages, len as usize) {
        panic!("boot image: padding after the image not zero");
    }
    ADDR.store(addr, Ordering::Relaxed);
    LEN.store(len, Ordering::Relaxed);
    let image = image();
    let init = image
        .entry(0)
        .unwrap_or_else(|| panic!("boot image: no init"));
    Pie::parse(image.bytes(&init)).unwrap_or_else(|e| panic!("boot image: init: {e}"));
    let files = image.len();
    let plural = if files > 1 { "s" } else { "" };
    println!("bootimg: {files} file{plural}, init {} bytes", init.len);
}

/// Adresse **physique** de la première page de l'image vérifiée par
/// [`init`] et son nombre de pages (`basalte_boot_info::boot_image_frames` :
/// `boot_image` est une adresse de la projection physique).
pub fn frames() -> (u64, u64) {
    let (addr, len) = (ADDR.load(Ordering::Relaxed), LEN.load(Ordering::Relaxed));
    boot_image_frames(addr, len).unwrap_or_else(|| panic!("boot image: not checked"))
}

/// Adresse physique de l'octet `byte` de l'image vérifiée par [`init`].
pub fn physical(byte: *const u8) -> u64 {
    let (addr, len) = (ADDR.load(Ordering::Relaxed), LEN.load(Ordering::Relaxed));
    let at = byte as u64;
    if at < addr || at - addr >= len {
        panic!("boot image: {at:#x} outside the image");
    }
    at - PHYS_OFFSET
}

/// Image vérifiée par [`init`].
pub fn image() -> Image<'static> {
    let (addr, len) = (ADDR.load(Ordering::Relaxed), LEN.load(Ordering::Relaxed));
    // Une adresse nulle (avant `init`) donne une tranche vide.
    let bytes = if addr == 0 {
        &[][..]
    } else {
        // SAFETY: `init` a vérifié que `[addr, addr + len)` est dans la
        // projection physique, projeté, et dans des régions `Loader` que
        // le noyau ne donne ni ne réutilise jamais : ces octets restent
        // valides et inchangés toute la vie du noyau.
        unsafe { core::slice::from_raw_parts(addr as *const u8, len as usize) }
    };
    Image::parse(bytes).unwrap_or_else(|e| panic!("boot image: {e}"))
}
