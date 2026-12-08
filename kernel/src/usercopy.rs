//! Copies entre le noyau et l'espace utilisateur (jalon 1.5) : seul module
//! qui touche la mémoire d'un processus. Chaque copie valide sa plage
//! (`silex_uspace::user_range`), lève `AC` le temps d'un `rep movsb`
//! (`stac`, `clac` : SMAP, SDM vol. 3A, 4.6.1), et une faute de page sur
//! l'adresse utilisateur reprend au point de reprise de la table des
//! exceptions au lieu de paniquer : la copie rend ce qui reste à copier,
//! le pager de l'appelant prend la page paresseuse qui manque
//! (`Kernel::user_fault`) et la copie reprend où elle s'était arrêtée ;
//! sinon `BadAddress`.
//!
//! La table des exceptions ne contient que les instructions de ce module ;
//! [`fixup`] n'est consulté que pour une faute de page venue de l'anneau 0
//! dont l'adresse fautive est une adresse utilisateur.

use core::arch::{asm, global_asm};

use silex_abi::{ACCESS_READ, ACCESS_WRITE, Error, IndexClamp};
use silex_uspace::{is_user_address, user_range};

global_asm!(
    ".pushsection .text.silex_usercopy,\"ax\",@progbits",
    // `silex_copy_user(dst = rdi, src = rsi, len = rdx) -> rax` : 0 copié,
    // sinon les octets qui restaient (`rcx`, au moins 1) quand l'octet
    // `len - rax` a fauté. `rep movsb` faute avec `rcx`, `rsi` et `rdi`
    // à jour de ce qui est copié, pour être reprise (SDM vol. 2B, `REP`,
    // écrit de mémoire). Même code dans les deux sens : seule la plage
    // utilisateur change de côté.
    ".p2align 4",
    ".globl silex_copy_user",
    ".hidden silex_copy_user",
    "silex_copy_user:",
    "mov rcx, rdx",
    "stac",
    // Barrière spéculative (relecture du jalon 1.5, noyau, M2) : le
    // contrôle de plage (`user_range`) est un branchement ; mal prédit,
    // `rep movsb` lirait d'avance une adresse du noyau choisie par
    // l'appelant. `lfence` attend la fin des instructions qui précèdent,
    // branchement résolu compris (Linux : `barrier_nospec` de
    // `copy_from_user`).
    "lfence",
    "silex_copy_user_fault:",
    "rep movsb",
    "clac",
    "xor eax, eax",
    "ret",
    "silex_copy_user_fixup:",
    "clac",
    "mov rax, rcx",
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

/// Prend la page utilisateur `va` (alignée) pour l'accès `ACCESS_*`
/// donné ; vrai si elle vient d'être prise. Ne rend vrai que pour une page
/// absente devenue présente : une copie ne reprend donc qu'au plus une
/// fois par page de sa plage.
pub type Pager<'a> = dyn FnMut(u64, u64) -> bool + 'a;

/// Pager qui ne prend rien : toute page absente est `BadAddress`.
pub fn no_pager(_va: u64, _access: u64) -> bool {
    false
}

/// Copie de `len` octets entre `kernel` et l'adresse utilisateur `user`
/// (vers l'utilisateur si `to_user`), reprise après chaque page prise par
/// `pager`.
fn copy(
    kernel: *mut u8,
    user: u64,
    len: usize,
    to_user: bool,
    pager: &mut Pager,
) -> Result<(), Error> {
    user_range(user, len as u64).ok_or(Error::BadAddress)?;
    let access = if to_user {
        ACCESS_READ | ACCESS_WRITE
    } else {
        ACCESS_READ
    };
    let mut done = 0;
    while done < len {
        let (k, u) = (kernel.wrapping_add(done), (user + done as u64) as *mut u8);
        let (dst, src) = if to_user {
            (u, k.cast_const())
        } else {
            (k, u.cast_const())
        };
        // SAFETY: `kernel..kernel + len` est un tampon du noyau valide
        // (en écriture si c'est la destination) ; `user..user + len` est
        // dans l'espace utilisateur (vérifié) : une page absente ou
        // interdite faute et reprend au point de reprise, sans rien écrire
        // au-delà de la plage. `AC` n'est levé que pendant `rep movsb`.
        let left = unsafe { silex_copy_user(dst, src, len - done) } as usize;
        if left == 0 {
            return Ok(());
        }
        // L'octet `len - left` a fauté : sa page est absente ou interdite.
        done = len - left;
        if !pager((user + done as u64) & !0xFFF, access) {
            return Err(Error::BadAddress);
        }
    }
    Ok(())
}

/// Copie `dst.len()` octets depuis l'adresse utilisateur `src` de l'espace
/// actif. `BadAddress` si la plage sort de l'espace utilisateur ou si une
/// page manque (ou n'est pas lisible) et que `pager` ne la prend pas.
pub fn copy_from_user(dst: &mut [u8], src: u64, pager: &mut Pager) -> Result<(), Error> {
    copy(dst.as_mut_ptr(), src, dst.len(), false, pager)
}

/// Copie `src` vers l'adresse utilisateur `dst` de l'espace actif.
/// `BadAddress` si la plage sort de l'espace utilisateur, ou si une page
/// manque ou n'est pas inscriptible (`CR0.WP`) et que `pager` ne la prend
/// pas.
pub fn copy_to_user(dst: u64, src: &[u8], pager: &mut Pager) -> Result<(), Error> {
    // La source n'est que lue : le pointeur mutable ne sert qu'au sens.
    copy(src.as_ptr().cast_mut(), dst, src.len(), true, pager)
}

/// Lit un mot de 8 octets à l'adresse utilisateur `src`.
pub fn read_user_u64(src: u64, pager: &mut Pager) -> Result<u64, Error> {
    let mut bytes = [0u8; 8];
    copy_from_user(&mut bytes, src, pager)?;
    Ok(u64::from_le_bytes(bytes))
}

/// Lit un mot de 4 octets à l'adresse utilisateur `src` (`futex_wait`).
pub fn read_user_u32(src: u64, pager: &mut Pager) -> Result<u32, Error> {
    let mut bytes = [0u8; 4];
    copy_from_user(&mut bytes, src, pager)?;
    Ok(u32::from_le_bytes(bytes))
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
