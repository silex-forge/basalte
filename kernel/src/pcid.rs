//! PCID par espace (jalon 1.5) : le cache de chaque cœur
//! (`basalte_uspace::PcidCache`, 8 cases, un par cœur depuis 0.16.0) donne à chaque espace utilisateur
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

use basalte_smp::MAX_CPUS;
use basalte_uspace::PcidCache;

use crate::sync::SpinLock;
use crate::{features, takeover};

/// `NOFLUSH` de `CR3` (bit 63 ; Linux, `X86_CR3_PCID_NOFLUSH`).
pub const NOFLUSH: u64 = 1 << 63;

/// Cache de chaque cœur : un PCID ne désigne un espace que sur son cœur.
static CACHE: [SpinLock<PcidCache>; MAX_CPUS] =
    [const { SpinLock::new(PcidCache::new()) }; MAX_CPUS];

/// Cache de ce cœur.
fn cache() -> &'static SpinLock<PcidCache> {
    &CACHE[crate::entry::current_cpu()]
}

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
    if !features::pcid_on() {
        return;
    }
    if value & NOFLUSH == 0 {
        KERNEL_FLUSHES.fetch_add(1, Ordering::Relaxed);
    }
    note_kernel_pcid(value);
    let root = value & !(NOFLUSH | 0xFFF);
    let mut stale = STALE[crate::entry::current_cpu()].lock();
    if let Some(i) = stale.iter().position(|&r| r == root) {
        if value & NOFLUSH != 0 {
            panic!(
                "pcid: a space that lost a translation while inactive was reloaded without a flush"
            );
        }
        stale[i] = 0;
        STALE_RELOADS.fetch_add(1, Ordering::Relaxed);
    }
}

/// PCID (vue du noyau, bit `p` pour le PCID `p`) sous lesquels une
/// traduction de la moitié haute peut être périmée : une projection du
/// noyau (alias de la projection physique scellé ou rendu inscriptible,
/// page retirée) a changé pendant qu'ils n'étaient pas chargés. Tenu sur
/// les valeurs réellement écrites dans `CR3`, sans rien demander au cache
/// (contrôle indépendant de sa logique) : levé pour tout PCID sauf celui de
/// `CR3` par [`kernel_mapping_changed`] (le PCID chargé a reçu `invlpg`),
/// baissé par une écriture de `CR3` sans `NOFLUSH` de ce PCID (qui vide
/// toutes ses entrées non globales). Une écriture avec `NOFLUSH` d'un PCID
/// levé panique. Un par cœur (0.16.0).
static STALE_KERNEL_PCIDS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// [`STALE_KERNEL_PCIDS`] de ce cœur.
fn stale_kernel_pcids() -> &'static AtomicU64 {
    &STALE_KERNEL_PCIDS[crate::entry::current_cpu()]
}

/// Contrôle et tient [`STALE_KERNEL_PCIDS`] pour la valeur `value` écrite
/// dans `CR3` (vue du noyau d'un espace, ou racine du noyau, PCID 0).
pub fn note_kernel_pcid(value: u64) {
    if !features::pcid_on() {
        return;
    }
    let bit = pcid_bit(value & 0xFFF);
    let stale = stale_kernel_pcids().load(Ordering::Relaxed);
    if value & NOFLUSH == 0 {
        stale_kernel_pcids().store(stale & !bit, Ordering::Relaxed);
    } else if stale & bit != 0 {
        panic!(
            "pcid: a kernel mapping changed and a PCID that held it was reloaded without a flush"
        );
    }
}

/// Bit du PCID `pcid` dans [`STALE_KERNEL_PCIDS`] ; le noyau n'emploie
/// que 0 à 8.
fn pcid_bit(pcid: u64) -> u64 {
    if pcid >= 64 {
        panic!("pcid: {pcid} out of the kernel's range");
    }
    1 << pcid
}

/// Note la valeur `value` rangée pour la sortie vers la vue utilisateur.
pub fn note_user_load(value: u64) {
    if features::pcid_on() && value & NOFLUSH == 0 {
        USER_FLUSHES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Espaces qui ont perdu une traduction pendant qu'ils étaient inactifs
/// et n'ont pas été rechargés depuis, notés à part du cache (contrôle
/// indépendant de sa logique) ; 0 : case libre. Pleine, la plus ancienne
/// note est perdue (le contrôle s'affaiblit, ne se trompe pas). Un par
/// cœur (0.16.0) : un autre cœur a vidé toute sa TLB à la demande.
static STALE: [SpinLock<[u64; 16]>; MAX_CPUS] = [const { SpinLock::new([0; 16]) }; MAX_CPUS];
/// Rechargements d'un tel espace, tous vérifiés vidés.
static STALE_RELOADS: AtomicU64 = AtomicU64::new(0);

/// L'espace inactif `root` a perdu une traduction : sa case est évincée,
/// et son prochain chargement devra vider (contrôlé par
/// [`note_kernel_load`]).
pub fn lost_translation(root: u64) {
    cache().lock().invalidate(root);
    if !features::pcid_on() {
        return;
    }
    let mut stale = STALE[crate::entry::current_cpu()].lock();
    if stale.contains(&root) {
        return;
    }
    let free = stale.iter().position(|&r| r == 0).unwrap_or(0);
    stale[free] = root;
}

/// Rechargements d'espaces qui avaient perdu une traduction inactifs,
/// tous vidés.
pub fn stale_reloads() -> u64 {
    STALE_RELOADS.load(Ordering::Relaxed)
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
    let p = cache().lock().assign(root);
    let value = root | u64::from(p.pcid);
    if p.fresh { value } else { value | NOFLUSH }
}

/// PCID de l'espace `root` pour la sortie vers sa vue utilisateur, et s'il
/// faut la vider ; `(0, true)` sans PCID ou hors du cache.
pub fn user_view(root: u64) -> (u64, bool) {
    if !features::pcid_on() {
        return (0, true);
    }
    match cache().lock().user_view(root) {
        Some(p) => (u64::from(p.pcid), p.fresh),
        None => (0, true),
    }
}

/// PCID de l'espace `root`, 0 sans PCID ou hors du cache.
pub fn of(root: u64) -> u64 {
    if !features::pcid_on() {
        return 0;
    }
    cache().lock().pcid_of(root).map_or(0, u64::from)
}

/// Vrai si l'espace `root` a une case.
pub fn cached(root: u64) -> bool {
    cache().lock().pcid_of(root).is_some()
}

/// La prochaine sortie vers `root` vide sa vue utilisateur.
pub fn flush_user_view(root: u64) {
    cache().lock().flush_user_view(root);
}

/// L'espace `root` meurt : sa racine peut resservir ; sa prochaine
/// reprise, sur tout cœur, prend une case neuve, vidée.
pub fn evict(root: u64) {
    for cache in &CACHE {
        cache.lock().invalidate(root);
    }
}

/// Une projection de la moitié haute a été retirée ou réduite (l'appelant
/// a fait `invlpg` dans l'espace actif) : ses traductions peuvent rester
/// sous le PCID de tout autre espace (pages du noyau non globales sous
/// tables isolées), qui est évincé.
pub fn kernel_mapping_changed() {
    let active = takeover::active_root().as_u64();
    cache().lock().invalidate_all_but(active);
    if features::pcid_on() {
        // PCID lu dans `CR3` même, pas dans le cache : seul lui a reçu
        // l'`invlpg` de l'appelant. Les autres cœurs vident toute leur
        // TLB à la demande (`smp::tlb_dirty`).
        let loaded = pcid_bit(crate::cpu::cr3() & 0xFFF);
        stale_kernel_pcids().store(!loaded, Ordering::Relaxed);
    }
}
