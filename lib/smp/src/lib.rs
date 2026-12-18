//! Démarrage et coordination des processeurs, sans accès au matériel.
//! L'ordre des processeurs est stable, même si leurs annonces arrivent
//! dans un autre ordre. Le cœur du démarrage porte toujours le numéro 0.
#![no_std]
#![forbid(unsafe_code)]

use core::sync::atomic::{AtomicBool, Ordering};

use basalte_boot_info::{MemoryKind, MemoryRegion};

/// Largeur d'un masque de placement.
pub const MAX_CPUS: usize = u64::BITS as usize;
pub const RESCHEDULE: u8 = 251;
pub const RENDEZVOUS: u8 = 252;

/// Les bits bas de l'identifiant APIC qui distinguent deux fils
/// matériels du même cœur. Feuilles CPUID 1FH ou 0BH, niveau SMT.
pub fn smt_shift(eax: u32, ebx: u32, ecx: u32) -> Option<u32> {
    (ebx & 0xFFFF != 0 && (ecx >> 8) & 0xFF == 1).then_some(eax & 31)
}

/// Cœurs sélectionnés dans l'ordre de la MADT après retrait des
/// doublons, des adresses de diffusion et, si nécessaire, des frères.
pub struct Topology {
    ids: [u32; MAX_CPUS],
    count: usize,
    pub siblings: bool,
    pub skipped_smt: usize,
}

impl Topology {
    pub fn select(bsp: u32, ids: &[u32], x2apic: bool, shift: u32, allow_smt: bool) -> Self {
        let mut t = Self {
            ids: [bsp; MAX_CPUS],
            count: 1,
            siblings: false,
            skipped_smt: 0,
        };
        let shift = shift.min(31);
        for &id in ids {
            if id == u32::MAX || (!x2apic && id >= 255) || t.ids().contains(&id) {
                continue;
            }
            if t.ids().iter().any(|&other| other >> shift == id >> shift) {
                if !allow_smt {
                    t.skipped_smt += 1;
                    continue;
                }
                t.siblings = true;
            }
            if t.count == MAX_CPUS {
                break;
            }
            t.ids[t.count] = id;
            t.count += 1;
        }
        t
    }

    pub fn ids(&self) -> &[u32] {
        &self.ids[..self.count]
    }
}

/// ICR de l'APIC local. Le niveau d'affirmation est le bit 14. La
/// séquence pour APIC intégré est celle de la table 10-1 du SDM vol. 3A
/// (253668, 2024), sans la désaffirmation propre aux anciens 82489DX.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ipi {
    Init,
    Startup(u8),
    Fixed(u8),
    /// NMI à un seul cœur : arrêt sur panique, cœur par cœur (un cœur
    /// encore dans son code d'entrée, sans IDT, ne doit pas en recevoir).
    Nmi,
    StopOthers,
}

impl Ipi {
    /// Mot complet pour le MSR x2APIC, ou deux moitiés à écrire dans
    /// l'ordre haut puis bas sur xAPIC. Jamais de diffusion implicite.
    pub fn icr(self, destination: u32, x2apic: bool) -> Option<u64> {
        let command = match self {
            Self::Init => 0x4500,
            Self::Startup(page @ 1..=0x9E) => 0x4600 | u64::from(page),
            Self::Fixed(vector @ 33..=254) => 0x4000 | u64::from(vector),
            Self::Nmi => 0x4400,
            Self::StopOthers => return Some(0x000C_4400),
            _ => return None,
        };
        let high = if x2apic {
            (destination != u32::MAX).then_some(destination)?
        } else {
            (destination < 255).then_some(destination << 24)?
        };
        Some((u64::from(high) << 32) | command)
    }
}

const PAGE: u64 = 4096;

/// Une page de code et quatre de tables d'identité temporaires. Pas
/// besoin qu'elles soient contiguës, ni que la carte soit triée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LowPages {
    pub code: u64,
    pub tables: [u64; 4],
}

impl LowPages {
    /// L'allocateur ignore le premier Mio. Ne jamais emprunter la page
    /// zéro, l'EBDA, ni une page partagée avec une région réservée.
    pub fn find(regions: &[MemoryRegion]) -> Option<Self> {
        let mut available = (1..0x9F).map(|p| p * PAGE).filter(|&p| {
            let mut found = false;
            for r in regions {
                let end = r.start.saturating_add(r.page_count.saturating_mul(PAGE));
                if r.start < p + PAGE && end > p {
                    if r.kind != MemoryKind::Usable || r.start > p || end < p + PAGE {
                        return false;
                    }
                    found = true;
                }
            }
            found
        });
        Some(Self {
            code: available.next()?,
            tables: [
                available.next()?,
                available.next()?,
                available.next()?,
                available.next()?,
            ],
        })
    }

    /// Une entrée par table, de la racine à la feuille. La feuille
    /// d'identité est exécutable et en lecture seule, en mode superviseur.
    pub fn identity(&self) -> [(u64, u64); 4] {
        [
            (self.tables[0], self.tables[1] | 3),
            (self.tables[1], self.tables[2] | 3),
            (self.tables[2], self.tables[3] | 3),
            (self.tables[3] + (self.code / PAGE) * 8, self.code | 1),
        ]
    }
}

/// Disposition de la page d'entrée. Les offsets sont partagés avec
/// l'assembleur et ne dépendent d'aucune adresse de liaison.
pub mod trampoline {
    use super::{LowPages, MAX_CPUS};

    pub const LONG: usize = 256;
    pub const ROOT: usize = 512;
    pub const ENTRY: usize = ROOT + 8;
    pub const TEMP: usize = ENTRY + 8;
    pub const GDTR: usize = TEMP + 8;
    pub const JUMP: usize = GDTR + 8;
    pub const GDT: usize = JUMP + 8;
    pub const LEAF: usize = GDT + 24;
    pub const COUNT: usize = LEAF + 4;
    pub const IDS: usize = COUNT + 4;
    pub const STACKS: usize = IDS + MAX_CPUS * 4;
    const _: () = assert!(STACKS + MAX_CPUS * 8 <= 4096);

    /// `page` contient déjà le code 16 et 64 bits. Ces paramètres sont
    /// immuables pendant toute l'exécution des autres processeurs.
    pub fn prepare(
        page: &mut [u8; 4096],
        low: LowPages,
        root: u64,
        entry: u64,
        cpuid_leaf: u32,
        ids: &[u32],
        stack_top: impl Fn(usize) -> u64,
    ) {
        assert!(!ids.is_empty() && ids.len() <= MAX_CPUS);
        let mut word = |offset: usize, n: u64| {
            page[offset..offset + 8].copy_from_slice(&n.to_le_bytes());
        };
        word(ROOT, root);
        word(ENTRY, entry);
        word(TEMP, low.tables[0]);
        word(GDTR, 23 | (low.code + GDT as u64) << 16);
        word(JUMP, (low.code + LONG as u64) | (8 << 32));
        // Bits « accessed » déjà levés : le processeur n'écrit pas
        // dans la GDT temporaire en lecture seule.
        word(GDT, 0);
        word(GDT + 8, 0x00AF_9B00_0000_FFFF);
        word(GDT + 16, 0x00CF_9300_0000_FFFF);
        word(LEAF, u64::from(cpuid_leaf) | (ids.len() as u64) << 32);
        for (cpu, id) in ids.iter().enumerate() {
            let offset = IDS + cpu * 4;
            page[offset..offset + 4].copy_from_slice(&id.to_le_bytes());
            let offset = STACKS + cpu * 8;
            page[offset..offset + 8].copy_from_slice(&stack_top(cpu).to_le_bytes());
        }
    }
}

/// Borne inférieure du décalage d'un TSC distant. La lecture a eu lieu
/// entre l'envoi et la réponse, donc une latence asymétrique ne suffit
/// pas à conclure au désaccord des horloges.
pub fn skew(before: u64, remote: u64, after: u64) -> u64 {
    remote
        .saturating_sub(after)
        .max(before.saturating_sub(remote))
}

/// Mot d'un verrou tournant sans file (0.17.3) : libre ou pris, rien
/// d'autre. Celui qui le voit libre le prend par compare-échange.
///
/// Les tickets d'avant servaient les cœurs dans l'ordre d'arrivée ; sous
/// un hyperviseur qui suspend un processeur simulé, le verrou rendu
/// attendait ce suivant désigné, et tous les autres avec lui (vu en
/// 0.17.1 : `boot-smp8` sans KVM, hôte trois fois surchargé, plus de
/// 1 500 s sans finir). Sans file, le premier cœur qui tourne et le voit
/// libre le prend. Linux fait de même sous un hyperviseur sans aide aux
/// verrous (`virt_spin_lock`). Prix : aucune équité garantie ; les
/// sections tenues sont courtes.
#[derive(Default)]
pub struct SpinFlag {
    taken: AtomicBool,
}

impl SpinFlag {
    pub const fn new() -> Self {
        Self {
            taken: AtomicBool::new(false),
        }
    }

    /// Vrai si le verrou est libre à cette lecture (sans écrire : l'attente
    /// ne fait pas circuler la ligne de cache entre les cœurs).
    pub fn is_free(&self) -> bool {
        !self.taken.load(Ordering::Relaxed)
    }

    /// Prend le verrou s'il est libre ; vrai si c'est fait.
    pub fn try_take(&self) -> bool {
        self.taken
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    }

    /// Rend le verrou pris par [`SpinFlag::try_take`].
    pub fn release(&self) {
        self.taken.store(false, Ordering::Release);
    }
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod models;
