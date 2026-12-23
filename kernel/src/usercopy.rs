//! Copies depuis l'espace utilisateur (jalon 1.5) : seul module qui lit la
//! mémoire d'un processus par ses adresses virtuelles. Chaque copie valide
//! sa plage (`basalte_uspace::user_range`), lève `AC` le temps d'un
//! `rep movsb` (`stac`, `clac` : SMAP, SDM vol. 3A, 4.6.1), et une faute
//! de page sur l'adresse utilisateur reprend au point de reprise de la
//! table des exceptions au lieu de paniquer : la copie rend ce qui reste à
//! copier, le pager de l'appelant prend la page paresseuse qui manque
//! (`Kernel::user_fault`) et la copie reprend où elle s'était arrêtée ;
//! sinon `BadAddress`.
//!
//! Aucun appel n'écrit dans la mémoire d'un processus par ses adresses
//! virtuelles (jalon 1.6) : les résultats partent en registres, et les
//! messages passent par la projection physique des tampons de messages,
//! pris à la déclaration. La copie vers l'utilisateur, qui n'avait que
//! l'autotest pour appelant, a été retirée (0.5.7).
//!
//! La table des exceptions ne contient que les instructions de ce module ;
//! [`fixup`] n'est consulté que pour une faute de page venue de l'anneau 0
//! dont l'adresse fautive est une adresse utilisateur.

use core::arch::{asm, global_asm};

use basalte_abi::{ACCESS_READ, Error, IndexClamp};
use basalte_uspace::{is_user_address, user_range};

global_asm!(
    ".pushsection .text.basalte_usercopy,\"ax\",@progbits",
    // `basalte_copy_user(dst = rdi, src = rsi, len = rdx) -> rax` : 0 copié,
    // sinon les octets qui restaient (`rcx`, au moins 1) quand l'octet
    // `len - rax` a fauté. `rep movsb` faute avec `rcx`, `rsi` et `rdi`
    // à jour de ce qui est copié, pour être reprise (SDM vol. 2B, `REP`,
    // écrit de mémoire). La source est la plage utilisateur.
    ".p2align 4",
    ".globl basalte_copy_user",
    ".hidden basalte_copy_user",
    "basalte_copy_user:",
    "mov rcx, rdx",
    "stac",
    // Barrière spéculative (relecture du jalon 1.5, noyau, M2) : le
    // contrôle de plage (`user_range`) est un branchement ; mal prédit,
    // `rep movsb` lirait d'avance une adresse du noyau choisie par
    // l'appelant. `lfence` attend la fin des instructions qui précèdent,
    // branchement résolu compris (Linux : `barrier_nospec` de
    // `copy_from_user`).
    "lfence",
    "basalte_copy_user_fault:",
    "rep movsb",
    "clac",
    "xor eax, eax",
    "ret",
    "basalte_copy_user_fixup:",
    "clac",
    "mov rax, rcx",
    "ret",
    // `basalte_read_user_u32(src = rdi) -> (rax = valeur, rdx = 0)` ou
    // `rdx = 1` si la lecture faute : une seule lecture alignée de 32 bits
    // (atomique, SDM vol. 3A, 9.1.1), pour le mot d'un futex (0.34.0 ;
    // `rep movsb` ne garantit pas une lecture d'un seul tenant).
    ".p2align 4",
    ".globl basalte_read_user_u32",
    ".hidden basalte_read_user_u32",
    "basalte_read_user_u32:",
    "xor edx, edx",
    "stac",
    "lfence",
    "basalte_read_user_u32_fault:",
    "mov eax, dword ptr [rdi]",
    "clac",
    "ret",
    "basalte_read_user_u32_fixup:",
    "clac",
    "xor eax, eax",
    "mov edx, 1",
    "ret",
    // `basalte_read_user_without_stac(src = rdi) -> (rax = valeur, rdx = 0)`
    // ou `rdx = 1` si la lecture faute. Sert seulement à l'autotest de
    // SMAP : sans `stac`, la lecture d'une page utilisateur doit fauter.
    ".p2align 4",
    ".globl basalte_read_user_without_stac",
    ".hidden basalte_read_user_without_stac",
    "basalte_read_user_without_stac:",
    "xor edx, edx",
    "basalte_read_user_without_stac_fault:",
    "mov rax, qword ptr [rdi]",
    "ret",
    "basalte_read_user_without_stac_fixup:",
    "xor eax, eax",
    "mov edx, 1",
    "ret",
    ".popsection",
    ".pushsection .rodata.basalte_usercopy,\"a\",@progbits",
    ".p2align 3",
    ".globl basalte_extable",
    ".hidden basalte_extable",
    "basalte_extable:",
    ".quad basalte_copy_user_fault, basalte_copy_user_fixup",
    ".quad basalte_read_user_without_stac_fault, basalte_read_user_without_stac_fixup",
    ".quad basalte_read_user_u32_fault, basalte_read_user_u32_fixup",
    ".popsection",
);

/// Entrées de la table des exceptions.
const EXTABLE_ENTRIES: usize = 3;

unsafe extern "C" {
    static basalte_extable: [[u64; 2]; EXTABLE_ENTRIES];
    fn basalte_copy_user(dst: *mut u8, src: *const u8, len: usize) -> u64;
    fn basalte_read_user_without_stac(src: u64) -> UnguardedRead;
    fn basalte_read_user_u32(src: u64) -> UnguardedRead;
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
    let table = unsafe { &basalte_extable };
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

/// Copie `dst.len()` octets depuis l'adresse utilisateur `src` de l'espace
/// actif, reprise après chaque page prise par `pager`. `BadAddress` si la
/// plage sort de l'espace utilisateur ou si une page manque (ou n'est pas
/// lisible) et que `pager` ne la prend pas.
pub fn copy_from_user(dst: &mut [u8], src: u64, pager: &mut Pager) -> Result<(), Error> {
    let len = dst.len();
    user_range(src, len as u64).ok_or(Error::BadAddress)?;
    let mut done = 0;
    while done < len {
        // SAFETY: `dst` est un tampon du noyau valide en écriture ;
        // `src..src + len` est dans l'espace utilisateur (vérifié) : une
        // page absente ou interdite faute et reprend au point de reprise,
        // sans rien écrire au-delà de `dst`. `AC` n'est levé que pendant
        // `rep movsb`.
        let left = unsafe {
            basalte_copy_user(
                dst.as_mut_ptr().add(done),
                (src + done as u64) as *const u8,
                len - done,
            )
        } as usize;
        if left == 0 {
            return Ok(());
        }
        // L'octet `len - left` a fauté : sa page est absente ou interdite.
        done = len - left;
        if !pager((src + done as u64) & !0xFFF, ACCESS_READ) {
            return Err(Error::BadAddress);
        }
    }
    Ok(())
}

/// Lit un mot de 8 octets à l'adresse utilisateur `src`.
pub fn read_user_u64(src: u64, pager: &mut Pager) -> Result<u64, Error> {
    let mut bytes = [0u8; 8];
    copy_from_user(&mut bytes, src, pager)?;
    Ok(u64::from_le_bytes(bytes))
}

/// Lit le mot de 4 octets à l'adresse utilisateur `src`, alignée sur 4
/// (`futex_wait`), d'une seule lecture : le mot qu'un autre fil écrit au
/// même moment est vu avant ou après, jamais à moitié. `BadAddress` si
/// `src` n'est pas alignée ou sort de l'espace utilisateur, ou si sa page
/// manque et que `pager` ne la prend pas.
pub fn read_user_u32(src: u64, pager: &mut Pager) -> Result<u32, Error> {
    if !src.is_multiple_of(4) {
        return Err(Error::BadAddress);
    }
    user_range(src, 4).ok_or(Error::BadAddress)?;
    loop {
        // SAFETY: `src` est une adresse utilisateur alignée sur 4 (vérifié)
        // : la lecture rend le mot, ou faute et reprend au point de
        // reprise ; elle n'écrit rien. `AC` n'est levé que le temps de la
        // lecture.
        let read = unsafe { basalte_read_user_u32(src) };
        if read.faulted == 0 {
            return Ok(read.value as u32);
        }
        if !pager(src & !0xFFF, ACCESS_READ) {
            return Err(Error::BadAddress);
        }
    }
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
    let r = unsafe { basalte_read_user_without_stac(src) };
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
