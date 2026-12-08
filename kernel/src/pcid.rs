//! PCID par espace (jalon 1.5) : le cache du cœur 0
//! (`silex_uspace::PcidCache`, 8 cases) donne à chaque espace utilisateur
//! chargé un PCID de 1 à 8 (vue du noyau ; vue utilisateur des tables
//! isolées : `pcid | 0x800`). La racine du noyau garde le PCID 0, chargée
//! sans `NOFLUSH` (`takeover::load_root`).
//!
//! Règles (SDM vol. 3A, 4.10.4.1, « MOV to CR3 » : bit 63 levé, aucune
//! entrée du PCID chargé n'est vidée ; baissé, toutes celles du PCID
//! chargé le sont, sauf les globales) :
//! - case neuve : chargement sans `NOFLUSH`, vue utilisateur vidée à la
//!   sortie qui suit ;
//! - case reprise : `NOFLUSH`, les traductions de l'espace restent ;
//! - page retirée d'un espace **inactif** : sa case est évincée
//!   ([`evict`]) ; page retirée de l'espace actif : `invlpg` et `INVPCID`
//!   (ou vidage de sa vue utilisateur à la sortie) ;
//! - projection du noyau changée : toute case sauf l'actif est évincée
//!   ([`kernel_mapping_changed`]) ;
//! - espace mort : sa case est évincée (sa racine peut resservir).
//!
//! Sans PCID (`CR4.PCIDE` baissé), tout chargement de `CR3` vide la TLB
//! (hors globales) : ce module ne fait rien.

use core::sync::atomic::{AtomicU64, Ordering};

use silex_uspace::PcidCache;

use crate::sync::SpinLock;
use crate::{features, takeover};

/// `NOFLUSH` de `CR3` (bit 63 ; Linux, `X86_CR3_PCID_NOFLUSH`).
pub const NOFLUSH: u64 = 1 << 63;

/// Cache du cœur 0 (les autres cœurs : jalon 1.8, un cache chacun).
static CACHE: SpinLock<PcidCache> = SpinLock::new(PcidCache::new());

/// Écritures de `CR3` sans `NOFLUSH` réellement émises par le cœur 0 vers un
/// espace utilisateur : vue du noyau (`takeover::load_space`), vue
/// utilisateur (valeur rangée pour la sortie, `entry::prepare_views`).
/// Comptées sur la valeur écrite, pas sur la décision du cache : un
/// chemin de chargement qui ignorerait la décision se voit ici, sans
/// dépendre de ce que la TLB matérielle garde ou perd. Par cœur au jalon
/// 1.8.
static KERNEL_FLUSHES: AtomicU64 = AtomicU64::new(0);
static USER_FLUSHES: AtomicU64 = AtomicU64::new(0);

/// Note la valeur `value` écrite dans `CR3` pour la vue du noyau d'un
/// espace utilisateur.
pub fn note_kernel_load(value: u64) {
    if features::pcid_on() && value & NOFLUSH == 0 {
        KERNEL_FLUSHES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Note la valeur `value` rangée pour la sortie vers la vue utilisateur.
pub fn note_user_load(value: u64) {
    if features::pcid_on() && value & NOFLUSH == 0 {
        USER_FLUSHES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Vidages émis jusqu'ici : (vue du noyau, vue utilisateur).
pub fn flushes() -> (u64, u64) {
    (
        KERNEL_FLUSHES.load(Ordering::Relaxed),
        USER_FLUSHES.load(Ordering::Relaxed),
    )
}

/// `CR3` (vue du noyau) qui charge l'espace de racine `root`.
pub fn load_value(root: u64) -> u64 {
    if !features::pcid_on() {
        return root;
    }
    let p = CACHE.lock().assign(root);
    let value = root | u64::from(p.pcid);
    if p.fresh { value } else { value | NOFLUSH }
}

/// PCID de l'espace `root` pour la sortie vers sa vue utilisateur, et s'il
/// faut la vider ; `(0, true)` sans PCID ou hors du cache.
pub fn user_view(root: u64) -> (u64, bool) {
    if !features::pcid_on() {
        return (0, true);
    }
    match CACHE.lock().user_view(root) {
        Some(p) => (u64::from(p.pcid), p.fresh),
        None => (0, true),
    }
}

/// PCID de l'espace `root`, 0 sans PCID ou hors du cache.
pub fn of(root: u64) -> u64 {
    if !features::pcid_on() {
        return 0;
    }
    CACHE.lock().pcid_of(root).map_or(0, u64::from)
}

/// Vrai si l'espace `root` a une case.
pub fn cached(root: u64) -> bool {
    CACHE.lock().pcid_of(root).is_some()
}

/// La prochaine sortie vers `root` vide sa vue utilisateur.
pub fn flush_user_view(root: u64) {
    CACHE.lock().flush_user_view(root);
}

/// L'espace `root`, inactif, a perdu une traduction, ou meurt : sa
/// prochaine reprise prend une case neuve, vidée.
pub fn evict(root: u64) {
    CACHE.lock().invalidate(root);
}

/// Une projection de la moitié haute a été retirée ou réduite (l'appelant
/// a fait `invlpg` dans l'espace actif) : ses traductions peuvent rester
/// sous le PCID de tout autre espace (pages du noyau non globales sous
/// tables isolées), qui est évincé.
pub fn kernel_mapping_changed() {
    let active = takeover::active_root().as_u64();
    CACHE.lock().invalidate_all_but(active);
}
