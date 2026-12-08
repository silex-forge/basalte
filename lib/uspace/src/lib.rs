//! Espace utilisateur, sans matériel : bornes de l'espace d'un processus et
//! validation de toute plage `(adresse, longueur)` venue de lui, avant que
//! le noyau ne la copie (`kernel/src/usercopy.rs`, seul module qui touche
//! la mémoire utilisateur). Plan du jalon 1.5, « Mémoire utilisateur ».
#![no_std]
#![forbid(unsafe_code)]

/// Première adresse utilisateur : les 64 premiers Kio ne sont jamais
/// projetés (un pointeur nul, même décalé, est une faute).
pub const USER_MIN: u64 = silex_abi::USER_START;

/// Fin (exclue) de l'espace utilisateur : la dernière page sous 2⁴⁷ n'est
/// jamais projetable, si bien qu'un `syscall` placé tout en haut ne peut
/// pas rendre un `rcx` hors de la moitié basse (`SYSRET` lève `#GP` à
/// l'anneau 0 si `rcx` n'est pas canonique, SDM vol. 2B, « 64-Bit Mode
/// Exceptions »).
pub const USER_TOP: u64 = silex_abi::USER_END;

/// Fin (exclue) de la plage `[addr, addr + len)` si elle ne déborde pas et
/// reste dans `[USER_MIN, USER_TOP]` ; une longueur nulle est permise.
pub const fn user_range(addr: u64, len: u64) -> Option<u64> {
    if addr < USER_MIN {
        return None;
    }
    match addr.checked_add(len) {
        Some(end) if end <= USER_TOP => Some(end),
        _ => None,
    }
}

/// Vrai si `addr` est une adresse de l'espace utilisateur.
pub const fn is_user_address(addr: u64) -> bool {
    addr >= USER_MIN && addr < USER_TOP
}

#[cfg(test)]
mod tests;
