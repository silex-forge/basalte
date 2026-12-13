//! Lecture **brute** du contrat de démarrage, pour la panique : l'adresse
//! reçue du chargeur est gardée dès l'entrée, et ce qu'il faut pour
//! montrer une panique précoce (écran, journal préservé, démarrage de
//! diagnostic) s'en lit sans jamais paniquer et sans former de référence
//! à la structure — tout motif de bits y est lu comme des entiers.

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_boot_info::{
    BOOT_INFO_DIAGNOSTIC, BOOT_INFO_SCREEN_MAPPED, BootInfo, MemoryRegion, are_valid_regions,
    is_boot_info_address, is_valid_header,
};

use crate::{physmap, takeover};

/// Adresse du `BootInfo` reçu par `_start`.
static BOOT_INFO: AtomicU64 = AtomicU64::new(0);

/// Garde l'adresse reçue du chargeur, avant toute vérification.
pub fn remember(ptr: *const BootInfo) {
    BOOT_INFO.store(ptr as u64, Ordering::Relaxed);
}

/// Le contrat gardé, si son adresse, sa projection, sa signature et sa
/// version sont celles d'un `BootInfo`.
fn checked() -> Option<*const BootInfo> {
    let ptr = BOOT_INFO.load(Ordering::Relaxed) as *const BootInfo;
    if !is_boot_info_address(ptr as u64)
        || !physmap::is_mapped(
            takeover::active_root(),
            ptr as u64,
            size_of::<BootInfo>() as u64,
        )
    {
        return None;
    }
    // SAFETY: `ptr` est aligné, la structure entière est dans la
    // projection physique et chacune de ses pages est projetée (vérifié
    // ci-dessus) ; lectures brutes de deux entiers.
    let valid = unsafe {
        is_valid_header(
            (&raw const (*ptr).magic).read(),
            (&raw const (*ptr).version).read(),
        )
    };
    valid.then_some(ptr)
}

/// Champs bruts du tampon d'écran : adresse, largeur, hauteur, pas, code
/// du format (une énumération dans le type, lue comme le `u32` qu'elle
/// occupe).
pub fn framebuffer() -> Option<(u64, u32, u32, u32, u32)> {
    let ptr = checked()?;
    // SAFETY: voir `checked` ; lectures brutes d'entiers, champ par champ.
    unsafe {
        let fb = &raw const (*ptr).framebuffer;
        Some((
            (&raw const (*fb).addr).read(),
            (&raw const (*fb).width).read(),
            (&raw const (*fb).height).read(),
            (&raw const (*fb).stride).read(),
            (&raw const (*fb).format).cast::<u32>().read(),
        ))
    }
}

/// Vrai si le chargeur a projeté le tampon d'image dans les tables du
/// noyau (`BOOT_INFO_SCREEN_MAPPED`) ; faux sans contrat lisible.
pub fn screen_is_mapped() -> bool {
    checked().is_some_and(|ptr| {
        // SAFETY: voir `checked` ; lecture brute d'un entier.
        unsafe { (&raw const (*ptr).flags).read() & BOOT_INFO_SCREEN_MAPPED != 0 }
    })
}

/// Vrai si le contrat gardé demande un démarrage de diagnostic.
pub fn is_diagnostic() -> bool {
    checked().is_some_and(|ptr| {
        // SAFETY: voir `checked` ; lecture brute d'un entier.
        unsafe { (&raw const (*ptr).flags).read() & BOOT_INFO_DIAGNOSTIC != 0 }
    })
}

/// Carte mémoire du contrat gardé, si son tableau est bien placé et
/// projeté (les mêmes contrôles que le démarrage, sans panique).
pub fn regions() -> Option<&'static [MemoryRegion]> {
    let ptr = checked()?;
    // SAFETY: voir `checked` ; lectures brutes d'un pointeur et d'un entier.
    let (regions, len) = unsafe {
        (
            (&raw const (*ptr).regions_ptr).read(),
            (&raw const (*ptr).regions_len).read(),
        )
    };
    if !are_valid_regions(regions as u64, len) {
        return None;
    }
    if len == 0 {
        return Some(&[]);
    }
    let bytes = len * size_of::<MemoryRegion>() as u64;
    if !physmap::is_mapped(takeover::active_root(), regions as u64, bytes) {
        return None;
    }
    // SAFETY: comme `regions` de `main.rs` : tableau aligné, non nul, dans
    // la projection physique, chaque page projetée ; contrat du chargeur :
    // `len` régions initialisées, jamais modifiées ni libérées.
    Some(unsafe { core::slice::from_raw_parts(regions, len as usize) })
}
