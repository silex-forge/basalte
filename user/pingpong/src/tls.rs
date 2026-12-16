//! Variables locales au fil de `ping` (0.11.0, exigence A3 de Pyrite) :
//! un `PT_TLS` réel, fait par l'éditeur de liens, que `init` charge
//! (`Pie::write_tls_block`). Les variables sont déclarées en assembleur
//! (`#[thread_local]` est instable sur la chaîne stable) et lues par le
//! modèle « local-exec » (`fs:[x@tpoff]`), celui que `#[thread_local]`
//! produit dans un exécutable statique.

use core::arch::{asm, global_asm};

/// Valeur écrite dans `.tbss` puis relue.
const SEED: u64 = 0x5EED_0FF1_C0DE;

global_asm!(
    ".pushsection .tdata.ping_tls,\"awT\",@progbits",
    ".p2align 4",
    "PING_TDATA: .quad 0x7E57DA7A0011",
    // Adresse absolue : relocation `R_X86_64_RELATIVE` dans `.tdata`,
    // que le bloc reçoit relogée.
    "PING_TPTR: .quad PING_ANCHOR",
    ".popsection",
    ".pushsection .tbss.ping_tls,\"awT\",@nobits",
    ".p2align 3",
    "PING_TBSS: .zero 16",
    ".popsection",
    ".pushsection .rodata.ping_anchor,\"a\",@progbits",
    "PING_ANCHOR: .quad 0",
    ".popsection",
);

/// Ce qui manque, ou `None` si tout est juste.
pub fn check() -> Option<&'static [u8]> {
    let (tdata, tptr, tbss, tbss_hi, me, anchor): (u64, u64, u64, u64, u64, u64);
    // SAFETY: lectures dans le bloc des variables locales du fil, que
    // `init` a projeté et dont `FS` désigne le bloc de contrôle ; aucune
    // écriture.
    unsafe {
        asm!(
            "mov {tdata}, qword ptr fs:[PING_TDATA@tpoff]",
            "mov {tptr}, qword ptr fs:[PING_TPTR@tpoff]",
            "mov {tbss}, qword ptr fs:[PING_TBSS@tpoff]",
            "mov {hi}, qword ptr fs:[PING_TBSS@tpoff + 8]",
            "mov {me}, qword ptr fs:0",
            "lea {anchor}, [rip + PING_ANCHOR]",
            tdata = out(reg) tdata,
            tptr = out(reg) tptr,
            tbss = out(reg) tbss,
            hi = out(reg) tbss_hi,
            me = out(reg) me,
            anchor = out(reg) anchor,
            options(nostack, readonly, preserves_flags),
        );
    }
    if tdata != 0x7E57_DA7A_0011 {
        return Some(b".tdata not copied");
    }
    if tptr != anchor {
        return Some(b".tdata not relocated");
    }
    if tbss != 0 || tbss_hi != 0 {
        return Some(b".tbss not zeroed");
    }
    if me == 0 || me % 16 != 0 {
        return Some(b"fs:0 does not hold the thread pointer");
    }
    let (written, through_fs): (u64, u64);
    // SAFETY: écriture puis lecture d'une variable de `.tbss` du fil
    // courant, par `fs` puis par son adresse `fs:0 + x@tpoff` : les deux
    // désignent le même mot si `fs:0` pointe sur lui-même.
    unsafe {
        asm!(
            "mov qword ptr fs:[PING_TBSS@tpoff], {v}",
            "lea {addr}, [{me} + PING_TBSS@tpoff]",
            "mov {written}, qword ptr [{addr}]",
            "mov qword ptr [{addr} + 8], {v}",
            "mov {through}, qword ptr fs:[PING_TBSS@tpoff + 8]",
            v = in(reg) SEED,
            me = in(reg) me,
            addr = out(reg) _,
            written = out(reg) written,
            through = out(reg) through_fs,
            options(nostack, preserves_flags),
        );
    }
    if written != SEED || through_fs != SEED {
        return Some(b"fs:0 does not point to the block");
    }
    None
}
