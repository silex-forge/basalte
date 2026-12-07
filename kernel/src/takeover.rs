//! Reprise en main du processeur laissé par le chargeur : GDT et IDT propres
//! au noyau, puis retrait de la moitié basse (projection identité du
//! firmware, inscriptible et exécutable sous OVMF).
//!
//! Tout l'`unsafe` de cette reprise est ici, dans de petites fonctions.

use core::arch::asm;
use core::mem::{size_of, size_of_val};

use silex_paging::{PhysAddr, clear_lower_half, lower_half_is_clear, root_from_cr3};

use crate::physmap::PhysmapTables;

/// Indice du descripteur de code 64 bits dans `GDT`.
const CODE_INDEX: usize = 1;
/// Indice du descripteur de données dans `GDT`.
const DATA_INDEX: usize = 2;

/// GDT du noyau : descripteur nul (indice 0), code 64 bits (`L = 1`),
/// données. Bits « accédé » déjà posés : le processeur n'a jamais à écrire
/// dans cette table, qui peut donc rester en lecture seule (`.rodata`).
static GDT: [u64; 3] = {
    let mut gdt = [0; 3];
    gdt[CODE_INDEX] = 0x00AF_9B00_0000_FFFF;
    gdt[DATA_INDEX] = 0x00CF_9300_0000_FFFF;
    gdt
};

/// Sélecteur de l'entrée `index` de `GDT`, niveau de privilège 0 : décalage
/// de l'entrée dans la table (bits 3 et plus), table globale (bit 2 nul),
/// RPL 0 (bits 0 et 1 nuls).
const fn selector(index: usize) -> u16 {
    assert!(index < GDT.len());
    (index * size_of::<u64>()) as u16
}

/// Sélecteur du segment de code 64 bits.
const KERNEL_CODE: u16 = selector(CODE_INDEX);
/// Sélecteur du segment de données.
const KERNEL_DATA: u16 = selector(DATA_INDEX);
const _: () = assert!(KERNEL_CODE == 0x08 && KERNEL_DATA == 0x10);
// La limite de `lgdt` (taille - 1) tient sur 16 bits.
const _: () = assert!(size_of_val(&GDT) <= 0x1_0000);

/// Opérande de `lgdt` et `lidt` : limite (taille - 1) puis adresse.
#[repr(C, packed)]
struct DescriptorTablePointer {
    limit: u16,
    base: u64,
}

/// Adresse sondée par le scénario `lowhalf` : basse, projetée à l'identique
/// par le firmware tant que la moitié basse n'est pas retirée.
const LOW_PROBE_ADDR: usize = 0x1000;

/// Charge la GDT et l'IDT du noyau, puis retire la moitié basse de l'espace
/// d'adressage. À appeler en tout premier : les tables du firmware (GDT,
/// IDT) vivent dans la moitié basse et deviennent inaccessibles.
///
/// L'IDT chargée est vide (limite 0) : jusqu'au jalon 1.3, toute exception
/// ou interruption non masquable finit en triple faute (arrêt de QEMU avec
/// `-no-reboot`). Les interruptions masquables restent coupées (`cli` du
/// chargeur).
pub fn take_over() {
    load_kernel_gdt();
    load_empty_idt();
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

fn load_kernel_gdt() {
    let pointer = DescriptorTablePointer {
        // Limite = taille - 1 : tient sur 16 bits (assertion ci-dessus).
        limit: (size_of_val(&GDT) - 1) as u16,
        base: GDT.as_ptr() as u64,
    };
    // SAFETY: `pointer` désigne `GDT`, statique (moitié haute, vit autant
    // que le noyau), dont les descripteurs 1 et 2 sont un code 64 bits et
    // des données de niveau 0. Le retour lointain recharge `CS` avec
    // `KERNEL_CODE` et reprend juste après, dans le même code ; les registres
    // de données reçoivent `KERNEL_DATA`. La pile ne sert qu'au retour
    // lointain, qui dépile ce qu'il a empilé.
    //
    // Correct quelle que soit l'attribution des registres : la seule entrée
    // en registre est `pointer`, lue par la première instruction (`lgdt`)
    // et plus jamais ensuite ; les sélecteurs sont des constantes (`const`),
    // pas des registres ; `tmp` est déclaré `out` (et non `lateout`), donc
    // jamais attribué au registre d'une entrée, et il reçoit le sélecteur de
    // données juste avant de le copier dans les registres de segment. Aucun
    // registre n'est ainsi écrit avant la dernière lecture d'une entrée qui
    // pourrait le partager.
    unsafe {
        asm!(
            "lgdt [{pointer}]",
            "push {code}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov {tmp:e}, {data}",
            "mov ds, {tmp:x}",
            "mov es, {tmp:x}",
            "mov ss, {tmp:x}",
            "mov fs, {tmp:x}",
            "mov gs, {tmp:x}",
            pointer = in(reg) &raw const pointer,
            code = const KERNEL_CODE,
            data = const KERNEL_DATA,
            tmp = out(reg) _,
            options(preserves_flags),
        );
    }
}

fn load_empty_idt() {
    let pointer = DescriptorTablePointer { limit: 0, base: 0 };
    // SAFETY: `lidt` ne lit que l'opérande, sur la pile. Une IDT vide rend
    // fatale toute exception (voir `take_over`) ; les interruptions
    // masquables sont coupées depuis le chargeur.
    unsafe {
        asm!("lidt [{}]", in(reg) &raw const pointer, options(readonly, nostack, preserves_flags));
    }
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
/// pour vider aussi les entrées globales.
fn flush_tlb() {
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
/// encore projetée ; sinon la faute de page, sans IDT, finit en triple faute.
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
