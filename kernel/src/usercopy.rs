//! Copies entre le noyau et l'espace utilisateur (jalon 1.5) : seul module
//! qui touche la mémoire d'un processus. Chaque copie valide sa plage
//! (`silex_uspace::user_range`), lève `AC` le temps d'un `rep movsb`
//! (`stac`, `clac` : SMAP, SDM vol. 3A, 4.6.1), et une faute de page sur
//! l'adresse utilisateur reprend au point de reprise de la table des
//! exceptions (`BadAddress`) au lieu de paniquer.
//!
//! La table des exceptions ne contient que les instructions de ce module ;
//! [`fixup`] n'est consulté que pour une faute de page venue de l'anneau 0
//! dont l'adresse fautive est une adresse utilisateur.

use core::arch::{asm, global_asm};

use silex_abi::{Error, IndexClamp};
use silex_uspace::{is_user_address, user_range};

global_asm!(
    ".pushsection .text.silex_usercopy,\"ax\",@progbits",
    // `silex_copy_user(dst = rdi, src = rsi, len = rdx) -> rax` : 0 copié,
    // 1 faute. Même code dans les deux sens : seule la plage utilisateur
    // change de côté.
    ".p2align 4",
    ".globl silex_copy_user",
    ".hidden silex_copy_user",
    "silex_copy_user:",
    "mov rcx, rdx",
    "stac",
    "silex_copy_user_fault:",
    "rep movsb",
    "clac",
    "xor eax, eax",
    "ret",
    "silex_copy_user_fixup:",
    "clac",
    "mov eax, 1",
    "ret",
    // `silex_read_user_without_stac(src = rdi) -> (rax = valeur, rdx = 0)`
    // ou `rdx = 1` si la lecture faute. Sert seulement à l'autotest de
    // SMAP : sans `stac`, la lecture d'une page utilisateur doit fauter.
    ".p2align 4",
    ".globl silex_read_user_without_stac",
    ".hidden silex_read_user_without_stac",
    "silex_read_user_without_stac:",
    "xor edx, edx",
    "silex_read_user_without_stac_fault:",
    "mov rax, qword ptr [rdi]",
    "ret",
    "silex_read_user_without_stac_fixup:",
    "xor eax, eax",
    "mov edx, 1",
    "ret",
    ".popsection",
    ".pushsection .rodata.silex_usercopy,\"a\",@progbits",
    ".p2align 3",
    ".globl silex_extable",
    ".hidden silex_extable",
    "silex_extable:",
    ".quad silex_copy_user_fault, silex_copy_user_fixup",
    ".quad silex_read_user_without_stac_fault, silex_read_user_without_stac_fixup",
    ".popsection",
);

/// Entrées de la table des exceptions.
const EXTABLE_ENTRIES: usize = 2;

unsafe extern "C" {
    static silex_extable: [[u64; 2]; EXTABLE_ENTRIES];
    fn silex_copy_user(dst: *mut u8, src: *const u8, len: usize) -> u64;
    fn silex_read_user_without_stac(src: u64) -> UnguardedRead;
}

#[repr(C)]
struct UnguardedRead {
    value: u64,
    faulted: u64,
}

/// Point de reprise d'une faute de page venue de l'anneau 0 à `rip` sur
/// l'adresse `cr2`, si `rip` est une instruction de copie et `cr2` une
/// adresse utilisateur.
pub fn fixup(rip: u64, cr2: u64) -> Option<u64> {
    if !is_user_address(cr2) {
        return None;
    }
    // SAFETY: table en lecture seule écrite par l'assembleur ci-dessus,
    // jamais modifiée.
    let table = unsafe { &silex_extable };
    table.iter().find(|e| e[0] == rip).map(|e| e[1])
}

/// Copie `dst.len()` octets depuis l'adresse utilisateur `src` de l'espace
/// actif. `BadAddress` si la plage sort de l'espace utilisateur ou si une
/// page manque (ou n'est pas lisible).
pub fn copy_from_user(dst: &mut [u8], src: u64) -> Result<(), Error> {
    user_range(src, dst.len() as u64).ok_or(Error::BadAddress)?;
    // SAFETY: `dst` est un tampon du noyau valide en écriture sur toute sa
    // longueur ; `src..src + len` est dans l'espace utilisateur (vérifié) :
    // une page absente faute et reprend au point de reprise, sans rien
    // écrire au-delà de `dst`. `AC` n'est levé que pendant `rep movsb`.
    let faulted = unsafe { silex_copy_user(dst.as_mut_ptr(), src as *const u8, dst.len()) };
    if faulted == 0 {
        Ok(())
    } else {
        Err(Error::BadAddress)
    }
}

/// Copie `src` vers l'adresse utilisateur `dst` de l'espace actif.
/// `BadAddress` si la plage sort de l'espace utilisateur, ou si une page
/// manque ou n'est pas inscriptible.
pub fn copy_to_user(dst: u64, src: &[u8]) -> Result<(), Error> {
    user_range(dst, src.len() as u64).ok_or(Error::BadAddress)?;
    // SAFETY: comme `copy_from_user`, en sens inverse ; `src` est lisible
    // sur toute sa longueur. Une page en lecture seule faute (`CR0.WP`).
    let faulted = unsafe { silex_copy_user(dst as *mut u8, src.as_ptr(), src.len()) };
    if faulted == 0 {
        Ok(())
    } else {
        Err(Error::BadAddress)
    }
}

/// Lit un mot de 8 octets à l'adresse utilisateur `src`.
pub fn read_user_u64(src: u64) -> Result<u64, Error> {
    let mut bytes = [0u8; 8];
    copy_from_user(&mut bytes, src)?;
    Ok(u64::from_le_bytes(bytes))
}

/// Lit `src` sans lever `AC` : sous SMAP, une page utilisateur projetée
/// doit fauter (`None`). Autotest seulement.
pub fn read_without_stac(src: u64) -> Option<u64> {
    if !is_user_address(src) {
        return None;
    }
    // SAFETY: `src` est une adresse utilisateur : la lecture faute (SMAP,
    // ou page absente) et reprend au point de reprise, ou rend le mot ;
    // elle n'écrit rien.
    let r = unsafe { silex_read_user_without_stac(src) };
    (r.faulted == 0).then_some(r.value)
}

/// Masquage d'un indice venu de l'espace utilisateur, sans branchement
/// prédictible : `cmp`, `sbb` puis `and` (Spectre v1, « bounds check
/// bypass » : même si le processeur passe le contrôle en spéculation,
/// l'indice utilisé vaut 0).
#[derive(Clone, Copy, Default)]
pub struct Clamp;

impl IndexClamp for Clamp {
    #[inline]
    fn clamp(&self, i: usize, len: usize) -> Option<usize> {
        let mask: usize;
        // SAFETY: calcul sur registres seulement, sans mémoire ni pile.
        unsafe {
            asm!(
                "cmp {i}, {len}",
                "sbb {m}, {m}",
                i = in(reg) i,
                len = in(reg) len,
                m = out(reg) mask,
                options(pure, nomem, nostack),
            );
        }
        (mask != 0).then_some(i & mask)
    }
}
