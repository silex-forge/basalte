//! Reprise en main du processeur laissé par le chargeur : GDT, TSS et IDT
//! propres au noyau (module `trap`), puis retrait de la moitié basse
//! (projection identité du firmware, inscriptible et exécutable sous OVMF).

use core::arch::asm;

use silex_paging::{PhysAddr, clear_lower_half, lower_half_is_clear, root_from_cr3};

use crate::physmap::PhysmapTables;
use crate::trap;

/// Adresse sondée par le scénario `lowhalf` : basse, projetée à l'identique
/// par le firmware tant que la moitié basse n'est pas retirée.
const LOW_PROBE_ADDR: usize = 0x1000;

/// Charge la GDT, le TSS et l'IDT du noyau (`trap::load`), puis retire la
/// moitié basse de l'espace d'adressage. À appeler en tout premier : les
/// tables du firmware (GDT, IDT) vivent dans la moitié basse et deviennent
/// inaccessibles.
///
/// Dès lors, toute exception est décrite par une panique, sur la pile
/// courante tant que les piles de secours n'existent pas
/// (`trap::init_ist_stacks`). Les interruptions masquables restent coupées
/// (`cli` du chargeur).
pub fn take_over() {
    trap::load();
    unmap_lower_half();
}

/// Vrai si la table racine active, relue, n'a plus aucune entrée dans la
/// moitié basse.
pub fn lower_half_is_unmapped() -> bool {
    // SAFETY: seule la racine active, construite par le chargeur dans une
    // trame `LOADER_DATA` projetée, est lue, entrée par entrée ; rien
    // d'autre ne l'emprunte (noyau mono-fil, interruptions coupées).
    let mut tables = unsafe { PhysmapTables::new() };
    lower_half_is_clear(&mut tables, active_root())
}

fn read_cr3() -> u64 {
    let cr3: u64;
    // SAFETY: lecture de `CR3`, sans effet de bord, au niveau 0.
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    cr3
}

/// Adresse physique de la table racine active.
pub fn active_root() -> PhysAddr {
    root_from_cr3(read_cr3())
}

/// Charge `root` dans `CR3`. `CR4.PCIDE` étant nul, l'écriture invalide
/// toutes les entrées de la TLB et des caches des structures de pagination
/// associées au PCID 000H, sauf les pages globales (SDM vol. 3A, 4.10.4.1,
/// « MOV to CR3 ») : rien de l'espace quitté ne reste en cache.
pub fn load_root(root: PhysAddr) {
    // SAFETY: `root` est une racine complète dont la moitié haute est celle
    // du noyau (racine du noyau, ou espace d'un processus qui la copie) :
    // le code, la pile et les données du noyau restent projetés à la même
    // adresse après l'écriture. Adresse alignée sur 4 Kio, bits bas nuls.
    unsafe {
        asm!("mov cr3, {}", in(reg) root.as_u64(), options(nostack, preserves_flags));
    }
}

/// Vrai si `CR4.PCIDE` (bit 17) est actif.
pub fn pcid_enabled() -> bool {
    let cr4: u64;
    // SAFETY: lecture de `CR4`, sans effet de bord, au niveau 0.
    unsafe { asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags)) };
    cr4 & (1 << 17) != 0
}

fn unmap_lower_half() {
    // SAFETY: seule la racine active, construite par le chargeur dans une
    // trame `LOADER_DATA` que la projection physique couvre en écriture,
    // est écrite, entrée par entrée ; rien d'autre ne l'emprunte (noyau
    // mono-fil, interruptions coupées).
    let mut tables = unsafe { PhysmapTables::new() };
    clear_lower_half(&mut tables, active_root());
    flush_tlb();
}

/// Vide la TLB : recharge `CR3`, puis, si `CR4.PGE` est actif, le bascule
/// pour vider aussi les entrées globales et les caches des structures de
/// pagination (SDM vol. 3A, 5.10.4.1).
pub fn flush_tlb() {
    // SAFETY: `CR3` reçoit sa propre valeur : même racine, seule la TLB est
    // vidée. Basculer `CR4.PGE` (bit 7) vide aussi les entrées globales et
    // rétablit la valeur d'origine. Le noyau ne s'exécute que dans la moitié
    // haute, que ce rechargement ne change pas.
    unsafe {
        asm!(
            "mov {tmp}, cr3",
            "mov cr3, {tmp}",
            "mov {tmp}, cr4",
            "btr {tmp}, 7",
            "jnc 2f",
            "mov cr4, {tmp}",
            "bts {tmp}, 7",
            "mov cr4, {tmp}",
            "2:",
            tmp = out(reg) _,
            options(nostack),
        );
    }
}

/// Lit un octet à `LOW_PROBE_ADDR`. Ne revient que si cette adresse est
/// encore projetée ; sinon la faute de page est décrite par une panique.
pub fn probe_low_byte() -> u8 {
    let value: u8;
    // SAFETY: lecture volontairement hors de toute donnée Rust, pour le seul
    // scénario de test `lowhalf` ; un octet lu par `mov` sans écriture, ni
    // pile ni drapeaux touchés. Si la page est projetée, la valeur est un
    // octet quelconque, sans invariant ; sinon la faute arrête la machine.
    unsafe {
        asm!("mov {}, byte ptr [{}]", out(reg_byte) value, in(reg) LOW_PROBE_ADDR, options(nostack, preserves_flags, readonly));
    }
    value
}
